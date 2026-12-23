//! 桌面宿主启动状态：任务根、本地状态与 `AppSnapshot`（对应 TS `initialize`）。

use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use moros_core::config::{
    ApprovalPolicy, ReasoningEffort, SettingsSnapshot, UiLanguage, read_settings,
};
use moros_core::mcp::McpStatus;
use moros_core::services::session::{
    ConfigSummary, ModelCatalog, SessionService, SessionServiceOptions,
};
use moros_core::session::{SessionManager, normalize_project_root};
use moros_core::skills::SkillSummary;
use moros_core::support::version::VERSION;
use serde::{Deserialize, Serialize};

use crate::error::RpcError;
use crate::events::{PushMessage, PushSink};
use crate::host::files::{
    PickedAttachment, PickedFiles, file_dialog_title_for, file_name, is_image_path,
};
use crate::host::images::{
    PreparedImage, PreparedImageStore, dialog_title_for, system_prefers_chinese,
};
use crate::host::mcp::{
    McpServerDetail, McpServerDraftInput, validate_draft_input, validate_server_name,
};
use crate::host::sessions::{
    ArchivedSessionPage, ArchivedSessionsQuery, SessionListQuery, SessionPage,
    list_archived_sessions, list_sessions,
};
use crate::host::store::{DesktopStore, RecentProject};
use crate::host::workspace::create_task_workspace;

