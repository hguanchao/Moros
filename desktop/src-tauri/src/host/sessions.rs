//! 会话域查询：把桌面 `WorkspaceTarget` 解析为 Core 项目根并复用 Core 分页；附带历史图片附件读取与对话事件分页。

use std::path::{Path, PathBuf};

use moros_core::diff::ChangeSummary;
use moros_core::events::{
    Event, EventRecord, FileChangeOp, ImageMediaType, MessageFeedbackPayload, Rating,
};
use moros_core::services::session::{
    ArchivedSessionsPageOptions, SessionListPageOptions, SessionService, SessionServiceError,
};
use moros_core::session::{
    EventPageOptions, EventReadOptions, NewEvent, Session, SessionMeta, normalize_project_root,
};
use moros_core::workspace::assert_workspace_root;
use serde::{Deserialize, Serialize};

use crate::error::RpcError;
use crate::host::app::WorkspaceTarget;
use crate::host::images::media_type_mime;

/// 与旧 IPC `SessionListQuerySchema` 对齐（字符串按 UTF-16 码元计数）。
const MAX_QUERY_UTF16_UNITS: usize = 200;
const MAX_SESSION_ID_UTF16_UNITS: usize = 200;
const MAX_CONVERSATION_EVENTS_LIMIT: usize = 500;
const MAX_FILE_CHANGES_LIMIT: usize = 500;
const MAX_PATH_UTF16_UNITS: usize = 4096;
const MAX_ROOTS: usize = 16;
const MAX_LIMIT: usize = 100;

/// 桌面会话列表查询；字段与 TS `SessionListQuery` 一致。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListQuery {
    pub target: Option<WorkspaceTarget>,
    pub query: Option<String>,
    pub include_archived: Option<bool>,
    pub cursor: Option<usize>,
    pub limit: Option<usize>,
}

/// 会话列表分页结果；字段与 TS `SessionPage` 一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPage {
    pub items: Vec<SessionMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<usize>,
}

/// 桌面归档会话查询；字段与 TS `ArchivedSessionsQuery` 一致。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedSessionsQuery {
    pub query: Option<String>,
    pub project_root: Option<String>,
    pub cursor: Option<usize>,
    pub limit: Option<usize>,
}

/// 归档会话分页结果；字段与 TS `ArchivedSessionPage` 一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedSessionPage {
    pub items: Vec<SessionMeta>,
    pub projects: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<usize>,
}

/// 历史图片附件内容；字段与 TS `AttachmentReadResult` 一致，不返回裸 Base64 `data`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentReadResult {
    pub attachment_id: String,
    pub media_type: ImageMediaType,
    pub width: u32,
    pub height: u32,
    pub data_url: String,
}

/// 折叠输入替换后的对话事件页；字段与 TS `ConversationEventsPage` 一致。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationEventsPage {
    pub events: Vec<EventRecord>,
    pub revision_seq: u64,
    pub last_seq: u64,
}

/// 对话文件变更摘要；字段与 TS `FileChangeSummary` 一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeSummary {
    pub seq: u64,
    pub path: String,
    pub op: FileChangeOp,
    pub ts: String,
}

/// 校验查询参数并按目标归属列出会话；`target` 缺省时查询当前 tasks 工作区。
pub async fn list_sessions(
    service: &SessionService,
    task_root: &str,
    query: SessionListQuery,
) -> Result<SessionPage, RpcError> {
    validate(&query)?;
    let root = resolve_target(task_root, query.target.as_ref()).await?;
    let page = service
        .list_sessions_page(
            Path::new(&root),
            SessionListPageOptions {
                cursor: query.cursor,
                limit: query.limit,
                query: query.query,
                include_archived: query.include_archived.unwrap_or(false),
            },
        )
        .await;
    Ok(SessionPage {
        items: page.items,
        next_cursor: page.next_cursor,
    })
}

