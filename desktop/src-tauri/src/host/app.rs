//! 桌面宿主启动状态：任务根、本地状态与 `AppSnapshot`（对应 TS `initialize`）。

use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use moros_core::config::{ApprovalPolicy, ReasoningEffort, SettingsSnapshot, read_settings};
use moros_core::mcp::McpStatus;
use moros_core::services::session::{ModelCatalog, SessionService, SessionServiceOptions};
use moros_core::session::{SessionManager, normalize_project_root};
use moros_core::skills::SkillSummary;
use moros_core::support::version::VERSION;
use serde::{Deserialize, Serialize};

use crate::error::RpcError;
use crate::events::{PushMessage, PushSink};
use crate::host::sessions::{
    ArchivedSessionPage, ArchivedSessionsQuery, SessionListQuery, SessionPage,
    list_archived_sessions, list_sessions,
};
use crate::host::store::{DesktopStore, RecentProject};
use crate::host::workspace::create_task_workspace;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppHostOptions {
    pub user_data_dir: PathBuf,
    pub documents_dir: PathBuf,
    pub home_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkspaceTarget {
    Tasks,
    Project {
        root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roots: Option<Vec<String>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustView {
    pub required: bool,
    pub decision: Option<bool>,
    pub files: Vec<String>,
    pub skill_directories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectConfigView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub reasoning_effort: ReasoningEffort,
    pub approval: ApprovalPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSnapshot {
    pub root: String,
    pub roots: Vec<String>,
    pub name: String,
    pub target: WorkspaceTarget,
    pub recent_projects: Vec<RecentProject>,
    pub trust: WorkspaceTrustView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<ProjectConfigView>,
    pub models: ModelCatalog,
    pub skills: Vec<SkillSummary>,
    pub mcp: Vec<McpStatus>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub version: String,
    pub platform: String,
    pub task_root: String,
    pub recent_projects: Vec<RecentProject>,
    pub sidebar_width: u32,
    pub panel_width: u32,
    pub pinned_session_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectSnapshot>,
}

pub struct AppHost {
    store: Mutex<DesktopStore>,
    task_root: String,
    home_dir: PathBuf,
    service: SessionService,
    push: PushSink,
}

impl AppHost {
    /// 打开桌面本地状态、创建稳定任务根并接入 Core 会话服务。
    pub async fn open(options: AppHostOptions) -> Result<Self, RpcError> {
        Self::open_with_push(options, Arc::new(|_| {})).await
    }

    /// 与 `open` 相同，但把会话推送交给给定通道（真实入口经 `moros:push` 转发）。
    pub async fn open_with_push(options: AppHostOptions, push: PushSink) -> Result<Self, RpcError> {
        let task_root = create_task_workspace(&options.documents_dir)
            .await
            .map_err(|error| RpcError::coded("task-workspace-error", error.message))?;
        let store = DesktopStore::open(&options.user_data_dir);
        let home_dir = env::var_os("MOROS_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or(options.home_dir);
        let service = SessionService::with_options(
            SessionManager::new(home_dir.join(".moros")),
            SessionServiceOptions {
                host_kind: Some("desktop".to_owned()),
                home_dir: Some(home_dir.clone()),
                ..Default::default()
            },
        );
        Ok(Self {
            store: Mutex::new(store),
            task_root,
            home_dir,
            service,
            push,
        })
    }

    pub fn task_root(&self) -> &str {
        &self.task_root
    }

    /// 读取全局设置快照（密钥脱敏）；每次实时读盘，设置页刷新后可拿到最新值。
    pub async fn settings(&self) -> Result<SettingsSnapshot, RpcError> {
        read_settings(&self.home_dir)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 按目标归属分页列出会话；只读，每次走 Core 列表投影。
    pub async fn list_sessions(&self, query: SessionListQuery) -> Result<SessionPage, RpcError> {
        list_sessions(&self.service, &self.task_root, query).await
    }

    /// 恢复已归档会话；成功后推 `session-updated` 与 `sessions-changed`，让主窗口侧栏刷新。
    pub async fn restore_archived_session(&self, id: &str) -> Result<(), RpcError> {
        let session = crate::host::sessions::restore_archived_session(&self.service, id).await?;
        self.push(PushMessage::SessionUpdated {
            meta: session.meta().clone(),
        });
        self.push(PushMessage::SessionsChanged);
        Ok(())
    }

    fn push(&self, message: PushMessage) {
        (self.push)(message);
    }

    /// 跨项目分页列出归档会话；独立于当前工作区与租约。
    pub async fn list_archived_sessions(
        &self,
        query: ArchivedSessionsQuery,
    ) -> Result<ArchivedSessionPage, RpcError> {
        list_archived_sessions(&self.service, query).await
    }

    /// 返回启动快照；首次进入 tasks 工作区，最近项目保留在侧栏列表中。
    pub async fn initialize(&self) -> Result<AppSnapshot, RpcError> {
        let recent_projects = self.filtered_recent_projects();
        let (sidebar_width, panel_width, pinned_session_ids) = {
            let store = self.lock_store();
            (
                store.sidebar_width(),
                store.panel_width(),
                store.pinned_session_ids().to_vec(),
            )
        };
        self.service
            .prepare_mcp(self.task_root.as_str(), None)
            .await;
        let project = self.tasks_project_snapshot(recent_projects.clone()).await;
        Ok(AppSnapshot {
            version: VERSION.to_owned(),
            platform: platform_name().to_owned(),
            task_root: self.task_root.clone(),
            recent_projects,
            sidebar_width,
            panel_width,
            pinned_session_ids,
            project: Some(project),
        })
    }

    fn filtered_recent_projects(&self) -> Vec<RecentProject> {
        let task_root = normalize_project_root(Path::new(&self.task_root));
        self.lock_store()
            .recent_projects()
            .iter()
            .filter(|project| normalize_project_root(Path::new(&project.root)) != task_root)
            .cloned()
            .collect()
    }

    async fn tasks_project_snapshot(&self, recent_projects: Vec<RecentProject>) -> ProjectSnapshot {
        let root_path = Path::new(&self.task_root);
        let trust = match self.service.get_workspace_trust(root_path, None).await {
            Ok(status) => WorkspaceTrustView {
                required: status.required,
                decision: status.decision,
                files: paths_to_strings(status.files),
                skill_directories: paths_to_strings(status.skill_directories),
            },
            Err(error) => {
                eprintln!("[moros] Could not read workspace trust: {error}");
                WorkspaceTrustView {
                    required: true,
                    decision: None,
                    files: Vec::new(),
                    skill_directories: Vec::new(),
                }
            }
        };
        let models = match self.service.list_models(Some(root_path)).await {
            Ok(models) => models,
            Err(error) => {
                eprintln!("[moros] Could not list models: {error}");
                ModelCatalog {
                    providers: Vec::new(),
                    selected: None,
                }
            }
        };
        let skills = match self.service.list_skills(Some(root_path), None).await {
            Ok(skills) => skills,
            Err(error) => {
                eprintln!("[moros] Could not list skills: {error}");
                Vec::new()
            }
        };
        let mcp = self.service.mcp_status(root_path, None);
        let config = self
            .service
            .get_config_summary(Some(root_path))
            .await
            .ok()
            .map(|summary| ProjectConfigView {
                provider: summary.provider,
                model: summary.model,
                reasoning_effort: summary.reasoning_effort,
                approval: summary.approval,
            });
        let name = root_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.task_root.clone());
        ProjectSnapshot {
            root: self.task_root.clone(),
            roots: vec![self.task_root.clone()],
            name,
            target: WorkspaceTarget::Tasks,
            recent_projects,
            trust,
            config,
            models,
            skills,
            mcp,
            warnings: Vec::new(),
        }
    }

    fn lock_store(&self) -> MutexGuard<'_, DesktopStore> {
        self.store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn paths_to_strings(paths: Vec<PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

fn platform_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        env::consts::OS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_target_serializes_to_contract_shape() {
        assert_eq!(
            serde_json::to_value(WorkspaceTarget::Tasks).unwrap(),
            serde_json::json!({ "kind": "tasks" })
        );
    }

    #[tokio::test]
    async fn initialize_returns_tasks_snapshot_and_filters_task_root_from_recent() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let task_root = create_task_workspace(&documents).await.unwrap();
        let other_root = temp.path().join("other-project");
        std::fs::create_dir_all(&other_root).unwrap();
        let other_root = other_root.to_string_lossy().into_owned();
        std::fs::write(
            user_data.join("desktop-state.json"),
            serde_json::to_vec(&serde_json::json!({
                "recentProjects": [
                    { "root": task_root, "name": "Moros", "lastOpenedAt": "2026-12-22T00:00:00.000Z" },
                    { "root": other_root, "name": "other-project", "lastOpenedAt": "2026-12-21T00:00:00.000Z" }
                ],
                "sidebarWidth": 301,
                "panelWidth": 333,
                "pinnedSessionIds": ["session-1"]
            }))
            .unwrap(),
        )
        .unwrap();

        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        let snapshot = host.initialize().await.unwrap();

        assert_eq!(snapshot.version, VERSION);
        assert_eq!(snapshot.platform, platform_name());
        assert_eq!(snapshot.task_root, task_root);
        assert_eq!(snapshot.sidebar_width, 301);
        assert_eq!(snapshot.panel_width, 333);
        assert_eq!(snapshot.pinned_session_ids, vec!["session-1".to_owned()]);
        assert_eq!(snapshot.recent_projects.len(), 1);
        assert_eq!(snapshot.recent_projects[0].root, other_root);

        let project = snapshot.project.as_ref().unwrap();
        assert_eq!(project.root, task_root);
        assert_eq!(project.roots, vec![task_root.clone()]);
        assert_eq!(project.name, "Moros");
        assert_eq!(project.target, WorkspaceTarget::Tasks);
        assert_eq!(project.recent_projects.len(), 1);
        assert!(!project.trust.required);
        assert_eq!(project.trust.decision, Some(true));
        assert!(project.models.providers.is_empty());
        assert!(project.skills.is_empty());
        assert!(project.mcp.is_empty());
        assert_eq!(
            project.config,
            Some(ProjectConfigView {
                provider: None,
                model: None,
                reasoning_effort: ReasoningEffort::Off,
                approval: ApprovalPolicy::Ask,
            })
        );

        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["taskRoot"], task_root);
        assert_eq!(
            value["recentProjects"][0]["lastOpenedAt"],
            "2026-12-21T00:00:00.000Z"
        );
        assert_eq!(
            value["project"]["target"],
            serde_json::json!({ "kind": "tasks" })
        );
        assert_eq!(
            value["project"]["trust"]["skillDirectories"],
            serde_json::json!([])
        );
        assert_eq!(value["project"]["config"]["reasoningEffort"], "off");
        assert_eq!(value["project"]["config"]["approval"], "ask");
    }

    #[tokio::test]
    async fn settings_returns_default_snapshot_with_paths() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home.clone(),
        })
        .await
        .unwrap();

        let snapshot = host.settings().await.unwrap();
        assert!(snapshot.providers.is_empty());
        assert!(snapshot.skipped.is_empty());
        assert_eq!(snapshot.config.reasoning_effort, ReasoningEffort::Off);
        assert_eq!(snapshot.config.ui.font_size, 14);
        assert_eq!(
            snapshot.config_path,
            home.join(".moros").join("config.toml").to_string_lossy()
        );
        assert_eq!(
            snapshot.providers_path,
            home.join(".moros").join("providers.json").to_string_lossy()
        );
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            value
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            [
                "config",
                "providers",
                "skipped",
                "configPath",
                "providersPath"
            ]
        );
        assert_eq!(value["config"]["ui"]["fontSize"], 14);
        assert_eq!(value["config"]["ui"]["theme"], "auto");
    }

    #[tokio::test]
    async fn settings_returns_core_redacted_provider_snapshot() {
        use moros_core::config::SecretSource;

        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(
            home.join(".moros").join("providers.json"),
            r#"{
                "providers": {
                    "literal": {
                        "api": "chat-completions",
                        "baseUrl": "https://a.example/v1",
                        "apiKey": "sk-very-secret",
                        "headers": { "Authorization": "Bearer secret", "X-Normal": "visible" },
                        "models": []
                    }
                }
            }"#,
        )
        .unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home,
        })
        .await
        .unwrap();

        let snapshot = host.settings().await.unwrap();
        assert_eq!(snapshot.providers.len(), 1);
        let provider = &snapshot.providers[0];
        assert_eq!(provider.name, "literal");
        assert_eq!(provider.api_key.display, "***");
        assert_eq!(provider.api_key.source, SecretSource::Literal);
        let headers = provider.headers.as_ref().unwrap();
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("***")
        );
        assert_eq!(headers.get("X-Normal").map(String::as_str), Some("visible"));
    }

    #[tokio::test]
    async fn restore_archived_session_pushes_meta_and_sessions_changed() {
        use moros_core::session::CreateSessionOptions;

        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let task_root = create_task_workspace(&documents).await.unwrap();
        let manager = SessionManager::new(home.join(".moros"));
        let mut session = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    mode: None,
                    title: Some("Restore Me".to_owned()),
                    id: Some("push-restore".to_owned()),
                    forked_from: None,
                    workspace_root: None,
                    roots: None,
                },
            )
            .await
            .unwrap();
        manager.archive(&mut session, true).await.unwrap();

        let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&messages);
        let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
        let host = AppHost::open_with_push(
            AppHostOptions {
                user_data_dir: user_data,
                documents_dir: documents,
                home_dir: home,
            },
            push,
        )
        .await
        .unwrap();

        host.restore_archived_session("push-restore").await.unwrap();
        {
            let captured = messages.lock().unwrap();
            assert_eq!(captured.len(), 2);
            match &captured[0] {
                PushMessage::SessionUpdated { meta } => {
                    assert_eq!(meta.id, "push-restore");
                    assert_eq!(meta.title, "Restore Me");
                    assert!(!meta.archived);
                }
                other => panic!("unexpected first push: {other:?}"),
            }
            assert_eq!(captured[1], PushMessage::SessionsChanged);
        }

        let error = host
            .restore_archived_session("push-restore")
            .await
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("session-not-archived"));
        assert_eq!(messages.lock().unwrap().len(), 2);
    }
}