const MAX_MCP_SERVER_NAME_UTF16_UNITS: usize = 200;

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
    prepared_images: Mutex<PreparedImageStore>,
    picked_files: Mutex<PickedFiles>,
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
            prepared_images: Mutex::new(PreparedImageStore::new()),
            picked_files: Mutex::new(PickedFiles::default()),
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

    /// 读取并校验本地图片，生成预览并缓存，供后续会话发送按 id 取用。
    pub async fn prepare_image_path(&self, path: &Path) -> Result<PreparedImage, RpcError> {
        let image = self
            .service
            .prepare_image(Path::new(&self.task_root), path)
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        let mut store = self
            .prepared_images
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Ok(store.remember(image))
    }

    /// 「上传文件」选中的路径：图片复用附件预处理与缓存，其余文件登记白名单并返回引用信息。
    pub async fn prepare_picked_file(&self, path: &Path) -> Result<PickedAttachment, RpcError> {
        let display_path = path.to_string_lossy().into_owned();
        if is_image_path(&display_path) {
            let image = self.prepare_image_path(path).await?;
            return Ok(PickedAttachment::Image { image });
        }
        self.picked_files
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remember(path)
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(PickedAttachment::File {
            name: file_name(&display_path),
            path: display_path,
        })
    }

    async fn dialog_language(&self) -> UiLanguage {
        self.settings()
            .await
            .ok()
            .map(|snapshot| snapshot.config.ui.language)
            .unwrap_or(UiLanguage::Auto)
    }

    /// 原生选图对话框标题，与界面语言保持一致；读取设置失败时按系统语言兜底。
    pub async fn image_dialog_title(&self) -> &'static str {
        dialog_title_for(self.dialog_language().await, system_prefers_chinese())
    }

    /// 原生选文件对话框标题，与界面语言保持一致；读取设置失败时按系统语言兜底。
    pub async fn file_dialog_title(&self) -> &'static str {
        file_dialog_title_for(self.dialog_language().await, system_prefers_chinese())
    }

    /// 按目标归属分页列出会话；只读，每次走 Core 列表投影。
    pub async fn list_sessions(&self, query: SessionListQuery) -> Result<SessionPage, RpcError> {
        list_sessions(&self.service, &self.task_root, query).await
    }

    /// 读取当前任务根的脱敏模型目录与默认选择；只读，直接走 Core 投影。
    pub async fn list_models(&self) -> Result<ModelCatalog, RpcError> {
        self.service
            .list_models(Some(Path::new(&self.task_root)))
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 读取当前任务根的脱敏生效配置摘要；只读，合并与信任门控由 Core 负责。
    pub async fn config_summary(&self) -> Result<ConfigSummary, RpcError> {
        self.service
            .get_config_summary(Some(Path::new(&self.task_root)))
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 列出当前任务根可用的技能摘要；只读，扫描、排序与信任门控由 Core 负责。
    pub async fn list_skills(&self) -> Result<Vec<SkillSummary>, RpcError> {
        self.service
            .list_skills(Some(Path::new(&self.task_root)), None)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 读取当前任务根的 MCP 连接状态快照；只读，尚未准备或配置损坏降级时为空。
    pub fn mcp_status(&self) -> Vec<McpStatus> {
        self.service.mcp_status(&self.task_root, None)
    }

    /// 手动重连单个 MCP server，返回可直接展示的结果说明；未知名称、无配置或服务释放返回错误。
    pub async fn reconnect_mcp(&self, name: &str) -> Result<String, RpcError> {
        if name.is_empty() {
            return Err(RpcError::invalid_request(
                "MCP server name must not be empty",
            ));
        }
        if name.encode_utf16().count() > MAX_MCP_SERVER_NAME_UTF16_UNITS {
            return Err(RpcError::invalid_request(format!(
                "MCP server name must be at most {MAX_MCP_SERVER_NAME_UTF16_UNITS} characters"
            )));
        }
        self.service
            .reconnect_mcp(&self.task_root, name, None)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 并发检查当前任务根全部 MCP 连接，每个 server 返回一行结果；无配置或未准备时为空。
    pub async fn mcp_health(&self) -> Vec<String> {
        self.service.health_check_mcp(&self.task_root, None).await
    }

    /// 新增或编辑当前任务根的用户级 MCP server；成功返回仅含表单字段的详情。
    pub async fn upsert_mcp_server(
        &self,
        name: &str,
        draft: McpServerDraftInput,
    ) -> Result<McpServerDetail, RpcError> {
        validate_server_name(name)?;
        validate_draft_input(&draft)?;
        let core_draft = draft.to_core_draft();
        let config = self
            .service
            .upsert_mcp_server(&self.task_root, name, &core_draft, None)
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(McpServerDetail::from_config(config))
    }

    /// 读取当前任务根的用户级 MCP server 表单详情；不存在返回 `None`，只读且不触碰管理器。
    pub async fn mcp_server_detail(&self, name: &str) -> Result<Option<McpServerDetail>, RpcError> {
        validate_server_name(name)?;
        let loaded = self
            .service
            .load_config(Some(Path::new(&self.task_root)))
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(loaded
            .config
            .mcp_servers
            .into_iter()
            .find(|server| server.name == name)
            .map(McpServerDetail::from_config))
    }

    /// 删除当前任务根的用户级 MCP server；成功写入配置后断开目标连接并在需要时关闭空管理器。
    pub async fn remove_mcp_server(&self, name: &str) -> Result<(), RpcError> {
        validate_server_name(name)?;
        self.service
            .remove_mcp_server(&self.task_root, name, None)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 重新读取磁盘上的 MCP 配置并重建当前任务根的连接；配置损坏时 Core 返回空状态并记录警告。
    pub async fn reload_mcp(&self) -> Result<(), RpcError> {
        self.service
            .reload_mcp(&self.task_root, None)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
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

    /// 永久删除已归档会话；成功后清理置顶记录并推送会话列表与置顶列表变更。
    pub async fn delete_archived_session(&self, id: &str) -> Result<(), RpcError> {
        let session = crate::host::sessions::delete_archived_session(&self.service, id).await?;
        let deleted_id = session.meta().id.clone();
        let pinned_session_ids = {
            let mut store = self.lock_store();
            if let Err(error) = store.unpin_sessions(std::slice::from_ref(&deleted_id)) {
                eprintln!(
                    "[moros] Deleted session {deleted_id}, but could not clear its pin: {error}"
                );
            }
            store.pinned_session_ids().to_vec()
        };
        self.push(PushMessage::SessionsChanged);
        self.push(PushMessage::SessionPins {
            ids: pinned_session_ids,
        });
        Ok(())
    }

    /// 设置或取消侧栏置顶；只接受完整且存在的会话 ID，归档会话不可置顶。
    pub async fn pin_session(&self, id: &str, pinned: bool) -> Result<Vec<String>, RpcError> {
        let session = crate::host::sessions::session_for_pin(&self.service, id).await?;
        if pinned && session.meta().archived {
            return Err(RpcError::coded(
                "session-archived",
                "Archived sessions cannot be pinned",
            ));
        }
        let ids = {
            let mut store = self.lock_store();
            store
                .set_pinned(&session.meta().id, pinned)
                .map_err(RpcError::new)?
        };
        self.push(PushMessage::SessionPins { ids: ids.clone() });
        Ok(ids)
    }

    /// 持久化侧栏宽度；返回钳制后的实际值并推送给渲染层。
    pub fn set_sidebar_width(&self, width: f64) -> Result<u32, RpcError> {
        let clamped = self
            .lock_store()
            .set_sidebar_width(width)
            .map_err(RpcError::new)?;
        self.push(PushMessage::SidebarWidth { width: clamped });
        Ok(clamped)
    }

    /// 持久化右侧面板宽度；返回钳制后的实际值并推送给渲染层。
    pub fn set_panel_width(&self, width: f64) -> Result<u32, RpcError> {
        let clamped = self
            .lock_store()
            .set_panel_width(width)
            .map_err(RpcError::new)?;
        self.push(PushMessage::PanelWidth { width: clamped });
        Ok(clamped)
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

    #[tokio::test]
    async fn delete_archived_session_unpins_pushes_and_rejects_non_archived() {
        use moros_core::session::CreateSessionOptions;

        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let state_path = user_data.join("desktop-state.json");
        std::fs::write(
            &state_path,
            r#"{
                "pinnedSessionIds": ["delete-me", "keep"],
                "window": { "x": 1, "y": 2, "width": 800, "height": 600 }
            }"#,
        )
        .unwrap();

        let task_root = create_task_workspace(&documents).await.unwrap();
        let manager = SessionManager::new(home.join(".moros"));
        let mut archived = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    mode: None,
                    title: Some("Delete Me".to_owned()),
                    id: Some("delete-me".to_owned()),
                    forked_from: None,
                    workspace_root: None,
                    roots: None,
                },
            )
            .await
            .unwrap();
        manager.archive(&mut archived, true).await.unwrap();
        manager
            .create(
                &task_root,
                CreateSessionOptions {
                    mode: None,
                    title: Some("Active".to_owned()),
                    id: Some("active-1".to_owned()),
                    forked_from: None,
                    workspace_root: None,
                    roots: None,
                },
            )
            .await
            .unwrap();

        let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&messages);
        let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
        let host = AppHost::open_with_push(
            AppHostOptions {
                user_data_dir: user_data.clone(),
                documents_dir: documents,
                home_dir: home,
            },
            push,
        )
        .await
        .unwrap();

        host.delete_archived_session("delete-me").await.unwrap();
        {
            let captured = messages.lock().unwrap();
            assert_eq!(
                *captured,
                vec![
                    PushMessage::SessionsChanged,
                    PushMessage::SessionPins {
                        ids: vec!["keep".to_owned()],
                    },
                ]
            );
        }
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["keep"]));
        assert_eq!(stored["window"]["width"], 800);
        let archived_page = host
            .list_archived_sessions(ArchivedSessionsQuery::default())
            .await
            .unwrap();
        assert!(archived_page.items.is_empty());

        let error = host.delete_archived_session("active-1").await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("session-not-archived"));
        assert_eq!(messages.lock().unwrap().len(), 2);
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["keep"]));
    }

    #[tokio::test]
    async fn pin_session_validates_full_id_rejects_archived_and_pushes() {
        use moros_core::session::CreateSessionOptions;

        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let task_root = create_task_workspace(&documents).await.unwrap();
        let manager = SessionManager::new(home.join(".moros"));
        for (id, title) in [
            ("pin-one", "Pin One"),
            ("pin-two", "Pin Two"),
            ("archived-pin", "Archived Pin"),
        ] {
            let mut session = manager
                .create(
                    &task_root,
                    CreateSessionOptions {
                        mode: None,
                        title: Some(title.to_owned()),
                        id: Some(id.to_owned()),
                        forked_from: None,
                        workspace_root: None,
                        roots: None,
                    },
                )
                .await
                .unwrap();
            if id == "archived-pin" {
                manager.archive(&mut session, true).await.unwrap();
            }
        }

        let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&messages);
        let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
        let host = AppHost::open_with_push(
            AppHostOptions {
                user_data_dir: user_data.clone(),
                documents_dir: documents,
                home_dir: home,
            },
            push,
        )
        .await
        .unwrap();

        let error = host.pin_session("pin-o", true).await.unwrap_err();
        assert_eq!(error.message, "A full session ID is required");
        assert!(messages.lock().unwrap().is_empty());

        assert_eq!(
            host.pin_session("pin-one", true).await.unwrap(),
            vec!["pin-one"]
        );
        assert_eq!(
            host.pin_session("pin-two", true).await.unwrap(),
            vec!["pin-two", "pin-one"]
        );
        assert_eq!(
            host.pin_session("pin-one", true).await.unwrap(),
            vec!["pin-one", "pin-two"]
        );
        assert_eq!(
            host.pin_session("pin-two", false).await.unwrap(),
            vec!["pin-one"]
        );
        {
            let captured = messages.lock().unwrap();
            assert_eq!(captured.len(), 4);
            assert_eq!(
                captured.last(),
                Some(&PushMessage::SessionPins {
                    ids: vec!["pin-one".to_owned()],
                })
            );
        }
        let stored: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["pin-one"]));

        let error = host.pin_session("archived-pin", true).await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("session-archived"));
        let error = host.pin_session("does-not-exist", true).await.unwrap_err();
        assert_eq!(error.code, None);
        assert_eq!(messages.lock().unwrap().len(), 4);
        let stored: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["pin-one"]));
    }

    #[tokio::test]
    async fn set_sidebar_width_pushes_clamps_and_persists() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            user_data.join("desktop-state.json"),
            r#"{ "window": { "x": 1, "y": 2, "width": 800, "height": 600 }, "panelWidth": 420 }"#,
        )
        .unwrap();

        let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&messages);
        let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
        let host = AppHost::open_with_push(
            AppHostOptions {
                user_data_dir: user_data.clone(),
                documents_dir: documents,
                home_dir: home,
            },
            push,
        )
        .await
        .unwrap();

        assert_eq!(host.set_sidebar_width(350.6).unwrap(), 351);
        assert_eq!(host.set_sidebar_width(9999.0).unwrap(), 480);
        assert_eq!(host.set_sidebar_width(-5.0).unwrap(), 200);
        assert_eq!(host.set_sidebar_width(f64::NAN).unwrap(), 200);
        {
            let captured = messages.lock().unwrap();
            assert_eq!(
                captured.as_slice(),
                &[
                    PushMessage::SidebarWidth { width: 351 },
                    PushMessage::SidebarWidth { width: 480 },
                    PushMessage::SidebarWidth { width: 200 },
                    PushMessage::SidebarWidth { width: 200 },
                ]
            );
        }
        let stored: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stored["sidebarWidth"], 200);
        assert_eq!(stored["panelWidth"], 420);
        assert_eq!(stored["window"]["width"], 800);

        let snapshot = host.initialize().await.unwrap();
        assert_eq!(snapshot.sidebar_width, 200);
        assert_eq!(snapshot.panel_width, 420);
    }

    #[tokio::test]
    async fn set_panel_width_pushes_clamps_and_persists() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            user_data.join("desktop-state.json"),
            r#"{ "window": { "x": 1, "y": 2, "width": 800, "height": 600 }, "sidebarWidth": 300 }"#,
        )
        .unwrap();

        let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&messages);
        let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
        let host = AppHost::open_with_push(
            AppHostOptions {
                user_data_dir: user_data.clone(),
                documents_dir: documents,
                home_dir: home,
            },
            push,
        )
        .await
        .unwrap();

        assert_eq!(host.set_panel_width(420.4).unwrap(), 420);
        assert_eq!(host.set_panel_width(9999.0).unwrap(), 560);
        assert_eq!(host.set_panel_width(-5.0).unwrap(), 260);
        assert_eq!(host.set_panel_width(f64::NAN).unwrap(), 260);
        {
            let captured = messages.lock().unwrap();
            assert_eq!(
                captured.as_slice(),
                &[
                    PushMessage::PanelWidth { width: 420 },
                    PushMessage::PanelWidth { width: 560 },
                    PushMessage::PanelWidth { width: 260 },
                    PushMessage::PanelWidth { width: 260 },
                ]
            );
        }
        let stored: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stored["panelWidth"], 260);
        assert_eq!(stored["sidebarWidth"], 300);
        assert_eq!(stored["window"]["width"], 800);

        let snapshot = host.initialize().await.unwrap();
        assert_eq!(snapshot.panel_width, 260);
        assert_eq!(snapshot.sidebar_width, 300);
    }

    #[tokio::test]
    async fn list_models_returns_redacted_catalog_with_selected_default() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(
            home.join(".moros").join("providers.json"),
            r#"{
                "providers": {
                    "fake": {
                        "api": "chat-completions",
                        "baseUrl": "https://provider.example/v1",
                        "apiKey": "secret-key",
                        "models": [
                            { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"], "contextWindow": 8000 },
                            {
                                "id": "fake-model-2",
                                "name": "Fake Two",
                                "maxTokens": 2000,
                                "reasoning": true,
                                "reasoningEfforts": ["minimal", "high"],
                                "input": ["text", "image"],
                                "capabilities": ["structured-output"],
                                "contextWindow": 16000
                            }
                        ]
                    }
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            home.join(".moros").join("config.toml"),
            "provider = \"fake\"\nmodel = \"fake-model\"\n",
        )
        .unwrap();

        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        let catalog = host.list_models().await.unwrap();

        assert_eq!(catalog.providers.len(), 1);
        assert_eq!(catalog.providers[0].name, "fake");
        assert_eq!(catalog.providers[0].models.len(), 2);
        assert_eq!(catalog.providers[0].models[0].id, "fake-model");
        assert_eq!(catalog.providers[0].models[0].max_tokens, 1000);
        assert_eq!(catalog.providers[0].models[0].context_window, Some(8000));
        assert_eq!(
            catalog.providers[0].models[1].name.as_deref(),
            Some("Fake Two")
        );
        let selected = catalog.selected.as_ref().unwrap();
        assert_eq!(selected.provider, "fake");
        assert_eq!(selected.model, "fake-model");

        let value = serde_json::to_value(&catalog).unwrap();
        assert_eq!(value["providers"][0]["name"], "fake");
        assert_eq!(value["providers"][0]["models"][0]["maxTokens"], 1000);
        assert_eq!(value["providers"][0]["models"][1]["contextWindow"], 16000);
        assert_eq!(
            value["providers"][0]["models"][1]["reasoningEfforts"],
            serde_json::json!(["minimal", "high"])
        );
        assert_eq!(value["selected"]["provider"], "fake");
        assert_eq!(value["selected"]["model"], "fake-model");
        assert!(value["providers"][0]["models"][0].get("name").is_none());
        let serialized = value.to_string();
        assert!(!serialized.contains("apiKey"));
        assert!(!serialized.contains("baseUrl"));
        assert!(!serialized.contains("secret-key"));
        assert!(!serialized.contains("cost"));
    }

    #[tokio::test]
    async fn config_summary_returns_redacted_effective_config() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(
            home.join(".moros").join("providers.json"),
            r#"{
                "providers": {
                    "fake": {
                        "api": "chat-completions",
                        "baseUrl": "https://provider.example/v1",
                        "apiKey": "secret-key",
                        "models": [
                            { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"] }
                        ]
                    }
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            home.join(".moros").join("config.toml"),
            r#"provider = "fake"
model = "fake-model"
reasoning_effort = "high"
approval = "auto"
shell_path = "/bin/zsh"
http_proxy = "http://127.0.0.1:7890"
unknown_top = 1

[mcp_servers.one]
command = "node"
args = ["secret-server.mjs"]
"#,
        )
        .unwrap();

        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        let summary = host.config_summary().await.unwrap();

        assert_eq!(summary.provider.as_deref(), Some("fake"));
        assert_eq!(summary.model.as_deref(), Some("fake-model"));
        assert_eq!(summary.approval, ApprovalPolicy::Auto);
        assert_eq!(summary.reasoning_effort, ReasoningEffort::High);
        assert_eq!(summary.shell_path.as_deref(), Some("/bin/zsh"));
        assert_eq!(summary.http_proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(summary.providers, ["fake"]);
        assert_eq!(summary.mcp_servers.len(), 1);
        assert_eq!(summary.mcp_servers[0].name, "one");
        assert!(summary.mcp_servers[0].enabled);
        let skipped_paths: Vec<_> = summary
            .skipped
            .iter()
            .map(|skip| skip.path.as_str())
            .collect();
        assert_eq!(skipped_paths, ["unknown_top"]);

        let value = serde_json::to_value(&summary).unwrap();
        assert_eq!(value["reasoningEffort"], "high");
        assert_eq!(value["approval"], "auto");
        assert_eq!(value["shellPath"], "/bin/zsh");
        assert_eq!(value["httpProxy"], "http://127.0.0.1:7890");
        assert_eq!(value["mcpServers"][0]["type"], "stdio");
        assert_eq!(value["mcpServers"][0]["enabled"], true);
        assert_eq!(value["skipped"][0]["path"], "unknown_top");
        let serialized = value.to_string();
        assert!(!serialized.contains("apiKey"));
        assert!(!serialized.contains("baseUrl"));
        assert!(!serialized.contains("secret-key"));
        assert!(!serialized.contains("secret-server.mjs"));
    }

    #[tokio::test]
    async fn list_skills_returns_sorted_user_summaries_without_bodies() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros/skills/user-beta")).unwrap();
        std::fs::create_dir_all(home.join(".agents/skills/agent-alpha")).unwrap();
        std::fs::write(
            home.join(".moros/skills/user-beta/SKILL.md"),
            "---\nname: user-beta\ndescription: Beta desc\n---\nBODY-SECRET\n",
        )
        .unwrap();
        std::fs::write(
            home.join(".agents/skills/agent-alpha/SKILL.md"),
            "---\nname: agent-alpha\ndescription: Alpha desc\n---\nalpha body\n",
        )
        .unwrap();

        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        let skills = host.list_skills().await.unwrap();

        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].name, "agent-alpha");
        assert_eq!(skills[0].description, "Alpha desc");
        assert_eq!(skills[0].scope, moros_core::skills::SkillScope::User);
        assert!(skills[0].path.ends_with("SKILL.md"));
        assert_eq!(skills[1].name, "user-beta");
        assert_eq!(skills[1].description, "Beta desc");
        assert_eq!(skills[1].scope, moros_core::skills::SkillScope::User);

        let value = serde_json::to_value(&skills).unwrap();
        assert_eq!(value[0]["name"], "agent-alpha");
        assert_eq!(value[0]["scope"], "user");
        assert!(value[0]["path"].as_str().unwrap().ends_with("SKILL.md"));
        assert!(!value.to_string().contains("BODY-SECRET"));
    }

    #[tokio::test]
    async fn mcp_status_returns_initialized_manager_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(
            home.join(".moros").join("config.toml"),
            r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
        )
        .unwrap();

        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        let statuses = host.mcp_status();

        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].name, "disabled");
        assert_eq!(
            statuses[0].status,
            moros_core::mcp::McpConnectionStatus::Disabled
        );
        let value = serde_json::to_value(&statuses).unwrap();
        assert_eq!(value[0]["name"], "disabled");
        assert_eq!(value[0]["status"], "disabled");
        assert!(value[0]["detail"].is_string());
        assert!(!value.to_string().contains("secret-server.mjs"));
    }

    #[tokio::test]
    async fn reconnect_mcp_validates_name_and_maps_missing_config() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        for error in [
            host.reconnect_mcp("").await.unwrap_err(),
            host.reconnect_mcp(&"a".repeat(201)).await.unwrap_err(),
        ] {
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert!(!error.message.is_empty());
        }
        let error = host.reconnect_mcp("ghost").await.unwrap_err();
        assert_eq!(error.message, "No MCP servers are configured");
        assert_eq!(error.code, None);
    }

    #[tokio::test]
    async fn reconnect_mcp_returns_disabled_message_and_maps_unknown_server() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(
            home.join(".moros").join("config.toml"),
            r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
        )
        .unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();

        let message = host.reconnect_mcp("disabled").await.unwrap();
        assert_eq!(message, "disabled is disabled in config.toml");
        let error = host.reconnect_mcp("missing").await.unwrap_err();
        assert_eq!(error.message, "Unknown MCP server: missing");
        assert_eq!(error.code, None);
        let statuses = host.mcp_status();
        assert_eq!(statuses.len(), 1);
        assert_eq!(
            statuses[0].status,
            moros_core::mcp::McpConnectionStatus::Disabled
        );
    }

    #[tokio::test]
    async fn mcp_health_returns_one_line_per_server_and_empty_without_config() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(
            home.join(".moros").join("config.toml"),
            r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
        )
        .unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        let lines = host.mcp_health().await;

        assert_eq!(lines, vec!["disabled: disabled"]);
        let value = serde_json::to_value(&lines).unwrap();
        assert_eq!(value, serde_json::json!(["disabled: disabled"]));
        assert!(!value.to_string().contains("secret-server.mjs"));

        let empty = tempfile::tempdir().unwrap();
        let empty_user_data = empty.path().join("user-data");
        let empty_documents = empty.path().join("documents");
        let empty_home = empty.path().join("home");
        std::fs::create_dir_all(&empty_user_data).unwrap();
        std::fs::create_dir_all(&empty_documents).unwrap();
        std::fs::create_dir_all(&empty_home).unwrap();
        let empty_host = AppHost::open(AppHostOptions {
            user_data_dir: empty_user_data,
            documents_dir: empty_documents,
            home_dir: empty_home,
        })
        .await
        .unwrap();
        assert!(empty_host.mcp_health().await.is_empty());
    }

    #[tokio::test]
    async fn upsert_mcp_server_writes_config_and_returns_form_detail() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        std::fs::write(
            &config_path,
            r#"[mcp_servers.fixture]
# keep me
command = "node"
args = ["secret-server.mjs"]
timeout = 30
disabled = true
"#,
        )
        .unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();

        let detail = host
            .upsert_mcp_server(
                "docs",
                McpServerDraftInput::Http {
                    url: "http://127.0.0.1:1/mcp".to_owned(),
                    headers: Some(std::collections::BTreeMap::from([(
                        "X-Test".to_owned(),
                        "1".to_owned(),
                    )])),
                },
            )
            .await
            .unwrap();
        let value = serde_json::to_value(&detail).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "http",
                "name": "docs",
                "url": "http://127.0.0.1:1/mcp",
                "headers": { "X-Test": "1" }
            })
        );
        let text = std::fs::read_to_string(&config_path).unwrap();
        assert!(text.contains("# keep me"));
        assert!(text.contains("timeout = 30"));
        assert!(text.contains("disabled = true"));
        assert!(text.contains("[mcp_servers.docs]"));
        assert!(text.contains("url = \"http://127.0.0.1:1/mcp\""));
        assert!(!value.to_string().contains("disabled"));
        assert!(!value.to_string().contains("timeout"));
    }

    #[tokio::test]
    async fn upsert_mcp_server_rejects_invalid_input_without_writing() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home.clone(),
        })
        .await
        .unwrap();

        let errors = [
            host.upsert_mcp_server(
                "bad name",
                McpServerDraftInput::Stdio {
                    command: "node".to_owned(),
                    args: None,
                    env: None,
                },
            )
            .await
            .unwrap_err(),
            host.upsert_mcp_server(
                "docs",
                McpServerDraftInput::Stdio {
                    command: String::new(),
                    args: None,
                    env: None,
                },
            )
            .await
            .unwrap_err(),
            host.upsert_mcp_server(
                "docs",
                McpServerDraftInput::Http {
                    url: "ftp://example.com/mcp".to_owned(),
                    headers: None,
                },
            )
            .await
            .unwrap_err(),
            host.upsert_mcp_server(
                "docs",
                McpServerDraftInput::Http {
                    url: "https://example.com/mcp".to_owned(),
                    headers: Some(std::collections::BTreeMap::from_iter(
                        (0..=64).map(|index| (format!("K{index}"), "V".to_owned())),
                    )),
                },
            )
            .await
            .unwrap_err(),
        ];
        for error in errors {
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert!(!error.message.is_empty());
        }
        assert!(!home.join(".moros").join("config.toml").exists());
    }

    #[tokio::test]
    async fn remove_mcp_server_deletes_table_and_preserves_remaining_server() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        std::fs::write(
            &config_path,
            r#"[mcp_servers.first]
# keep first
command = "node"
args = ["first.mjs"]
timeout = 30
disabled = true

[mcp_servers.second]
command = "node"
args = ["second.mjs"]
disabled = true
"#,
        )
        .unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        assert_eq!(host.mcp_status().len(), 2);

        host.remove_mcp_server("second").await.unwrap();
        let text = std::fs::read_to_string(&config_path).unwrap();
        assert!(text.contains("[mcp_servers.first]"));
        assert!(text.contains("# keep first"));
        assert!(text.contains("timeout = 30"));
        assert!(text.contains("disabled = true"));
        assert!(!text.contains("[mcp_servers.second]"));
        assert!(!text.contains("second.mjs"));
        let statuses = host.mcp_status();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].name, "first");

        host.remove_mcp_server("missing").await.unwrap();
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), text);
        assert_eq!(host.mcp_status().len(), 1);

        host.remove_mcp_server("first").await.unwrap();
        let text = std::fs::read_to_string(&config_path).unwrap();
        assert!(!text.contains("[mcp_servers.first]"));
        assert!(!text.contains("first.mjs"));
        assert!(host.mcp_status().is_empty());
    }

    #[tokio::test]
    async fn remove_mcp_server_validates_name_without_changing_config() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        let original = r#"[mcp_servers.first]
