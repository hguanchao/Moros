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
mod tests {
    use super::*;
    use crate::host::workspace::create_task_workspace;
    use moros_core::session::CreateSessionOptions;

    fn options(id: &str, title: &str) -> CreateSessionOptions {
        CreateSessionOptions {
            id: Some(id.to_owned()),
            title: Some(title.to_owned()),
            ..Default::default()
        }
    }

    fn sorted_ids(page: &SessionPage) -> Vec<&str> {
        let mut ids: Vec<_> = page.items.iter().map(|meta| meta.id.as_str()).collect();
        ids.sort_unstable();
        ids
    }

    #[tokio::test]
    async fn lists_tasks_sessions_with_archive_search_and_pagination() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let manager = service.manager();
        manager
            .create(&task_root, options("a", "Alpha Task"))
            .await
            .unwrap();
        let mut archived = manager
            .create(&task_root, options("b", "Beta alpha"))
            .await
            .unwrap();
        manager.archive(&mut archived, true).await.unwrap();
        manager
            .create(&task_root, options("c", "Gamma"))
            .await
            .unwrap();

        let active = list_sessions(&service, &task_root, SessionListQuery::default())
            .await
            .unwrap();
        assert_eq!(sorted_ids(&active), ["a", "c"]);
        assert_eq!(active.next_cursor, None);

        let with_archived = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                include_archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(sorted_ids(&with_archived), ["a", "b", "c"]);

        let searched = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                query: Some("ALPHA".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(sorted_ids(&searched), ["a"]);

        let searched_archived = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                query: Some("alpha".to_owned()),
                include_archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(sorted_ids(&searched_archived), ["a", "b"]);

        let first = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                target: Some(WorkspaceTarget::Tasks),
                include_archived: Some(true),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.next_cursor, Some(1));
        let value = serde_json::to_value(&first).unwrap();
        assert_eq!(value["nextCursor"], 1);
        let item = &value["items"][0];
        assert!(matches!(
            item["mode"].as_str(),
            Some("standard" | "creator")
        ));
        assert_eq!(item["archived"], false);
        assert_eq!(item["projectRoot"], task_root.as_str());
        assert!(item["createdAt"].is_string());
        assert!(item["updatedAt"].is_string());
        assert!(item.get("workspaceRoot").is_none());
        assert!(item.get("roots").is_none());
        assert!(item.get("forkedFrom").is_none());

