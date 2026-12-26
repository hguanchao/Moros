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
mod tests {
    use super::*;

    fn serve_models_once(body: &str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let body = body.to_owned();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let read = stream.read(&mut buffer).unwrap_or(0);
                if read == 0 {
                    break;
                }
                raw.extend_from_slice(&buffer[..read]);
                if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&raw).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
            request
        });
        (format!("http://{address}/v1"), handle)
    }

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
    async fn user_instructions_returns_empty_snapshot_and_preserves_oversized_status() {
        const MAX_BYTES: usize = 32 * 1024;
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home.clone(),
        })
        .await
        .unwrap();
        let path = home.join(".moros").join("AGENTS.md");

        let initial = host.user_instructions().await.unwrap();
        assert_eq!(initial.content, "");
        assert_eq!(initial.revision, None);
        assert!(!initial.oversized);
        assert_eq!(initial.max_bytes, MAX_BYTES);
        assert!(!path.exists());

        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "使用中文回答。\n").unwrap();
        let loaded = host.user_instructions().await.unwrap();
        let revision = loaded.revision.clone().unwrap();
        assert_eq!(loaded.content, "使用中文回答。\n");
        assert_eq!(revision.len(), 64);
        assert!(
            revision
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        );
        assert!(!loaded.oversized);
        assert_eq!(loaded.max_bytes, MAX_BYTES);
        assert_eq!(
            serde_json::to_value(&loaded).unwrap(),
            serde_json::json!({
                "content": "使用中文回答。\n",
                "revision": revision,
                "oversized": false,
                "maxBytes": MAX_BYTES
            })
        );

        std::fs::write(&path, "x".repeat(MAX_BYTES + 1)).unwrap();
        let oversized = host.user_instructions().await.unwrap();
        assert_eq!(oversized.content, "");
        assert_eq!(oversized.revision, None);
        assert!(oversized.oversized);
        assert_eq!(oversized.max_bytes, MAX_BYTES);

        std::fs::write(&path, [0xff]).unwrap();
        let error = host.user_instructions().await.unwrap_err();
        assert_eq!(error.code, None);
        assert_eq!(error.message, "个性化指令文件不是有效的 UTF-8 文本");
    }

    #[tokio::test]
    async fn user_instructions_save_enforces_revision_and_ipc_input_bounds() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home.clone(),
        })
        .await
        .unwrap();
        let path = home.join(".moros").join("AGENTS.md");

        let initial = host
            .user_instructions_save("中文规则\n", None)
            .await
            .unwrap();
        let first_revision = initial.revision.clone().unwrap();
        assert_eq!(initial.content, "中文规则\n");
        assert_eq!(first_revision.len(), 64);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "中文规则\n");

        let updated = host
            .user_instructions_save("更新规则\n", Some(&first_revision))
            .await
            .unwrap();
        let latest_revision = updated.revision.clone().unwrap();
        assert_eq!(updated.content, "更新规则\n");
        assert_ne!(latest_revision, first_revision);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

        for expected_revision in [Some(first_revision.as_str()), None] {
            let conflict = host
                .user_instructions_save("stale", expected_revision)
                .await
                .unwrap_err();
            assert_eq!(conflict.code.as_deref(), Some("user-instructions-conflict"));
            assert_eq!(
                conflict.message,
                "个性化指令文件已在其他位置修改，请重新加载后再保存"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");
        }

        let too_large_bytes = "中".repeat(11_000);
        let too_large = host
            .user_instructions_save(&too_large_bytes, Some(&latest_revision))
            .await
            .unwrap_err();
        assert_eq!(too_large.code, None);
        assert_eq!(too_large.message, "个性化指令不能超过 32 KiB");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

        let too_many_units = "x".repeat(40_001);
        let too_long = host
            .user_instructions_save(&too_many_units, Some(&latest_revision))
            .await
            .unwrap_err();
        assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
        assert_eq!(too_long.message, "content must be at most 40000 characters");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

        for invalid_revision in [
            "abc".to_owned(),
            "A".repeat(64),
            "a".repeat(63),
            "a".repeat(65),
        ] {
            let error = host
                .user_instructions_save("rules", Some(&invalid_revision))
                .await
                .unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert_eq!(
                error.message,
                "expectedRevision must be a 64-character lowercase hex string"
            );
        }

        let oversized_existing = "x".repeat(32 * 1024 + 1);
        std::fs::write(&path, &oversized_existing).unwrap();
        let existing = host.user_instructions_save("new", None).await.unwrap_err();
        assert_eq!(existing.code, None);
        assert_eq!(
            existing.message,
            "现有个性化指令超过 32 KiB，请在外部缩减后重新载入"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), oversized_existing);
    }

    #[tokio::test]
    async fn workspace_defaults_merges_project_config_with_trust_and_resolves_targets() {
        const PROVIDERS: &str = r#"{
  "providers": {
    "fake": {
      "api": "chat-completions",
      "baseUrl": "https://fake.test/v1",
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
}"#;
        const PROJECT_CONFIG: &str = "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"auto\"\nreasoning_effort = \"high\"\n";

        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        let trusted_project = temp.path().join("trusted-project");
        let untrusted_project = temp.path().join("untrusted-project");
        for project in [&trusted_project, &untrusted_project] {
            std::fs::create_dir_all(project.join(".moros")).unwrap();
            std::fs::write(project.join(".moros/project.toml"), PROJECT_CONFIG).unwrap();
        }
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(home.join(".moros/providers.json"), PROVIDERS).unwrap();
        let trusted_key =
            serde_json::to_string(&normalize_project_root(&trusted_project).to_string_lossy())
                .unwrap();
        std::fs::write(
            home.join(".moros/config.toml"),
            format!(
                "provider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\n\n[trusts]\n{trusted_key} = true\n"
            ),
        )
        .unwrap();
        let task_root = create_task_workspace(&documents).await.unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();

        let trusted = host
            .workspace_defaults(WorkspaceTarget::Project {
                root: trusted_project.to_string_lossy().into_owned(),
                roots: None,
            })
            .await
            .unwrap();
        assert_eq!(
            trusted,
            ProjectConfigView {
                provider: Some("fake".to_owned()),
                model: Some("fake-model-2".to_owned()),
                reasoning_effort: ReasoningEffort::High,
                approval: ApprovalPolicy::Auto,
            }
        );
        assert_eq!(
            serde_json::to_value(&trusted).unwrap(),
            serde_json::json!({
                "provider": "fake",
                "model": "fake-model-2",
                "reasoningEffort": "high",
                "approval": "auto"
            })
        );

        let untrusted = host
            .workspace_defaults(WorkspaceTarget::Project {
                root: untrusted_project.to_string_lossy().into_owned(),
                roots: None,
            })
            .await
            .unwrap();
        assert_eq!(
            untrusted,
            ProjectConfigView {
                provider: Some("fake".to_owned()),
                model: Some("fake-model".to_owned()),
                reasoning_effort: ReasoningEffort::Off,
                approval: ApprovalPolicy::Yolo,
            }
        );
        assert_eq!(
            host.workspace_defaults(WorkspaceTarget::Tasks)
                .await
                .unwrap(),
            untrusted
        );

        let missing = host
            .workspace_defaults(WorkspaceTarget::Project {
                root: temp
                    .path()
                    .join("missing-project")
                    .to_string_lossy()
                    .into_owned(),
                roots: None,
            })
            .await
            .unwrap_err();
        assert_eq!(missing.code.as_deref(), Some("invalid-project"));
        assert_eq!(missing.message, "The project folder is not accessible");

        let task_as_project = host
            .workspace_defaults(WorkspaceTarget::Project {
                root: task_root,
                roots: None,
            })
            .await
            .unwrap_err();
        assert_eq!(task_as_project.code.as_deref(), Some("invalid-project"));
        assert_eq!(
            task_as_project.message,
            "The tasks workspace cannot be selected as a project"
        );
    }

    #[tokio::test]
    async fn update_settings_validates_patch_model_reference_and_invalidates_config_cache() {
        const PROVIDERS: &str = r#"{
  "providers": {
    "fake": {
      "api": "chat-completions",
      "baseUrl": "https://fake.test/v1",
      "apiKey": "secret-key",
      "models": [
        { "id": "fake-model", "maxTokens": 1000, "reasoning": false, "input": ["text"] },
        { "id": "fake-model-2", "maxTokens": 2000, "reasoning": true, "input": ["text"] }
      ]
    }
  }
}"#;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::write(home.join(".moros").join("providers.json"), PROVIDERS).unwrap();
        let config_path = home.join(".moros").join("config.toml");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home,
        })
        .await
        .unwrap();

        let before = host.config_summary().await.unwrap();
        assert_eq!(before.provider, None);
        assert_eq!(before.reasoning_effort, ReasoningEffort::Off);

        for (patch, code, message) in [
            (
                serde_json::json!({ "bogus": 1 }),
                Some("invalid-request"),
                Some("Unrecognized key: \"bogus\""),
            ),
            (
                serde_json::json!({ "limits": { "maxParallelToolCalls": 0 } }),
                Some("invalid-request"),
                Some("Too small at limits.maxParallelToolCalls: expected number to be >=1"),
            ),
            (
                serde_json::json!({ "provider": "fake" }),
                None,
                Some("provider and model must be updated together"),
            ),
            (
                serde_json::json!({ "model": "fake-model" }),
                None,
                Some("provider and model must be updated together"),
            ),
            (
                serde_json::json!({ "provider": "missing", "model": "fake-model" }),
                None,
                Some("Unknown provider: missing"),
            ),
            (
                serde_json::json!({ "provider": "fake", "model": "missing" }),
                None,
                Some("Unknown model: fake/missing"),
            ),
        ] {
            let error = host.update_settings(&patch).await.unwrap_err();
            assert_eq!(error.code.as_deref(), code, "patch: {patch}");
            if let Some(message) = message {
                assert_eq!(error.message, message, "patch: {patch}");
            }
        }
        assert!(!config_path.exists());
        assert_eq!(host.config_summary().await.unwrap().provider, None);

        let updated = host
            .update_settings(&serde_json::json!({
                "provider": "fake",
                "model": "fake-model-2",
                "reasoningEffort": "high",
                "approval": "auto",
                "shellPath": null,
                "ui": {
                    "theme": "dark",
                    "language": "zh-CN",
                    "notify": "bell",
                    "fontSize": 16,
                    "workStepDetail": "detailed"
                },
                "limits": {
                    "maxTurns": 12,
                    "spillThreshold": 4096,
                    "streamIdleTimeoutSec": 45.5,
                    "maxParallelToolCalls": 4
                },
                "retry": { "maxRetries": 3, "maxDelayMs": 1500 },
                "memory": {
                    "enabled": true,
                    "mode": "incremental",
                    "windowMessages": 40,
                    "maxInjectChars": 4096
                },
                "lsp": { "enabled": true, "requestTimeoutMs": 2000, "maxResults": 50 },
                "compaction": { "compactAt": 0.75, "keepRecent": 0.25, "summaryTimeoutSec": 30 }
            }))
            .await
            .unwrap();
        let value = serde_json::to_value(&updated).unwrap();
        assert_eq!(value["config"]["provider"], "fake");
        assert_eq!(value["config"]["model"], "fake-model-2");
        assert_eq!(value["config"]["reasoningEffort"], "high");
        assert_eq!(value["config"]["approval"], "auto");
        assert_eq!(value["config"]["ui"]["theme"], "dark");
        assert_eq!(value["config"]["ui"]["language"], "zh-CN");
        assert_eq!(value["config"]["ui"]["notify"], "bell");
        assert_eq!(value["config"]["ui"]["fontSize"], 16);
        assert_eq!(value["config"]["ui"]["workStepDetail"], "detailed");
        assert_eq!(value["config"]["limits"]["maxTurns"], 12);
        assert_eq!(value["config"]["limits"]["spillThreshold"], 4096);
        assert_eq!(value["config"]["limits"]["streamIdleTimeoutSec"], 45.5);
        assert_eq!(value["config"]["limits"]["maxParallelToolCalls"], 4);
        assert_eq!(value["config"]["retry"]["maxRetries"], 3);
        assert_eq!(value["config"]["retry"]["maxDelayMs"], 1500);
        assert_eq!(value["config"]["memory"]["windowMessages"], 40);
        assert_eq!(value["config"]["memory"]["maxInjectChars"], 4096);
        assert_eq!(value["config"]["lsp"]["requestTimeoutMs"], 2000);
        assert_eq!(value["config"]["lsp"]["maxResults"], 50);
        assert_eq!(value["config"]["compaction"]["compactAt"], 0.75);
        assert_eq!(value["config"]["compaction"]["keepRecent"], 0.25);
        assert_eq!(value["config"]["compaction"]["summaryTimeoutSec"], 30.0);
        let written = std::fs::read_to_string(&config_path).unwrap();
        assert!(written.contains("provider = \"fake\""));
        assert!(written.contains("model = \"fake-model-2\""));
        assert!(written.contains("reasoning_effort = \"high\""));
        assert!(written.contains("font_size = 16"));

        let after = host.config_summary().await.unwrap();
        assert_eq!(after.provider.as_deref(), Some("fake"));
        assert_eq!(after.model.as_deref(), Some("fake-model-2"));
        assert_eq!(after.reasoning_effort, ReasoningEffort::High);
        assert_eq!(after.approval, ApprovalPolicy::Auto);
        assert!(
            host.settings().await.unwrap().providers[0]
                .api_key
                .display
                .contains("***")
        );
    }

    #[tokio::test]
    async fn upsert_provider_validates_name_and_draft_and_preserves_secret() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let providers_path = home.join(".moros").join("providers.json");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home,
        })
        .await
        .unwrap();

        let empty_name = host
            .upsert_provider("", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert_eq!(empty_name.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty_name.message, "Provider name must not be empty");

        let long_name = "x".repeat(101);
        let long = host
            .upsert_provider(&long_name, &serde_json::json!({}))
            .await
            .unwrap_err();
        assert_eq!(long.code.as_deref(), Some("invalid-request"));
        assert_eq!(long.message, "Provider name must be at most 100 characters");

        let blank_name = host
            .upsert_provider("   ", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert_eq!(blank_name.code, None);
        assert_eq!(blank_name.message, "Provider name must not be empty");

        for (draft, message) in [
            (
                serde_json::json!(null),
                Some("Invalid input: expected object"),
            ),
            (
                serde_json::json!({ "bogus": 1 }),
                Some("Unrecognized key: \"bogus\""),
            ),
            (
                serde_json::json!({ "baseUrl": "ftp://fixture.example/v1" }),
                Some("baseUrl must use HTTP or HTTPS"),
            ),
        ] {
            let error = host.upsert_provider("fixture", &draft).await.unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            if let Some(message) = message {
                assert_eq!(error.message, message, "draft: {draft}");
            }
        }

        let invalid_api = host
            .upsert_provider("fixture", &serde_json::json!({ "api": "unknown" }))
            .await
            .unwrap_err();
        assert_eq!(invalid_api.code.as_deref(), Some("invalid-request"));
        assert!(invalid_api.message.contains("Invalid option at api"));

        let missing_fields = host
            .upsert_provider("unconfigured", &serde_json::json!({ "models": [] }))
            .await
            .unwrap_err();
        assert_eq!(missing_fields.code, None);
        assert!(
            missing_fields
                .message
                .starts_with("Invalid provider unconfigured:")
        );
        assert!(!providers_path.exists());

        let created = host
            .upsert_provider(
                "fixture",
                &serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": "https://fixture.example/v1",
                    "apiKey": "secret-key",
                    "headers": { "Authorization": "Bearer secret", "X-Normal": "visible" },
                    "timeoutMs": 60_000,
                    "models": [
                        { "id": "sample", "maxTokens": 1000, "reasoning": true, "input": ["text"] },
                        { "id": "second", "maxTokens": 2000, "reasoning": false, "input": ["text"] }
                    ]
                }),
            )
            .await
            .unwrap();
        let provider = created
            .providers
            .iter()
            .find(|provider| provider.name == "fixture")
            .unwrap();
        assert_eq!(provider.api_key.display, "***");
        assert_eq!(provider.timeout_ms, 60_000);
        let headers = provider.headers.as_ref().unwrap();
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("***")
        );
        assert_eq!(headers.get("X-Normal").map(String::as_str), Some("visible"));
        assert_eq!(
            provider
                .models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["sample", "second"]
        );
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");
        assert_eq!(raw["providers"]["fixture"]["timeoutMs"], 60_000);

        let preserved = host
            .upsert_provider(
                "fixture",
                &serde_json::json!({ "apiKey": "***", "timeoutMs": 45_000 }),
            )
            .await
            .unwrap();
        let provider = preserved
            .providers
            .iter()
            .find(|provider| provider.name == "fixture")
            .unwrap();
        assert_eq!(provider.api_key.display, "***");
        assert_eq!(provider.timeout_ms, 45_000);
        assert_eq!(provider.models.len(), 2);
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");
        assert_eq!(
            raw["providers"]["fixture"]["headers"]["Authorization"],
            "Bearer secret"
        );

        host.update_settings(&serde_json::json!({
            "provider": "fixture",
            "model": "sample"
        }))
        .await
        .unwrap();
        let before = host.config_summary().await.unwrap();
        assert_eq!(before.provider.as_deref(), Some("fixture"));
        assert_eq!(before.model.as_deref(), Some("sample"));

        let cleared = host
            .upsert_provider(
                "fixture",
                &serde_json::json!({ "apiKey": "***", "models": [] }),
            )
            .await
            .unwrap();
        let provider = cleared
            .providers
            .iter()
            .find(|provider| provider.name == "fixture")
            .unwrap();
        assert_eq!(provider.api_key.display, "***");
        assert_eq!(provider.timeout_ms, 120_000);
        assert!(provider.models.is_empty());
        assert_eq!(cleared.config.provider, None);
        assert_eq!(cleared.config.model, None);
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");
        assert_eq!(raw["providers"]["fixture"]["timeoutMs"], 120_000);
        assert_eq!(raw["providers"]["fixture"]["models"], serde_json::json!([]));
        let after = host.config_summary().await.unwrap();
        assert_eq!(after.provider, None);
        assert_eq!(after.model, None);
        let catalog = host.list_models().await.unwrap();
        assert_eq!(catalog.providers.len(), 1);
        assert_eq!(catalog.providers[0].name, "fixture");
        assert!(catalog.providers[0].models.is_empty());
    }

    #[tokio::test]
    async fn delete_provider_validates_name_and_clears_stale_default() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let providers_path = home.join(".moros").join("providers.json");
        let config_path = home.join(".moros").join("config.toml");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home,
        })
        .await
        .unwrap();

        for (name, model) in [("other", "other-model"), ("fixture", "sample")] {
            host.upsert_provider(
                name,
                &serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": format!("https://{name}.example/v1"),
                    "apiKey": format!("{name}-key"),
                    "models": [
                        { "id": model, "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                    ]
                }),
            )
            .await
            .unwrap();
        }
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(
            raw["providers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["other", "fixture"]
        );
        host.update_settings(&serde_json::json!({
            "provider": "fixture",
            "model": "sample"
        }))
        .await
        .unwrap();
        assert_eq!(
            host.config_summary().await.unwrap().provider.as_deref(),
            Some("fixture")
        );

        let empty_name = host.delete_provider("").await.unwrap_err();
        assert_eq!(empty_name.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty_name.message, "Provider name must not be empty");

        let long_name = host.delete_provider(&"x".repeat(101)).await.unwrap_err();
        assert_eq!(long_name.code.as_deref(), Some("invalid-request"));
        assert_eq!(
            long_name.message,
            "Provider name must be at most 100 characters"
        );

        let blank_name = host.delete_provider("   ").await.unwrap_err();
        assert_eq!(blank_name.code, None);
        assert_eq!(blank_name.message, "Unknown provider:    ");

        for unknown in ["missing", "fixture "] {
            let error = host.delete_provider(unknown).await.unwrap_err();
            assert_eq!(error.code, None);
            assert_eq!(error.message, format!("Unknown provider: {unknown}"));
        }
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(
            raw["providers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["other", "fixture"]
        );

        let deleted = host.delete_provider("fixture").await.unwrap();
        assert_eq!(deleted.providers.len(), 1);
        assert_eq!(deleted.providers[0].name, "other");
        assert_eq!(deleted.providers[0].api_key.display, "***");
        assert_eq!(deleted.providers[0].models[0].id, "other-model");
        assert_eq!(deleted.config.provider, None);
        assert_eq!(deleted.config.model, None);
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(
            raw["providers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["other"]
        );
        assert!(raw["providers"].get("fixture").is_none());
        let written = std::fs::read_to_string(&config_path).unwrap_or_default();
        assert!(!written.contains("provider ="));
        assert!(!written.contains("model ="));

        let summary = host.config_summary().await.unwrap();
        assert_eq!(summary.provider, None);
        assert_eq!(summary.model, None);
        let catalog = host.list_models().await.unwrap();
        assert_eq!(catalog.providers.len(), 1);
        assert_eq!(catalog.providers[0].name, "other");
        assert_eq!(catalog.providers[0].models[0].id, "other-model");

        let again = host.delete_provider("fixture").await.unwrap_err();
        assert_eq!(again.code, None);
        assert_eq!(again.message, "Unknown provider: fixture");
    }

    #[tokio::test]
    async fn rename_provider_validates_and_migrates_active_provider() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let providers_path = home.join(".moros").join("providers.json");
        let config_path = home.join(".moros").join("config.toml");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home,
        })
        .await
        .unwrap();

        host.upsert_provider(
            "other",
            &serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "https://other.example/v1",
                "apiKey": "other-key",
                "models": [
                    { "id": "other-model", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                ]
            }),
        )
        .await
        .unwrap();
        host.upsert_provider(
            "fixture",
            &serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "https://fixture.example/v1",
                "apiKey": "fixture-key",
                "headers": { "Authorization": "Bearer secret", "X-Normal": "visible" },
                "timeoutMs": 60_000,
                "models": [
                    { "id": "fixture-model", "maxTokens": 2000, "reasoning": true, "input": ["text"] }
                ]
            }),
        )
        .await
        .unwrap();
        host.update_settings(&serde_json::json!({
            "provider": "fixture",
            "model": "fixture-model"
        }))
        .await
        .unwrap();
        assert_eq!(
            host.config_summary().await.unwrap().provider.as_deref(),
            Some("fixture")
        );

        let empty_from = host.rename_provider("", "x").await.unwrap_err();
        assert_eq!(empty_from.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty_from.message, "Provider name must not be empty");

        let empty_to = host.rename_provider("fixture", "").await.unwrap_err();
        assert_eq!(empty_to.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty_to.message, "Provider name must not be empty");

        let long_from = host
            .rename_provider(&"x".repeat(101), "x")
            .await
            .unwrap_err();
        assert_eq!(long_from.code.as_deref(), Some("invalid-request"));
        assert_eq!(
            long_from.message,
            "Provider name must be at most 100 characters"
        );

        let long_to = host
            .rename_provider("fixture", &"x".repeat(101))
            .await
            .unwrap_err();
        assert_eq!(long_to.code.as_deref(), Some("invalid-request"));
        assert_eq!(
            long_to.message,
            "Provider name must be at most 100 characters"
        );

        let blank_to = host.rename_provider("fixture", "   ").await.unwrap_err();
        assert_eq!(blank_to.code, None);
        assert_eq!(blank_to.message, "Provider name must not be empty");

        let unknown = host.rename_provider("missing", "x").await.unwrap_err();
        assert_eq!(unknown.code, None);
        assert_eq!(unknown.message, "Unknown provider: missing");

        let conflict = host
            .rename_provider("fixture", " other ")
            .await
            .unwrap_err();
        assert_eq!(conflict.code, None);
        assert_eq!(conflict.message, "Provider other already exists");

        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(
            raw["providers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["other", "fixture"]
        );
        assert_eq!(raw["providers"]["fixture"]["apiKey"], "fixture-key");
        let summary = host.config_summary().await.unwrap();
        assert_eq!(summary.provider.as_deref(), Some("fixture"));
        assert_eq!(summary.model.as_deref(), Some("fixture-model"));

        let renamed = host.rename_provider("fixture", "  alpha  ").await.unwrap();
        assert_eq!(
            renamed
                .providers
                .iter()
                .map(|provider| provider.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "other"]
        );
        assert_eq!(renamed.config.provider.as_deref(), Some("alpha"));
        assert_eq!(renamed.config.model.as_deref(), Some("fixture-model"));
        let provider = renamed
            .providers
            .iter()
            .find(|provider| provider.name == "alpha")
            .unwrap();
        assert_eq!(provider.api_key.display, "***");
        assert_eq!(provider.timeout_ms, 60_000);
        assert_eq!(
            provider
                .headers
                .as_ref()
                .and_then(|headers| headers.get("Authorization"))
                .map(String::as_str),
            Some("***")
        );
        assert_eq!(
            provider
                .headers
                .as_ref()
                .and_then(|headers| headers.get("X-Normal"))
                .map(String::as_str),
            Some("visible")
        );
        assert_eq!(provider.models.len(), 1);
        assert_eq!(provider.models[0].id, "fixture-model");

        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(
            raw["providers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["other", "alpha"]
        );
        assert!(raw["providers"].get("fixture").is_none());
        assert_eq!(raw["providers"]["alpha"]["apiKey"], "fixture-key");
        assert_eq!(raw["providers"]["alpha"]["timeoutMs"], 60_000);
        assert_eq!(
            raw["providers"]["alpha"]["headers"]["Authorization"],
            "Bearer secret"
        );
        assert_eq!(raw["providers"]["alpha"]["headers"]["X-Normal"], "visible");
        assert_eq!(
            raw["providers"]["alpha"]["models"][0]["id"],
            "fixture-model"
        );
        let written = std::fs::read_to_string(&config_path).unwrap_or_default();
        assert!(written.contains("provider = \"alpha\""));
        assert!(written.contains("model = \"fixture-model\""));
        assert!(!written.contains("provider = \"fixture\""));

        let summary = host.config_summary().await.unwrap();
        assert_eq!(summary.provider.as_deref(), Some("alpha"));
        assert_eq!(summary.model.as_deref(), Some("fixture-model"));
        let catalog = host.list_models().await.unwrap();
        assert_eq!(
            catalog
                .providers
                .iter()
                .map(|provider| provider.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "other"]
        );
        assert_eq!(catalog.providers[0].models[0].id, "fixture-model");

        let conflict = host.rename_provider("other", " alpha ").await.unwrap_err();
        assert_eq!(conflict.code, None);
        assert_eq!(conflict.message, "Provider alpha already exists");

        let same_name = host.rename_provider("other", " other ").await.unwrap();
        assert_eq!(
            same_name
                .providers
                .iter()
                .map(|provider| provider.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "other"]
        );
        assert_eq!(same_name.config.provider.as_deref(), Some("alpha"));
        assert_eq!(same_name.config.model.as_deref(), Some("fixture-model"));
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
        assert_eq!(
            raw["providers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["alpha", "other"]
        );
        assert_eq!(raw["providers"]["other"]["apiKey"], "other-key");
        assert_eq!(raw["providers"]["other"]["models"][0]["id"], "other-model");
    }

    #[tokio::test]
    async fn reveal_provider_secret_validates_and_returns_raw_expression() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let providers_path = home.join(".moros").join("providers.json");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home,
        })
        .await
        .unwrap();

        let missing = host.reveal_provider_secret("missing").await.unwrap_err();
        assert_eq!(missing.code, None);
        assert_eq!(missing.message, "Unknown provider: missing");

        for (name, api_key) in [
            ("fixture", "${MOROS_TEST_KEY}"),
            ("literal", "sk-literal-secret"),
            ("command", "!printf token"),
            ("blank", ""),
        ] {
            host.upsert_provider(
                name,
                &serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": format!("https://{name}.example/v1"),
                    "apiKey": api_key,
                    "models": [
                        { "id": "sample", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                    ]
                }),
            )
            .await
            .unwrap();
        }

        let empty_name = host.reveal_provider_secret("").await.unwrap_err();
        assert_eq!(empty_name.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty_name.message, "Provider name must not be empty");

        let long_name = host
            .reveal_provider_secret(&"x".repeat(101))
            .await
            .unwrap_err();
        assert_eq!(long_name.code.as_deref(), Some("invalid-request"));
        assert_eq!(
            long_name.message,
            "Provider name must be at most 100 characters"
        );

        let blank_name = host.reveal_provider_secret("   ").await.unwrap_err();
        assert_eq!(blank_name.code, None);
        assert_eq!(blank_name.message, "Unknown provider:    ");

        let raw_before = std::fs::read_to_string(&providers_path).unwrap();
        assert_eq!(
            host.reveal_provider_secret("fixture").await.unwrap(),
            "${MOROS_TEST_KEY}"
        );
        assert_eq!(
            host.reveal_provider_secret("literal").await.unwrap(),
            "sk-literal-secret"
        );
        assert_eq!(
            host.reveal_provider_secret("command").await.unwrap(),
            "!printf token"
        );
        assert_eq!(host.reveal_provider_secret("blank").await.unwrap(), "");
        assert_eq!(
            std::fs::read_to_string(&providers_path).unwrap(),
            raw_before
        );
    }

    #[tokio::test]
    async fn lookup_model_metadata_validates_id_and_reads_cache_and_bundled_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let cache_path = home.join("model-catalog.json");
        let cache_contents = serde_json::json!({
            "fetchedAt": now_ms,
            "catalog": {
                "desktop-cache-only": { "name": "From Desktop Cache", "contextWindow": 4096 }
            }
        })
        .to_string();
        std::fs::write(&cache_path, &cache_contents).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home,
        })
        .await
        .unwrap();

        let empty = host.lookup_model_metadata("").await.unwrap_err();
        assert_eq!(empty.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty.message, "Model ID must not be empty");

        let long = host
            .lookup_model_metadata(&"x".repeat(201))
            .await
            .unwrap_err();
        assert_eq!(long.code.as_deref(), Some("invalid-request"));
        assert_eq!(long.message, "Model ID must be at most 200 characters");

        let cached = host
            .lookup_model_metadata("desktop-cache-only")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(&cached).unwrap(),
            serde_json::json!({ "name": "From Desktop Cache", "contextWindow": 4096 })
        );
        let prefixed = host
            .lookup_model_metadata("auto/desktop-cache-only")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(prefixed, cached);
        let bundled = host
            .lookup_model_metadata("glm-4.7")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(&bundled).unwrap(),
            serde_json::json!({
                "name": "GLM-4.7",
                "contextWindow": 202752,
                "maxTokens": 16384,
                "input": ["text"],
                "reasoningEfforts": ["medium"]
            })
        );
        assert!(
            host.lookup_model_metadata("unknown-model")
                .await
                .unwrap()
                .is_none()
        );
        assert!(host.lookup_model_metadata("   ").await.unwrap().is_none());
        assert!(
            host.lookup_model_metadata(&"x".repeat(200))
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            cache_contents
        );
    }

    #[tokio::test]
    async fn discover_models_validates_input_and_uses_direct_or_saved_key() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let host = AppHost::open(AppHostOptions {
            user_data_dir: temp.path().join("user-data"),
            documents_dir: temp.path().join("documents"),
            home_dir: home.clone(),
        })
        .await
        .unwrap();
        host.upsert_provider(
            "fixture",
            &serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "https://fixture.example/v1",
                "apiKey": "saved-key",
                "models": [
                    { "id": "fixture-model", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                ]
            }),
        )
        .await
        .unwrap();

        let not_object = host
            .discover_models(&serde_json::json!(null))
            .await
            .unwrap_err();
        assert_eq!(not_object.code.as_deref(), Some("invalid-request"));
        assert_eq!(not_object.message, "Invalid input: expected object");

        let unknown_key = host
            .discover_models(&serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "timeoutMs": 1000
            }))
            .await
            .unwrap_err();
        assert_eq!(unknown_key.code.as_deref(), Some("invalid-request"));
        assert_eq!(unknown_key.message, "Unrecognized key: \"timeoutMs\"");

        let missing_api = host
            .discover_models(&serde_json::json!({ "baseUrl": "http://127.0.0.1:1/v1" }))
            .await
            .unwrap_err();
        assert_eq!(missing_api.code.as_deref(), Some("invalid-request"));
        assert_eq!(missing_api.message, "Invalid input: expected string at api");

        for (case, expected) in [
            (
                serde_json::json!({
                    "api": "openai",
                    "baseUrl": "http://127.0.0.1:1/v1"
                }),
                "Invalid option at api",
            ),
            (
                serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": ""
                }),
                "Base URL must not be empty",
            ),
            (
                serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": "x".repeat(4097)
                }),
                "Base URL must be at most 4096 characters",
            ),
            (
                serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": "http://127.0.0.1:1/v1",
                    "apiKey": 7
                }),
                "Invalid input: expected string at apiKey",
            ),
            (
                serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": "http://127.0.0.1:1/v1",
                    "apiKey": "k".repeat(8193)
                }),
                "API key must be at most 8192 characters",
            ),
            (
                serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": "http://127.0.0.1:1/v1",
                    "providerName": ""
                }),
                "Provider name must not be empty",
            ),
            (
                serde_json::json!({
                    "api": "chat-completions",
                    "baseUrl": "http://127.0.0.1:1/v1",
                    "providerName": "p".repeat(101)
                }),
                "Provider name must be at most 100 characters",
            ),
        ] {
            let error = host.discover_models(&case).await.unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert_eq!(error.message, expected);
        }

        let missing_key = host
            .discover_models(&serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1"
            }))
            .await
            .unwrap_err();
        assert_eq!(missing_key.code, None);
        assert_eq!(missing_key.message, "请先填写 API Key");

        let unknown_provider = host
            .discover_models(&serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "apiKey": "   ",
                "providerName": "missing"
            }))
            .await
            .unwrap_err();
        assert_eq!(unknown_provider.code, None);
        assert_eq!(unknown_provider.message, "Unknown provider: missing");

        let bad_scheme = host
            .discover_models(&serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "ftp://example/v1",
                "apiKey": "k"
            }))
            .await
            .unwrap_err();
        assert_eq!(bad_scheme.code, None);
        assert_eq!(bad_scheme.message, "Base URL 必须是 HTTP 或 HTTPS 地址");

        let providers_path = home.join(".moros").join("providers.json");
        let raw_before = std::fs::read_to_string(&providers_path).unwrap();

        let (base_url, handle) = serve_models_once(
            r#"{"data":[{"id":"model-a","name":"Model A","context_window":64000,"reasoning":true}]}"#,
        );
        let direct = host
            .discover_models(&serde_json::json!({
                "api": "chat-completions",
                "baseUrl": base_url,
                "apiKey": "  sk-direct  "
            }))
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&direct).unwrap(),
            serde_json::json!([{
                "id": "model-a",
                "name": "Model A",
                "contextWindow": 64000,
                "reasoning": true
            }])
        );
        let captured = handle.join().unwrap();
        assert!(captured.starts_with("GET /v1/models "));
        assert!(
            captured
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-direct")
        );

        let (base_url, handle) = serve_models_once(r#"{"data":[{"id":"saved-model"}]}"#);
        let saved = host
            .discover_models(&serde_json::json!({
                "api": "chat-completions",
                "baseUrl": base_url,
                "providerName": "fixture"
            }))
            .await
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, "saved-model");
        let captured = handle.join().unwrap();
        assert!(
            captured
                .to_ascii_lowercase()
                .contains("authorization: bearer saved-key")
        );
        assert_eq!(
            std::fs::read_to_string(&providers_path).unwrap(),
            raw_before
        );
        assert!(!home.join(".moros").join("config.toml").exists());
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
        let statuses = host.mcp_status().await;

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
        let statuses = host.mcp_status().await;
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
        assert_eq!(host.mcp_status().await.len(), 2);

        host.remove_mcp_server("second").await.unwrap();
        let text = std::fs::read_to_string(&config_path).unwrap();
        assert!(text.contains("[mcp_servers.first]"));
        assert!(text.contains("# keep first"));
        assert!(text.contains("timeout = 30"));
        assert!(text.contains("disabled = true"));
        assert!(!text.contains("[mcp_servers.second]"));
        assert!(!text.contains("second.mjs"));
        let statuses = host.mcp_status().await;
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].name, "first");

        host.remove_mcp_server("missing").await.unwrap();
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), text);
        assert_eq!(host.mcp_status().await.len(), 1);

        host.remove_mcp_server("first").await.unwrap();
        let text = std::fs::read_to_string(&config_path).unwrap();
        assert!(!text.contains("[mcp_servers.first]"));
        assert!(!text.contains("first.mjs"));
        assert!(host.mcp_status().await.is_empty());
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
        assert!(host.mcp_status().await.is_empty());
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
        assert_eq!(host.mcp_status().await[0].name, "first");

        let manual = r#"[mcp_servers.manual]
