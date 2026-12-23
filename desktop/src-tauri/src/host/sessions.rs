//! 会话列表查询：把桌面 `WorkspaceTarget` 解析为 Core 项目根并复用 Core 分页。

use std::path::{Path, PathBuf};

use moros_core::services::session::{
    ArchivedSessionsPageOptions, SessionListPageOptions, SessionService, SessionServiceError,
};
use moros_core::session::{Session, SessionMeta, normalize_project_root};
use moros_core::workspace::assert_workspace_root;
use serde::{Deserialize, Serialize};

use crate::error::RpcError;
use crate::host::app::WorkspaceTarget;

/// 与旧 IPC `SessionListQuerySchema` 对齐（字符串按 UTF-16 码元计数）。
const MAX_QUERY_UTF16_UNITS: usize = 200;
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

fn map_archived_session_error(error: SessionServiceError) -> RpcError {
    match error {
        SessionServiceError::SessionNotArchived => {
            RpcError::coded("session-not-archived", error.to_string())
        }
        SessionServiceError::SessionBusy => RpcError::coded("session-busy", error.to_string()),
        other => RpcError::new(other.to_string()),
    }
}

async fn resolve_target(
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
}