/// 跨项目列出归档会话；不依赖当前工作区或租约，复用 Core 归档列表投影。
pub async fn list_archived_sessions(
    service: &SessionService,
    query: ArchivedSessionsQuery,
) -> Result<ArchivedSessionPage, RpcError> {
    validate_query_text(query.query.as_deref())?;
    if let Some(root) = query.project_root.as_deref() {
        validate_path(root)?;
    }
    validate_limit(query.limit)?;
    let page = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            cursor: query.cursor,
            limit: query.limit,
            query: query.query,
            project_root: query.project_root.map(PathBuf::from),
        })
        .await;
    Ok(ArchivedSessionPage {
        items: page.items,
        projects: page.projects,
        next_cursor: page.next_cursor,
    })
}

/// 恢复已归档会话：只接受完整 ID，归档状态与租约保护由 Core 处理。
pub async fn restore_archived_session(
    service: &SessionService,
    id: &str,
) -> Result<Session, RpcError> {
    validate_archived_session_id(id)?;
    service
        .restore_archived_session(id)
        .await
        .map_err(map_archived_session_error)
}

/// 永久删除已归档会话：只接受完整 ID，归档状态与租约保护由 Core 处理。
pub async fn delete_archived_session(
    service: &SessionService,
    id: &str,
) -> Result<Session, RpcError> {
    validate_archived_session_id(id)?;
    service
        .delete_archived_session(id)
        .await
        .map_err(map_archived_session_error)
}

/// 置顶校验：要求完整且存在的会话 ID；只轻量读取元数据，不加载事件流。
pub async fn session_for_pin(service: &SessionService, id: &str) -> Result<Session, RpcError> {
    let resolved = service
        .resolve_session_id(id)
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    if resolved != id {
        return Err(RpcError::new("A full session ID is required"));
    }
    service
        .open_session_for_mutation(&resolved)
        .await
        .map_err(|error| RpcError::new(error.to_string()))
}

/// 读取历史消息图片附件：解析会话并校验归属当前任务根后，按事件引用读取附件并转 dataUrl。
pub async fn read_attachment(
    service: &SessionService,
    task_root: &str,
    session_id: &str,
    attachment_id: &str,
) -> Result<AttachmentReadResult, RpcError> {
    validate_session_id(session_id)?;
    validate_attachment_id(attachment_id)?;
    let session = session_in_project(service, task_root, session_id).await?;
    let content = service
        .read_attachment(&session, attachment_id)
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    Ok(AttachmentReadResult {
        attachment_id: content.attachment_id,
        media_type: content.media_type,
        width: content.width,
        height: content.height,
        data_url: format!(
            "data:{};base64,{}",
            media_type_mime(content.media_type),
            content.data
        ),
    })
}

/// 分页读取输入替换折叠后的对话事件，校验会话归属当前任务根。
pub async fn read_conversation_events_page(
    service: &SessionService,
    task_root: &str,
    session_id: &str,
    before_seq: Option<i64>,
    limit: Option<i64>,
) -> Result<ConversationEventsPage, RpcError> {
    validate_session_id(session_id)?;
    let before_seq = validate_before_seq(before_seq)?;
    let limit = validate_conversation_events_limit(limit)?;
    let session = session_in_project(service, task_root, session_id).await?;
    let page = service
        .read_conversation_events_page(&session, EventPageOptions { before_seq, limit })
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    Ok(ConversationEventsPage {
        events: page.events,
        revision_seq: page.revision_seq,
        last_seq: page.last_seq,
    })
}

/// 读取会话的文件变更摘要（最近 500 条）；缺省会话 ID 在无活动会话时返回与 Electron 一致的错误。
pub async fn read_session_changes(
    service: &SessionService,
    task_root: &str,
    session_id: Option<&str>,
) -> Result<Vec<FileChangeSummary>, RpcError> {
    let Some(session_id) = session_id else {
        return Err(RpcError::new("No session is active"));
    };
    validate_session_id(session_id)?;
    let session = session_in_project(service, task_root, session_id).await?;
    let events = service
        .read_events(&session, EventReadOptions::default())
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    let mut changes: Vec<FileChangeSummary> = events
        .into_iter()
        .filter_map(|record| match record.event {
            Event::FileChanged { payload } => Some(FileChangeSummary {
                seq: record.seq,
                path: payload.path,
                op: payload.op,
                ts: record.ts,
            }),
            _ => None,
        })
        .collect();
    if changes.len() > MAX_FILE_CHANGES_LIMIT {
        changes.drain(..changes.len() - MAX_FILE_CHANGES_LIMIT);
    }
    Ok(changes)
}