command = "node"
disabled = true
"#;
        std::fs::write(&config_path, original).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        let too_long = "a".repeat(65);
        for invalid in ["", "bad name", "服务器", too_long.as_str()] {
            let error = host.remove_mcp_server(invalid).await.unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert!(!error.message.is_empty());
        }
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
    }

    #[tokio::test]
    async fn mcp_server_detail_returns_form_detail_without_advanced_fields() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        let original = r#"[mcp_servers.runner]
command = "node"
args = ["runner.mjs"]
timeout = 30
disabled = true

[mcp_servers.runner.env]
TOKEN = "secret"

[mcp_servers.docs]
type = "http"
url = "https://example.com/mcp"
timeout = 15
disabled = true

[mcp_servers.docs.headers]
Authorization = "Bearer token"
"#;
        std::fs::write(&config_path, original).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        let stdio = host.mcp_server_detail("runner").await.unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&stdio).unwrap(),
            serde_json::json!({
                "type": "stdio",
                "name": "runner",
                "command": "node",
                "args": ["runner.mjs"],
                "env": { "TOKEN": "secret" }
            })
        );
        let http = host.mcp_server_detail("docs").await.unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&http).unwrap(),
            serde_json::json!({
                "type": "http",
                "name": "docs",
                "url": "https://example.com/mcp",
                "headers": { "Authorization": "Bearer token" }
            })
        );
        assert!(host.mcp_server_detail("missing").await.unwrap().is_none());
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
        assert!(host.mcp_status().is_empty());
    }

    #[tokio::test]
    async fn mcp_server_detail_validates_name_and_maps_config_errors() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        std::fs::write(&config_path, "[mcp_servers.one]\ncommand = \"node\"\n").unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        let too_long = "a".repeat(65);
        for invalid in ["", "bad name", "服务器", too_long.as_str()] {
            let error = host.mcp_server_detail(invalid).await.unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert!(!error.message.is_empty());
        }

        std::fs::write(&config_path, "not valid = [").unwrap();
        let error = host.mcp_server_detail("one").await.unwrap_err();
        assert_eq!(error.code, None);
        assert!(!error.message.is_empty());
        let invalid = host.mcp_server_detail("bad name").await.unwrap_err();
        assert_eq!(invalid.code.as_deref(), Some("invalid-request"));
        assert!(!invalid.message.is_empty());
    }

    #[tokio::test]
    async fn reload_mcp_rereads_manual_config_and_replaces_manager() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        std::fs::write(
            &config_path,
            r#"[mcp_servers.first]
command = "node"
args = ["first.mjs"]
disabled = true
"#,
        )
        .unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        assert_eq!(host.mcp_status()[0].name, "first");

        let manual = r#"[mcp_servers.manual]
