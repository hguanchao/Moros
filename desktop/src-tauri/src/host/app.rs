//! 桌面宿主启动状态：任务根、本地状态与 `AppSnapshot`（对应 TS `initialize`）。

use std::collections::HashSet;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::Mutex as AsyncMutex;

use moros_core::config::model_catalog::ModelMetadata;
use moros_core::config::{
    ApprovalPolicy, DiscoverModelsRequest, DiscoveredModel, ProviderApi, ReasoningEffort,
    SettingEdit, SettingsSnapshot, UiLanguage, parse_provider_draft, parse_settings_patch,
    read_settings,
};
use moros_core::events::EventRecord;
use moros_core::harness::{
    ApprovalBroker, PathPlatform, PathSandboxOptions, QuestionBroker, resolve_sandbox_path,
    unqualify_workspace_path,
};
use moros_core::instructions::{InstructionsError, UserInstructionsSnapshot};
use moros_core::llm::{MAX_IMAGE_BYTES_PER_REQUEST, format_image_bytes};
use moros_core::mcp::McpStatus;
use moros_core::services::session::{
    ConfigSummary, ModelCatalog, SessionListPageOptions, SessionService, SessionServiceError,
    SessionServiceOptions,
};
use moros_core::session::{SessionImageInput, SessionManager, normalize_project_root};
use moros_core::skills::SkillSummary;
use moros_core::support::version::VERSION;
use moros_core::workspace::{ReadTextFileOptions, ReadTextFileResult, read_text_file_at};
use serde::{Deserialize, Serialize};

use crate::error::RpcError;
use crate::events::{PushMessage, PushSink};
use crate::host::files::{
    MAX_PICKED_PATH_UTF16_UNITS, NOT_PICKED_FILE_MESSAGE, PickedAttachment, PickedFiles,
    file_dialog_title_for, file_name, is_image_path,
};
use crate::host::images::{
    PreparedImage, PreparedImageStore, dialog_title_for, media_type_mime, system_prefers_chinese,
};
use crate::host::mcp::{
    McpServerDetail, McpServerDraftInput, validate_draft_input, validate_server_name,
};
use crate::host::sessions::{
    ArchivedSessionPage, ArchivedSessionsQuery, AttachmentReadResult, ConversationEventsPage,
    FileChangeSummary, SessionListQuery, SessionPage, list_archived_sessions, list_sessions,
};
use crate::host::store::{DesktopStore, RecentProject, WindowBounds};
use crate::host::workspace::{WorkspaceHost, create_task_workspace};
use moros_core::diff::ChangeSummary;

const MAX_MCP_SERVER_NAME_UTF16_UNITS: usize = 200;
const MAX_PROVIDER_NAME_UTF16_UNITS: usize = 100;
const MAX_MODEL_ID_UTF16_UNITS: usize = 200;
const MAX_DISCOVER_BASE_URL_UTF16_UNITS: usize = 4096;
const MAX_DISCOVER_API_KEY_UTF16_UNITS: usize = 8192;
const MAX_WORKSPACE_IMAGE_PATH_UTF16_UNITS: usize = 4096;
const MAX_IMAGE_MEDIA_TYPE_UTF16_UNITS: usize = 100;
const MAX_USER_INSTRUCTIONS_CONTENT_UTF16_UNITS: usize = 40_000;

fn validate_provider_name(name: &str) -> Result<(), RpcError> {
    if name.is_empty() {
        return Err(RpcError::invalid_request("Provider name must not be empty"));
    }
    if name.encode_utf16().count() > MAX_PROVIDER_NAME_UTF16_UNITS {
        return Err(RpcError::invalid_request(format!(
            "Provider name must be at most {MAX_PROVIDER_NAME_UTF16_UNITS} characters"
        )));
    }
    Ok(())
}