/// 读取会话级净变更统计：复用 Core 按路径去重（首个 before → 末个 after）计算增删行。
pub async fn read_session_change_stats(
    service: &SessionService,
    task_root: &str,
    session_id: &str,
) -> Result<ChangeSummary, RpcError> {
    validate_session_id(session_id)?;
    let session = session_in_project(service, task_root, session_id).await?;
    service
        .change_stats(&session)
        .await
        .map_err(|error| RpcError::new(error.to_string()))
}

/// 对某条 `llm.response` 事件写入点赞/点踩/撤销反馈；目标是当前会话里的原始事件 seq。
pub async fn message_feedback(
    service: &SessionService,
    task_root: &str,
    session_id: &str,
    target_seq: i64,
    rating: &str,
) -> Result<(), RpcError> {
    validate_session_id(session_id)?;
    if target_seq <= 0 {
        return Err(RpcError::invalid_request(
            "targetSeq must be a positive integer",
        ));
    }
    let rating = parse_rating(rating)?;
    let session = session_in_project(service, task_root, session_id).await?;
    let events = service
        .read_events(&session, EventReadOptions::default())
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    let target_seq = target_seq as u64;
    let is_response = events.iter().any(|record| {
        record.seq == target_seq && matches!(record.event, Event::LlmResponse { .. })
    });
    if !is_response {
        return Err(RpcError::new(format!(
            "Feedback target is not a response: {target_seq}"
        )));
    }
    session
        .append(NewEvent::new(Event::MessageFeedback {
            payload: MessageFeedbackPayload { target_seq, rating },
        }))
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    Ok(())
}

/// 返回会话全部原始事件（不做输入替换折叠），校验会话归属当前任务根。
pub async fn replay_session(
    service: &SessionService,
    task_root: &str,
    session_id: &str,
) -> Result<Vec<EventRecord>, RpcError> {
    validate_session_id(session_id)?;
    let session = session_in_project(service, task_root, session_id).await?;
    service
        .read_events(&session, EventReadOptions::default())
        .await
        .map_err(|error| RpcError::new(error.to_string()))
}

fn parse_rating(rating: &str) -> Result<Rating, RpcError> {
    match rating {
        "up" => Ok(Rating::Up),
        "down" => Ok(Rating::Down),
        "none" => Ok(Rating::None),
        _ => Err(RpcError::invalid_request(
            "rating must be one of up, down, none",
        )),
    }
}

async fn session_in_project(
    service: &SessionService,
    task_root: &str,
    session_id: &str,
) -> Result<Session, RpcError> {
    let resolved = service
        .resolve_session_id(session_id)
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    let session = service
        .open_session_for_mutation(&resolved)
        .await
        .map_err(|error| RpcError::new(error.to_string()))?;
    let meta = session.meta();
    if normalize_project_root(Path::new(&meta.project_root))
        != normalize_project_root(Path::new(task_root))
    {
        return Err(RpcError::new(format!(
            "Session {} belongs to another project",
            meta.id
        )));
    }
    Ok(session)
}

fn validate_session_id(session_id: &str) -> Result<(), RpcError> {
    if session_id.is_empty() {
        return Err(RpcError::invalid_request("Session ID must not be empty"));
    }
    if session_id.encode_utf16().count() > MAX_SESSION_ID_UTF16_UNITS {
        return Err(RpcError::invalid_request(format!(
            "Session ID must be at most {MAX_SESSION_ID_UTF16_UNITS} characters"
        )));
    }
    Ok(())
}

fn validate_attachment_id(attachment_id: &str) -> Result<(), RpcError> {
    let valid_attachment_id = !attachment_id.is_empty()
        && attachment_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if !valid_attachment_id {
        return Err(RpcError::invalid_request("Invalid attachment ID"));
    }
    Ok(())
}