command = "node"
args = ["manual.mjs"]
disabled = true
"#;
        std::fs::write(&config_path, manual).unwrap();
        assert_eq!(host.mcp_status().await[0].name, "first");

        host.reload_mcp().await.unwrap();
        let statuses = host.mcp_status().await;
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].name, "manual");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), manual);

        let broken = "provider = [\n";
        std::fs::write(&config_path, broken).unwrap();
        host.reload_mcp().await.unwrap();
        assert!(host.mcp_status().await.is_empty());
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), broken);

        std::fs::write(&config_path, "").unwrap();
        host.reload_mcp().await.unwrap();
        assert!(host.mcp_status().await.is_empty());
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
    async fn prepare_workspace_image_resolves_paths_and_caches_image() {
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
        let photo = Path::new(host.task_root()).join("photo.png");
        std::fs::write(&photo, &bytes).unwrap();
        let expected_data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let expected_data_url = format!("data:image/png;base64,{expected_data}");

        for path in [
            "photo.png".to_owned(),
            "root:1/photo.png".to_owned(),
            photo.to_string_lossy().into_owned(),
        ] {
            let preview = host.prepare_workspace_image(&path).await.unwrap();
            assert_eq!(preview.media_type, ImageMediaType::Png);
            assert_eq!(preview.width, 10);
            assert_eq!(preview.height, 20);
            assert_eq!(preview.bytes, bytes.len());
            assert_eq!(preview.data_url, expected_data_url);
            assert_eq!(
                host.prepared_images
                    .lock()
                    .unwrap()
                    .take(&preview.id)
                    .unwrap(),
                SessionImageInput {
                    media_type: ImageMediaType::Png,
                    data: expected_data.clone(),
                    width: 10,
                    height: 20,
                    source_url: None,
                }
            );
        }
    }

    #[tokio::test]
    async fn prepare_workspace_image_rejects_invalid_and_outside_paths() {
        let temp = tempfile::tempdir().unwrap();
        let user_data = temp.path().join("user-data");
        let documents = temp.path().join("documents");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents.clone(),
            home_dir: home,
        })
        .await
        .unwrap();
        let task_root = Path::new(host.task_root());
        let outside = documents.join("outside.png");
        let bytes = png_header(10, 20);
        std::fs::write(&outside, &bytes).unwrap();
        std::fs::create_dir_all(task_root.join(".git")).unwrap();
        std::fs::write(task_root.join(".git").join("photo.png"), &bytes).unwrap();
        std::fs::write(task_root.join("corrupt.png"), b"not an image").unwrap();
        std::fs::write(task_root.join("wide.png"), png_header(2001, 10)).unwrap();

        let empty = host.prepare_workspace_image("").await.unwrap_err();
        assert_eq!(empty.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty.message, "Workspace image path must not be empty");

        let too_long = host
            .prepare_workspace_image(&"a".repeat(4097))
            .await
            .unwrap_err();
        assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
        assert_eq!(too_long.message, "Workspace image path is too long");

        let escaped = host
            .prepare_workspace_image("../outside.png")
            .await
            .unwrap_err();
        assert_eq!(escaped.code, None);
        assert_eq!(escaped.message, "Path escapes the project root");

        let outside_absolute = host
            .prepare_workspace_image(&outside.to_string_lossy())
            .await
            .unwrap_err();
        assert_eq!(outside_absolute.code, None);
        assert_eq!(outside_absolute.message, "Path escapes the project root");

        let unknown_root = host
            .prepare_workspace_image("root:2/photo.png")
            .await
            .unwrap_err();
        assert_eq!(unknown_root.code, None);
        assert_eq!(
            unknown_root.message,
            "Unknown workspace root in path: root:2/photo.png"
        );

        let protected = host
            .prepare_workspace_image(".git/photo.png")
            .await
            .unwrap_err();
        assert_eq!(protected.code, None);
        assert_eq!(
            protected.message,
            "Access to protected project metadata is not allowed"
        );

        let missing = host
            .prepare_workspace_image("missing.png")
            .await
            .unwrap_err();
        assert_eq!(missing.code, None);
        assert!(!missing.message.is_empty());

        let corrupt = host
            .prepare_workspace_image("corrupt.png")
            .await
            .unwrap_err();
        assert_eq!(corrupt.code, None);
        assert_eq!(
            corrupt.message,
            "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
        );

        let wide = host.prepare_workspace_image("wide.png").await.unwrap_err();
        assert_eq!(wide.code, None);
        assert_eq!(
            wide.message,
            "Image is 2001x10; the maximum is 2000x2000. Resize it before attaching."
        );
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

    #[tokio::test]
    async fn read_picked_file_rejects_unpicked_and_enforces_path_bounds() {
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

        let unpicked = host
            .read_picked_file("C:/tmp/never-picked.txt")
            .await
            .unwrap_err();
        assert_eq!(unpicked.code, None);
        assert_eq!(unpicked.message, NOT_PICKED_FILE_MESSAGE);

        let empty = host.read_picked_file("").await.unwrap_err();
        assert_eq!(empty.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty.message, "Picked file path must not be empty");

        let too_long = host.read_picked_file(&"a".repeat(4097)).await.unwrap_err();
        assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
        assert_eq!(too_long.message, "Picked file path is too long");

        let at_limit = host.read_picked_file(&"a".repeat(4096)).await.unwrap_err();
        assert_eq!(at_limit.code, None);
        assert_eq!(at_limit.message, NOT_PICKED_FILE_MESSAGE);
    }

    #[tokio::test]
    async fn read_picked_file_reads_text_and_degrades_binary_and_large_files() {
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

        let notes = temp.path().join("notes.txt");
        let content = "hello 世界";
        std::fs::write(&notes, content).unwrap();
        host.prepare_picked_file(&notes).await.unwrap();
        let display = notes.to_string_lossy().into_owned();
        let result = host.read_picked_file(&display).await.unwrap();
        assert_eq!(result.path, display);
        assert_eq!(result.bytes, content.len() as u64);
        assert_eq!(result.text.as_deref(), Some(content));
        assert!(!result.binary);
        assert!(!result.truncated);
        assert!(result.mtime_ms > 0.0);

        let binary = temp.path().join("data.bin");
        std::fs::write(&binary, [0u8, 1, 2]).unwrap();
        host.prepare_picked_file(&binary).await.unwrap();
        let result = host
            .read_picked_file(&binary.to_string_lossy())
            .await
            .unwrap();
        assert_eq!(result.bytes, 3);
        assert_eq!(result.text, None);
        assert!(result.binary);
        assert!(!result.truncated);

        let large = temp.path().join("large.txt");
        let large_content = vec![b'a'; 1024 * 1024 + 5];
        std::fs::write(&large, &large_content).unwrap();
        host.prepare_picked_file(&large).await.unwrap();
        let result = host
            .read_picked_file(&large.to_string_lossy())
            .await
            .unwrap();
        assert_eq!(result.bytes, large_content.len() as u64);
        assert!(result.truncated);
        assert!(!result.binary);
        let text = result.text.unwrap();
        assert_eq!(text.len(), 1024 * 1024);
        assert!(text.bytes().all(|byte| byte == b'a'));

        let photo = temp.path().join("photo.png");
        std::fs::write(&photo, png_header(10, 20)).unwrap();
        host.prepare_picked_file(&photo).await.unwrap();
        let image_error = host
            .read_picked_file(&photo.to_string_lossy())
            .await
            .unwrap_err();
        assert_eq!(image_error.code, None);
        assert_eq!(image_error.message, NOT_PICKED_FILE_MESSAGE);

        let removed = temp.path().join("removed.txt");
        std::fs::write(&removed, "gone soon").unwrap();
        host.prepare_picked_file(&removed).await.unwrap();
        std::fs::remove_file(&removed).unwrap();
        let missing_error = host
            .read_picked_file(&removed.to_string_lossy())
            .await
            .unwrap_err();
        assert_eq!(missing_error.code, None);
        assert!(!missing_error.message.is_empty());
    }

    #[tokio::test]
    async fn prepare_image_bytes_validates_and_caches_images() {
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
        let expected_data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let expected_data_url = format!("data:image/png;base64,{expected_data}");
        for media_type in [Some("image/png"), None] {
            let preview = host.prepare_image_bytes(&bytes, media_type).unwrap();
            assert_eq!(preview.media_type, ImageMediaType::Png);
            assert_eq!(preview.width, 10);
            assert_eq!(preview.height, 20);
            assert_eq!(preview.bytes, bytes.len());
            assert_eq!(preview.data_url, expected_data_url);
            assert_eq!(
                host.prepared_images
                    .lock()
                    .unwrap()
                    .take(&preview.id)
                    .unwrap(),
                SessionImageInput {
                    media_type: ImageMediaType::Png,
                    data: expected_data.clone(),
                    width: 10,
                    height: 20,
                    source_url: None,
                }
            );
        }

        let hundred = "a".repeat(100);
        for media_type in ["image/jpeg", "image/bmp", hundred.as_str()] {
            let error = host
                .prepare_image_bytes(&bytes, Some(media_type))
                .unwrap_err();
            assert_eq!(error.code, None);
            assert_eq!(
                error.message,
                format!("Unsupported image type: {media_type}")
            );
        }

        let too_long = host
            .prepare_image_bytes(&bytes, Some(&"a".repeat(101)))
            .unwrap_err();
        assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
        assert_eq!(too_long.message, "Image media type is too long");
    }

    #[tokio::test]
    async fn prepare_image_bytes_enforces_size_and_format_limits() {
        use moros_core::llm::MAX_IMAGE_BYTES;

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

        let empty = host
            .prepare_image_bytes(&[], Some("image/png"))
            .unwrap_err();
        assert_eq!(empty.code, None);
        assert_eq!(empty.message, "Image is empty");

        let empty_too_long = host
            .prepare_image_bytes(&[], Some(&"a".repeat(101)))
            .unwrap_err();
        assert_eq!(empty_too_long.code.as_deref(), Some("invalid-request"));
        assert_eq!(empty_too_long.message, "Image media type is too long");

        let corrupt = host
            .prepare_image_bytes(b"not an image", Some("image/png"))
            .unwrap_err();
        assert_eq!(corrupt.code, None);
        assert_eq!(
            corrupt.message,
            "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
        );

        let wide = host
            .prepare_image_bytes(&png_header(2001, 10), None)
            .unwrap_err();
        assert_eq!(wide.code, None);
        assert_eq!(
            wide.message,
            "Image is 2001x10; the maximum is 2000x2000. Resize it before attaching."
        );

        let over_request_budget = host
            .prepare_image_bytes(&vec![0u8; MAX_IMAGE_BYTES_PER_REQUEST + 1], None)
            .unwrap_err();
        assert_eq!(over_request_budget.code, None);
        assert_eq!(
            over_request_budget.message,
            "Image is too large; the maximum is 20.0 MB"
        );

        let mut over_single_image = png_header(10, 20);
        over_single_image.resize(MAX_IMAGE_BYTES + 1, 0);
        let single_error = host
            .prepare_image_bytes(&over_single_image, Some("image/png"))
            .unwrap_err();
        assert_eq!(single_error.code, None);
        assert_eq!(
            single_error.message,
            format!(
                "Image is {}; the maximum is {}. Recompress or resize it before attaching.",
                format_image_bytes(MAX_IMAGE_BYTES + 1),
                format_image_bytes(MAX_IMAGE_BYTES)
            )
        );
    }
}