fn validate_model_id(id: &str) -> Result<(), RpcError> {
    if id.is_empty() {
        return Err(RpcError::invalid_request("Model ID must not be empty"));
    }
    if id.encode_utf16().count() > MAX_MODEL_ID_UTF16_UNITS {
        return Err(RpcError::invalid_request(format!(
            "Model ID must be at most {MAX_MODEL_ID_UTF16_UNITS} characters"
        )));
    }
    Ok(())
}

fn parse_discover_models_request(
    input: &serde_json::Value,
) -> Result<DiscoverModelsRequest, RpcError> {
    let object = input
        .as_object()
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected object"))?;
    for key in object.keys() {
        if !matches!(key.as_str(), "api" | "baseUrl" | "apiKey" | "providerName") {
            return Err(RpcError::invalid_request(format!(
                "Unrecognized key: \"{key}\""
            )));
        }
    }
    let api_value = match object.get("api") {
        Some(serde_json::Value::String(value)) => value.as_str(),
        _ => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at api",
            ));
        }
    };
    let api = match api_value {
        "anthropic-messages" => ProviderApi::AnthropicMessages,
        "chat-completions" => ProviderApi::ChatCompletions,
        "responses" => ProviderApi::Responses,
        "google-generative-ai" => ProviderApi::GoogleGenerativeAi,
        _ => return Err(RpcError::invalid_request("Invalid option at api")),
    };
    let base_url = match object.get("baseUrl") {
        Some(serde_json::Value::String(value)) => {
            if value.is_empty() {
                return Err(RpcError::invalid_request("Base URL must not be empty"));
            }
            if value.encode_utf16().count() > MAX_DISCOVER_BASE_URL_UTF16_UNITS {
                return Err(RpcError::invalid_request(format!(
                    "Base URL must be at most {MAX_DISCOVER_BASE_URL_UTF16_UNITS} characters"
                )));
            }
            value.clone()
        }
        _ => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at baseUrl",
            ));
        }
    };
    let api_key = match object.get("apiKey") {
        None => None,
        Some(serde_json::Value::String(value)) => {
            if value.encode_utf16().count() > MAX_DISCOVER_API_KEY_UTF16_UNITS {
                return Err(RpcError::invalid_request(format!(
                    "API key must be at most {MAX_DISCOVER_API_KEY_UTF16_UNITS} characters"
                )));
            }
            Some(value.clone())
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at apiKey",
            ));
        }
    };
    let provider_name = match object.get("providerName") {
        None => None,
        Some(serde_json::Value::String(value)) => {
            if value.is_empty() {
                return Err(RpcError::invalid_request("Provider name must not be empty"));
            }
            if value.encode_utf16().count() > MAX_PROVIDER_NAME_UTF16_UNITS {
                return Err(RpcError::invalid_request(format!(
                    "Provider name must be at most {MAX_PROVIDER_NAME_UTF16_UNITS} characters"
                )));
            }
            Some(value.clone())
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at providerName",
            ));
        }
    };
    Ok(DiscoverModelsRequest {
        api,
        base_url,
        api_key,
        provider_name,
        timeout_ms: None,
    })
}