command = "node"
args = ["manual.mjs"]
disabled = true
"#;
        std::fs::write(&config_path, manual).unwrap();
        assert_eq!(host.mcp_status()[0].name, "first");

        host.reload_mcp().await.unwrap();
        let statuses = host.mcp_status();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].name, "manual");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), manual);

        let broken = "provider = [\n";
        std::fs::write(&config_path, broken).unwrap();
        host.reload_mcp().await.unwrap();
        assert!(host.mcp_status().is_empty());
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), broken);

        std::fs::write(&config_path, "").unwrap();
        host.reload_mcp().await.unwrap();
        assert!(host.mcp_status().is_empty());
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), "");
    }

    #[tokio::test]
    async fn reload_mcp_maps_disposed_error_without_touching_config() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        let original = r#"[mcp_servers.first]
command = "node"
disabled = true
"#;
        std::fs::write(&config_path, original).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();

        host.service.dispose().await;
        let error = host.reload_mcp().await.unwrap_err();
        assert_eq!(error.code, None);
        assert_eq!(error.message, "Core is disposed");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes
    }

    #[tokio::test]
    async fn prepare_image_path_returns_preview_and_caches_image() {
        use base64::Engine as _;
        use moros_core::events::ImageMediaType;
        use moros_core::session::SessionImageInput;

        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        let bytes = png_header(10, 20);
        let photo = temp.path().join("photo.png");
        std::fs::write(&photo, &bytes).unwrap();
        let preview = host.prepare_image_path(&photo).await.unwrap();
        let expected_data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        assert_eq!(preview.media_type, ImageMediaType::Png);
        assert_eq!(preview.width, 10);
        assert_eq!(preview.height, 20);
        assert_eq!(preview.bytes, bytes.len());
        assert_eq!(
            preview.data_url,
            format!("data:image/png;base64,{expected_data}")
        );
        let stored = host
            .prepared_images
            .lock()
            .unwrap()
            .take(&preview.id)
            .unwrap();
        assert_eq!(
            stored,
            SessionImageInput {
                media_type: ImageMediaType::Png,
                data: expected_data,
                width: 10,
                height: 20,
                source_url: None,
            }
        );

        let second = host.prepare_image_path(&photo).await.unwrap();
        assert_ne!(second.id, preview.id);
    }

    #[tokio::test]
    async fn prepare_image_path_maps_core_image_errors() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        let missing = host
            .prepare_image_path(&temp.path().join("missing.png"))
            .await
            .unwrap_err();
        assert_eq!(missing.code, None);
        assert!(missing.message.starts_with("Image file not found:"));

        let corrupt = temp.path().join("corrupt.png");
        std::fs::write(&corrupt, b"not an image").unwrap();
        let corrupt_error = host.prepare_image_path(&corrupt).await.unwrap_err();
        assert_eq!(corrupt_error.code, None);
        assert_eq!(
            corrupt_error.message,
            "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
        );

        let wide = temp.path().join("wide.png");
        std::fs::write(&wide, png_header(2001, 10)).unwrap();
        let wide_error = host.prepare_image_path(&wide).await.unwrap_err();
        assert_eq!(wide_error.code, None);
        assert_eq!(
            wide_error.message,
            "Image is 2001x10; the maximum is 2000x2000. Resize it before attaching."
        );
    }

    #[tokio::test]
    async fn image_dialog_title_follows_ui_language_setting() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        std::fs::write(&config_path, "[ui]\nlanguage = \"en\"\n").unwrap();
        assert_eq!(host.image_dialog_title().await, "Attach image");

        std::fs::write(&config_path, "[ui]\nlanguage = \"zh-CN\"\n").unwrap();
        assert_eq!(host.image_dialog_title().await, "附加图片");

        std::fs::write(&config_path, "[ui]\nlanguage = \"auto\"\n").unwrap();
        let auto_title = host.image_dialog_title().await;
        assert!(auto_title == "Attach image" || auto_title == "附加图片");
    }

    #[tokio::test]
    async fn prepare_picked_file_returns_image_preview_or_file_and_whitelists() {
        use moros_core::events::ImageMediaType;

        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        let photo = temp.path().join("photo.PNG");
        std::fs::write(&photo, png_header(10, 20)).unwrap();
        let first = host.prepare_picked_file(&photo).await.unwrap();
        let PickedAttachment::Image { image } = first else {
            panic!("PNG 扩展名应返回图片附件");
        };
        assert_eq!(image.media_type, ImageMediaType::Png);
        assert_eq!(image.width, 10);
        assert_eq!(image.height, 20);
        assert!(image.data_url.starts_with("data:image/png;base64,"));
        let PickedAttachment::Image { image: second } =
            host.prepare_picked_file(&photo).await.unwrap()
        else {
            panic!("重复选择应返回图片附件");
        };
        assert_ne!(second.id, image.id);

        let notes = temp.path().join("notes.txt");
        std::fs::write(&notes, "hello").unwrap();
        let picked = host.prepare_picked_file(&notes).await.unwrap();
        assert_eq!(
            picked,
            PickedAttachment::File {
                path: notes.to_string_lossy().into_owned(),
                name: "notes.txt".to_owned(),
            }
        );
        {
            let picked_files = host.picked_files.lock().unwrap();
            assert!(picked_files.contains(&notes));
            assert!(picked_files.contains(&temp.path().join("sub").join("..").join("notes.txt")));
        }

        let missing = temp.path().join("missing.txt");
        let picked_missing = host.prepare_picked_file(&missing).await.unwrap();
        assert_eq!(
            picked_missing,
            PickedAttachment::File {
                path: missing.to_string_lossy().into_owned(),
                name: "missing.txt".to_owned(),
            }
        );
        assert!(host.picked_files.lock().unwrap().contains(&missing));

        let corrupt = temp.path().join("corrupt.png");
        std::fs::write(&corrupt, b"not an image").unwrap();
        let error = host.prepare_picked_file(&corrupt).await.unwrap_err();
        assert_eq!(error.code, None);
        assert_eq!(
            error.message,
            "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
        );
    }

    #[tokio::test]
    async fn file_dialog_title_follows_ui_language_setting() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        std::fs::write(&config_path, "[ui]\nlanguage = \"en\"\n").unwrap();
        assert_eq!(host.file_dialog_title().await, "Add file");

        std::fs::write(&config_path, "[ui]\nlanguage = \"zh-CN\"\n").unwrap();
        assert_eq!(host.file_dialog_title().await, "添加文件");
    }
}