        let second = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                target: Some(WorkspaceTarget::Tasks),
                include_archived: Some(true),
                cursor: Some(1),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.next_cursor, Some(2));

        let last = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                target: Some(WorkspaceTarget::Tasks),
                include_archived: Some(true),
                cursor: Some(2),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(last.items.len(), 1);
        assert_eq!(last.next_cursor, None);
        let last_value = serde_json::to_value(&last).unwrap();
        assert!(last_value.get("nextCursor").is_none());
    }

    #[tokio::test]
    async fn project_target_reads_only_that_project() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let project_dir = temp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let project_root = assert_workspace_root(&project_dir).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let manager = service.manager();
        manager
            .create(&task_root, options("task-1", "Task"))
            .await
            .unwrap();
        manager
            .create(&project_root, options("project-1", "Project"))
            .await
            .unwrap();

        let page = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                target: Some(WorkspaceTarget::Project {
                    root: project_root.clone(),
                    roots: Some(vec![project_root.clone()]),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(sorted_ids(&page), ["project-1"]);
        assert_eq!(page.items[0].project_root, project_root);
    }

    #[tokio::test]
    async fn rejects_inaccessible_targets_with_contract_error_codes() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));

        let error = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                target: Some(WorkspaceTarget::Project {
                    root: task_root.clone(),
                    roots: None,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-project"));
        assert_eq!(
            error.message,
            "The tasks workspace cannot be selected as a project"
        );

        let missing = temp.path().join("missing");
        let error = list_sessions(
            &service,
            &task_root,
            SessionListQuery {
                target: Some(WorkspaceTarget::Project {
                    root: missing.to_string_lossy().into_owned(),
                    roots: None,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-project"));
        assert_eq!(error.message, "The project folder is not accessible");

        let file = temp.path().join("not-a-directory");
        std::fs::write(&file, "x").unwrap();
        let bad_task_root = file.to_string_lossy().into_owned();
        for target in [None, Some(WorkspaceTarget::Tasks)] {
            let error = list_sessions(
                &service,
                &bad_task_root,
                SessionListQuery {
                    target,
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
            assert_eq!(error.code.as_deref(), Some("task-workspace-error"));
            assert_eq!(
                error.message,
                "The default tasks workspace is not accessible"
            );
        }
    }

    #[tokio::test]
    async fn rejects_out_of_contract_query_fields() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));

        let invalid_queries = [
            SessionListQuery {
                limit: Some(0),
                ..Default::default()
            },
            SessionListQuery {
                limit: Some(101),
                ..Default::default()
            },
            SessionListQuery {
                query: Some("a".repeat(201)),
                ..Default::default()
            },
            SessionListQuery {
                target: Some(WorkspaceTarget::Project {
                    root: String::new(),
                    roots: None,
                }),
                ..Default::default()
            },
            SessionListQuery {
                target: Some(WorkspaceTarget::Project {
                    root: task_root.clone(),
                    roots: Some(Vec::new()),
                }),
                ..Default::default()
            },
            SessionListQuery {
                target: Some(WorkspaceTarget::Project {
                    root: task_root.clone(),
                    roots: Some(vec![task_root.clone(); 17]),
                }),
                ..Default::default()
            },
        ];
        for query in invalid_queries {
            let error = list_sessions(&service, &task_root, query)
                .await
                .unwrap_err();
            assert_eq!(
                error.code.as_deref(),
                Some("invalid-request"),
                "{}",
                error.message
            );
        }
    }

    fn sorted_archived_ids(page: &ArchivedSessionPage) -> Vec<&str> {
        let mut ids: Vec<_> = page.items.iter().map(|meta| meta.id.as_str()).collect();
        ids.sort_unstable();
        ids
    }

    #[tokio::test]
    async fn lists_archived_sessions_across_projects_with_filters_and_pagination() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let project_dir = temp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let project_root = assert_workspace_root(&project_dir).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let manager = service.manager();
        let mut task_archived = manager
            .create(&task_root, options("task-archived", "Alpha Old"))
            .await
            .unwrap();
        manager.archive(&mut task_archived, true).await.unwrap();
        manager
            .create(&task_root, options("task-active", "Alpha Active"))
            .await
            .unwrap();
        let mut project_archived = manager
            .create(&project_root, options("project-archived", "Beta Old"))
            .await
            .unwrap();
        manager.archive(&mut project_archived, true).await.unwrap();

        let all = list_archived_sessions(
            &service,
            ArchivedSessionsQuery {
                limit: Some(50),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            sorted_archived_ids(&all),
            ["project-archived", "task-archived"]
        );
        let mut expected_projects = vec![project_root.clone(), task_root.clone()];
        expected_projects.sort();
        assert_eq!(all.projects, expected_projects);
        assert_eq!(all.next_cursor, None);

        let searched = list_archived_sessions(
            &service,
            ArchivedSessionsQuery {
                query: Some("ALPHA".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(sorted_archived_ids(&searched), ["task-archived"]);
        assert_eq!(searched.projects, expected_projects);

        let by_project = list_archived_sessions(
            &service,
            ArchivedSessionsQuery {
                project_root: Some(project_root.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(sorted_archived_ids(&by_project), ["project-archived"]);

        let combined = list_archived_sessions(
            &service,
            ArchivedSessionsQuery {
                query: Some("beta".to_owned()),
                project_root: Some(project_root.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(sorted_archived_ids(&combined), ["project-archived"]);

        let excluded = list_archived_sessions(
            &service,
            ArchivedSessionsQuery {
                query: Some("alpha".to_owned()),
                project_root: Some(project_root),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(excluded.items.is_empty());

        let first = list_archived_sessions(
            &service,
            ArchivedSessionsQuery {
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.next_cursor, Some(1));
        let value = serde_json::to_value(&first).unwrap();
        assert_eq!(value["nextCursor"], 1);
        assert!(value["items"].is_array());
        assert!(value["projects"].is_array());
        let item = &value["items"][0];
        assert_eq!(item["archived"], true);
        assert!(matches!(
            item["mode"].as_str(),
            Some("standard" | "creator")
        ));
        assert!(item["projectRoot"].is_string());
        assert!(item["createdAt"].is_string());
        assert!(item["updatedAt"].is_string());
        assert!(item.get("workspaceRoot").is_none());
        assert!(item.get("roots").is_none());
        assert!(item.get("forkedFrom").is_none());

        let last = list_archived_sessions(
            &service,
            ArchivedSessionsQuery {
                cursor: Some(1),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(last.items.len(), 1);
        assert_eq!(last.next_cursor, None);
        let last_value = serde_json::to_value(&last).unwrap();
        assert!(last_value.get("nextCursor").is_none());
    }

    #[tokio::test]
    async fn rejects_out_of_contract_archived_query_fields() {
        let service = SessionService::new(tempfile::tempdir().unwrap().path().join("data"));
        let invalid_queries = [
            ArchivedSessionsQuery {
                limit: Some(0),
                ..Default::default()
            },
            ArchivedSessionsQuery {
                limit: Some(101),
                ..Default::default()
            },
            ArchivedSessionsQuery {
                query: Some("a".repeat(201)),
                ..Default::default()
            },
            ArchivedSessionsQuery {
                project_root: Some(String::new()),
                ..Default::default()
            },
            ArchivedSessionsQuery {
                project_root: Some("a".repeat(4097)),
                ..Default::default()
            },
        ];
        for query in invalid_queries {
            let error = list_archived_sessions(&service, query).await.unwrap_err();
            assert_eq!(
                error.code.as_deref(),
                Some("invalid-request"),
                "{}",
                error.message
            );
        }
    }

    #[tokio::test]
    async fn restores_archived_session_and_rejects_non_archived_or_invalid_ids() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let manager = service.manager();
        let mut archived = manager
            .create(&task_root, options("restore-me", "Restorable"))
            .await
            .unwrap();
        manager.archive(&mut archived, true).await.unwrap();
        manager
            .create(&task_root, options("active-1", "Active"))
            .await
            .unwrap();

        let before = list_archived_sessions(&service, ArchivedSessionsQuery::default())
            .await
            .unwrap();
        assert_eq!(sorted_archived_ids(&before), ["restore-me"]);

        let restored = restore_archived_session(&service, "restore-me")
            .await
            .unwrap();
        assert_eq!(restored.meta().id, "restore-me");
        assert!(!restored.meta().archived);
        let after = list_archived_sessions(&service, ArchivedSessionsQuery::default())
            .await
            .unwrap();
        assert!(after.items.is_empty());
        let active = list_sessions(&service, &task_root, SessionListQuery::default())
            .await
            .unwrap();
        assert_eq!(sorted_ids(&active), ["active-1", "restore-me"]);
        assert!(active.items.iter().all(|meta| !meta.archived));

        let error = restore_archived_session(&service, "restore-me")
            .await
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("session-not-archived"));
        assert_eq!(error.message, "Session is not archived");

        let error = restore_archived_session(&service, "missing-id")
            .await
            .unwrap_err();
        assert_eq!(error.code, None);
        assert!(!error.message.is_empty());

        let too_long = "a".repeat(65);
        for id in ["", "a/b", "a b", "会话", too_long.as_str()] {
            let error = restore_archived_session(&service, id).await.unwrap_err();
            assert_eq!(
                error.code.as_deref(),
                Some("invalid-request"),
                "{id}: {}",
                error.message
            );
        }
    }

    async fn create_attached_session(
        service: &SessionService,
        project_root: &Path,
        id: &str,
        attachment_id: &str,
        bytes: &[u8],
    ) -> Session {
        use moros_core::events::{Event, ImageMediaType, UserInputImage, UserInputPayload};
        use moros_core::session::{AttachmentStore, NewEvent};

        let session = service
            .manager()
            .create(project_root, options(id, "With Image"))
            .await
            .unwrap();
        AttachmentStore::new()
            .put(session.directory(), attachment_id, bytes)
            .await
            .unwrap();
        session
            .append(NewEvent::new(Event::UserInput {
                payload: UserInputPayload {
                    text: "look".to_owned(),
                    images: Some(vec![UserInputImage {
                        attachment_id: attachment_id.to_owned(),
                        media_type: ImageMediaType::Png,
                        width: 10,
                        height: 20,
                        bytes: bytes.len() as u32,
                        source_url: None,
                    }]),
                    replaces_input_seq: None,
                },
            }))
            .await
            .unwrap();
        session
    }

    #[tokio::test]
    async fn reads_attachment_and_enforces_session_scope() {
        use base64::Engine as _;
        use moros_core::events::ImageMediaType;

        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let bytes = [0x89, b'P', b'N', b'G'];
        create_attached_session(&service, Path::new(&task_root), "attach-1", "img_1", &bytes).await;

        let result = read_attachment(&service, &task_root, "attach-1", "img_1")
            .await
            .unwrap();
        assert_eq!(result.attachment_id, "img_1");
        assert_eq!(result.media_type, ImageMediaType::Png);
        assert_eq!(result.width, 10);
        assert_eq!(result.height, 20);
        let expected = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        assert_eq!(result.data_url, expected);
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(value["attachmentId"], "img_1");
        assert_eq!(value["mediaType"], "image/png");
        assert_eq!(value["width"], 10);
        assert_eq!(value["height"], 20);
        assert_eq!(value["dataUrl"], expected);
        assert!(value.get("data").is_none());

        let by_prefix = read_attachment(&service, &task_root, "attach", "img_1")
            .await
            .unwrap();
        assert_eq!(by_prefix, result);

        let unknown = read_attachment(&service, &task_root, "attach-1", "missing")
            .await
            .unwrap_err();
        assert_eq!(unknown.code, None);
        assert_eq!(unknown.message, "Unknown attachment: missing");

        let other_project = temp.path().join("other");
        std::fs::create_dir_all(&other_project).unwrap();
        let other_root = assert_workspace_root(&other_project).await.unwrap();
        create_attached_session(&service, Path::new(&other_root), "other-1", "img_2", &bytes).await;
        let denied = read_attachment(&service, &task_root, "other-1", "img_2")
            .await
            .unwrap_err();
        assert_eq!(denied.code, None);
        assert_eq!(denied.message, "Session other-1 belongs to another project");
    }

    #[tokio::test]
    async fn attachment_read_validates_session_and_attachment_ids() {
        let temp = tempfile::tempdir().unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let task_root = temp.path().join("tasks").to_string_lossy().into_owned();

        for (session_id, attachment_id, expected) in [
            ("", "img_1", "Session ID must not be empty"),
            ("session-1", "", "Invalid attachment ID"),
            ("session-1", "bad/id", "Invalid attachment ID"),
            ("session-1", "img id", "Invalid attachment ID"),
            ("session-1", "img.1", "Invalid attachment ID"),
            ("session-1", "附件", "Invalid attachment ID"),
        ] {
            let error = read_attachment(&service, &task_root, session_id, attachment_id)
                .await
                .unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert_eq!(error.message, expected);
        }

        let too_long_session = "a".repeat(MAX_SESSION_ID_UTF16_UNITS + 1);
        let error = read_attachment(&service, &task_root, &too_long_session, "img_1")
            .await
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert_eq!(error.message, "Session ID must be at most 200 characters");

        let max_session = "a".repeat(MAX_SESSION_ID_UTF16_UNITS);
        let error = read_attachment(&service, &task_root, &max_session, "img_1")
            .await
            .unwrap_err();
        assert_eq!(error.code, None);
        assert_ne!(error.code.as_deref(), Some("invalid-request"));
    }

    async fn append_text_input(session: &Session, text: &str, replaces_input_seq: Option<u64>) {
        use moros_core::events::{Event, UserInputPayload};
        use moros_core::session::NewEvent;

        session
            .append(NewEvent::new(Event::UserInput {
                payload: UserInputPayload {
                    text: text.to_owned(),
                    images: None,
                    replaces_input_seq,
                },
            }))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn reads_folded_conversation_events_page_and_enforces_project_scope() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let session = service
            .manager()
            .create(Path::new(&task_root), options("events-1", "Events"))
            .await
            .unwrap();
        append_text_input(&session, "old", None).await;
        append_text_input(&session, "new", Some(2)).await;
        append_text_input(&session, "third", None).await;
        append_text_input(&session, "fourth", None).await;

        let tail = read_conversation_events_page(&service, &task_root, "events-1", None, Some(2))
            .await
            .unwrap();
        let tail_seqs: Vec<u64> = tail.events.iter().map(|event| event.seq).collect();
        assert_eq!(tail_seqs, [4, 5]);
        assert_eq!(tail.revision_seq, 3);
        assert_eq!(tail.last_seq, 5);

        let older =
            read_conversation_events_page(&service, &task_root, "events-1", Some(4), Some(2))
                .await
                .unwrap();
        let older_seqs: Vec<u64> = older.events.iter().map(|event| event.seq).collect();
        assert_eq!(older_seqs, [1, 3]);
        assert_eq!(older.revision_seq, 3);
        assert_eq!(older.last_seq, 5);
        let value = serde_json::to_value(&older).unwrap();
        assert_eq!(value["revisionSeq"], 3);
        assert_eq!(value["lastSeq"], 5);
        assert!(value.get("revision_seq").is_none());
        assert_eq!(value["events"][1]["seq"], 3);
        assert_eq!(value["events"][1]["type"], "user.input");
        assert_eq!(value["events"][1]["payload"]["text"], "new");

        let by_prefix =
            read_conversation_events_page(&service, &task_root, "events", Some(4), Some(2))
                .await
                .unwrap();
        assert_eq!(by_prefix, older);

        let other_project = temp.path().join("other");
        std::fs::create_dir_all(&other_project).unwrap();
        let other_root = assert_workspace_root(&other_project).await.unwrap();
        service
            .manager()
            .create(
                Path::new(&other_root),
                options("other-events-1", "Other Events"),
            )
            .await
            .unwrap();
        let denied =
            read_conversation_events_page(&service, &task_root, "other-events-1", None, None)
                .await
                .unwrap_err();
        assert_eq!(denied.code, None);
        assert_eq!(
            denied.message,
            "Session other-events-1 belongs to another project"
        );
    }

    #[tokio::test]
    async fn conversation_events_validates_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let task_root = temp.path().join("tasks").to_string_lossy().into_owned();

        for (session_id, before_seq, limit, expected) in [
            ("", None, None, "Session ID must not be empty"),
            (
                "session-1",
                Some(0),
                None,
                "beforeSeq must be a positive integer",
            ),
            (
                "session-1",
                Some(-5),
                None,
                "beforeSeq must be a positive integer",
            ),
            (
                "session-1",
                None,
                Some(0),
                "limit must be between 1 and 500",
            ),
            (
                "session-1",
                None,
                Some(501),
                "limit must be between 1 and 500",
            ),
            (
                "session-1",
                None,
                Some(-1),
                "limit must be between 1 and 500",
            ),
        ] {
            let error =
                read_conversation_events_page(&service, &task_root, session_id, before_seq, limit)
                    .await
                    .unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert_eq!(error.message, expected);
        }

        let too_long_session = "a".repeat(MAX_SESSION_ID_UTF16_UNITS + 1);
        let error =
            read_conversation_events_page(&service, &task_root, &too_long_session, None, None)
                .await
                .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert_eq!(error.message, "Session ID must be at most 200 characters");

        let max_session = "a".repeat(MAX_SESSION_ID_UTF16_UNITS);
        let error =
            read_conversation_events_page(&service, &task_root, &max_session, Some(1), Some(500))
                .await
                .unwrap_err();
        assert_eq!(error.code, None);
        assert_ne!(error.code.as_deref(), Some("invalid-request"));
    }

    async fn append_llm_response(session: &Session) -> u64 {
        use moros_core::events::{Event, LlmResponsePayload, Usage};
        use moros_core::session::NewEvent;

        session
            .append(NewEvent::new(Event::LlmResponse {
                payload: LlmResponsePayload {
                    text: "answer".to_owned(),
                    reasoning: None,
                    tool_calls: Vec::new(),
                    consumed_task_ids: None,
                    usage: Usage::default(),
                    stop_reason: "stop".to_owned(),
                },
            }))
            .await
            .unwrap()
            .seq
    }

    #[tokio::test]
    async fn message_feedback_appends_events_and_enforces_target_scope() {
        use moros_core::events::{Event, MessageFeedbackPayload, Rating};

        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let data_root = temp.path().join("data");
        let service = SessionService::new(&data_root);
        let session = service
            .manager()
            .create(Path::new(&task_root), options("feedback-1", "Feedback"))
            .await
            .unwrap();
        append_text_input(&session, "question", None).await;
        let before = service
            .read_events(&session, EventReadOptions::default())
            .await
            .unwrap();
        let input_seq = before
            .iter()
            .find(|record| matches!(record.event, Event::UserInput { .. }))
            .unwrap()
            .seq;
        let response_seq = append_llm_response(&session).await;

        for rating in ["up", "down", "none"] {
            message_feedback(
                &service,
                &task_root,
                "feedback",
                response_seq as i64,
                rating,
            )
            .await
            .unwrap();
        }

        let current = service
            .open_session_for_mutation("feedback-1")
            .await
            .unwrap();
        let events = service
            .read_events(&current, EventReadOptions::default())
            .await
            .unwrap();
        let feedbacks: Vec<&EventRecord> = events
            .iter()
            .filter(|record| matches!(&record.event, Event::MessageFeedback { .. }))
            .collect();
        assert_eq!(feedbacks.len(), 3);
        let expected = [Rating::Up, Rating::Down, Rating::None];
        for (record, rating) in feedbacks.iter().zip(expected) {
            assert_eq!(
                record.event,
                Event::MessageFeedback {
                    payload: MessageFeedbackPayload {
                        target_seq: response_seq,
                        rating,
                    },
                }
            );
        }
        let value = serde_json::to_value(feedbacks[0]).unwrap();
        assert_eq!(value["type"], "message.feedback");
        assert_eq!(value["payload"]["targetSeq"], response_seq);
        assert_eq!(value["payload"]["rating"], "up");
        assert!(value["payload"].get("target_seq").is_none());
        let count = events.len();

        let restarted = SessionService::new(&data_root);
        let reopened = restarted
            .open_session_for_mutation("feedback-1")
            .await
            .unwrap();
        let persisted = restarted
            .read_events(&reopened, EventReadOptions::default())
            .await
            .unwrap();
        let persisted_ratings: Vec<Rating> = persisted
            .iter()
            .filter_map(|record| match &record.event {
                Event::MessageFeedback { payload } => Some(payload.rating),
                _ => None,
            })
            .collect();
        assert_eq!(
            persisted_ratings,
            vec![Rating::Up, Rating::Down, Rating::None]
        );

        for invalid_target in [input_seq, response_seq + 100] {
            let error = message_feedback(
                &service,
                &task_root,
                "feedback-1",
                invalid_target as i64,
                "up",
            )
            .await
            .unwrap_err();
            assert_eq!(error.code, None);
            assert_eq!(
                error.message,
                format!("Feedback target is not a response: {invalid_target}")
            );
        }

        let other_project = temp.path().join("other");
        std::fs::create_dir_all(&other_project).unwrap();
        let other_root = assert_workspace_root(&other_project).await.unwrap();
        let other_session = service
            .manager()
            .create(
                Path::new(&other_root),
                options("other-feedback-1", "Other Feedback"),
            )
            .await
            .unwrap();
        let other_response_seq = append_llm_response(&other_session).await;
        let denied = message_feedback(
            &service,
            &task_root,
            "other-feedback-1",
            other_response_seq as i64,
            "up",
        )
        .await
        .unwrap_err();
        assert_eq!(denied.code, None);
        assert_eq!(
            denied.message,
            "Session other-feedback-1 belongs to another project"
        );

        let unchanged = service
            .open_session_for_mutation("feedback-1")
            .await
            .unwrap();
        let events_after_errors = service
            .read_events(&unchanged, EventReadOptions::default())
            .await
            .unwrap();
        assert_eq!(events_after_errors.len(), count);
    }

    #[tokio::test]
    async fn message_feedback_validates_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let task_root = temp.path().join("tasks").to_string_lossy().into_owned();

        for (session_id, target_seq, rating, expected) in [
            ("", 1, "up", "Session ID must not be empty"),
            ("session-1", 0, "up", "targetSeq must be a positive integer"),
            (
                "session-1",
                -1,
                "up",
                "targetSeq must be a positive integer",
            ),
            ("session-1", 1, "", "rating must be one of up, down, none"),
            ("session-1", 1, "UP", "rating must be one of up, down, none"),
            (
                "session-1",
                1,
                "love",
                "rating must be one of up, down, none",
            ),
        ] {
            let error = message_feedback(&service, &task_root, session_id, target_seq, rating)
                .await
                .unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert_eq!(error.message, expected);
        }

        let too_long_session = "a".repeat(MAX_SESSION_ID_UTF16_UNITS + 1);
        let error = message_feedback(&service, &task_root, &too_long_session, 1, "up")
            .await
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert_eq!(error.message, "Session ID must be at most 200 characters");

        let max_session = "a".repeat(MAX_SESSION_ID_UTF16_UNITS);
        let error = message_feedback(&service, &task_root, &max_session, 1, "up")
            .await
            .unwrap_err();
        assert_eq!(error.code, None);
        assert_ne!(error.code.as_deref(), Some("invalid-request"));
    }

    #[tokio::test]
    async fn replay_session_returns_raw_events_and_enforces_project_scope() {
        use moros_core::events::Event;

        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let session = service
            .manager()
            .create(Path::new(&task_root), options("replay-1", "Replay"))
            .await
            .unwrap();
        append_text_input(&session, "first", None).await;
        append_text_input(&session, "revised", Some(2)).await;
        let response_seq = append_llm_response(&session).await;
        message_feedback(&service, &task_root, "replay-1", response_seq as i64, "up")
            .await
            .unwrap();

        let events = replay_session(&service, &task_root, "replay")
            .await
            .unwrap();
        let seqs: Vec<u64> = events.iter().map(|event| event.seq).collect();
        assert_eq!(seqs, [1, 2, 3, 4, 5]);
        let inputs: Vec<&str> = events
            .iter()
            .filter_map(|record| match &record.event {
                Event::UserInput { payload } => Some(payload.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(inputs, ["first", "revised"]);
        assert!(events.iter().any(|record| matches!(
            &record.event,
            Event::MessageFeedback { payload } if payload.target_seq == response_seq
        )));
        let value = serde_json::to_value(&events).unwrap();
        assert_eq!(value[2]["type"], "user.input");
        assert_eq!(value[2]["payload"]["text"], "revised");
        assert_eq!(value[4]["type"], "message.feedback");
        assert_eq!(value[4]["payload"]["targetSeq"], response_seq);

        let empty = replay_session(&service, &task_root, "").await.unwrap_err();
        assert_eq!(empty.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty.message, "Session ID must not be empty");
        let too_long = "a".repeat(MAX_SESSION_ID_UTF16_UNITS + 1);
        let too_long = replay_session(&service, &task_root, &too_long)
            .await
            .unwrap_err();
        assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
        assert_eq!(
            too_long.message,
            "Session ID must be at most 200 characters"
        );

        let other_project = temp.path().join("other");
        std::fs::create_dir_all(&other_project).unwrap();
        let other_root = assert_workspace_root(&other_project).await.unwrap();
        service
            .manager()
            .create(
                Path::new(&other_root),
                options("other-replay-1", "Other Replay"),
            )
            .await
            .unwrap();
        let denied = replay_session(&service, &task_root, "other-replay-1")
            .await
            .unwrap_err();
        assert_eq!(denied.code, None);
        assert_eq!(
            denied.message,
            "Session other-replay-1 belongs to another project"
        );
    }

    async fn append_file_change(session: &Session, path: &str, op: FileChangeOp) -> u64 {
        use moros_core::events::{Event, FileChangedPayload};
        use moros_core::session::NewEvent;

        session
            .append(NewEvent::new(Event::FileChanged {
                payload: FileChangedPayload {
                    path: path.to_owned(),
                    op,
                    before: None,
                    after: None,
                    snapshot_id: format!("snap-{path}"),
                },
            }))
            .await
            .unwrap()
            .seq
    }

    #[tokio::test]
    async fn read_session_changes_maps_file_events_and_enforces_scope() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let session = service
            .manager()
            .create(Path::new(&task_root), options("changes-1", "Changes"))
            .await
            .unwrap();
        append_text_input(&session, "question", None).await;
        append_file_change(&session, "src/a.ts", FileChangeOp::Create).await;
        append_file_change(&session, "src/b.ts", FileChangeOp::Modify).await;
        append_file_change(&session, "src/a.ts", FileChangeOp::Delete).await;
        let raw = service
            .read_events(&session, EventReadOptions::default())
            .await
            .unwrap();
        let expected_ts: Vec<&str> = raw
            .iter()
            .filter(|record| matches!(record.event, Event::FileChanged { .. }))
            .map(|record| record.ts.as_str())
            .collect();

        let changes = read_session_changes(&service, &task_root, Some("changes"))
            .await
            .unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(
            changes.iter().map(|change| change.seq).collect::<Vec<_>>(),
            [3, 4, 5]
        );
        assert_eq!(
            changes
                .iter()
                .map(|change| change.path.as_str())
                .collect::<Vec<_>>(),
            ["src/a.ts", "src/b.ts", "src/a.ts"]
        );
        assert_eq!(
            changes.iter().map(|change| change.op).collect::<Vec<_>>(),
            [
                FileChangeOp::Create,
                FileChangeOp::Modify,
                FileChangeOp::Delete
            ]
        );
        assert_eq!(
            changes
                .iter()
                .map(|change| change.ts.as_str())
                .collect::<Vec<_>>(),
            expected_ts
        );
        let value = serde_json::to_value(&changes).unwrap();
        assert_eq!(value[0]["op"], "create");
        assert_eq!(value[0]["path"], "src/a.ts");
        assert_eq!(value[0]["seq"], 3);
        assert!(value[0].get("ts").is_some());
        assert_eq!(value[2]["op"], "delete");
        assert!(value[0].get("before").is_none());
        assert!(value[0].get("snapshotId").is_none());

        let missing = read_session_changes(&service, &task_root, None)
            .await
            .unwrap_err();
        assert_eq!(missing.code, None);
        assert_eq!(missing.message, "No session is active");
        let empty = read_session_changes(&service, &task_root, Some(""))
            .await
            .unwrap_err();
        assert_eq!(empty.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty.message, "Session ID must not be empty");
        let too_long = "a".repeat(MAX_SESSION_ID_UTF16_UNITS + 1);
        let too_long = read_session_changes(&service, &task_root, Some(&too_long))
            .await
            .unwrap_err();
        assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
        assert_eq!(
            too_long.message,
            "Session ID must be at most 200 characters"
        );

        let other_project = temp.path().join("other");
        std::fs::create_dir_all(&other_project).unwrap();
        let other_root = assert_workspace_root(&other_project).await.unwrap();
        let other_session = service
            .manager()
            .create(
                Path::new(&other_root),
                options("other-changes-1", "Other Changes"),
            )
            .await
            .unwrap();
        append_file_change(&other_session, "src/x.ts", FileChangeOp::Modify).await;
        let denied = read_session_changes(&service, &task_root, Some("other-changes-1"))
            .await
            .unwrap_err();
        assert_eq!(denied.code, None);
        assert_eq!(
            denied.message,
            "Session other-changes-1 belongs to another project"
        );
    }

    #[tokio::test]
    async fn read_session_changes_keeps_last_500_entries() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let service = SessionService::new(temp.path().join("data"));
        let session = service
            .manager()
            .create(
                Path::new(&task_root),
                options("changes-cap-1", "Changes Cap"),
            )
            .await
            .unwrap();
        for index in 0..502 {
            let op = match index % 3 {
                0 => FileChangeOp::Create,
                1 => FileChangeOp::Modify,
                _ => FileChangeOp::Delete,
            };
            append_file_change(&session, &format!("src/{index}.ts"), op).await;
        }

        let changes = read_session_changes(&service, &task_root, Some("changes-cap-1"))
            .await
            .unwrap();
        assert_eq!(changes.len(), MAX_FILE_CHANGES_LIMIT);
        assert_eq!(changes.first().unwrap().seq, 4);
        assert_eq!(changes.first().unwrap().path, "src/2.ts");
        assert_eq!(changes.last().unwrap().seq, 503);
        assert_eq!(changes.last().unwrap().path, "src/501.ts");
        assert_eq!(changes.last().unwrap().op, FileChangeOp::Create);
    }

    #[tokio::test]
    async fn read_session_change_stats_aggregates_net_changes_and_enforces_scope() {
        use moros_core::events::{FileChangeOp, FileChangedPayload};
        use moros_core::session::{FileSnapshotStore, NewEvent};

        async fn append_snapshot_change(
            session: &Session,
            store: &FileSnapshotStore,
            path: &str,
            before: Option<&[u8]>,
            after: Option<&[u8]>,
            missing_before: Option<&str>,
        ) {
            let before_hash = match (before, missing_before) {
                (Some(bytes), None) => Some(store.put(bytes).await.unwrap()),
                (None, Some(hash)) => Some(hash.to_owned()),
                _ => None,
            };
            let after_hash = match after {
                Some(bytes) => Some(store.put(bytes).await.unwrap()),
                None => None,
            };
            session
                .append(NewEvent::new(Event::FileChanged {
                    payload: FileChangedPayload {
                        path: path.to_owned(),
                        op: FileChangeOp::Modify,
                        before: before_hash,
                        after: after_hash,
                        snapshot_id: format!("snap-{path}"),
                    },
                }))
                .await
                .unwrap();
        }

        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("documents");
        let task_root = create_task_workspace(&documents).await.unwrap();
        let data = temp.path().join("data");
        let service = SessionService::new(&data);
        let store = FileSnapshotStore::new(data.join("snapshots"));
        let session = service
            .manager()
            .create(
                Path::new(&task_root),
                options("change-stats-1", "Change Stats"),
            )
            .await
            .unwrap();

        let empty = read_session_change_stats(&service, &task_root, "change-stats")
            .await
            .unwrap();
        assert_eq!((empty.files, empty.added, empty.removed), (0, 0, 0));
        assert_eq!(
            serde_json::to_value(empty).unwrap(),
            serde_json::json!({ "files": 0, "added": 0, "removed": 0 })
        );

        let a0 = b"x\n";
        let a1 = b"x\ny\n";
        let a2 = b"x\ny\nz\n";
        let same = b"same\n";
        let changed = b"changed\n";
        let old_file = b"p\nq\n";
        let new_file = b"line1\nline2\n";
        let good = b"ok\n";
        let missing = "0".repeat(64);

        append_snapshot_change(&session, &store, "a.txt", Some(a0), Some(a1), None).await;
        let a1_hash = store.put(a1).await.unwrap();
        let a2_hash = store.put(a2).await.unwrap();
        session
            .append(NewEvent::new(Event::FileChanged {
                payload: FileChangedPayload {
                    path: "a.txt".to_owned(),
                    op: FileChangeOp::Modify,
                    before: Some(a1_hash),
                    after: Some(a2_hash),
                    snapshot_id: "snap-a2".to_owned(),
                },
            }))
            .await
            .unwrap();
        append_snapshot_change(
            &session,
            &store,
            "revert.txt",
            Some(same),
            Some(changed),
            None,
        )
        .await;
        let changed_hash = store.put(changed).await.unwrap();
        let same_hash = store.put(same).await.unwrap();
        session
            .append(NewEvent::new(Event::FileChanged {
                payload: FileChangedPayload {
                    path: "revert.txt".to_owned(),
                    op: FileChangeOp::Modify,
                    before: Some(changed_hash),
                    after: Some(same_hash),
                    snapshot_id: "snap-revert-2".to_owned(),
                },
            }))
            .await
            .unwrap();
        append_snapshot_change(&session, &store, "old.txt", Some(old_file), None, None).await;
        append_snapshot_change(
            &session,
            &store,
            "broken.txt",
            None,
            Some(good),
            Some(&missing),
        )
        .await;
        append_snapshot_change(&session, &store, "new.txt", None, Some(new_file), None).await;

        let stats = read_session_change_stats(&service, &task_root, "change-stats")
            .await
            .unwrap();
        assert_eq!((stats.files, stats.added, stats.removed), (3, 4, 2));
        assert_eq!(
            serde_json::to_value(stats).unwrap(),
            serde_json::json!({ "files": 3, "added": 4, "removed": 2 })
        );

        let too_long = "a".repeat(MAX_SESSION_ID_UTF16_UNITS + 1);
        for (id, expected) in [
            ("", "Session ID must not be empty"),
            (
                too_long.as_str(),
                "Session ID must be at most 200 characters",
            ),
        ] {
            let invalid = read_session_change_stats(&service, &task_root, id)
                .await
                .unwrap_err();
            assert_eq!(invalid.code.as_deref(), Some("invalid-request"));
            assert_eq!(invalid.message, expected);
        }

        let other_project = temp.path().join("other");
        std::fs::create_dir_all(&other_project).unwrap();
        let other_root = assert_workspace_root(&other_project).await.unwrap();
        service
            .manager()
            .create(
                Path::new(&other_root),
                options("other-change-stats-1", "Other Change Stats"),
            )
            .await
            .unwrap();
        let denied = read_session_change_stats(&service, &task_root, "other-change-stats-1")
            .await
            .unwrap_err();
        assert_eq!(denied.code, None);
        assert_eq!(
            denied.message,
            "Session other-change-stats-1 belongs to another project"
        );
    }
}