fn validate_user_instructions_input(
    content: &str,
    expected_revision: Option<&str>,
) -> Result<(), RpcError> {
    if content.encode_utf16().count() > MAX_USER_INSTRUCTIONS_CONTENT_UTF16_UNITS {
        return Err(RpcError::invalid_request(format!(
            "content must be at most {MAX_USER_INSTRUCTIONS_CONTENT_UTF16_UNITS} characters"
        )));
    }
    if let Some(revision) = expected_revision
        && (revision.len() != 64
            || !revision
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
    {
        return Err(RpcError::invalid_request(
            "expectedRevision must be a 64-character lowercase hex string",
        ));
    }
    Ok(())
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<serde_json::Value>,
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

#[derive(Debug, Clone, Default)]
pub struct ActiveWorkspace {
    pub project_root: Option<String>,
    pub roots: Vec<String>,
    pub current_session: Option<String>,
}

pub struct AppHost {
    pub(crate) store: Mutex<DesktopStore>,
    pub(crate) task_root: String,
    pub(crate) home_dir: PathBuf,
    pub(crate) service: Arc<SessionService>,
    pub(crate) push: PushSink,
    pub(crate) prepared_images: Mutex<PreparedImageStore>,
    pub(crate) picked_files: Mutex<PickedFiles>,
    pub(crate) feedback_writes: AsyncMutex<()>,
    pub(crate) workspace: AsyncMutex<ActiveWorkspace>,
    pub(crate) workspace_host: Arc<WorkspaceHost>,
    pub(crate) read_only_sessions: Mutex<HashSet<String>>,
    pub(crate) created_sessions: Mutex<HashSet<String>>,
    pub(crate) chat: crate::host::chat::ChatRuntime,
    pub(crate) approvals: ApprovalBroker,
    pub(crate) questions: QuestionBroker,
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
        let approvals = ApprovalBroker::default();
        let questions = QuestionBroker::default();
        let request_approval =
            crate::host::chat::approval_callback(approvals.clone(), push.clone());
        let request_user_input =
            crate::host::chat::question_callback(questions.clone(), push.clone());
        let service = Arc::new(SessionService::with_options(
            SessionManager::new(home_dir.join(".moros")),
            SessionServiceOptions {
                host_kind: Some("desktop".to_owned()),
                home_dir: Some(home_dir.clone()),
                request_approval: Some(request_approval),
                request_user_input: Some(request_user_input),
                ..Default::default()
            },
        ));
        let workspace_host = Arc::new(WorkspaceHost::new(push.clone()));
        Ok(Self {
            store: Mutex::new(store),
            task_root,
            home_dir,
            service,
            push,
            prepared_images: Mutex::new(PreparedImageStore::new()),
            picked_files: Mutex::new(PickedFiles::default()),
            feedback_writes: AsyncMutex::new(()),
            workspace: AsyncMutex::new(ActiveWorkspace::default()),
            workspace_host,
            read_only_sessions: Mutex::new(HashSet::new()),
            created_sessions: Mutex::new(HashSet::new()),
            chat: crate::host::chat::ChatRuntime::default(),
            approvals,
            questions,
        })
    }

    pub fn task_root(&self) -> &str {
        &self.task_root
    }

    pub(crate) fn workspace_host_arc(&self) -> Arc<WorkspaceHost> {
        Arc::clone(&self.workspace_host)
    }

    pub(crate) fn emit(&self, message: PushMessage) {
        (self.push)(message);
    }

    /// 读取目标工作区生效的默认配置（project > global，经过信任门控）；只读，不切换工作区。
    pub async fn workspace_defaults(
        &self,
        target: WorkspaceTarget,
    ) -> Result<ProjectConfigView, RpcError> {
        let root = crate::host::sessions::resolve_target(&self.task_root, Some(&target)).await?;
        let summary = self
            .service
            .get_config_summary(Some(Path::new(&root)))
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(ProjectConfigView {
            provider: summary.provider,
            model: summary.model,
            reasoning_effort: summary.reasoning_effort,
            approval: summary.approval,
        })
    }

    /// 读取全局设置快照（密钥脱敏）；每次实时读盘，设置页刷新后可拿到最新值。
    pub async fn settings(&self) -> Result<SettingsSnapshot, RpcError> {
        read_settings(&self.home_dir)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 校验设置补丁后写回全局配置并返回最新快照；默认模型变更先按注册目录校验。
    pub async fn update_settings(
        &self,
        patch: &serde_json::Value,
    ) -> Result<SettingsSnapshot, RpcError> {
        let parsed = parse_settings_patch(patch).map_err(RpcError::invalid_request)?;
        if parsed.provider.is_some() || parsed.model.is_some() {
            let (Some(SettingEdit::Set(provider)), Some(SettingEdit::Set(model))) =
                (parsed.provider.as_ref(), parsed.model.as_ref())
            else {
                return Err(RpcError::new("provider and model must be updated together"));
            };
            let catalog = self.list_models().await?;
            let Some(provider_entry) = catalog
                .providers
                .iter()
                .find(|entry| entry.name.as_str() == provider.as_str())
            else {
                return Err(RpcError::new(format!("Unknown provider: {provider}")));
            };
            if !provider_entry
                .models
                .iter()
                .any(|candidate| candidate.id.as_str() == model.as_str())
            {
                return Err(RpcError::new(format!("Unknown model: {provider}/{model}")));
            }
        }
        let snapshot = self
            .service
            .update_settings(&parsed)
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        self.after_settings_change().await;
        Ok(snapshot)
    }

    async fn after_settings_change(&self) {
        self.push_settings_snapshot().await;
        self.refresh_current_view().await;
    }

    /// 按 IPC 名称边界与草稿 schema 校验后新增或局部更新供应商，返回脱敏设置快照。
    pub async fn upsert_provider(
        &self,
        name: &str,
        draft: &serde_json::Value,
    ) -> Result<SettingsSnapshot, RpcError> {
        validate_provider_name(name)?;
        let parsed = parse_provider_draft(draft).map_err(RpcError::invalid_request)?;
        let snapshot = self
            .service
            .upsert_provider(name, &parsed)
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        self.after_settings_change().await;
        Ok(snapshot)
    }

    /// 按 IPC 名称边界校验后删除供应商及其模型与密钥配置，清理失效默认模型并返回最新快照。
    pub async fn delete_provider(&self, name: &str) -> Result<SettingsSnapshot, RpcError> {
        validate_provider_name(name)?;
        let snapshot = self
            .service
            .delete_provider(name)
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        self.after_settings_change().await;
        Ok(snapshot)
    }

    /// 按 IPC 名称边界校验后重命名供应商并迁移其全部配置，同步激活引用并返回最新快照。
    pub async fn rename_provider(
        &self,
        from: &str,
        to: &str,
    ) -> Result<SettingsSnapshot, RpcError> {
        validate_provider_name(from)?;
        validate_provider_name(to)?;
        let snapshot = self
            .service
            .rename_provider(from, to)
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        self.after_settings_change().await;
        Ok(snapshot)
    }

    /// 按 IPC 名称边界校验后返回供应商的原始密钥表达式（不展开环境变量、不执行命令）。
    pub async fn reveal_provider_secret(&self, name: &str) -> Result<String, RpcError> {
        validate_provider_name(name)?;
        self.service
            .reveal_provider_secret(name)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 按 IPC 边界校验模型 ID 后查询 models.dev 元数据；未命中返回 None。
    pub async fn lookup_model_metadata(&self, id: &str) -> Result<Option<ModelMetadata>, RpcError> {
        validate_model_id(id)?;
        Ok(self.service.lookup_model_metadata(id).await)
    }

    /// 按 Electron 严格请求结构校验后从供应商 `/models` 发现模型；不写配置。
    pub async fn discover_models(
        &self,
        input: &serde_json::Value,
    ) -> Result<Vec<DiscoveredModel>, RpcError> {
        let request = parse_discover_models_request(input)?;
        self.service
            .discover_models(&request)
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 读取用户级个性化指令快照；不创建文件，超限文件只返回 oversized 状态。
    pub async fn user_instructions(&self) -> Result<UserInstructionsSnapshot, RpcError> {
        self.service
            .get_user_instructions()
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 按 IPC 入参边界校验后，以 revision 乐观锁原子保存用户级个性化指令。
    pub async fn user_instructions_save(
        &self,
        content: &str,
        expected_revision: Option<&str>,
    ) -> Result<UserInstructionsSnapshot, RpcError> {
        validate_user_instructions_input(content, expected_revision)?;
        match self
            .service
            .save_user_instructions(content, expected_revision)
            .await
        {
            Ok(snapshot) => Ok(snapshot),
            Err(SessionServiceError::Instructions(InstructionsError::Conflict)) => {
                Err(RpcError::coded(
                    "user-instructions-conflict",
                    InstructionsError::Conflict.to_string(),
                ))
            }
            Err(error) => Err(RpcError::new(error.to_string())),
        }
    }

    /// 读取并校验本地图片，生成预览并缓存，供后续会话发送按 id 取用。
    pub async fn prepare_image_path(&self, path: &Path) -> Result<PreparedImage, RpcError> {
        let root = self.active_root().await;
        let image = self
            .service
            .prepare_image(Path::new(&root), path)
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(self.remember_prepared_image(image))
    }

    /// 工作区文件浏览器点击图片：按当前工作区根沙箱解析后交给 Core 预处理并缓存预览。
    pub async fn prepare_workspace_image(&self, path: &str) -> Result<PreparedImage, RpcError> {
        if path.is_empty() {
            return Err(RpcError::invalid_request(
                "Workspace image path must not be empty",
            ));
        }
        if path.encode_utf16().count() > MAX_WORKSPACE_IMAGE_PATH_UTF16_UNITS {
            return Err(RpcError::invalid_request(
                "Workspace image path is too long",
            ));
        }
        let root = self.active_root().await;
        let root_paths = self.active_roots().await;
        let roots: Vec<String> = root_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let unqualified = unqualify_workspace_path(&roots, path, PathPlatform::host())
            .map_err(|error| RpcError::new(error.to_string()))?;
        let absolute =
            resolve_sandbox_path(&root_paths, &unqualified, &PathSandboxOptions::default())
                .await
                .map_err(|error| RpcError::new(error.to_string()))?;
        let image = self
            .service
            .prepare_image(Path::new(&root), Path::new(&absolute))
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(self.remember_prepared_image(image))
    }

    /// 校验内存图片字节（拖拽/粘贴/历史附件重编辑），与文件入口共用 Core 规则并缓存预览。
    pub fn prepare_image_bytes(
        &self,
        bytes: &[u8],
        media_type: Option<&str>,
    ) -> Result<PreparedImage, RpcError> {
        if let Some(media_type) = media_type
            && media_type.encode_utf16().count() > MAX_IMAGE_MEDIA_TYPE_UTF16_UNITS
        {
            return Err(RpcError::invalid_request("Image media type is too long"));
        }
        if bytes.is_empty() {
            return Err(RpcError::new("Image is empty"));
        }
        if bytes.len() > MAX_IMAGE_BYTES_PER_REQUEST {
            return Err(RpcError::new(format!(
                "Image is too large; the maximum is {}",
                format_image_bytes(MAX_IMAGE_BYTES_PER_REQUEST)
            )));
        }
        let image = self
            .service
            .prepare_image_bytes(bytes)
            .map_err(|error| RpcError::new(error.to_string()))?;
        if let Some(media_type) = media_type
            && media_type_mime(image.media_type) != media_type
        {
            return Err(RpcError::new(format!(
                "Unsupported image type: {media_type}"
            )));
        }
        Ok(self.remember_prepared_image(image))
    }

    fn remember_prepared_image(&self, image: SessionImageInput) -> PreparedImage {
        let mut store = self
            .prepared_images
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        store.remember(image)
    }

    /// 「本地文件 / 本地文件夹」选中的路径：目录登记后作为目录引用返回，图片复用附件预处理与缓存，
    /// 其余文件登记白名单并返回引用信息。
    pub async fn prepare_picked_file(&self, path: &Path) -> Result<PickedAttachment, RpcError> {
        let display_path = path.to_string_lossy().into_owned();
        if path.is_dir() {
            self.picked_files
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .remember(path)
                .map_err(|error| RpcError::new(error.to_string()))?;
            return Ok(PickedAttachment::Directory {
                name: file_name(&display_path),
                path: display_path,
            });
        }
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

    /// 读取本次运行内挑选过的外部文件；白名单外一律拒绝，二进制/超限按 Core 默认规则降级。
    pub async fn read_picked_file(&self, path: &str) -> Result<ReadTextFileResult, RpcError> {
        if path.is_empty() {
            return Err(RpcError::invalid_request(
                "Picked file path must not be empty",
            ));
        }
        if path.encode_utf16().count() > MAX_PICKED_PATH_UTF16_UNITS {
            return Err(RpcError::invalid_request("Picked file path is too long"));
        }
        let picked = {
            let picked_files = self
                .picked_files
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            picked_files.contains(Path::new(path))
        };
        if !picked {
            return Err(RpcError::new(NOT_PICKED_FILE_MESSAGE));
        }
        read_text_file_at(path, path, &ReadTextFileOptions::default())
            .await
            .map_err(RpcError::from)
    }

    pub(crate) async fn dialog_language(&self) -> UiLanguage {
        self.settings()
            .await
            .ok()
            .map(|snapshot| snapshot.config.ui.language)
            .unwrap_or(UiLanguage::Auto)
    }

    pub(crate) async fn prefers_chinese(&self) -> bool {
        match self.dialog_language().await {
            UiLanguage::ZhCn => true,
            UiLanguage::En => false,
            UiLanguage::Auto => system_prefers_chinese(),
        }
    }

    /// 原生选图对话框标题，与界面语言保持一致；读取设置失败时按系统语言兜底。
    pub async fn image_dialog_title(&self) -> &'static str {
        dialog_title_for(self.dialog_language().await, system_prefers_chinese())
    }

    /// 按界面语言选择目录对话框标题。
    pub async fn folder_dialog_title(&self, zh: &'static str, en: &'static str) -> &'static str {
        match self.dialog_language().await {
            moros_core::config::schema::UiLanguage::ZhCn => zh,
            moros_core::config::schema::UiLanguage::En => en,
            moros_core::config::schema::UiLanguage::Auto => {
                if system_prefers_chinese() {
                    zh
                } else {
                    en
                }
            }
        }
    }

    /// 原生选文件对话框标题，与界面语言保持一致；读取设置失败时按系统语言兜底。
    pub async fn file_dialog_title(&self) -> &'static str {
        file_dialog_title_for(self.dialog_language().await, system_prefers_chinese())
    }

    /// 按目标归属分页列出会话；只读，每次走 Core 列表投影。未显式指定目标时查询当前工作区。
    pub async fn list_sessions(
        &self,
        mut query: SessionListQuery,
    ) -> Result<SessionPage, RpcError> {
        if query.target.is_none() {
            let root = self.active_root().await;
            let roots = if same_root_text(&root, &self.task_root) {
                None
            } else {
                Some(
                    self.active_roots()
                        .await
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect::<Vec<_>>(),
                )
            };
            query.target = Some(if roots.is_none() {
                WorkspaceTarget::Tasks
            } else {
                let roots = roots.filter(|items| items.len() > 1);
                WorkspaceTarget::Project { root, roots }
            });
        }
        list_sessions(&self.service, &self.task_root, query).await
    }

    /// 读取历史消息图片附件，校验会话归属当前工作区后返回 dataUrl。
    pub async fn read_attachment(
        &self,
        session_id: &str,
        attachment_id: &str,
    ) -> Result<AttachmentReadResult, RpcError> {
        let root = self.active_root().await;
        crate::host::sessions::read_attachment(&self.service, &root, session_id, attachment_id)
            .await
    }

    /// 分页读取输入替换折叠后的对话事件，校验会话归属当前工作区。
    pub async fn read_conversation_events_page(
        &self,
        session_id: &str,
        before_seq: Option<i64>,
        limit: Option<i64>,
    ) -> Result<ConversationEventsPage, RpcError> {
        let root = self.active_root().await;
        crate::host::sessions::read_conversation_events_page(
            &self.service,
            &root,
            session_id,
            before_seq,
            limit,
        )
        .await
    }

    /// 返回会话全部原始事件，校验会话归属当前工作区。
    pub async fn replay_session(&self, session_id: &str) -> Result<Vec<EventRecord>, RpcError> {
        let root = self.active_root().await;
        crate::host::sessions::replay_session(&self.service, &root, session_id).await
    }

    /// 返回会话最近 500 条文件变更摘要；缺省会话 ID 取当前活动会话。
    pub async fn read_session_changes(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<FileChangeSummary>, RpcError> {
        let root = self.active_root().await;
        let owned = match session_id {
            Some(id) => id.to_owned(),
            None => self.active_session().await?,
        };
        crate::host::sessions::read_session_changes(&self.service, &root, Some(&owned)).await
    }

    /// 读取会话级净变更统计，校验会话归属当前工作区。
    pub async fn read_session_change_stats(
        &self,
        session_id: &str,
    ) -> Result<ChangeSummary, RpcError> {
        let root = self.active_root().await;
        crate::host::sessions::read_session_change_stats(&self.service, &root, session_id).await
    }

    /// 写入消息反馈；串行化并发请求，避免一次性 Session 句柄各自基于旧末尾分配同一 seq。
    pub async fn message_feedback(
        &self,
        session_id: &str,
        target_seq: i64,
        rating: &str,
    ) -> Result<(), RpcError> {
        let _guard = self.feedback_writes.lock().await;
        let root = self.active_root().await;
        crate::host::sessions::message_feedback(
            &self.service,
            &root,
            session_id,
            target_seq,
            rating,
        )
        .await
    }

    /// 读取当前工作区的脱敏模型目录与默认选择；只读，直接走 Core 投影。
    pub async fn list_models(&self) -> Result<ModelCatalog, RpcError> {
        let root = self.active_root().await;
        self.service
            .list_models(Some(Path::new(&root)))
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 读取当前工作区的脱敏生效配置摘要；只读，合并与信任门控由 Core 负责。
    pub async fn config_summary(&self) -> Result<ConfigSummary, RpcError> {
        let root = self.active_root().await;
        self.service
            .get_config_summary(Some(Path::new(&root)))
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 列出当前工作区可用的技能摘要；只读，扫描、排序与信任门控由 Core 负责。
    pub async fn list_skills(&self) -> Result<Vec<SkillSummary>, RpcError> {
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service
            .list_skills(Some(Path::new(&root)), Some(&roots))
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 读取当前工作区的 MCP 连接状态快照；只读，尚未准备或配置损坏降级时为空。
    pub async fn mcp_status(&self) -> Vec<McpStatus> {
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service.mcp_status(&root, Some(&roots))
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
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service
            .reconnect_mcp(&root, name, Some(&roots))
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 并发检查当前工作区全部 MCP 连接，每个 server 返回一行结果；无配置或未准备时为空。
    pub async fn mcp_health(&self) -> Vec<String> {
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service.health_check_mcp(&root, Some(&roots)).await
    }

    /// 新增或编辑当前工作区的用户级 MCP server；成功返回仅含表单字段的详情。
    pub async fn upsert_mcp_server(
        &self,
        name: &str,
        draft: McpServerDraftInput,
    ) -> Result<McpServerDetail, RpcError> {
        self.assert_workspace_idle().await?;
        validate_server_name(name)?;
        validate_draft_input(&draft)?;
        let core_draft = draft.to_core_draft();
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        let config = self
            .service
            .upsert_mcp_server(&root, name, &core_draft, Some(&roots))
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(McpServerDetail::from_config(config))
    }

    /// 读取当前工作区的用户级 MCP server 表单详情；不存在返回 `None`，只读且不触碰管理器。
    pub async fn mcp_server_detail(&self, name: &str) -> Result<Option<McpServerDetail>, RpcError> {
        validate_server_name(name)?;
        let root = self.active_root().await;
        let loaded = self
            .service
            .load_config(Some(Path::new(&root)))
            .await
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(loaded
            .config
            .mcp_servers
            .into_iter()
            .find(|server| server.name == name)
            .map(McpServerDetail::from_config))
    }

    /// 删除当前工作区的用户级 MCP server；成功写入配置后断开目标连接并在需要时关闭空管理器。
    pub async fn remove_mcp_server(&self, name: &str) -> Result<(), RpcError> {
        self.assert_workspace_idle().await?;
        validate_server_name(name)?;
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service
            .remove_mcp_server(&root, name, Some(&roots))
            .await
            .map_err(|error| RpcError::new(error.to_string()))
    }

    /// 重新读取磁盘上的 MCP 配置并重建当前工作区的连接；配置损坏时 Core 返回空状态并记录警告。
    pub async fn reload_mcp(&self) -> Result<(), RpcError> {
        self.assert_workspace_idle().await?;
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service
            .reload_mcp(&root, Some(&roots))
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
        self.chat.forget_session(&deleted_id);
        self.unmark_created(&deleted_id);
        self.set_read_only(&deleted_id, false);
        let active = self.workspace.lock().await.current_session.clone();
        let cleared = active.as_deref() == Some(deleted_id.as_str());
        if cleared {
            self.workspace.lock().await.current_session = None;
        }
        self.push(PushMessage::SessionsChanged);
        self.push(PushMessage::SessionPins {
            ids: pinned_session_ids,
        });
        if cleared {
            let root = self.active_root().await;
            let page = self
                .service
                .list_sessions_page(
                    Path::new(&root),
                    SessionListPageOptions {
                        limit: Some(1),
                        include_archived: false,
                        ..Default::default()
                    },
                )
                .await;
            let mut activated = false;
            if let Some(latest) = page.items.first()
                && let Ok(context) = self.sessions_activate(&latest.id).await
                && let Some(view) = context.get("session").cloned()
            {
                self.push(PushMessage::SessionActivated { view });
                activated = true;
            }
            if !activated {
                self.push(PushMessage::SessionCleared {
                    session_id: deleted_id,
                });
            }
        }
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

    pub fn window_bounds(&self) -> Option<WindowBounds> {
        self.lock_store().window_bounds()
    }

    pub fn window_maximized(&self) -> bool {
        self.lock_store().window_maximized()
    }

    pub fn remember_window(
        &self,
        bounds: Option<WindowBounds>,
        maximized: bool,
    ) -> Result<(), RpcError> {
        self.lock_store()
            .remember_window(bounds, maximized)
            .map_err(RpcError::new)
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
        let roots = {
            let mut workspace = self.workspace.lock().await;
            if workspace.project_root.is_none() {
                workspace.project_root = Some(self.task_root.clone());
                workspace.roots = vec![self.task_root.clone()];
            }
            if workspace.roots.is_empty() {
                workspace.roots = vec![self.task_root.clone()];
            }
            workspace.roots.clone()
        };
        self.workspace_host.set_roots(roots.clone());
        let root_paths: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        self.service
            .prepare_mcp(&self.task_root, Some(&root_paths))
            .await;
        let recent_projects = self.filtered_recent_projects();
        let (sidebar_width, panel_width, pinned_session_ids) = {
            let store = self.lock_store();
            (
                store.sidebar_width(),
                store.panel_width(),
                store.pinned_session_ids().to_vec(),
            )
        };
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

    pub(crate) fn filtered_recent_projects(&self) -> Vec<RecentProject> {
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
            session: None,
        }
    }

    pub(crate) fn lock_store(&self) -> MutexGuard<'_, DesktopStore> {
        self.store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn same_root_text(left: &str, right: &str) -> bool {
    normalize_project_root(Path::new(left)) == normalize_project_root(Path::new(right))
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
#[path = "app_tests.rs"]
mod tests;