fn validate_before_seq(before_seq: Option<i64>) -> Result<Option<u64>, RpcError> {
    match before_seq {
        Some(value) if value <= 0 => Err(RpcError::invalid_request(
            "beforeSeq must be a positive integer",
        )),
        Some(value) => Ok(Some(value as u64)),
        None => Ok(None),
    }
}

fn validate_conversation_events_limit(limit: Option<i64>) -> Result<Option<usize>, RpcError> {
    match limit {
        Some(value) if !(1..=MAX_CONVERSATION_EVENTS_LIMIT as i64).contains(&value) => {
            Err(RpcError::invalid_request(format!(
                "limit must be between 1 and {MAX_CONVERSATION_EVENTS_LIMIT}"
            )))
        }
        Some(value) => Ok(Some(value as usize)),
        None => Ok(None),
    }
}

fn map_archived_session_error(error: SessionServiceError) -> RpcError {
    match error {
        SessionServiceError::SessionNotArchived => {
            RpcError::coded("session-not-archived", error.to_string())
        }
        SessionServiceError::SessionBusy => RpcError::coded("session-busy", error.to_string()),
        other => RpcError::new(other.to_string()),
    }
}

pub(crate) async fn resolve_target(
    task_root: &str,
    target: Option<&WorkspaceTarget>,
) -> Result<String, RpcError> {
    match target {
        None | Some(WorkspaceTarget::Tasks) => {
            let root = assert_workspace_root(task_root)
                .await
                .map_err(|_| task_workspace_error())?;
            if normalize_project_root(Path::new(&root))
                != normalize_project_root(Path::new(task_root))
            {
                return Err(task_workspace_error());
            }
            Ok(root)
        }
        Some(WorkspaceTarget::Project { root, .. }) => {
            let canonical = assert_workspace_root(root).await.map_err(|_| {
                RpcError::coded("invalid-project", "The project folder is not accessible")
            })?;
            if normalize_project_root(Path::new(&canonical))
                == normalize_project_root(Path::new(task_root))
            {
                return Err(RpcError::coded(
                    "invalid-project",
                    "The tasks workspace cannot be selected as a project",
                ));
            }
            Ok(canonical)
        }
    }
}

fn task_workspace_error() -> RpcError {
    RpcError::coded(
        "task-workspace-error",
        "The default tasks workspace is not accessible",
    )
}

fn validate(query: &SessionListQuery) -> Result<(), RpcError> {
    validate_query_text(query.query.as_deref())?;
    validate_limit(query.limit)?;
    if let Some(WorkspaceTarget::Project { root, roots }) = &query.target {
        validate_path(root)?;
        if let Some(roots) = roots {
            if roots.is_empty() || roots.len() > MAX_ROOTS {
                return Err(RpcError::invalid_request(format!(
                    "roots must contain 1 to {MAX_ROOTS} paths"
                )));
            }
            for root in roots {
                validate_path(root)?;
            }
        }
    }
    Ok(())
}

fn validate_query_text(query: Option<&str>) -> Result<(), RpcError> {
    if let Some(value) = query
        && value.encode_utf16().count() > MAX_QUERY_UTF16_UNITS
    {
        return Err(RpcError::invalid_request(format!(
            "query must be at most {MAX_QUERY_UTF16_UNITS} characters"
        )));
    }
    Ok(())
}

fn validate_limit(limit: Option<usize>) -> Result<(), RpcError> {
    if let Some(limit) = limit
        && !(1..=MAX_LIMIT).contains(&limit)
    {
        return Err(RpcError::invalid_request(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    Ok(())
}

fn validate_archived_session_id(id: &str) -> Result<(), RpcError> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if !valid {
        return Err(RpcError::invalid_request("invalid archived session id"));
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<(), RpcError> {
    if path.is_empty() || path.encode_utf16().count() > MAX_PATH_UTF16_UNITS {
        return Err(RpcError::invalid_request(format!(
            "path must be 1 to {MAX_PATH_UTF16_UNITS} characters"
        )));
    }
    Ok(())
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
