//! Core 会话服务：会话创建/打开、前缀解析、普通与归档会话分页浏览、事件读取与订阅、会话租约协调。
//!
//! 对应原 `core.ts` 的 `createSession` / `openSession` / `resolveSessionId` /
//! `openSessionForMutation` / `subscribeEvents` / `readEvents` / `readEventsPage` /
//! `readConversationEvents` / `readConversationEventsPage` / `listSessions` /
//! `listSessionsPage` / `listArchivedSessionsPage` / `latestSessionId` /
//! `acquireSessionLease` / `releaseSessionLease` / `hasSessionLease` /
//! `refreshSessionUnderLease` / `forkSession` / `renameSession` /
//! `archiveSession` / `restoreArchivedSession` / `deleteArchivedSession` /
//! `deleteSession` / `deleteSessions` / `discardEmptySession` / `approvedScopesFor`
//! （会话级放行作用域表）、租约绑定会话句柄表（`getSessionLeaseSession`）、
//! `dispose` 有序关闭、同会话管理串行队列及后台/子代理任务管理器接线
//! （管理写操作忙检查、删除清理与关闭）、会话运行/管理互斥状态机与 `with_session_run`。
//! 其余管理操作在后续阶段接入。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex as StdMutex, MutexGuard, Weak};
use std::time::{Duration, Instant};
use uuid::Uuid;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

use crate::agent_loop::{
    AgentLoop, AgentLoopInput, LoadImageFn, LoadImageFuture, LoopCompactor,
    LoopInputConsumedCallback, LoopLlm, LoopOptions, LoopResult, LoopTextCallback,
    LoopToolExecutor, LoopVoidCallback, StoreImagesFn, StoreImagesFuture, TodoReminderOptions,
    ToolExecuteFuture, ToolInvocation, ToolOutcome, replay_messages,
};
use crate::compaction::{
    CompactionEventFuture, CompactionEventSink, CompactionOptions, ContextCompactor,
    SummaryGenerator,
};
use crate::config::model_catalog::{LookupCatalogOptions, ModelMetadata};
use crate::config::secrets::parse_env_placeholder;
use crate::config::{
    AppConfig, ApprovalPolicy, CompactionConfig, ConfigLoaderError, ConfigLoaderOptions,
    ConfigSkip, ConfigWriterError, DiscoverModelsError, DiscoverModelsRequest,
    DiscoverProviderModelsInput, DiscoverProviderModelsOptions, DiscoveredModel, GlobalConfigPatch,
    LimitsConfig, LoadedConfig, McpServersPatch, MemoryConfig, MemoryMode, ModelCapability,
    ModelInputType, ModelReasoningEffort, ProviderApi, ProviderConfig, ProviderDraft,
    ProviderResolutionOptions, ProviderResolveError, ProvidersFile, ProxyMode, ReasoningEffort,
    ResolvedProvider, RetryConfig, SecretResolverOptions, SettingsError, SettingsPatch,
    SettingsSnapshot, TestModelRequest, TestModelResult, TrustsPatch, UiConfig, is_local_endpoint,
    load_config, parse_model_ref, parse_providers_file, read_settings, redact_secrets,
    resolve_active_provider, resolve_secret, update_global_config, update_global_mcp_servers,
    update_global_trusts, write_settings,
};
use crate::diff::{
    ChangeSummary, DiffOptions, DiffResult, FileChangeEntry, decode_diff_text, diff_lines,
    summarize_change_stats,
};
use crate::events::{
    AbortReason, BackgroundTaskFinishedPayload, BackgroundTaskStartedPayload, Event, EventRecord,
    FileChangeOp, ImageMediaType, Mode, PlanApprovedPayload, SubagentFinishedPayload,
    SubagentStartedPayload, SubagentStatus, UserInputImage,
};
use crate::harness::{
    ApprovalMode, CheckpointRestore, CommandReviewer, CommandReviewerOptions, HookEventName,
    HookManager, HookManagerOptions, HookOutcome, HookRunner, HookTriggerInput, HookTrustChecker,
    HookWarningCallback, PathSandboxOptions, PipelineEventSink, PipelineOptions, PolicyOverlay,
    RequestApproval, RollbackPlan, ToolOutputCallback, ToolPipeline, create_command_reviewer,
    create_policy, resolve_sandbox_path,
};
use crate::instructions::{
    InstructionsError, UserInstructionsSnapshot, WorkspaceInstructionsOptions,
    load_workspace_instructions, read_user_instructions, write_user_instructions,
};
use crate::llm::image_limits::{
    MAX_IMAGE_BYTES_PER_REQUEST, MAX_IMAGES_PER_REQUEST, format_image_bytes, image_byte_length,
};
use crate::llm::types::ModelTool;
use crate::llm::{
    CanonicalMessage, CompleteOptions, LlmClient, LlmClientOptions, ModelRequest, RetryLimits,
    UserContent, request_client_headers,
};
use crate::lsp::registry::LspManagerRegistry;
use crate::mcp::{
    McpManager, McpManagerOptions, McpRequestOptions, McpServerConfig, McpServerDraft,
    McpServerType, McpStatus, validate_mcp_server_draft,
};
use crate::memory::{
    FileMemoryStore, MemoryStore, MemoryType, MemoryUpdateInput, MemoryWriteInput,
};
use crate::plans::{
    latest_plan_submission, plan_file_stem, plan_implementation_prompt, plan_relative_path,
    write_plan_document,
};
use crate::prompt::{
    SpecPrompt, SystemPromptInput, ToolSummary, build_system_message, format_constraint_section,
    format_skills_section,
};
use crate::session::event_store::current_iso8601;
use crate::session::project_dir::resolve_project_path;
use crate::session::session_export::event_type;
use crate::session::{
    AttachmentStore, AttachmentStoreError, ConversationEventsPage, CreateSessionOptions,
    DEFAULT_HEARTBEAT_MS, DEFAULT_SESSION_TITLE, DEFAULT_STALE_MS, EventPageOptions,
    EventReadOptions, EventStoreError, EventSubscription, FileSnapshotStore, ForkResult,
    HeartbeatErrorCallback, ImageFileError, ImageUrlError, NewEvent, ProcessAliveChecker, Session,
    SessionExportFormat, SessionExportMeta, SessionExportResult, SessionImageInput, SessionLease,
    SessionLeaseClock, SessionLeaseError, SessionLeaseOptions, SessionManager, SessionManagerError,
    SessionMeta, SnapshotFile, SnapshotPhase, SnapshotRecord, SnapshotStore, SnapshotStoreOptions,
    encode_base64, normalize_project_root, normalize_workspace_roots, prepare_image_buffer,
    prepare_image_file, prepare_image_url as fetch_image_url, render_session_export,
    resolve_session_title,
};
use crate::skills::{
    ListSkillsOptions, SkillDocument, SkillDraft, SkillSummary, create_user_skill,
    delete_user_skill, import_skill_from_folder, list_skills as collect_skills,
    project_skills_directory, read_skill_body, read_skill_document, update_user_skill,
    user_skill_directories, user_skills_directory,
};
use crate::specs::{
    SpecProgress, SpecStage, allocate_spec_slug, assert_spec_slug, ensure_spec_directory,
    infer_spec_progress, latest_spec_submission, next_spec_stage, spec_exists,
    spec_implementation_prompt, spec_stage_prompt, write_spec_document,
};
use crate::support::atomic_file::atomic_write_file;
use crate::support::version::VERSION;
use crate::tools::builtins::{
    AskUserTool, BackgroundTaskFinished, BackgroundTaskManager, BackgroundTaskManagerOptions,
    BackgroundTaskOptions, BackgroundTaskStarted, LspManager as ToolLspManager, PlanTool,
    RequestUserInput, SkillTool, SpecTool, SubagentRunResult, SubagentTaskFinished,
    SubagentTaskManager, SubagentTaskManagerOptions, SubagentTaskStarted, SubagentTaskStatus,
    TaskRunner, create_background_task_tools, create_memory_tools, create_subagent_task_tools,
};
use crate::tools::{
    BuiltinToolOptions, EnvironmentOptions, EnvironmentTool, Tool, ToolContext, ToolError,
    ToolFuture, ToolResource, ToolResult, ToolRisk, ToolRiskLevel, create_builtin_tools,
    detect_environment,
};
use crate::trust::{
    WorkspaceTrustResources, requires_workspace_trust, resolve_workspace_trust,
    resolve_workspace_trust_for_roots, trust_prompt_skill_files, workspace_trust_resources,
};

/// 分页默认条数，对齐 TS。
const DEFAULT_PAGE_LIMIT: usize = 50;
/// 分页条数上限，对齐 TS。
const MAX_PAGE_LIMIT: usize = 100;
/// 对话投影分页默认条数，对齐 TS / `EventStore::read_page`。
const DEFAULT_CONVERSATION_PAGE_LIMIT: usize = 200;
/// 对话投影分页条数上限，对齐 TS / `EventStore::read_page`。
const MAX_CONVERSATION_PAGE_LIMIT: usize = 500;

/// 会话服务错误。
#[derive(Debug)]
pub enum SessionServiceError {
    /// 修改/轻量打开需要完整会话 ID。
    FullSessionIdRequired,
    /// 目标会话当前不处于归档状态，不能执行仅限归档会话的操作。
    SessionNotArchived,
    /// 透传会话存储错误。
    Session(SessionManagerError),
    /// 透传事件流错误。
    EventStore(EventStoreError),
    /// 刷新会话快照前未持有该会话的租约。
    LeaseRequired,
    /// 会话租约心跳失败，必须先重新打开租约才能继续写。
    LeaseHeartbeatFailed,
    /// 透传会话目录磁盘租约错误。
    SessionLease(SessionLeaseError),
    /// 透传会话图片附件存储错误。
    AttachmentStore(AttachmentStoreError),
    /// 透传本地图片读取与校验错误。
    ImageFile(ImageFileError),
    /// 透传网络图片抓取与校验错误。
    ImageUrl(ImageUrlError),
    /// 事件流中不存在该附件 ID 的元数据引用。
    Attachment(String),
    /// 目标会话仍有运行中的后台 Shell 或子代理任务，管理写操作被拒绝。
    SessionHasRunningTasks,
    /// 目标会话正在运行，或管理写操作正在进行，互斥入口被拒绝。
    SessionBusy,
    /// 会话 Plan/Spec 叠加层状态冲突或规格目录操作失败。
    PlanSpec(String),
    /// 透传配置装载错误。
    Config(ConfigLoaderError),
    /// 透传全局配置写回错误。
    ConfigWrite(ConfigWriterError),
    /// 透传设置页读写错误。
    Settings(SettingsError),
    /// 透传用户级个性化指令读写错误。
    Instructions(InstructionsError),
    /// 用户技能读取、创建、更新、删除或导入失败。
    Skill(String),
    /// 会话导出路径校验或写入失败。
    Export(String),
    /// 项目审计查询参数或记录序列化失败。
    Audit(String),
    /// 快照记录读取或回滚/检查点恢复失败。
    Snapshot(String),
    /// 文件变更事件定位失败（seq 不存在或对应事件不是 `file.changed`）。
    FileChange(String),
    /// 透传供应商模型发现错误。
    ModelDiscovery(DiscoverModelsError),
    /// 透传激活供应商解析错误（未知 provider/model、缺少密钥、密钥表达式失败等）。
    ProviderResolve(ProviderResolveError),
    /// 模型选择校验失败（未知供应商或未知模型）。
    ModelSelection(String),
    /// MCP 运行时控制操作失败（无配置、未知 server 等）。
    Mcp(String),
    /// 会话运行控制失败（无活动循环、策略关闭断点等）。
    SessionControl(String),
    /// 服务已调用 `dispose`，不再接受新的租约获取或写操作。
    Disposed,
    /// 运行会话时解析运行时、重放历史或执行压缩失败。
    Runtime(String),
}

impl fmt::Display for SessionServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FullSessionIdRequired => write!(formatter, "A full session ID is required"),
            Self::SessionNotArchived => write!(formatter, "Session is not archived"),
            Self::Session(error) => error.fmt(formatter),
            Self::EventStore(error) => error.fmt(formatter),
            Self::LeaseRequired => write!(formatter, "Session lease is required"),
            Self::LeaseHeartbeatFailed => write!(
                formatter,
                "Session lease heartbeat failed; reopen the session to continue"
            ),
            Self::SessionLease(error) => error.fmt(formatter),
            Self::AttachmentStore(error) => error.fmt(formatter),
            Self::ImageFile(error) => error.fmt(formatter),
            Self::ImageUrl(error) => error.fmt(formatter),
            Self::Attachment(message) => formatter.write_str(message),
            Self::SessionHasRunningTasks => {
                write!(formatter, "Session has running background tasks")
            }
            Self::SessionBusy => write!(formatter, "Session is busy"),
            Self::PlanSpec(message) => formatter.write_str(message),
            Self::Config(error) => error.fmt(formatter),
            Self::ConfigWrite(error) => error.fmt(formatter),
            Self::Settings(error) => error.fmt(formatter),
            Self::Instructions(error) => error.fmt(formatter),
            Self::Skill(message) => formatter.write_str(message),
            Self::Export(message) => formatter.write_str(message),
            Self::Audit(message) => formatter.write_str(message),
            Self::Snapshot(message) => formatter.write_str(message),
            Self::FileChange(message) => formatter.write_str(message),
            Self::ModelDiscovery(error) => error.fmt(formatter),
            Self::ProviderResolve(error) => error.fmt(formatter),
            Self::ModelSelection(message) => formatter.write_str(message),
            Self::Mcp(message) => formatter.write_str(message),
            Self::SessionControl(message) => formatter.write_str(message),
            Self::Disposed => write!(formatter, "Core is disposed"),
            Self::Runtime(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for SessionServiceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::FullSessionIdRequired
            | Self::SessionNotArchived
            | Self::LeaseRequired
            | Self::LeaseHeartbeatFailed
            | Self::SessionHasRunningTasks
            | Self::SessionBusy
            | Self::PlanSpec(_)
            | Self::ModelSelection(_)
            | Self::Mcp(_)
            | Self::SessionControl(_)
            | Self::FileChange(_)
            | Self::Attachment(_)
            | Self::Skill(_)
            | Self::Export(_)
            | Self::Audit(_)
            | Self::Disposed
            | Self::Runtime(_) => None,
            Self::Session(error) => Some(error),
            Self::EventStore(error) => Some(error),
            Self::SessionLease(error) => Some(error),
            Self::AttachmentStore(error) => Some(error),
            Self::ImageFile(error) => Some(error),
            Self::ImageUrl(error) => Some(error),
            Self::Config(error) => Some(error),
            Self::ConfigWrite(error) => Some(error),
            Self::Settings(error) => Some(error),
            Self::Instructions(error) => Some(error),
            Self::Snapshot(_) => None,
            Self::ModelDiscovery(error) => Some(error),
            Self::ProviderResolve(error) => Some(error),
        }
    }
}

impl From<SessionManagerError> for SessionServiceError {
    fn from(error: SessionManagerError) -> Self {
        Self::Session(error)
    }
}

impl From<EventStoreError> for SessionServiceError {
    fn from(error: EventStoreError) -> Self {
        Self::EventStore(error)
    }
}

impl From<SessionLeaseError> for SessionServiceError {
    fn from(error: SessionLeaseError) -> Self {
        Self::SessionLease(error)
    }
}

impl From<AttachmentStoreError> for SessionServiceError {
    fn from(error: AttachmentStoreError) -> Self {
        Self::AttachmentStore(error)
    }
}

impl From<ImageFileError> for SessionServiceError {
    fn from(error: ImageFileError) -> Self {
        Self::ImageFile(error)
    }
}

impl From<ImageUrlError> for SessionServiceError {
    fn from(error: ImageUrlError) -> Self {
        Self::ImageUrl(error)
    }
}

impl From<ConfigLoaderError> for SessionServiceError {
    fn from(error: ConfigLoaderError) -> Self {
        Self::Config(error)
    }
}

impl From<ConfigWriterError> for SessionServiceError {
    fn from(error: ConfigWriterError) -> Self {
        Self::ConfigWrite(error)
    }
}

impl From<SettingsError> for SessionServiceError {
    fn from(error: SettingsError) -> Self {
        Self::Settings(error)
    }
}

impl From<DiscoverModelsError> for SessionServiceError {
    fn from(error: DiscoverModelsError) -> Self {
        Self::ModelDiscovery(error)
    }
}

impl From<ProviderResolveError> for SessionServiceError {
    fn from(error: ProviderResolveError) -> Self {
        Self::ProviderResolve(error)
    }
}

impl From<InstructionsError> for SessionServiceError {
    fn from(error: InstructionsError) -> Self {
        Self::Instructions(error)
    }
}

/// 服务告警回调（租约心跳失败等非致命诊断）。
pub type ServiceWarningCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Core 会话服务选项；默认值与 TS 的 5 秒心跳、30 秒过期一致。
#[derive(Clone, Default)]
pub struct SessionServiceOptions {
    /// 写入租约 owner 的进程 ID；缺省使用当前进程 ID。
    pub process_id: Option<u32>,
    /// 写入租约 owner 的宿主类型（`tui` / `test` 等）。
    pub host_kind: Option<String>,
    /// 租约心跳失败等诊断告警回调。
    pub on_warning: Option<ServiceWarningCallback>,
    /// 租约时钟；缺省使用系统时钟。
    pub lease_clock: Option<SessionLeaseClock>,
    /// 租约心跳间隔毫秒数；缺省为 `DEFAULT_HEARTBEAT_MS`。
    pub lease_heartbeat_ms: Option<u64>,
    /// 租约过期毫秒数；缺省为 `DEFAULT_STALE_MS`。
    pub lease_stale_ms: Option<u64>,
    /// 租约 stale 判定使用的进程存活检查；缺省使用 `process_alive`。
    pub lease_process_alive: Option<ProcessAliveChecker>,
    /// 可选的会话后台 Shell 任务管理器；缺省由 Core 自动创建并接入 started/finished 事件与租约回调，
    /// 注入后管理写操作遇运行中任务拒绝，删除/空清理成功时调用 `forget_session`，`dispose` 时关闭管理器。
    pub background_tasks: Option<Arc<BackgroundTaskManager>>,
    /// 可选的会话后台子代理任务管理器；缺省由 Core 自动创建并接入子代理运行回调，
    /// 行为同 `background_tasks`。
    pub subagent_tasks: Option<Arc<SubagentTaskManager>>,
    /// 配置所在的用户主目录（`~/.moros/config.toml` 与 `providers.json` 的父目录）；
    /// 缺省按 `MOROS_HOME` 非空值 → 会话数据目录父目录解析。
    pub home_dir: Option<PathBuf>,
    /// 传递给钩子子进程的环境变量覆盖；缺省继承当前进程环境。
    pub env: Option<HashMap<String, String>>,
    /// 工具审批回调；缺省时管线遇需人工审批的调用直接走拒绝路径。
    pub request_approval: Option<RequestApproval>,
    /// 结构化提问回调；只有提供时才向主会话装配 `ask_user` 工具。
    pub request_user_input: Option<RequestUserInput>,
}

/// 普通会话分页参数；`include_archived = false` 时只返回未归档会话。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionListPageOptions {
    pub cursor: Option<usize>,
    pub limit: Option<usize>,
    pub query: Option<String>,
    pub include_archived: bool,
}

/// 普通会话分页结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionListPage {
    pub items: Vec<SessionMeta>,
    pub next_cursor: Option<usize>,
}

/// 归档会话分页参数；`project_root` 按规范化项目根过滤。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchivedSessionsPageOptions {
    pub cursor: Option<usize>,
    pub limit: Option<usize>,
    pub query: Option<String>,
    pub project_root: Option<PathBuf>,
}

/// 归档会话分页结果；`projects` 为所有含归档会话的项目根（未受查询/项目过滤影响）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedSessionsPage {
    pub items: Vec<SessionMeta>,
    pub projects: Vec<String>,
    pub next_cursor: Option<usize>,
}

/// 批量删除中的单项失败；`error` 为服务层错误文案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteSessionFailure {
    pub id: String,
    pub error: String,
}

/// 批量删除结果，字段与 TS `deleteSessions` 的 `{ deleted, failed }` 一致。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteSessionsResult {
    pub deleted: Vec<String>,
    pub failed: Vec<DeleteSessionFailure>,
}

/// 会话当前进行中的 Spec 叠加层状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSpec {
    pub slug: String,
    pub stage: SpecStage,
}

/// `start_spec` 结果，对应 TS `{ slug }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartSpecResult {
    pub slug: String,
}

/// `resume_spec` 结果，对应 TS `{ slug, stage, prompt }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeSpecResult {
    pub slug: String,
    pub stage: SpecProgress,
    pub prompt: String,
}

/// `approve_plan` 结果，对应 TS `{ path, prompt }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovePlanResult {
    pub path: String,
    pub prompt: String,
}

/// `approve_spec_stage` 结果，对应 TS `{ slug, nextStage, prompt }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApproveSpecStageResult {
    pub slug: String,
    pub next_stage: SpecProgress,
    pub prompt: String,
}

/// 会话内选中的供应商与模型（对应 TS `{ provider, model }`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedModel {
    pub provider: String,
    pub model: String,
}

/// 面向 UI 的脱敏模型目录（对应 TS `ModelCatalog`），不含端点、密钥与成本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    pub providers: Vec<ModelCatalogProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<SelectedModel>,
}

/// 模型目录中的供应商条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogProvider {
    pub name: String,
    pub models: Vec<ModelCatalogModel>,
}

/// 模型目录中的模型条目；可选字段对齐 TS 缺省省略规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    pub reasoning: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts: Option<Vec<ModelReasoningEffort>>,
    pub input: Vec<ModelInputType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<ModelCapability>>,
}

/// 脱敏的三层合并配置摘要（对应 TS `getConfigSummary` 返回值）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub approval: ApprovalPolicy,
    pub reasoning_effort: ReasoningEffort,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_proxy: Option<String>,
    pub memory: MemoryConfig,
    pub limits: LimitsConfig,
    pub retry: RetryConfig,
    pub compaction: CompactionConfig,
    pub ui: UiConfig,
    pub providers: Vec<String>,
    pub mcp_servers: Vec<ConfigSummaryMcpServer>,
    pub skipped: Vec<ConfigSkip>,
}

/// 配置摘要中的 MCP server 简要状态，不暴露命令、地址、请求头与环境变量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSummaryMcpServer {
    pub name: String,
    #[serde(rename = "type")]
    pub server_type: McpServerType,
    pub enabled: bool,
}

/// 会话内存工作流与覆盖状态：计划/规格叠加层、模型/推理强度/审批档位覆盖。
#[derive(Default)]
struct OverlayState {
    plans: HashMap<String, u64>,
    specs: HashMap<String, ActiveSpec>,
    models: HashMap<String, SelectedModel>,
    efforts: HashMap<String, ReasoningEffort>,
    approvals: HashMap<String, ApprovalMode>,
}

struct LeaseState {
    leases: HashMap<String, Arc<SessionLease>>,
    sessions: HashMap<String, Session>,
    failed: HashSet<String>,
    uses: HashMap<String, usize>,
    deferred_releases: HashSet<String>,
    disposed: bool,
}

struct LeaseCoordinator {
    process_id: Option<u32>,
    host_kind: Option<String>,
    on_warning: Option<ServiceWarningCallback>,
    lease_clock: Option<SessionLeaseClock>,
    heartbeat_ms: Option<u64>,
    stale_ms: Option<u64>,
    process_alive: Option<ProcessAliveChecker>,
    state: Arc<StdMutex<LeaseState>>,
    operation_locks: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    dispose_lock: AsyncMutex<()>,
    leases_idle: Notify,
}

impl LeaseCoordinator {
    fn new(options: SessionServiceOptions) -> Self {
        Self {
            process_id: options.process_id,
            host_kind: options.host_kind,
            on_warning: options.on_warning,
            lease_clock: options.lease_clock,
            heartbeat_ms: options.lease_heartbeat_ms,
            stale_ms: options.lease_stale_ms,
            process_alive: options.lease_process_alive,
            state: Arc::new(StdMutex::new(LeaseState {
                leases: HashMap::new(),
                sessions: HashMap::new(),
                failed: HashSet::new(),
                uses: HashMap::new(),
                deferred_releases: HashSet::new(),
                disposed: false,
            })),
            operation_locks: StdMutex::new(HashMap::new()),
            dispose_lock: AsyncMutex::new(()),
            leases_idle: Notify::new(),
        }
    }

    fn operation_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = lock_unpoisoned(&self.operation_locks);
        if let Some(lock) = locks.get(session_id).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, weak| weak.upgrade().is_some());
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(session_id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    async fn acquire(&self, session: &Session, force: bool) -> Result<(), SessionServiceError> {
        let session_id = session.meta().id.clone();
        let gate = self.operation_lock(&session_id);
        let _guard = gate.lock().await;
        {
            let state = lock_unpoisoned(&self.state);
            if state.disposed {
                return Err(SessionServiceError::Disposed);
            }
        }

        let stale_lease = {
            let mut state = lock_unpoisoned(&self.state);
            if state.leases.contains_key(&session_id) && !state.failed.contains(&session_id) {
                state.deferred_releases.remove(&session_id);
                if !state.sessions.contains_key(&session_id) {
                    state.sessions.insert(session_id.clone(), session.clone());
                }
                return Ok(());
            }
            state.failed.remove(&session_id);
            state.deferred_releases.remove(&session_id);
            state.sessions.remove(&session_id);
            state.leases.remove(&session_id)
        };
        if let Some(stale_lease) = stale_lease {
            stale_lease.release().await;
        }

        let state = Arc::clone(&self.state);
        let warning = self.on_warning.clone();
        let callback_session_id = session_id.clone();
        let on_heartbeat_error: HeartbeatErrorCallback = Arc::new(move |message| {
            let active = {
                let mut state = lock_unpoisoned(&state);
                if state.leases.contains_key(&callback_session_id) {
                    state.failed.insert(callback_session_id.clone());
                    true
                } else {
                    false
                }
            };
            if active && let Some(on_warning) = &warning {
                on_warning(&format!(
                    "Session lease heartbeat failed for {callback_session_id}: {message}. Writes are blocked until the session is reopened."
                ));
            }
        });
        let mut lease_options = SessionLeaseOptions::new();
        lease_options.pid = self.process_id;
        lease_options.now = self.lease_clock.clone();
        lease_options.heartbeat_ms = self.heartbeat_ms.unwrap_or(DEFAULT_HEARTBEAT_MS);
        lease_options.stale_ms = self.stale_ms.unwrap_or(DEFAULT_STALE_MS);
        lease_options.host = self.host_kind.clone();
        lease_options.force = force;
        lease_options.process_alive = self.process_alive.clone();
        lease_options.on_heartbeat_error = Some(on_heartbeat_error);

        let lease = SessionLease::acquire_with_options(
            session.directory(),
            session_id.clone(),
            lease_options,
        )
        .await?;
        let rejected_lease = {
            let mut state = lock_unpoisoned(&self.state);
            if state.disposed {
                Some(lease)
            } else {
                state.failed.remove(&session_id);
                state.deferred_releases.remove(&session_id);
                state.leases.insert(session_id.clone(), Arc::new(lease));
                state.sessions.insert(session_id, session.clone());
                None
            }
        };
        if let Some(lease) = rejected_lease {
            lease.release().await;
            return Err(SessionServiceError::Disposed);
        }
        Ok(())
    }

    async fn release(&self, session_id: &str) {
        let gate = self.operation_lock(session_id);
        let _guard = gate.lock().await;
        let lease = {
            let mut state = lock_unpoisoned(&self.state);
            if state.uses.contains_key(session_id) {
                state.deferred_releases.insert(session_id.to_owned());
                return;
            }
            state.failed.remove(session_id);
            state.sessions.remove(session_id);
            state.leases.remove(session_id)
        };
        if let Some(lease) = lease {
            lease.release().await;
        }
    }

    fn session(&self, session_id: &str) -> Option<Session> {
        lock_unpoisoned(&self.state)
            .sessions
            .get(session_id)
            .cloned()
    }

    fn sync_session(&self, session: &Session) {
        let session_id = &session.meta().id;
        let mut state = lock_unpoisoned(&self.state);
        if state.leases.contains_key(session_id) {
            state.sessions.insert(session_id.clone(), session.clone());
        }
    }

    fn mark_disposed(&self) -> bool {
        let mut state = lock_unpoisoned(&self.state);
        if state.disposed {
            return false;
        }
        state.disposed = true;
        true
    }

    fn is_disposed(&self) -> bool {
        lock_unpoisoned(&self.state).disposed
    }

    async fn wait_uses_idle(&self) {
        loop {
            let notified = self.leases_idle.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            if lock_unpoisoned(&self.state).uses.is_empty() {
                return;
            }
            notified.await;
        }
    }

    async fn wait_operation_gates(&self) {
        let gates: Vec<Arc<AsyncMutex<()>>> = {
            let locks = lock_unpoisoned(&self.operation_locks);
            locks.values().filter_map(Weak::upgrade).collect()
        };
        for gate in gates {
            let guard = gate.lock().await;
            drop(guard);
        }
    }

    fn leased_sessions(&self) -> Vec<Session> {
        let mut sessions: Vec<Session> = lock_unpoisoned(&self.state)
            .sessions
            .values()
            .cloned()
            .collect();
        sessions.sort_by(|left, right| left.meta().id.cmp(&right.meta().id));
        sessions
    }

    fn leased_session_ids(&self) -> Vec<String> {
        let state = lock_unpoisoned(&self.state);
        let mut ids = BTreeSet::new();
        ids.extend(state.leases.keys().cloned());
        ids.extend(state.sessions.keys().cloned());
        ids.into_iter().collect()
    }

    fn begin_use(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<(LeaseUseGuard, bool), SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.disposed {
            return Err(SessionServiceError::Disposed);
        }
        if state.failed.contains(session_id) {
            return Err(SessionServiceError::LeaseHeartbeatFailed);
        }
        let existing = state.leases.contains_key(session_id);
        *state.uses.entry(session_id.to_owned()).or_insert(0) += 1;
        Ok((
            LeaseUseGuard {
                coordinator: Arc::clone(self),
                session_id: session_id.to_owned(),
                active: true,
            },
            existing,
        ))
    }

    fn mark_deferred(&self, session_id: &str) {
        lock_unpoisoned(&self.state)
            .deferred_releases
            .insert(session_id.to_owned());
    }

    fn drop_use(&self, session_id: &str) -> bool {
        let (should_release, idle) = {
            let mut state = lock_unpoisoned(&self.state);
            let Some(remaining) = state.uses.get(session_id).copied() else {
                return false;
            };
            if remaining > 1 {
                state.uses.insert(session_id.to_owned(), remaining - 1);
                (false, false)
            } else {
                state.uses.remove(session_id);
                let deferred = state.deferred_releases.remove(session_id);
                (deferred && !state.disposed, state.uses.is_empty())
            }
        };
        if idle {
            self.leases_idle.notify_waiters();
        }
        should_release
    }

    fn has(&self, session_id: &str) -> bool {
        lock_unpoisoned(&self.state).leases.contains_key(session_id)
    }

    fn is_failed(&self, session_id: &str) -> bool {
        lock_unpoisoned(&self.state).failed.contains(session_id)
    }

    /// 为后台任务保留一份租约引用计数；要求已有活动租约且未失效。
    fn retain_lease_use(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.disposed {
            return Err(SessionServiceError::Disposed);
        }
        if state.failed.contains(session_id) {
            return Err(SessionServiceError::LeaseHeartbeatFailed);
        }
        if !state.leases.contains_key(session_id) || !state.sessions.contains_key(session_id) {
            return Err(SessionServiceError::LeaseRequired);
        }
        *state.uses.entry(session_id.to_owned()).or_insert(0) += 1;
        Ok(())
    }

    /// 释放后台任务保留的租约引用；若已标记延迟释放且这是最后一个使用者，立即真正释放。
    async fn release_lease_use(&self, session_id: &str) {
        if self.drop_use(session_id) {
            self.release(session_id).await;
        }
    }

    fn verify_writable(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let state = lock_unpoisoned(&self.state);
        if !state.leases.contains_key(session_id) {
            return Err(SessionServiceError::LeaseRequired);
        }
        if state.failed.contains(session_id) {
            return Err(SessionServiceError::LeaseHeartbeatFailed);
        }
        Ok(())
    }
}

struct LeaseUseGuard {
    coordinator: Arc<LeaseCoordinator>,
    session_id: String,
    active: bool,
}

impl LeaseUseGuard {
    async fn finish(mut self) {
        let should_release = self.coordinator.drop_use(&self.session_id);
        self.active = false;
        if should_release {
            let coordinator = Arc::clone(&self.coordinator);
            let session_id = self.session_id.clone();
            let handle = tokio::spawn(async move {
                coordinator.release(&session_id).await;
            });
            let _ = handle.await;
        }
    }
}

impl Drop for LeaseUseGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let should_release = self.coordinator.drop_use(&self.session_id);
        if should_release && let Ok(handle) = tokio::runtime::Handle::try_current() {
            let coordinator = Arc::clone(&self.coordinator);
            let session_id = self.session_id.clone();
            handle.spawn(async move {
                coordinator.release(&session_id).await;
            });
        }
    }
}

/// 按会话 ID 串行化管理写操作的 FIFO 队列（weak 表，空闲后自动淘汰）。
struct ManagementCoordinator {
    queues: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
}

impl ManagementCoordinator {
    fn new() -> Self {
        Self {
            queues: StdMutex::new(HashMap::new()),
        }
    }

    fn lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        let mut queues = lock_unpoisoned(&self.queues);
        if let Some(lock) = queues.get(session_id).and_then(Weak::upgrade) {
            return lock;
        }
        queues.retain(|_, weak| weak.upgrade().is_some());
        let lock = Arc::new(AsyncMutex::new(()));
        queues.insert(session_id.to_owned(), Arc::downgrade(&lock));
        lock
    }
}

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn resolve_home_dir(explicit: Option<&Path>, data_root: &Path) -> PathBuf {
    if let Some(home) = explicit {
        return resolve_project_path(home);
    }
    if let Some(env_home) = std::env::var_os("MOROS_HOME").filter(|value| !value.is_empty()) {
        return resolve_project_path(Path::new(&env_home));
    }
    data_root
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn checkpoint_info(record: SnapshotRecord, include_phase: bool) -> CheckpointInfo {
    CheckpointInfo {
        id: record.id,
        seq: record.seq,
        ts: record.ts,
        phase: include_phase.then_some(record.phase),
        files: record.files,
    }
}

fn event_reasoning_effort(effort: crate::events::ReasoningEffort) -> ReasoningEffort {
    use crate::events::ReasoningEffort as Event;
    match effort {
        Event::Off => ReasoningEffort::Off,
        Event::Minimal => ReasoningEffort::Minimal,
        Event::Low => ReasoningEffort::Low,
        Event::Medium => ReasoningEffort::Medium,
        Event::High => ReasoningEffort::High,
        Event::Xhigh => ReasoningEffort::Xhigh,
        Event::Max => ReasoningEffort::Max,
    }
}

fn is_registered_model(loaded: &LoadedConfig, provider: &str, model: &str) -> bool {
    loaded
        .providers
        .providers
        .get(provider)
        .is_some_and(|registry| {
            registry
                .models
                .iter()
                .any(|candidate| candidate.id == model)
        })
}

fn assert_registered_model(
    loaded: &LoadedConfig,
    provider: &str,
    model: &str,
) -> Result<(), SessionServiceError> {
    let Some(registry) = loaded.providers.providers.get(provider) else {
        return Err(SessionServiceError::ModelSelection(format!(
            "Unknown provider: {provider}"
        )));
    };
    if !registry
        .models
        .iter()
        .any(|candidate| candidate.id == model)
    {
        return Err(SessionServiceError::ModelSelection(format!(
            "Unknown model: {provider}/{model}"
        )));
    }
    Ok(())
}

#[derive(Default)]
struct ActivityState {
    session_runs: HashSet<String>,
    management_active: HashSet<String>,
}

/// 会话运行/管理互斥状态：运行之间互斥、运行与管理写操作互斥。
/// 所有检查与登记都在同一把短锁内完成，不跨 `await` 持锁；守卫在 drop 时清理。
struct SessionActivity {
    state: StdMutex<ActivityState>,
}

impl SessionActivity {
    fn new() -> Self {
        Self {
            state: StdMutex::new(ActivityState::default()),
        }
    }

    /// 对齐 TS `#assertSessionIdle`：当前只检查活跃运行（`sessionLoops` 尚未迁移）。
    fn assert_idle(&self, session_id: &str) -> Result<(), SessionServiceError> {
        if lock_unpoisoned(&self.state)
            .session_runs
            .contains(session_id)
        {
            Err(SessionServiceError::SessionBusy)
        } else {
            Ok(())
        }
    }

    fn enter_management(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<ManagementActiveGuard, SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.session_runs.contains(session_id) {
            return Err(SessionServiceError::SessionBusy);
        }
        state.management_active.insert(session_id.to_owned());
        drop(state);
        Ok(ManagementActiveGuard {
            activity: Arc::clone(self),
            session_id: session_id.to_owned(),
        })
    }

    fn begin_run(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<SessionRunGuard, SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.management_active.contains(session_id) || state.session_runs.contains(session_id) {
            return Err(SessionServiceError::SessionBusy);
        }
        state.session_runs.insert(session_id.to_owned());
        drop(state);
        Ok(SessionRunGuard {
            activity: Arc::clone(self),
            session_id: session_id.to_owned(),
        })
    }

    fn finish_management(&self, session_id: &str) {
        lock_unpoisoned(&self.state)
            .management_active
            .remove(session_id);
    }

    fn finish_run(&self, session_id: &str) {
        lock_unpoisoned(&self.state).session_runs.remove(session_id);
    }
}

struct ManagementActiveGuard {
    activity: Arc<SessionActivity>,
    session_id: String,
}

impl Drop for ManagementActiveGuard {
    fn drop(&mut self) {
        self.activity.finish_management(&self.session_id);
    }
}

struct SessionRunGuard {
    activity: Arc<SessionActivity>,
    session_id: String,
}

impl Drop for SessionRunGuard {
    fn drop(&mut self) {
        self.activity.finish_run(&self.session_id);
    }
}

/// 可恢复检查点摘要（对应 TS `latestCheckpoint` / `listCheckpoints` 返回项）；
/// `latestCheckpoint` 不含 `phase`，`listCheckpoints` 带 `phase`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointInfo {
    pub id: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<SnapshotPhase>,
    pub files: Vec<SnapshotFile>,
}

/// 一次文件变更快照的完整内容（对应 TS `FileChangeContent`）；文件新建时 `before` 为 `None`，
/// 被删除时 `after` 为 `None`。字节以 `Vec<u8>` 返回，经 JSON 序列化时是字节数组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeContent {
    pub seq: u64,
    pub path: String,
    pub op: FileChangeOp,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// 一次文件变更的行级 Diff（对应 TS `FileChangeDiff extends DiffResult`），JSON 与 `DiffResult`
/// 顶层字段平铺合并。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeDiff {
    pub seq: u64,
    pub path: String,
    pub op: FileChangeOp,
    #[serde(flatten)]
    pub diff: DiffResult,
}

/// 历史图片附件内容（对应 TS `readAttachment` 返回对象）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentContent {
    pub attachment_id: String,
    pub media_type: ImageMediaType,
    pub width: u32,
    pub height: u32,
    pub data: String,
}

/// 工作区信任状态（对应 TS `getWorkspaceTrust` 返回对象）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustStatus {
    pub required: bool,
    /// `Some(true)` 已信任、`Some(false)` 明确拒绝、`None` 待询问。
    pub decision: Option<bool>,
    /// 信任页展示的项目配置、`AGENTS.md` 与技能 `SKILL.md` 清单。
    pub files: Vec<PathBuf>,
    /// 各根存在的 `.moros/skills` 目录。
    pub skill_directories: Vec<PathBuf>,
}

/// 技能目录信息（对应 TS `skillsDirectories` 返回对象）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsDirectories {
    pub user: PathBuf,
    pub all_user: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
}

/// 会话用量指标（对应 TS `SessionMetrics`，供页脚直接展示）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMetrics {
    /// 最近一次请求的输入 token，近似当前上下文占用。
    pub context_used: u64,
    /// 累计缓存读取 / 累计总输入，范围 0.0–1.0。
    pub cache_hit_rate: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

/// 项目审计记录（对应 TS `readAudit` 返回项 `{ sid, seq, type, summary }`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub sid: String,
    pub seq: u64,
    #[serde(rename = "type")]
    pub event_type: String,
    pub summary: JsonValue,
}

/// 配置中的供应商及各启用状态诊断（不含密钥、请求头或 baseUrl）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticProvider {
    pub name: String,
    pub available: bool,
    pub model_count: usize,
}

/// 配置中的 MCP server 开关状态（不含 command、url、headers 与环境变量）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticMcpServer {
    pub name: String,
    #[serde(rename = "type")]
    pub server_type: McpServerType,
    pub enabled: bool,
}

/// 环境诊断报告（对齐 TS `DiagnosticReport`；`coreVersion` 取代 Node 专属的 `nodeVersion`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub core_version: String,
    pub config_loaded: bool,
    pub providers: Vec<DiagnosticProvider>,
    pub mcp_servers: Vec<DiagnosticMcpServer>,
    pub environment: BTreeMap<String, EnvironmentTool>,
    pub errors: Vec<String>,
}

/// 截取字符串前 `max_units` 个 UTF-16 码元（对齐 JS `slice(0, 200)`），不追加省略号。
fn truncate_utf16(text: &str, max_units: usize) -> String {
    if text.encode_utf16().count() <= max_units {
        return text.to_owned();
    }
    let units: Vec<u16> = text.encode_utf16().take(max_units).collect();
    String::from_utf16_lossy(&units)
}

/// 非空字符串才写入摘要字段（对齐 TS truthy 条件展开）。
fn insert_non_empty(map: &mut JsonMap<String, JsonValue>, key: &str, value: &str) {
    if !value.is_empty() {
        map.insert(key.to_owned(), JsonValue::String(value.to_owned()));
    }
}

/// 从事件 payload 派生精简审计摘要：保留路径、命令、审批结果与耗时等可 grep 字段，
/// 不把工具输出全文、图片数据或上下文消息带进查询目标。
fn audit_summary(event: &Event) -> JsonValue {
    match event {
        Event::SessionCreated { payload } => json!({
            "title": payload.title,
            "mode": payload.mode,
        }),
        Event::ModeSwitched { payload } => json!({
            "from": payload.from,
            "to": payload.to,
        }),
        Event::MessageFeedback { payload } => json!({
            "targetSeq": payload.target_seq,
            "rating": payload.rating,
        }),
        Event::ModelChanged { payload } => json!({
            "from": payload.from_model,
            "to": payload.to_model,
            "appliesNextTurn": payload.applies_next_turn,
        }),
        Event::SessionRenamed { payload } => json!({ "title": payload.title }),
        Event::SessionArchived { payload } => json!({ "archived": payload.archived }),
        Event::UserInput { payload } => {
            let mut map = JsonMap::new();
            map.insert(
                "text".to_owned(),
                JsonValue::String(truncate_utf16(&payload.text, 200)),
            );
            if let Some(images) = &payload.images {
                map.insert("images".to_owned(), json!(images.len()));
            }
            JsonValue::Object(map)
        }
        Event::LlmRequest { payload } => json!({
            "endpoint": payload.endpoint,
            "model": payload.model,
            "messageCount": payload.message_count,
        }),
        Event::LlmResponse { payload } => json!({
            "stopReason": payload.stop_reason,
            "toolCalls": payload.tool_calls.len(),
        }),
        Event::ToolCall { payload } => {
            let mut map = JsonMap::new();
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("args".to_owned(), payload.args.clone());
            insert_non_empty(&mut map, "toolCallId", &payload.tool_call_id);
            JsonValue::Object(map)
        }
        Event::ToolResult { payload } => {
            let mut map = JsonMap::new();
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("isError".to_owned(), json!(payload.is_error));
            if let Some(elapsed_ms) = payload.elapsed_ms {
                map.insert("elapsedMs".to_owned(), json!(elapsed_ms));
            }
            insert_non_empty(&mut map, "toolCallId", &payload.tool_call_id);
            JsonValue::Object(map)
        }
        Event::ApprovalRequested { payload } => json!({
            "id": payload.id,
            "tool": payload.tool,
            "args": payload.args,
            "reason": payload.reason,
        }),
        Event::ApprovalGranted { payload } => {
            let mut map = JsonMap::new();
            if let Some(id) = &payload.id {
                insert_non_empty(&mut map, "id", id);
            }
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("decisionMs".to_owned(), json!(payload.decision_ms));
            if payload.automatic == Some(true) {
                map.insert("automatic".to_owned(), JsonValue::Bool(true));
            }
            if payload.session_approved == Some(true) {
                map.insert("sessionApproved".to_owned(), JsonValue::Bool(true));
            }
            JsonValue::Object(map)
        }
        Event::ApprovalDenied { payload } => json!({
            "id": payload.id,
            "tool": payload.tool,
            "decisionMs": payload.decision_ms,
        }),
        Event::ApprovalReviewed { payload } => {
            let mut map = JsonMap::new();
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("risk".to_owned(), json!(payload.risk));
            map.insert("decision".to_owned(), json!(payload.decision));
            map.insert("reason".to_owned(), json!(payload.reason));
            if let Some(model) = &payload.model {
                insert_non_empty(&mut map, "model", model);
            }
            JsonValue::Object(map)
        }
        Event::QuestionAsked { payload } => json!({
            "id": payload.id,
            "toolCallId": payload.tool_call_id,
            "questions": payload.questions.len(),
        }),
        Event::QuestionAnswered { payload } => json!({
            "id": payload.id,
            "outcome": payload.outcome,
            "durationMs": payload.duration_ms,
        }),
        Event::PlanApproved { payload } => json!({
            "toolCallId": payload.tool_call_id,
            "path": payload.path,
        }),
        Event::FileChanged { payload } => json!({
            "path": payload.path,
            "op": payload.op,
            "snapshotId": payload.snapshot_id,
        }),
        Event::RollbackDone { payload } => json!({
            "scope": payload.scope,
            "files": payload.files,
        }),
        Event::BreakpointPaused { payload } => json!({ "reason": payload.reason }),
        Event::BreakpointResumed { payload } => json!({ "reason": payload.reason }),
        Event::RunAborted { payload } => {
            let mut map = JsonMap::new();
            if let Some(reason) = payload.reason {
                map.insert("reason".to_owned(), json!(reason));
            }
            JsonValue::Object(map)
        }
        Event::CompactionStart { payload } => json!({ "messageCount": payload.message_count }),
        Event::CompactionDone { payload } => json!({
            "fromSeq": payload.from_seq,
            "toSeq": payload.to_seq,
            "summaryChars": payload.summary_chars,
        }),
        Event::SubagentStarted { payload } => json!({
            "toolCallId": payload.tool_call_id,
            "task": payload.task,
        }),
        Event::SubagentFinished { payload } => json!({
            "toolCallId": payload.tool_call_id,
            "steps": payload.steps,
            "totalTokens": payload.total_tokens,
            "durationMs": payload.duration_ms,
            "ok": payload.ok,
        }),
        Event::BackgroundTaskStarted { payload } => json!(payload),
        Event::BackgroundTaskFinished { payload } => json!(payload),
        Event::LimitBlocked { payload } => {
            let mut map = JsonMap::new();
            if let Some(rule) = payload.rule {
                map.insert("rule".to_owned(), json!(rule));
            }
            if let Some(kind) = &payload.kind {
                insert_non_empty(&mut map, "kind", kind);
            }
            if let Some(message) = &payload.message {
                insert_non_empty(&mut map, "message", message);
            }
            if let Some(command) = &payload.command {
                insert_non_empty(&mut map, "command", command);
            }
            JsonValue::Object(map)
        }
        Event::Error { payload } => json!({
            "kind": payload.kind,
            "message": payload.message,
            "recoverable": payload.recoverable,
        }),
    }
}

static DOCTOR_CREDENTIAL_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)authorization|api.?key|token|secret|password")
        .expect("credential header regex is valid")
});

fn env_value(name: &str, env: Option<&HashMap<String, String>>) -> Option<String> {
    match env {
        Some(values) => values.get(name).cloned(),
        None => std::env::var(name).ok(),
    }
}

fn env_truthy(name: &str, env: Option<&HashMap<String, String>>) -> bool {
    env_value(name, env).is_some_and(|value| !value.is_empty())
}

/// 对齐 TS `providerHasConfiguredCredential`：纯静态判断凭据是否已配置，
/// 不解析 `!command`、不发请求，也不透露密钥内容。
fn provider_has_configured_credential(
    provider: &ProviderConfig,
    env: Option<&HashMap<String, String>>,
) -> bool {
    if !provider.api_key.is_empty() {
        return match parse_env_placeholder(&provider.api_key) {
            Some(name) => env_truthy(name, env),
            None => true,
        };
    }
    let fallback = match provider.api {
        ProviderApi::AnthropicMessages => env_truthy("ANTHROPIC_API_KEY", env),
        ProviderApi::GoogleGenerativeAi => match env_value("GEMINI_API_KEY", env) {
            Some(value) => !value.is_empty(),
            None => env_truthy("GOOGLE_API_KEY", env),
        },
        ProviderApi::ChatCompletions | ProviderApi::Responses => env_truthy("OPENAI_API_KEY", env),
    };
    if fallback || is_local_endpoint(&provider.base_url).unwrap_or(false) {
        return true;
    }
    provider.headers.as_ref().is_some_and(|headers| {
        headers.iter().any(|(name, value)| {
            DOCTOR_CREDENTIAL_HEADER.is_match(name)
                && match parse_env_placeholder(value) {
                    Some(env_name) => env_truthy(env_name, env),
                    None => !value.is_empty(),
                }
        })
    })
}

/// 目标路径是否按绝对路径处理（对齐 Node `path.isAbsolute` 的 Windows 盘符/根斜杠语义）。
fn is_absolute_export_target(target: &str) -> bool {
    Path::new(target).is_absolute()
        || (cfg!(windows) && (target.starts_with('/') || target.starts_with('\\')))
}

/// 会话工作区根：优先会话 `workspace_root`，否则解析项目根（对齐 TS `workspaceRootOf`）。
fn session_workspace_root(session: &Session) -> PathBuf {
    let meta = session.meta();
    resolve_project_path(Path::new(
        meta.workspace_root
            .as_deref()
            .unwrap_or(meta.project_root.as_str()),
    ))
}

/// 会话可用的工作区根：优先多根配置，旧会话回退到主工作区根（缺省为项目根）。
fn session_workspace_roots(session: &Session) -> Vec<PathBuf> {
    let meta = session.meta();
    if let Some(roots) = &meta.roots {
        return roots.iter().map(PathBuf::from).collect();
    }
    let primary = meta
        .workspace_root
        .as_deref()
        .unwrap_or(meta.project_root.as_str());
    vec![resolve_project_path(Path::new(primary))]
}

/// 去重后的工作区根（主根在前，保留首次出现的词法绝对路径）。
fn unique_workspace_roots(primary: Option<&Path>, extra: Option<&[PathBuf]>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    let primary_roots = primary.map(Path::to_path_buf);
    let extra_roots = extra.into_iter().flatten().cloned();
    for root in primary_roots.into_iter().chain(extra_roots) {
        if seen.insert(normalize_project_root(&root)) {
            roots.push(resolve_project_path(&root));
        }
    }
    roots
}

/// 手动压缩结果统计；字段与原 `compactSession` 返回值一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactSessionResult {
    pub compacted: bool,
    pub covered: u64,
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub from_seq: u64,
    pub to_seq: u64,
    pub summary_chars: u64,
    pub degraded: bool,
}

/// 子代理运行进度；供宿主实时展示（不落盘）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentProgress {
    pub tool_call_id: String,
    pub steps: u64,
    pub total_tokens: u64,
    pub elapsed_ms: u64,
}

/// 子代理进度回调。
pub type RunSubagentProgressCallback = Arc<dyn Fn(SubagentProgress) + Send + Sync>;

/// 单次子代理运行的内部参数（对应 TS `#runSubagent` 的 context / runOptions / options）。
#[derive(Clone, Default)]
struct SubagentInvocation {
    /// 父会话工具调用 ID；同步 `task` 用于父子事件关联，后台任务缺省使用任务 ID。
    tool_call_id: Option<String>,
    /// 取消信号；父会话取消/后台任务停止时传递给子循环。
    signal: Option<CancellationToken>,
    /// 子代理是否隐藏真实工作区路径（`/review` 等一次性内部任务使用）。
    internal_workspace: bool,
    /// 父运行请求的进度回调；每 500ms 收到一次步数/token/耗时快照。
    on_subagent: Option<RunSubagentProgressCallback>,
    /// 后台子代理任务 ID；存在时由管理器负责父子事件并给 finished 事件附带状态。
    task_id: Option<String>,
    /// 后台管理器自行处理 `subagent.started` / `subagent.finished`，运行函数不重复落盘。
    defer_events: bool,
}

/// 只读审查子会话（`/review`）的用户指令前缀；逐字对齐 TS `REVIEW_INSTRUCTION`。
pub const REVIEW_INSTRUCTION: &str = "You are running a read-only review. Inspect the workspace with the read tools; make no edits and run no mutating commands. Report only defects you can tie to specific code: severity, file and line, the concrete failure, and the smallest fix. Do not report style preferences or speculative concerns. If the evidence is incomplete, say what is missing. Be concise.";

const DEFAULT_REVIEW_SCOPE: &str =
    "Review the current workspace for correctness, security, and maintainability issues.";

/// 一次只读审查的可选参数；字段对齐 TS `reviewSession` options。
#[derive(Clone, Default)]
pub struct ReviewSessionOptions {
    pub signal: Option<CancellationToken>,
    pub on_text: Option<LoopTextCallback>,
    pub on_retry: Option<LoopVoidCallback>,
    pub internal_workspace: bool,
}

/// 只读审查结束原因；序列化口径对齐 TS `"done" | "steps" | "aborted"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStopReason {
    Done,
    Steps,
    Aborted,
}

/// 只读审查结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewSessionResult {
    pub report: String,
    pub turns: u64,
    pub stop_reason: ReviewStopReason,
}

/// 一次会话运行的可选参数；字段对齐 TS `RunSessionOptions`。
#[derive(Clone, Default)]
pub struct RunSessionOptions {
    pub signal: Option<CancellationToken>,
    pub images: Vec<SessionImageInput>,
    pub replaces_input_seq: Option<u64>,
    pub on_input_committed: Option<LoopVoidCallback>,
    pub on_text: Option<LoopTextCallback>,
    pub on_warning: Option<ServiceWarningCallback>,
    pub on_reasoning: Option<LoopTextCallback>,
    pub on_retry: Option<LoopVoidCallback>,
    pub subagent: bool,
    pub internal_workspace: bool,
    pub on_subagent: Option<RunSubagentProgressCallback>,
    pub on_tool_output: Option<ToolOutputCallback>,
    pub on_input_consumed: Option<LoopInputConsumedCallback>,
}

/// 会话运行时：模型运行时与已接线的压缩器，供压缩与运行会话共用。
struct SessionRuntime {
    project_root: PathBuf,
    config: AppConfig,
    providers: ProvidersFile,
    active: ResolvedProvider,
    llm: LlmClient,
    request: ModelRequest,
    compactor: ContextCompactor,
}

/// 使用会话模型或辅助压缩模型生成摘要的摘要生成器。
struct LlmSummaryGenerator {
    llm: LlmClient,
    request: ModelRequest,
}

impl SummaryGenerator for LlmSummaryGenerator {
    fn summarize<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        signal: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>> {
        let llm = self.llm.clone();
        let request = self.request.clone();
        Box::pin(async move {
            let serialized = serde_json::to_string(messages).map_err(|error| error.to_string())?;
            let mut request = request;
            request.messages = vec![
                CanonicalMessage::System {
                    content: "Summarize the conversation as durable project context. Include decisions with rationale, completed work, pending tasks, open risks, and relevant file paths. Preserve exact identifiers and paths. Do not invent facts. Keep the summary under 200 words.".to_owned(),
                },
                CanonicalMessage::User {
                    content: UserContent::Text(serialized),
                },
            ];
            llm.complete(
                &request,
                CompleteOptions {
                    signal,
                    ..CompleteOptions::default()
                },
            )
            .await
            .map(|response| response.text)
            .map_err(|error| error.to_string())
        })
    }
}

fn approval_policy_from_mode(mode: ApprovalMode) -> ApprovalPolicy {
    match mode {
        ApprovalMode::Ask => ApprovalPolicy::Ask,
        ApprovalMode::Auto => ApprovalPolicy::Auto,
        ApprovalMode::Yolo => ApprovalPolicy::Yolo,
    }
}

/// 构造模型请求模板（不含消息）；字段口径对齐 TS `#modelRequest`。
fn approval_mode_from_policy(policy: ApprovalPolicy) -> ApprovalMode {
    match policy {
        ApprovalPolicy::Ask => ApprovalMode::Ask,
        ApprovalPolicy::Auto => ApprovalMode::Auto,
        ApprovalPolicy::Yolo => ApprovalMode::Yolo,
    }
}

/// 与 Node `Buffer.from(data, "base64")` 等价的宽松解码：跳过空白与非法字符，
/// `-`/`_` 等价 `+`/`/`，遇 `=` 停止，丢弃尾部不完整余位。
fn decode_base64_lenient(data: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len() / 4 * 3);
    let mut accumulator: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in data.as_bytes() {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        accumulator = (accumulator << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((accumulator >> bits) & 0xff) as u8);
        }
    }
    output
}

/// 校验图片预算与规范 Base64 后写入会话附件目录，返回事件与循环使用的图片引用。
async fn store_images_for_session(
    session_directory: &Path,
    images: &[SessionImageInput],
) -> Result<Vec<UserInputImage>, String> {
    if images.len() > MAX_IMAGES_PER_REQUEST {
        return Err(format!(
            "Too many images: {}; the maximum per message is {MAX_IMAGES_PER_REQUEST}",
            images.len()
        ));
    }
    let total_bytes: usize = images
        .iter()
        .map(|image| image_byte_length(&image.data))
        .sum();
    if total_bytes > MAX_IMAGE_BYTES_PER_REQUEST {
        return Err(format!(
            "Images total {}; the maximum per message is {}",
            format_image_bytes(total_bytes),
            format_image_bytes(MAX_IMAGE_BYTES_PER_REQUEST)
        ));
    }
    let mut decoded = Vec::with_capacity(images.len());
    for image in images {
        let bytes = decode_base64_lenient(&image.data);
        if encode_base64(&bytes) != image.data {
            return Err("Image data must use canonical Base64 encoding".to_owned());
        }
        decoded.push((image, bytes));
    }
    let store = AttachmentStore::new();
    let mut stored = Vec::with_capacity(decoded.len());
    for (image, bytes) in decoded {
        let attachment_id = Uuid::new_v4().simple().to_string();
        let byte_len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        store
            .put(session_directory, &attachment_id, &bytes)
            .await
            .map_err(|error| format!("Failed to store image attachment: {error}"))?;
        stored.push(UserInputImage {
            attachment_id,
            media_type: image.media_type,
            width: image.width,
            height: image.height,
            bytes: byte_len,
            source_url: image.source_url.clone(),
        });
    }
    Ok(stored)
}

/// 取规范消息中最后一条助手文本；不存在时为空串。
fn last_assistant_text(messages: &[CanonicalMessage]) -> String {
    for message in messages.iter().rev() {
        if let CanonicalMessage::Assistant { content, .. } = message {
            return content.clone();
        }
    }
    String::new()
}

fn model_request(
    active: &ResolvedProvider,
    config: &AppConfig,
    messages: Vec<CanonicalMessage>,
) -> ModelRequest {
    let proxy = match config.proxy_mode {
        ProxyMode::Manual => match config
            .http_proxy
            .as_deref()
            .filter(|proxy| !proxy.is_empty())
        {
            Some(proxy) => (Some(ProxyMode::Manual), Some(proxy.to_owned())),
            None => (Some(ProxyMode::Direct), None),
        },
        mode => (Some(mode), None),
    };
    ModelRequest {
        provider: active.name.clone(),
        model: active.model_id.clone(),
        api: active.api,
        base_url: active.base_url.clone(),
        proxy_mode: proxy.0,
        http_proxy: proxy.1,
        api_key: active.api_key.clone(),
        headers: request_client_headers(&active.headers, config.client_identity),
        timeout_ms: Some(active.timeout_ms),
        stream_idle_timeout_sec: Some(config.limits.stream_idle_timeout_sec.max(0.0).trunc() as u64),
        max_tokens: active.max_tokens,
        reasoning_effort: Some(config.reasoning_effort),
        messages,
        tools: None,
    }
}

/// MCP 工具名：`mcp__{server}__{tool}`，非 ASCII 字母数字下划线替换为 `_`。
fn mcp_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// 将 MCP 进度通知格式化为一行可读文本；无有效信息时返回 `None`。
fn format_mcp_progress(progress: &serde_json::Value) -> Option<String> {
    let message = progress
        .get("message")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty());
    let current = progress
        .get("progress")
        .and_then(serde_json::Value::as_f64)
        .map(|value| value.to_string());
    let total = progress
        .get("total")
        .and_then(serde_json::Value::as_f64)
        .map(|value| value.to_string());
    let counter = match (&current, &total) {
        (Some(current), Some(total)) => Some(format!("{current}/{total}")),
        (Some(current), None) => Some(current.clone()),
        _ => None,
    };
    match (message, counter) {
        (Some(message), Some(counter)) => Some(format!("[MCP progress {counter}] {message}\n")),
        (Some(message), None) => Some(format!("[MCP progress] {message}\n")),
        (None, Some(counter)) => Some(format!("[MCP progress {counter}]\n")),
        (None, None) => None,
    }
}

/// 远端 MCP 工具到本地 `Tool` 的适配器。
struct McpToolAdapter {
    name: String,
    description: String,
    parameters: serde_json::Map<String, serde_json::Value>,
    server: String,
    tool: String,
    manager: Arc<McpManager>,
}

impl Tool for McpToolAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> serde_json::Map<String, serde_json::Value> {
        self.parameters.clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Shell
    }

    fn risk(&self) -> Option<ToolRisk> {
        Some(ToolRisk {
            level: ToolRiskLevel::High,
            rule: "mcp-tool",
        })
    }

    fn execute<'a>(
        &'a self,
        arguments: serde_json::Map<String, serde_json::Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        let manager = Arc::clone(&self.manager);
        let server = self.server.clone();
        let tool = self.tool.clone();
        let write_output = context.write_output.clone();
        let signal = context.signal.clone();
        Box::pin(async move {
            let on_progress = write_output.map(|output| {
                Arc::new(move |progress: &serde_json::Value| {
                    let Some(text) = format_mcp_progress(progress) else {
                        return;
                    };
                    let output = output.clone();
                    tokio::spawn(async move {
                        output.write(text).await;
                    });
                }) as crate::mcp::client::ProgressCallback
            });
            let result = manager
                .call_tool(
                    &server,
                    &tool,
                    arguments,
                    McpRequestOptions {
                        signal,
                        timeout_ms: None,
                        on_progress,
                    },
                )
                .await;
            Ok(ToolResult {
                content: result.content,
                is_error: result.is_error,
                ..ToolResult::default()
            })
        })
    }
}

/// 将运行循环的工具调用转入 `ToolPipeline` 的执行器。
struct RunPipelineToolExecutor {
    pipeline: Arc<ToolPipeline>,
    tools: HashMap<String, Arc<dyn Tool>>,
}

impl LoopToolExecutor for RunPipelineToolExecutor {
    fn execute(
        &self,
        invocation: ToolInvocation,
        corr: String,
        signal: CancellationToken,
    ) -> ToolExecuteFuture {
        let pipeline = Arc::clone(&self.pipeline);
        let name = invocation.name;
        let arguments = serde_json::Value::Object(invocation.arguments);
        let call_id = invocation.id;
        Box::pin(async move {
            match pipeline
                .run(&name, arguments, &corr, Some(signal), Some(&call_id))
                .await
            {
                Ok(result) => Ok(ToolOutcome {
                    content: result.content,
                    is_error: result.is_error,
                    paused: result.paused,
                    images: result.stored_images,
                }),
                Err(error) => Ok(ToolOutcome {
                    content: error,
                    is_error: true,
                    paused: false,
                    images: Vec::new(),
                }),
            }
        })
    }

    fn is_concurrency_safe(&self, invocation: &ToolInvocation) -> bool {
        self.tools
            .get(&invocation.name)
            .is_some_and(|tool| tool.is_concurrency_safe(&invocation.arguments))
    }
}

/// 运行结束后将本次注册的循环与管线从服务注册表中移除；按指针相等避免误删接管后的新运行。
struct LoopRegistrationGuard<'a> {
    service: &'a SessionService,
    session_id: String,
    agent_loop: Arc<AgentLoop>,
    pipeline: Arc<ToolPipeline>,
}

impl Drop for LoopRegistrationGuard<'_> {
    fn drop(&mut self) {
        {
            let mut loops = lock_unpoisoned(&self.service.session_loops);
            if loops
                .get(&self.session_id)
                .is_some_and(|current| Arc::ptr_eq(current, &self.agent_loop))
            {
                loops.remove(&self.session_id);
            }
        }
        let mut pipelines = lock_unpoisoned(&self.service.session_pipelines);
        if pipelines
            .get(&self.session_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.pipeline))
        {
            pipelines.remove(&self.session_id);
        }
    }
}

struct RunPipelineInput<'a> {
    session: &'a Session,
    runtime: &'a SessionRuntime,
    workspace_root: &'a Path,
    roots: Vec<PathBuf>,
    tools: Vec<Arc<dyn Tool>>,
    overlay: PolicyOverlay,
    options: &'a RunSessionOptions,
}

type SessionApprovedScopes = Arc<StdMutex<HashSet<String>>>;
type SessionApprovedScopeMap = Arc<StdMutex<HashMap<String, SessionApprovedScopes>>>;

/// 单会话标题派生任务队列：一个 worker 按入队顺序串行消费，避免并发抢锁乱序。
struct TitleQueueState {
    running: bool,
    jobs: VecDeque<TitleJob>,
}

struct TitleJob {
    session: Session,
    text: String,
}

struct MemoryExtractionInput {
    session: Session,
    llm: LlmClient,
    request: ModelRequest,
    trusted: bool,
    enabled: bool,
    window_messages: u64,
    explicit: bool,
}

/// 记忆抽取在所有退出路径（含 panic 展开）删除项目活跃标记。
struct MemoryActiveGuard {
    active: Arc<StdMutex<HashSet<String>>>,
    project_root: String,
}

impl Drop for MemoryActiveGuard {
    fn drop(&mut self) {
        lock_unpoisoned(&self.active).remove(&self.project_root);
    }
}

const MEMORY_EXTRACTION_PROMPT: &str = "Extract durable memories from the conversation. Return only a JSON array of objects with title, type, summary, body. Types: user, feedback, project, reference. Skip secrets, raw commands, tool logs, and facts derivable from code. Return [] when nothing is worth keeping.";

static MEMORY_FENCE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^```(?:json)?\s*\n?|\n?```\s*$").expect("valid fence regex"));

/// 对齐 TS `/记住|remember/i` 的显式记忆触发判断。
fn memory_explicit_request(text: &str) -> bool {
    text.contains("记住") || text.to_ascii_lowercase().contains("remember")
}

/// Core 会话服务门面：持有 `SessionManager` 并提供会话访问/浏览、事件读取与租约协调。
///
/// 共享状态字段均为 `Arc` 包裹，克隆得到的是共享同一批状态与锁的轻量服务句柄；
/// 供 `task` 工具与后台子代理回调跨 await 持有。
#[derive(Clone)]
pub struct SessionService {
    sessions: SessionManager,
    snapshots: FileSnapshotStore,
    hooks: Arc<HookManager>,
    request_approval: Option<RequestApproval>,
    request_user_input: Option<RequestUserInput>,
    session_loops: Arc<StdMutex<HashMap<String, Arc<AgentLoop>>>>,
    session_pipelines: Arc<StdMutex<HashMap<String, Arc<ToolPipeline>>>>,
    lsp_managers: Arc<LspManagerRegistry>,
    leases: Arc<LeaseCoordinator>,
    management: Arc<ManagementCoordinator>,
    activity: Arc<SessionActivity>,
    overlays: Arc<StdMutex<OverlayState>>,
    approved_scopes: SessionApprovedScopeMap,
    background_tasks: Option<Arc<BackgroundTaskManager>>,
    subagent_tasks: Option<Arc<SubagentTaskManager>>,
    title_tasks: Arc<StdMutex<HashMap<String, TitleQueueState>>>,
    memory_active: Arc<StdMutex<HashSet<String>>>,
    memory_tasks: Arc<StdMutex<Vec<JoinHandle<()>>>>,
    home_dir: PathBuf,
    /// 诊断与供应商解析使用的注入环境；`None` 时读进程环境。
    env: Option<HashMap<String, String>>,
    loaded_configs: Arc<StdMutex<HashMap<PathBuf, Arc<LoadedConfig>>>>,
    /// 仅本次进程有效的正向工作区信任集合（归一化根路径）。
    session_trust: Arc<StdMutex<HashSet<PathBuf>>>,
    /// 全局配置写队列：串行化 `~/.moros/config.toml` 的读-改-写，避免并发丢更新。
    settings_writes: Arc<AsyncMutex<()>>,
    /// 用户级指令文件队列：串行化 `~/.moros/AGENTS.md` 的乐观锁保存，并让读取等待在途写入。
    user_instructions_write: Arc<AsyncMutex<()>>,
    /// 诊断告警回调；MCP 配置损坏等非致命问题经它上报。
    on_warning: Option<ServiceWarningCallback>,
    /// 按「主根 + 全部工作区根」缓存的项目 MCP 管理器。
    mcp_managers: Arc<StdMutex<HashMap<String, Arc<McpManager>>>>,
    /// 串行化 MCP 管理器的首次创建，避免并发 prepare 重复拉起子进程。
    mcp_prepare: Arc<AsyncMutex<()>>,
}

/// 构造默认后台 Shell 管理器：回调在保留会话租约的前提下追加 started/finished 事件，
/// 写入失败回滚 started 的租约引用，finished 始终释放引用；管理器回调持有清空
/// `background_tasks` / `subagent_tasks` 的克隆句柄，避免 Arc 环。
fn build_default_background_manager(
    service: SessionService,
    on_warning: Option<ServiceWarningCallback>,
) -> BackgroundTaskManager {
    let started_service = service.clone();
    let on_started = Arc::new(
        move |started: BackgroundTaskStarted| -> ToolFuture<'static, Result<(), String>> {
            let service = started_service.clone();
            Box::pin(async move {
                let session = service
                    .leases
                    .session(&started.session_id)
                    .filter(|_| !service.leases.is_failed(&started.session_id))
                    .ok_or_else(|| "Session lease is unavailable".to_owned())?;
                service
                    .leases
                    .retain_lease_use(&started.session_id)
                    .map_err(|_| "Session lease is unavailable".to_owned())?;
                let outcome = session
                    .append(NewEvent::new(Event::BackgroundTaskStarted {
                        payload: BackgroundTaskStartedPayload {
                            task_id: started.id.clone(),
                        },
                    }))
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string());
                if outcome.is_err() {
                    service.leases.release_lease_use(&started.session_id).await;
                }
                outcome
            })
        },
    );

    let finished_service = service;
    let on_finished = Arc::new(
        move |finished: BackgroundTaskFinished| -> ToolFuture<'static, Result<(), String>> {
            let service = finished_service.clone();
            Box::pin(async move {
                let outcome = async {
                    let session = service
                        .leases
                        .session(&finished.session_id)
                        .filter(|_| !service.leases.is_failed(&finished.session_id))
                        .ok_or_else(|| "Session lease heartbeat failed".to_owned())?;
                    let status = match finished.status {
                        crate::tools::builtins::BackgroundTaskStatus::Exited
                        | crate::tools::builtins::BackgroundTaskStatus::Running => {
                            crate::events::BackgroundTaskStatus::Exited
                        }
                        crate::tools::builtins::BackgroundTaskStatus::Stopped => {
                            crate::events::BackgroundTaskStatus::Stopped
                        }
                        crate::tools::builtins::BackgroundTaskStatus::Timeout => {
                            crate::events::BackgroundTaskStatus::Timeout
                        }
                    };
                    session
                        .append(NewEvent::new(Event::BackgroundTaskFinished {
                            payload: BackgroundTaskFinishedPayload {
                                task_id: finished.id.clone(),
                                status,
                                exit_code: finished.exit_code,
                            },
                        }))
                        .await
                        .map_err(|error| error.to_string())?;
                    if !lock_unpoisoned(&service.session_loops).contains_key(&finished.session_id) {
                        session
                            .events()
                            .flush_durable()
                            .await
                            .map_err(|error| error.to_string())?;
                    }
                    Ok(())
                }
                .await;
                service.leases.release_lease_use(&finished.session_id).await;
                outcome
            })
        },
    );

    let mut options = BackgroundTaskManagerOptions {
        now: None,
        on_started: Some(on_started),
        on_finished: Some(on_finished),
        on_warning: None,
    };
    if let Some(on_warning) = on_warning {
        options.on_warning = Some(Arc::new(move |message| on_warning(&message)));
    }
    BackgroundTaskManager::new(options)
}

/// 构造默认后台子代理管理器：运行、开始与结束回调共用同一服务句柄
/// （`subagent_tasks = None` 的克隆，避免 Arc 环），在保留父会话租约的前提下写父子事件。
fn build_default_subagent_manager(
    service: SessionService,
    on_warning: Option<ServiceWarningCallback>,
) -> SubagentTaskManager {
    let run_service = service.clone();
    let mut options = SubagentTaskManagerOptions::new(move |input| {
        let service = run_service.clone();
        Box::pin(async move {
            let parent = service
                .leases
                .session(&input.session_id)
                .filter(|_| !service.leases.is_failed(&input.session_id))
                .ok_or_else(|| "Session lease is unavailable".to_owned())?;
            let project_root = session_workspace_root(&parent);
            let log = input.log.clone();
            service
                .run_subagent(
                    &parent,
                    &project_root,
                    &input.task,
                    SubagentInvocation {
                        tool_call_id: None,
                        signal: Some(input.signal.clone()),
                        internal_workspace: false,
                        on_subagent: Some(Arc::new(move |progress: SubagentProgress| {
                            (log)(format!(
                                "steps={} tokens={} elapsed={}ms",
                                progress.steps, progress.total_tokens, progress.elapsed_ms
                            ));
                        })),
                        task_id: Some(input.id.clone()),
                        defer_events: true,
                    },
                )
                .await
        })
    });

    let started_service = service.clone();
    options = options.with_on_started(move |started: SubagentTaskStarted| {
        let service = started_service.clone();
        Box::pin(async move {
            let parent = service
                .leases
                .session(&started.session_id)
                .filter(|_| !service.leases.is_failed(&started.session_id))
                .ok_or_else(|| "Session lease is unavailable".to_owned())?;
            service
                .leases
                .retain_lease_use(&started.session_id)
                .map_err(|_| "Session lease is unavailable".to_owned())?;
            let outcome = parent
                .append(NewEvent::new(Event::SubagentStarted {
                    payload: SubagentStartedPayload {
                        tool_call_id: started.id.clone(),
                        task: truncate_utf16(&started.task, 2000),
                        task_id: Some(started.id.clone()),
                    },
                }))
                .await
                .map(|_| ())
                .map_err(|error| error.to_string());
            if outcome.is_err() {
                service.leases.release_lease_use(&started.session_id).await;
            }
            outcome
        })
    });

    let finished_service = service;
    options = options.with_on_finished(move |finished: SubagentTaskFinished| {
        let service = finished_service.clone();
        Box::pin(async move {
            let outcome = async {
                let parent = service
                    .leases
                    .session(&finished.session_id)
                    .filter(|_| !service.leases.is_failed(&finished.session_id))
                    .ok_or_else(|| "Session lease heartbeat failed".to_owned())?;
                let status = match finished.status {
                    SubagentTaskStatus::Exited => SubagentStatus::Exited,
                    SubagentTaskStatus::Stopped => SubagentStatus::Stopped,
                    SubagentTaskStatus::Error | SubagentTaskStatus::Running => {
                        SubagentStatus::Error
                    }
                };
                let ok = status == SubagentStatus::Exited && finished.result.ok;
                parent
                    .append(NewEvent::new(Event::SubagentFinished {
                        payload: SubagentFinishedPayload {
                            tool_call_id: finished.id.clone(),
                            steps: finished.result.steps,
                            total_tokens: finished.result.total_tokens,
                            duration_ms: finished.result.duration_ms,
                            ok,
                            paused: finished.result.paused,
                            preview: truncate_utf16(&finished.result.content, 500),
                            task_id: Some(finished.id.clone()),
                            status: Some(status),
                        },
                    }))
                    .await
                    .map_err(|error| error.to_string())?;
                if !lock_unpoisoned(&service.session_loops).contains_key(&finished.session_id) {
                    parent
                        .events()
                        .flush_durable()
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            }
            .await;
            service.leases.release_lease_use(&finished.session_id).await;
            outcome
        })
    });

    if let Some(on_warning) = on_warning {
        let warning = Arc::clone(&on_warning);
        options = options.with_on_warning(move |message| warning(&message));
    }
    SubagentTaskManager::new(options)
}

impl SessionService {
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self::with_manager(SessionManager::new(data_dir))
    }

    pub fn with_manager(sessions: SessionManager) -> Self {
        Self::with_options(sessions, SessionServiceOptions::default())
    }

    pub fn with_options(sessions: SessionManager, options: SessionServiceOptions) -> Self {
        let background_tasks = options.background_tasks.clone();
        let subagent_tasks = options.subagent_tasks.clone();
        let request_approval = options.request_approval.clone();
        let request_user_input = options.request_user_input.clone();
        let env = options.env.clone();
        let on_warning = options.on_warning.clone();
        let home_dir = resolve_home_dir(options.home_dir.as_deref(), sessions.root());
        let snapshots = FileSnapshotStore::with_options(
            sessions.root().join("snapshots"),
            SnapshotStoreOptions {
                now: None,
                on_recovery_warning: options.on_warning.clone(),
            },
        );
        let hook_on_warning = options.on_warning.clone().map(|callback| {
            Arc::new(move |message: String| callback(&message)) as HookWarningCallback
        });
        let trust_home = home_dir.clone();
        let session_trust: Arc<StdMutex<HashSet<PathBuf>>> =
            Arc::new(StdMutex::new(HashSet::new()));
        let trust_session = Arc::clone(&session_trust);
        let is_trusted: HookTrustChecker = Arc::new(move |project_root| {
            let home_dir = trust_home.clone();
            let trust_session = Arc::clone(&trust_session);
            Box::pin(async move {
                let project = resolve_project_path(&project_root);
                if lock_unpoisoned(&trust_session).contains(&normalize_project_root(&project)) {
                    return Ok(true);
                }
                if !requires_workspace_trust(&project).await {
                    return Ok(true);
                }
                let global = load_config(&ConfigLoaderOptions {
                    home_dir,
                    project_root: None,
                })
                .await
                .map_err(|error| error.to_string())?;
                let session_trusted = lock_unpoisoned(&trust_session).clone();
                Ok(
                    resolve_workspace_trust(&global.config, &project, Some(&session_trusted)).await
                        == Some(true),
                )
            }) as Pin<Box<dyn Future<Output = Result<bool, String>> + Send>>
        });
        let hooks = Arc::new(HookManager::new(HookManagerOptions {
            home_dir: home_dir.clone(),
            on_warning: hook_on_warning,
            env: options.env.clone(),
            is_trusted: Some(is_trusted),
        }));
        let mut lsp_managers = LspManagerRegistry::new(home_dir.clone());
        if let Some(env) = &env {
            lsp_managers = lsp_managers.with_env(env.clone());
        }
        if let Some(on_warning) = &on_warning {
            let on_warning = Arc::clone(on_warning);
            lsp_managers =
                lsp_managers.with_on_warning(move |message: String| on_warning(&message));
        }
        let mut service = Self {
            sessions,
            snapshots,
            hooks,
            request_approval,
            request_user_input,
            session_loops: Arc::new(StdMutex::new(HashMap::new())),
            session_pipelines: Arc::new(StdMutex::new(HashMap::new())),
            lsp_managers: Arc::new(lsp_managers),
            leases: Arc::new(LeaseCoordinator::new(options)),
            management: Arc::new(ManagementCoordinator::new()),
            activity: Arc::new(SessionActivity::new()),
            overlays: Arc::new(StdMutex::new(OverlayState::default())),
            approved_scopes: Arc::new(StdMutex::new(HashMap::new())),
            background_tasks,
            subagent_tasks,
            title_tasks: Arc::new(StdMutex::new(HashMap::new())),
            memory_active: Arc::new(StdMutex::new(HashSet::new())),
            memory_tasks: Arc::new(StdMutex::new(Vec::new())),
            home_dir,
            env,
            loaded_configs: Arc::new(StdMutex::new(HashMap::new())),
            session_trust,
            settings_writes: Arc::new(AsyncMutex::new(())),
            user_instructions_write: Arc::new(AsyncMutex::new(())),
            on_warning,
            mcp_managers: Arc::new(StdMutex::new(HashMap::new())),
            mcp_prepare: Arc::new(AsyncMutex::new(())),
        };
        if service.background_tasks.is_none() {
            service.background_tasks = Some(Arc::new(build_default_background_manager(
                service.callback_handle(),
                service.on_warning.clone(),
            )));
        }
        if service.subagent_tasks.is_none() {
            service.subagent_tasks = Some(Arc::new(build_default_subagent_manager(
                service.callback_handle(),
                service.on_warning.clone(),
            )));
        }
        service
    }

    /// 构造管理器回调使用的服务句柄：共享全部运行状态，但清空 `background_tasks`
    /// 与 `subagent_tasks` 字段，避免管理器回调与服务字段之间形成 `Arc` 循环引用。
    fn callback_handle(&self) -> Self {
        Self {
            sessions: self.sessions.clone(),
            snapshots: self.snapshots.clone(),
            hooks: Arc::clone(&self.hooks),
            request_approval: self.request_approval.clone(),
            request_user_input: self.request_user_input.clone(),
            session_loops: Arc::clone(&self.session_loops),
            session_pipelines: Arc::clone(&self.session_pipelines),
            lsp_managers: Arc::clone(&self.lsp_managers),
            leases: Arc::clone(&self.leases),
            management: Arc::clone(&self.management),
            activity: Arc::clone(&self.activity),
            overlays: Arc::clone(&self.overlays),
            approved_scopes: Arc::clone(&self.approved_scopes),
            background_tasks: None,
            subagent_tasks: None,
            title_tasks: Arc::clone(&self.title_tasks),
            memory_active: Arc::clone(&self.memory_active),
            memory_tasks: Arc::clone(&self.memory_tasks),
            home_dir: self.home_dir.clone(),
            env: self.env.clone(),
            loaded_configs: Arc::clone(&self.loaded_configs),
            session_trust: Arc::clone(&self.session_trust),
            settings_writes: Arc::clone(&self.settings_writes),
            user_instructions_write: Arc::clone(&self.user_instructions_write),
            on_warning: self.on_warning.clone(),
            mcp_managers: Arc::clone(&self.mcp_managers),
            mcp_prepare: Arc::clone(&self.mcp_prepare),
        }
    }

    pub fn manager(&self) -> &SessionManager {
        &self.sessions
    }

    /// 创建一个项目会话；项目根由 `SessionManager` 规范化。
    pub async fn create_session(
        &self,
        project_root: impl AsRef<Path>,
        options: CreateSessionOptions,
    ) -> Result<Session, SessionServiceError> {
        Ok(self.sessions.create(project_root, options).await?)
    }

    /// 接受完整会话 ID 或唯一前缀，加载并校验完整事件流；打开后从最近
    /// `llm.request` 折叠恢复会话级模型与推理强度覆盖（旧格式无 provider 即停）。
    pub async fn open_session(&self, session_spec: &str) -> Result<Session, SessionServiceError> {
        let id = self.sessions.resolve_id(session_spec).await?;
        let session = self.sessions.open(&id).await?;
        self.restore_session_runtime(&session).await?;
        Ok(session)
    }

    /// 解析会话当前运行时：合并模型/推理强度/审批覆盖，解析激活供应商并接线摘要压缩器。
    async fn resolve_runtime(
        &self,
        session: &Session,
        signal: Option<&CancellationToken>,
    ) -> Result<SessionRuntime, SessionServiceError> {
        let project_root = resolve_project_path(Path::new(&session.meta().project_root));
        let loaded = self.load_config_for_project(Some(&project_root)).await?;
        let session_id = session.meta().id.clone();
        let (model, effort, approval) = {
            let mut overlays = lock_unpoisoned(&self.overlays);
            let selected = overlays.models.get(&session_id).cloned();
            let model = selected
                .as_ref()
                .filter(|model| is_registered_model(&loaded, &model.provider, &model.model))
                .cloned();
            let invalid = selected.is_some() && model.is_none();
            if invalid {
                overlays.models.remove(&session_id);
                overlays.efforts.remove(&session_id);
            }
            let effort = if invalid {
                None
            } else {
                overlays.efforts.get(&session_id).copied()
            };
            let approval = overlays.approvals.get(&session_id).copied();
            (model, effort, approval)
        };
        let mut config = loaded.config.clone();
        if let Some(model) = model {
            config.provider = Some(model.provider);
            config.model = Some(model.model);
        }
        if let Some(effort) = effort {
            config.reasoning_effort = effort;
        }
        if let Some(approval) = approval {
            config.approval = approval_policy_from_mode(approval);
        }
        let options = ProviderResolutionOptions {
            env: self.env.as_ref(),
            cancel: signal,
        };
        let active = resolve_active_provider(&config, &loaded.providers, &options)
            .await?
            .ok_or_else(|| {
                SessionServiceError::Runtime(
                    "No active provider and model are configured".to_owned(),
                )
            })?;
        if active.context_window == 0 {
            return Err(SessionServiceError::Runtime(format!(
                "Model {}/{} must define a positive contextWindow",
                active.name, active.model_id
            )));
        }
        let llm = LlmClient::new(LlmClientOptions {
            env: self.env.clone(),
            retry: RetryLimits {
                max_retries: Some(u32::try_from(config.retry.max_retries).unwrap_or(u32::MAX)),
                max_delay_ms: Some(config.retry.max_delay_ms),
            },
            ..LlmClientOptions::default()
        });
        let request = model_request(&active, &config, Vec::new());
        let mut summary_request = request.clone();
        if let Some(raw) = config
            .compact_model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let parsed = parse_model_ref(raw, |name| loaded.providers.providers.contains_key(name));
            if !parsed.model.is_empty() {
                let provider = parsed.provider.unwrap_or(active.name.as_str()).to_owned();
                let mut aux_config = config.clone();
                aux_config.provider = Some(provider.clone());
                aux_config.model = Some(parsed.model.to_owned());
                let aux_options = ProviderResolutionOptions {
                    env: self.env.as_ref(),
                    cancel: None,
                };
                match resolve_active_provider(&aux_config, &loaded.providers, &aux_options).await {
                    Ok(Some(aux)) => {
                        summary_request = model_request(&aux, &config, Vec::new());
                    }
                    Ok(None) => {
                        if let Some(on_warning) = &self.on_warning {
                            on_warning(&format!(
                                "Compaction model is unavailable: {provider}/{}",
                                parsed.model
                            ));
                        }
                    }
                    Err(error) => {
                        if let Some(on_warning) = &self.on_warning {
                            on_warning(&format!("Compaction model is unavailable: {error}"));
                        }
                    }
                }
            }
        }
        let store = session.events().clone();
        let sink = Arc::new(move |event: Event| -> CompactionEventFuture<'static> {
            let store = store.clone();
            Box::pin(async move {
                store
                    .append(NewEvent::new(event))
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })
        }) as Arc<dyn CompactionEventSink>;
        let compactor = ContextCompactor::new(
            CompactionOptions::from(&config.compaction),
            Arc::new(LlmSummaryGenerator {
                llm: llm.clone(),
                request: summary_request,
            }),
            sink,
        );
        Ok(SessionRuntime {
            project_root,
            providers: loaded.providers.clone(),
            config,
            active,
            llm,
            request,
            compactor,
        })
    }

    /// 手动压缩当前会话有效历史：与普通运行互斥，强制触发一次摘要压缩并返回统计。
    pub async fn compact_session(
        &self,
        session: &mut Session,
        signal: Option<CancellationToken>,
    ) -> Result<CompactSessionResult, SessionServiceError> {
        self.with_session_run(session, async |current| {
            let runtime = self.resolve_runtime(current, signal.as_ref()).await?;
            let directory = current.directory().to_path_buf();
            let load_image: LoadImageFn = Arc::new(move |image: &UserInputImage| {
                let directory = directory.clone();
                let attachment_id = image.attachment_id.clone();
                Box::pin(async move {
                    let bytes = AttachmentStore::new()
                        .get(&directory, &attachment_id)
                        .await
                        .map_err(|error| error.to_string())?;
                    Ok(encode_base64(&bytes))
                }) as LoadImageFuture
            });
            let events = self.read_conversation_events(current).await?;
            let replayed = replay_messages(&events, Some(&load_image))
                .await
                .map_err(SessionServiceError::Runtime)?;
            let result = runtime
                .compactor
                .compact(
                    &replayed.messages,
                    runtime.active.context_window,
                    signal.clone(),
                    &replayed.seqs,
                    true,
                )
                .await
                .map_err(SessionServiceError::Runtime)?;
            Ok(CompactSessionResult {
                compacted: result.compacted,
                covered: result.covered.unwrap_or(0),
                tokens_before: result.tokens_before.unwrap_or(0),
                tokens_after: result.tokens_after.unwrap_or(0),
                from_seq: result.from_seq.unwrap_or(0),
                to_seq: result.to_seq.unwrap_or(0),
                summary_chars: result.summary_chars.unwrap_or(0),
                degraded: result.degraded,
            })
        })
        .await
    }

    /// 将运行中输入投递到会话的活动循环；会话没有可接收的循环时返回 `false`。
    ///
    /// 只做注册表路由，准入判定（是否正在接收、是否已取消、是否达到最大回合数）
    /// 与输入缓存由 [`AgentLoop::enqueue_input`] 统一负责。
    pub fn enqueue_session_input(&self, session_id: &str, input: AgentLoopInput) -> bool {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned();
        agent_loop.is_some_and(|agent_loop| agent_loop.enqueue_input(input))
    }

    /// 请求活动会话的循环在当前模型或工具步骤结束后暂停。
    ///
    /// 会话没有活动循环或当前策略关闭断点时返回 [`SessionServiceError::SessionControl`]；
    /// 暂停在下一个检查点生效并写入 `breakpoint.paused`。
    pub fn pause_session(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::SessionControl(format!(
                    "Session {session_id} has no active loop"
                ))
            })?;
        if !agent_loop.pause() {
            return Err(SessionServiceError::SessionControl(
                "Breakpoints are disabled by the active policy".to_owned(),
            ));
        }
        Ok(())
    }

    /// 恢复活动会话被暂停的循环，使其从检查点继续执行。
    ///
    /// 会话没有活动循环或当前策略关闭断点时返回 [`SessionServiceError::SessionControl`]；
    /// 循环被唤醒后在检查点写入 `breakpoint.resumed` 并继续下一模型请求。
    pub fn resume_session(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::SessionControl(format!(
                    "Session {session_id} has no active loop"
                ))
            })?;
        if !agent_loop.resume() {
            return Err(SessionServiceError::SessionControl(
                "Breakpoints are disabled by the active policy".to_owned(),
            ));
        }
        Ok(())
    }

    /// 中止活动会话当前执行；`None` 归一为外部中止。
    ///
    /// 会话没有活动循环时返回 [`SessionServiceError::SessionControl`]；中止不受断点策略限制，
    /// 模型请求、工具执行与暂停等待都由循环统一取消并写入 `run.aborted`。
    pub fn abort_session(
        &self,
        session_id: &str,
        reason: Option<AbortReason>,
    ) -> Result<(), SessionServiceError> {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::SessionControl(format!(
                    "Session {session_id} has no active loop"
                ))
            })?;
        agent_loop.abort(reason);
        Ok(())
    }

    /// 运行一次子代理临时会话并汇总结果（对应 TS `#runSubagent`）。
    ///
    /// 创建 `Creator` 模式且标题为 `Subagent task` 的一次性子会话；子会话不装配
    /// `task`、后台子代理、记忆、MCP 与 `ask_user` 工具。非 `defer_events` 时向父会话写
    /// `subagent.started` / `subagent.finished`；无论成功失败取消都关闭事件流并删除临时会话。
    fn run_subagent<'a>(
        &'a self,
        parent: &'a Session,
        project_root: &'a Path,
        task: &'a str,
        invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<SubagentRunResult, String>> + Send + 'a>> {
        Box::pin(async move {
            let inherited_roots = {
                let meta = parent.meta();
                if meta.workspace_root.is_none() {
                    meta.roots
                        .as_ref()
                        .map(|roots| roots.iter().map(PathBuf::from).collect::<Vec<_>>())
                } else {
                    None
                }
            };
            let mut child = self
                .create_session(
                    project_root,
                    CreateSessionOptions {
                        mode: Some(Mode::Creator),
                        title: Some("Subagent task".to_owned()),
                        roots: inherited_roots,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|error| error.to_string())?;
            let child_id = child.meta().id.clone();
            let tool_call_id = invocation
                .task_id
                .clone()
                .or_else(|| invocation.tool_call_id.clone())
                .unwrap_or_else(|| "task".to_owned());
            let started_at = Instant::now();
            if !invocation.defer_events {
                self.append_subagent_event(
                    parent,
                    Event::SubagentStarted {
                        payload: SubagentStartedPayload {
                            tool_call_id: tool_call_id.clone(),
                            task: truncate_utf16(task, 2000),
                            task_id: invocation.task_id.clone(),
                        },
                    },
                )
                .await;
            }

            let steps = Arc::new(AtomicU64::new(0));
            let total_tokens = Arc::new(AtomicU64::new(0));
            let subscription = {
                let steps = Arc::clone(&steps);
                let total_tokens = Arc::clone(&total_tokens);
                child.events().subscribe(move |record| {
                    if let Event::LlmResponse { payload } = &record.event {
                        steps.fetch_add(1, Ordering::Relaxed);
                        let tokens = payload
                            .usage
                            .input_tokens
                            .saturating_add(payload.usage.output_tokens);
                        total_tokens.fetch_add(tokens, Ordering::Relaxed);
                    }
                })
            };
            let stop_progress = CancellationToken::new();
            let progress_handle = invocation.on_subagent.clone().map(|on_subagent| {
                let stop = stop_progress.clone();
                let steps = Arc::clone(&steps);
                let total_tokens = Arc::clone(&total_tokens);
                let tool_call_id = tool_call_id.clone();
                tokio::spawn(async move {
                    let mut interval = tokio::time::interval_at(
                        tokio::time::Instant::now() + Duration::from_millis(500),
                        Duration::from_millis(500),
                    );
                    loop {
                        tokio::select! {
                            _ = stop.cancelled() => break,
                            _ = interval.tick() => on_subagent(SubagentProgress {
                                tool_call_id: tool_call_id.clone(),
                                steps: steps.load(Ordering::Relaxed),
                                total_tokens: total_tokens.load(Ordering::Relaxed),
                                elapsed_ms: u64::try_from(started_at.elapsed().as_millis())
                                    .unwrap_or(u64::MAX),
                            }),
                        }
                    }
                })
            });

            let child_outcome = self
                .run_session(
                    &mut child,
                    task,
                    RunSessionOptions {
                        signal: invocation.signal.clone(),
                        subagent: true,
                        internal_workspace: invocation.internal_workspace,
                        ..Default::default()
                    },
                )
                .await;
            stop_progress.cancel();
            if let Some(handle) = progress_handle {
                let _ = handle.await;
            }
            drop(subscription);

            let duration_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
            let steps = steps.load(Ordering::Relaxed);
            let total_tokens = total_tokens.load(Ordering::Relaxed);
            let result = match child_outcome {
                Ok(result) => {
                    let final_text = last_assistant_text(&result.messages);
                    let aborted = invocation
                        .signal
                        .as_ref()
                        .is_some_and(CancellationToken::is_cancelled);
                    let failure = result.error.clone();
                    let failed = failure.is_some();
                    let (body, is_error) = if let Some(error) = &failure {
                        (format!("Subagent failed: {error}"), true)
                    } else if aborted && final_text.is_empty() {
                        (
                            "Subagent was cancelled before producing a result.".to_owned(),
                            true,
                        )
                    } else if !final_text.is_empty() {
                        (final_text.clone(), false)
                    } else {
                        (
                            "The subagent finished without a final answer.".to_owned(),
                            false,
                        )
                    };
                    let elapsed_seconds = duration_ms as f64 / 1000.0;
                    let content = format!(
                        "[subagent] steps: {steps} · tokens: {total_tokens} · {elapsed_seconds}s\n\n{body}"
                    );
                    let ok = !aborted && !failed;
                    if !invocation.defer_events {
                        let status = invocation.task_id.as_ref().map(|_| {
                            if aborted {
                                SubagentStatus::Stopped
                            } else if failed {
                                SubagentStatus::Error
                            } else {
                                SubagentStatus::Exited
                            }
                        });
                        self.append_subagent_event(
                            parent,
                            Event::SubagentFinished {
                                payload: SubagentFinishedPayload {
                                    tool_call_id: tool_call_id.clone(),
                                    steps,
                                    total_tokens,
                                    duration_ms,
                                    ok,
                                    paused: result.paused,
                                    preview: truncate_utf16(&final_text, 500),
                                    task_id: invocation.task_id.clone(),
                                    status,
                                },
                            },
                        )
                        .await;
                    }
                    SubagentRunResult {
                        content,
                        is_error,
                        changed_paths: Vec::new(),
                        paused: result.paused,
                        images: Vec::new(),
                        steps,
                        total_tokens,
                        duration_ms,
                        ok,
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    if !invocation.defer_events {
                        let status = invocation.task_id.as_ref().map(|_| SubagentStatus::Error);
                        self.append_subagent_event(
                            parent,
                            Event::SubagentFinished {
                                payload: SubagentFinishedPayload {
                                    tool_call_id: tool_call_id.clone(),
                                    steps: 0,
                                    total_tokens: 0,
                                    duration_ms,
                                    ok: false,
                                    paused: false,
                                    preview: truncate_utf16(&message, 500),
                                    task_id: invocation.task_id.clone(),
                                    status,
                                },
                            },
                        )
                        .await;
                    }
                    SubagentRunResult {
                        content: format!("Subagent failed: {message}"),
                        is_error: true,
                        changed_paths: Vec::new(),
                        paused: false,
                        images: Vec::new(),
                        steps: 0,
                        total_tokens: 0,
                        duration_ms,
                        ok: false,
                    }
                }
            };

            self.forget_approved_scopes(&child_id);
            child.events().close().await;
            let _ = self.sessions.delete(&child_id).await;
            Ok(result)
        })
    }

    async fn append_subagent_event(&self, parent: &Session, event: Event) {
        if let Err(error) = parent.append(NewEvent::new(event)).await
            && let Some(on_warning) = &self.on_warning
        {
            on_warning(&format!("Subagent event write failed: {error}"));
        }
    }

    /// 只读审查：在一次性标准模式会话里运行审查指令，完成后删除该会话。
    ///
    /// 空 `prompt` 使用默认审查范围；成功返回最后一条助手报告、回合数与结束原因。
    /// 运行错误优先返回；未中止但报告为空时报 `The review produced no report`；
    /// 调用方取消优先映射 [`ReviewStopReason::Aborted`]，其次 `paused` 映射
    /// [`ReviewStopReason::Steps`]，否则 [`ReviewStopReason::Done`]。
    pub async fn review_session(
        &self,
        project_root: impl AsRef<Path>,
        prompt: &str,
        options: ReviewSessionOptions,
    ) -> Result<ReviewSessionResult, SessionServiceError> {
        let mut session = self
            .create_session(
                project_root,
                CreateSessionOptions {
                    mode: Some(Mode::Standard),
                    title: Some("Code review".to_owned()),
                    ..Default::default()
                },
            )
            .await?;
        let session_id = session.meta().id.clone();
        let outcome = async {
            let trimmed = prompt.trim();
            let scope = if trimmed.is_empty() {
                DEFAULT_REVIEW_SCOPE
            } else {
                trimmed
            };
            let instruction = format!("{REVIEW_INSTRUCTION}\n\nReview scope:\n{scope}");
            let signal = options.signal.clone();
            let result = self
                .run_session_internal(
                    &mut session,
                    &instruction,
                    RunSessionOptions {
                        signal: signal.clone(),
                        on_text: options.on_text,
                        on_retry: options.on_retry,
                        internal_workspace: options.internal_workspace,
                        ..Default::default()
                    },
                    false,
                )
                .await?;
            let report = last_assistant_text(&result.messages);
            if let Some(error) = result.error {
                return Err(SessionServiceError::Runtime(error));
            }
            let aborted = signal.as_ref().is_some_and(CancellationToken::is_cancelled);
            if !aborted && report.trim().is_empty() {
                return Err(SessionServiceError::Runtime(
                    "The review produced no report".to_owned(),
                ));
            }
            let stop_reason = if aborted {
                ReviewStopReason::Aborted
            } else if result.paused {
                ReviewStopReason::Steps
            } else {
                ReviewStopReason::Done
            };
            Ok(ReviewSessionResult {
                report,
                turns: result.turns,
                stop_reason,
            })
        }
        .await;
        self.forget_approved_scopes(&session_id);
        session.events().close().await;
        let _ = self.sessions.delete(&session_id).await;
        outcome
    }

    /// 运行一次会话：执行用户提示钩子、解析运行时、装配工具/管线/系统提示并驱动主循环。
    ///
    /// 与手动压缩和管理写操作互斥；同会话已有活动循环时返回错误。运行期间可通过
    /// `options.signal` 取消；结束后清理循环/管线注册表并刷盘事件。
    pub async fn run_session(
        &self,
        session: &mut Session,
        text: &str,
        options: RunSessionOptions,
    ) -> Result<LoopResult, SessionServiceError> {
        self.run_session_internal(session, text, options, true)
            .await
    }

    async fn run_session_internal(
        &self,
        session: &mut Session,
        text: &str,
        options: RunSessionOptions,
        background_enabled: bool,
    ) -> Result<LoopResult, SessionServiceError> {
        if options.replaces_input_seq.is_some()
            && options
                .signal
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(SessionServiceError::Runtime("Operation aborted".to_owned()));
        }
        self.with_session_run(session, async |current| {
            self.run_session_with_hooks(current, text, options, background_enabled)
                .await
        })
        .await
    }

    async fn run_session_with_hooks(
        &self,
        session: &mut Session,
        text: &str,
        options: RunSessionOptions,
        background_enabled: bool,
    ) -> Result<LoopResult, SessionServiceError> {
        let meta = session.meta().clone();
        let prompt_hook = self
            .run_hooks(
                HookEventName::UserPromptSubmit,
                HookTriggerInput {
                    session_id: meta.id.clone(),
                    project_root: PathBuf::from(&meta.project_root),
                    cwd: std::env::current_dir().ok(),
                    timestamp: None,
                    prompt: Some(text.to_owned()),
                    tool: None,
                    tool_input: None,
                    tool_result: None,
                    is_error: None,
                    reason: None,
                    final_text: None,
                },
                options.signal.clone(),
            )
            .await;
        if prompt_hook.denied {
            return Err(SessionServiceError::Runtime(
                prompt_hook
                    .reason
                    .unwrap_or_else(|| "Prompt blocked by UserPromptSubmit hook".to_owned()),
            ));
        }
        let hook_context = (!prompt_hook.additional_context.is_empty())
            .then(|| prompt_hook.additional_context.clone());
        let result = self
            .run_session_unlocked(
                session,
                text,
                options.clone(),
                hook_context,
                background_enabled,
            )
            .await?;
        let stop_hook = self
            .run_hooks(
                HookEventName::Stop,
                HookTriggerInput {
                    session_id: meta.id.clone(),
                    project_root: PathBuf::from(&meta.project_root),
                    cwd: std::env::current_dir().ok(),
                    timestamp: None,
                    prompt: None,
                    tool: None,
                    tool_input: None,
                    tool_result: None,
                    is_error: None,
                    reason: None,
                    final_text: Some(last_assistant_text(&result.messages)),
                },
                options.signal.clone(),
            )
            .await;
        if stop_hook.denied
            && let Some(on_warning) = options.on_warning.as_ref().or(self.on_warning.as_ref())
        {
            on_warning(
                &stop_hook
                    .reason
                    .unwrap_or_else(|| "Stop hook blocked completion".to_owned()),
            );
        }
        Ok(result)
    }

    /// 将一次标题派生任务追加到会话 FIFO 队列；首个任务启动单 worker 串行消费。
    fn schedule_derived_title(&self, session: Session, text: String) {
        if self.leases.is_disposed() {
            return;
        }
        let session_id = session.meta().id.clone();
        let spawn = {
            let mut queues = lock_unpoisoned(&self.title_tasks);
            if self.leases.is_disposed() {
                return;
            }
            let queue = queues
                .entry(session_id.clone())
                .or_insert_with(|| TitleQueueState {
                    running: false,
                    jobs: VecDeque::new(),
                });
            queue.jobs.push_back(TitleJob { session, text });
            if queue.running {
                false
            } else {
                queue.running = true;
                true
            }
        };
        if spawn {
            let service = self.clone();
            tokio::spawn(async move {
                service.run_title_queue(&session_id).await;
            });
        }
    }

    async fn run_title_queue(&self, session_id: &str) {
        loop {
            let job = {
                let mut queues = lock_unpoisoned(&self.title_tasks);
                if self.leases.is_disposed() {
                    queues.remove(session_id);
                    return;
                }
                let Some(queue) = queues.get_mut(session_id) else {
                    return;
                };
                match queue.jobs.pop_front() {
                    Some(job) => Some(job),
                    None => {
                        queues.remove(session_id);
                        None
                    }
                }
            };
            let Some(job) = job else {
                return;
            };
            let session = job.session;
            if let Err(error) = self.run_derived_title(&session, &job.text).await
                && let Some(on_warning) = &self.on_warning
            {
                on_warning(&format!("Session title derivation failed: {error}"));
            }
        }
    }

    async fn run_derived_title(
        &self,
        session: &Session,
        text: &str,
    ) -> Result<(), SessionServiceError> {
        if !self.sessions.is_auto_titleable(session).await {
            return Ok(());
        }
        let title = resolve_session_title(DEFAULT_SESSION_TITLE, Some(text));
        if self.leases.is_disposed() {
            return Ok(());
        }
        let mut handle = session.clone();
        let result = self
            .with_session_lease(&mut handle, false, async |current| {
                if !self.sessions.is_auto_titleable(current).await {
                    return Ok(());
                }
                self.sessions.rename(current, &title).await?;
                Ok(())
            })
            .await;
        if result.is_err() && self.leases.is_disposed() {
            return Ok(());
        }
        result
    }

    /// 调度一次非阻塞记忆抽取；按项目根去重并在 `memory_tasks` 中登记，dispose 时统一等待。
    fn schedule_memory_extraction(&self, input: MemoryExtractionInput) {
        if !input.enabled || !input.trusted {
            return;
        }
        let project_root = resolve_project_path(Path::new(&input.session.meta().project_root))
            .to_string_lossy()
            .into_owned();
        let mut tasks = lock_unpoisoned(&self.memory_tasks);
        if self.leases.is_disposed() {
            return;
        }
        {
            let mut active = lock_unpoisoned(&self.memory_active);
            if !active.insert(project_root.clone()) {
                return;
            }
        }
        tasks.retain(|handle| !handle.is_finished());
        let service = self.clone();
        let handle = tokio::spawn(async move {
            let _guard = MemoryActiveGuard {
                active: Arc::clone(&service.memory_active),
                project_root: project_root.clone(),
            };
            if let Err(error) = service
                .extract_memory(
                    &input.session,
                    &input.llm,
                    &input.request,
                    &project_root,
                    input.window_messages,
                    input.explicit,
                )
                .await
                && let Some(on_warning) = &service.on_warning
            {
                on_warning(&format!("Memory extraction failed: {error}"));
            }
        });
        tasks.push(handle);
    }

    async fn wait_memory_tasks(&self) {
        loop {
            let handles = {
                let mut tasks = lock_unpoisoned(&self.memory_tasks);
                std::mem::take(&mut *tasks)
            };
            if handles.is_empty() {
                return;
            }
            for handle in handles {
                let _ = handle.await;
            }
        }
    }

    async fn extract_memory(
        &self,
        session: &Session,
        llm: &LlmClient,
        request: &ModelRequest,
        project_root: &str,
        window_messages: u64,
        explicit: bool,
    ) -> Result<(), String> {
        let store = FileMemoryStore::new(self.home_dir.clone());
        let events = session
            .events()
            .load()
            .await
            .map_err(|error| error.to_string())?;
        let current_last = events.last().map(|record| record.seq).unwrap_or(0);
        let last_seq = store.get_last_seq(project_root).await?;
        if last_seq == 0 && !explicit {
            store.set_last_seq(project_root, current_last).await?;
            return Ok(());
        }
        let window: Vec<&EventRecord> = events
            .iter()
            .filter(|record| record.seq > last_seq)
            .collect();
        let user_count = window
            .iter()
            .filter(|record| matches!(record.event, Event::UserInput { .. }))
            .count();
        if !explicit && (user_count as u64) < window_messages {
            return Ok(());
        }
        let recent_start = window.len().saturating_sub(40);
        let mut lines = Vec::new();
        for record in &window[recent_start..] {
            match &record.event {
                Event::UserInput { payload } => lines.push(format!("User: {}", payload.text)),
                Event::LlmResponse { payload } => {
                    lines.push(format!("Assistant: {}", truncate_utf16(&payload.text, 500)));
                }
                _ => {}
            }
        }
        let transcript = lines.join("\n");
        if transcript.is_empty() {
            return Ok(());
        }

        let mut memory_request = request.clone();
        memory_request.max_tokens = 1024;
        memory_request.reasoning_effort = Some(ReasoningEffort::Off);
        memory_request.tools = None;
        memory_request.messages = vec![
            CanonicalMessage::System {
                content: MEMORY_EXTRACTION_PROMPT.to_owned(),
            },
            CanonicalMessage::User {
                content: UserContent::Text(transcript),
            },
        ];
        let response = llm
            .complete(&memory_request, CompleteOptions::default())
            .await
            .map_err(|error| error.to_string())?;
        let stripped = MEMORY_FENCE_RE.replace_all(&response.text, "");
        let raw = stripped.trim();
        let parsed: JsonValue = if raw.is_empty() {
            json!([])
        } else {
            serde_json::from_str(raw).map_err(|error| error.to_string())?
        };
        let Some(items) = parsed.as_array() else {
            return Ok(());
        };
        let mut existing = store.list(project_root).await?;
        for item in items.iter().take(8) {
            let Some(object) = item.as_object() else {
                continue;
            };
            let Some(title_raw) = object.get("title").and_then(JsonValue::as_str) else {
                continue;
            };
            let Some(summary_raw) = object.get("summary").and_then(JsonValue::as_str) else {
                continue;
            };
            let Some(body_raw) = object.get("body").and_then(JsonValue::as_str) else {
                continue;
            };
            let title = truncate_utf16(title_raw, 120);
            let summary = truncate_utf16(summary_raw, 240);
            let body = truncate_utf16(body_raw, 8192);
            if title.is_empty() || summary.is_empty() || body.is_empty() {
                continue;
            }
            let memory_type = object
                .get("type")
                .and_then(JsonValue::as_str)
                .and_then(MemoryType::from_name)
                .unwrap_or(MemoryType::Project);
            if let Some(index) = existing.iter().position(|entry| entry.title == title) {
                let updated = store
                    .update(
                        project_root,
                        &existing[index].id,
                        MemoryUpdateInput {
                            memory_type: Some(memory_type),
                            title: None,
                            summary: Some(summary),
                            body: Some(body),
                            related: None,
                        },
                    )
                    .await?;
                existing[index] = updated;
            } else {
                let written = store
                    .write(
                        project_root,
                        MemoryWriteInput {
                            id: None,
                            memory_type,
                            title,
                            summary,
                            body,
                            related: None,
                        },
                    )
                    .await?;
                existing.push(written);
            }
        }
        store.set_last_seq(project_root, current_last).await?;
        Ok(())
    }

    async fn run_session_unlocked(
        &self,
        session: &Session,
        text: &str,
        options: RunSessionOptions,
        hook_context: Option<String>,
        background_enabled: bool,
    ) -> Result<LoopResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if lock_unpoisoned(&self.session_loops).contains_key(&session_id) {
            return Err(SessionServiceError::Runtime(
                "Agent loop is already running".to_owned(),
            ));
        }
        let signal = options.signal.clone();
        let runtime = self.resolve_runtime(session, signal.as_ref()).await?;
        let project_root = runtime.project_root.clone();
        let config = runtime.config.clone();
        let meta = session.meta().clone();
        let workspace_root = meta
            .workspace_root
            .as_deref()
            .map(|root| resolve_project_path(Path::new(root)))
            .unwrap_or_else(|| project_root.clone());
        let session_roots = session_workspace_roots(session);
        let normalized_project = normalize_project_root(&project_root);
        let normalized_workspace = normalize_project_root(&workspace_root);
        let extra_roots: Vec<PathBuf> = unique_workspace_roots(None, Some(&session_roots))
            .into_iter()
            .filter(|root| {
                let normalized = normalize_project_root(root);
                normalized != normalized_project && normalized != normalized_workspace
            })
            .collect();
        let instruction_roots = unique_workspace_roots(Some(&project_root), Some(&extra_roots));
        let workspace_directories =
            unique_workspace_roots(Some(&workspace_root), Some(&extra_roots));
        let pipeline_roots = normalize_workspace_roots(&workspace_root, Some(&session_roots))
            .map_err(|error| SessionServiceError::Runtime(error.to_string()))?;
        if !options.images.is_empty() && !runtime.active.input.contains(&ModelInputType::Image) {
            return Err(SessionServiceError::Runtime(format!(
                "Model {}/{} does not accept image input",
                runtime.active.name, runtime.active.model_id
            )));
        }
        let image_attachments = store_images_for_session(session.directory(), &options.images)
            .await
            .map_err(SessionServiceError::Runtime)?;
        let plan = self.is_session_plan(session);
        let spec = self.get_active_spec(session);
        let overlay = if spec.is_some() {
            PolicyOverlay::Spec
        } else if plan {
            PolicyOverlay::Plan
        } else {
            PolicyOverlay::None
        };
        let skills = self
            .list_skills(Some(&project_root), Some(&instruction_roots))
            .await?;
        let mut mcp_tools: Vec<Arc<dyn Tool>> = Vec::new();
        if !options.subagent
            && let Some((_, manager)) = self
                .ensure_mcp_manager(&project_root, Some(&workspace_directories))
                .await
        {
            manager.start();
            manager.await_startup().await;
            for (server, info) in manager.tool_infos() {
                let name = mcp_tool_name(&server, &info.name);
                let description = match info.description.trim() {
                    "" => format!("[MCP {server}] remote tool {}", info.name),
                    description => format!("[MCP {server}] {description}"),
                };
                mcp_tools.push(Arc::new(McpToolAdapter {
                    name,
                    description,
                    parameters: info.input_schema,
                    server: server.clone(),
                    tool: info.name,
                    manager: Arc::clone(&manager),
                }) as Arc<dyn Tool>);
            }
        }
        let lsp_manager = self.lsp_managers.get_manager(&workspace_root, &config.lsp);
        let task_runner: Option<TaskRunner> = (!options.subagent).then(|| {
            let service = self.clone();
            let parent = session.clone();
            let project_root = project_root.clone();
            let internal_workspace = options.internal_workspace;
            let on_subagent = options.on_subagent.clone();
            let runner: TaskRunner = Arc::new(
                move |task: String,
                      context: ToolContext|
                      -> ToolFuture<'static, Result<ToolResult, ToolError>> {
                    let service = service.clone();
                    let parent = parent.clone();
                    let project_root = project_root.clone();
                    let on_subagent = on_subagent.clone();
                    Box::pin(async move {
                        match service
                            .run_subagent(
                                &parent,
                                &project_root,
                                &task,
                                SubagentInvocation {
                                    tool_call_id: context.tool_call_id,
                                    signal: context.signal,
                                    internal_workspace,
                                    on_subagent,
                                    task_id: None,
                                    defer_events: false,
                                },
                            )
                            .await
                        {
                            Ok(result) => Ok(result.into_tool_result()),
                            Err(error) => Err(ToolError::new(error)),
                        }
                    })
                },
            );
            runner
        });
        let mut local_tools = create_builtin_tools(BuiltinToolOptions {
            shell_path: config.shell_path.clone(),
            platform: None,
            env: self.env.clone(),
            timeout_ms: None,
            task_runner,
            proxy_mode: Some(config.proxy_mode),
            http_proxy: config.http_proxy.clone(),
            lsp_manager: lsp_manager.map(|manager| manager as Arc<dyn ToolLspManager>),
        });
        let memory_enabled = config.memory.enabled && config.memory.mode != MemoryMode::Off;
        if !options.subagent && memory_enabled {
            let store: Arc<dyn MemoryStore> = Arc::new(FileMemoryStore::new(self.home_dir.clone()));
            local_tools.extend(create_memory_tools(store, meta.project_root.clone()));
        }
        if !options.subagent {
            if let Some(manager) = &self.background_tasks {
                local_tools.extend(create_background_task_tools(
                    Arc::clone(manager),
                    BackgroundTaskOptions {
                        shell_path: config.shell_path.clone(),
                        platform: None,
                        env: self.env.clone(),
                    },
                ));
            }
            if let Some(manager) = &self.subagent_tasks {
                local_tools.extend(create_subagent_task_tools(Arc::clone(manager)));
            }
        }
        if !skills.is_empty() {
            local_tools.push(Arc::new(SkillTool::new(
                skills.clone(),
                |skill: SkillSummary| async move {
                    read_skill_body(&skill).await.map_err(ToolError::new)
                },
            )) as Arc<dyn Tool>);
        }
        if plan {
            local_tools.push(Arc::new(PlanTool) as Arc<dyn Tool>);
        }
        if let Some(spec) = &spec {
            local_tools
                .push(Arc::new(SpecTool::new(spec.slug.clone(), spec.stage)) as Arc<dyn Tool>);
        }
        if self.request_user_input.is_some() {
            local_tools.push(Arc::new(AskUserTool::new()) as Arc<dyn Tool>);
        }
        if options.subagent {
            local_tools.retain(|tool| tool.name() != "ask_user");
        }
        let local_summaries: Vec<ToolSummary> = local_tools
            .iter()
            .map(|tool| ToolSummary {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
            })
            .collect();
        let mcp_summaries: Vec<ToolSummary> = mcp_tools
            .iter()
            .map(|tool| ToolSummary {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
            })
            .collect();
        let mut tools = local_tools;
        tools.extend(mcp_tools.iter().cloned());
        let tool_schemas: Vec<ModelTool> = tools
            .iter()
            .map(|tool| ModelTool {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
                parameters: tool.parameters(),
            })
            .collect();
        let pipeline = self
            .create_run_pipeline(RunPipelineInput {
                session,
                runtime: &runtime,
                workspace_root: &workspace_root,
                roots: pipeline_roots,
                tools: tools.clone(),
                overlay,
                options: &options,
            })
            .await?;
        let warning_callback = options
            .on_warning
            .clone()
            .or_else(|| self.on_warning.clone());
        let mut trust_gated = false;
        for root in &instruction_roots {
            if self.is_trust_gated(root).await? {
                trust_gated = true;
            }
        }
        let trusted_project = !trust_gated;
        let on_skip = warning_callback.clone().map(|callback| {
            Arc::new(move |message: &str| callback(message))
                as crate::instructions::InstructionSkipCallback
        });
        let instructions = load_workspace_instructions(&WorkspaceInstructionsOptions {
            home_dir: self.home_dir.clone(),
            project_root: project_root.clone(),
            roots: instruction_roots,
            include_project: trusted_project,
            on_skip,
        })
        .await;
        let memory_entries = if memory_enabled && trusted_project && !options.subagent {
            match FileMemoryStore::new(self.home_dir.clone())
                .list(&meta.project_root)
                .await
            {
                Ok(entries) => entries,
                Err(error) => {
                    if let Some(callback) = &warning_callback {
                        callback(&format!("Failed to load memory index: {error}"));
                    }
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let memory_section = FileMemoryStore::format_section(
            &memory_entries,
            usize::try_from(config.memory.max_inject_chars).unwrap_or(usize::MAX),
        );
        let skills_section = format_skills_section(&skills);
        let constraint_section = format_constraint_section(&instructions);
        let (working_directory, working_directories) = if options.internal_workspace {
            (None, None)
        } else {
            (
                Some(workspace_root.to_string_lossy().into_owned()),
                Some(
                    workspace_directories
                        .iter()
                        .map(|root| root.to_string_lossy().into_owned())
                        .collect(),
                ),
            )
        };
        let system_message = build_system_message(&SystemPromptInput {
            tools: local_summaries,
            mcp_tools: mcp_summaries,
            plan,
            spec: spec.as_ref().map(|spec| SpecPrompt {
                slug: spec.slug.clone(),
                stage: spec.stage,
            }),
            skills_section,
            memory_section,
            working_directory,
            working_directories,
            constraint_section,
        });
        let system_message = match hook_context {
            Some(context) if !context.is_empty() => {
                format!("{system_message}\n\n## Hook context\n{context}")
            }
            _ => system_message,
        };
        let tool_map: HashMap<String, Arc<dyn Tool>> = tools
            .iter()
            .map(|tool| (tool.name().to_owned(), Arc::clone(tool)))
            .collect();
        let executor = Arc::new(RunPipelineToolExecutor {
            pipeline: Arc::clone(&pipeline),
            tools: tool_map,
        });
        let context_window = runtime.active.context_window;
        let request = {
            let mut request = runtime.request.clone();
            request.tools = Some(tool_schemas);
            request
        };
        let llm: Arc<dyn LoopLlm> = Arc::new(runtime.llm.clone());
        let mut loop_options = LoopOptions::new(
            llm,
            request,
            executor,
            session.events().clone(),
            context_window,
            usize::try_from(config.limits.max_turns).unwrap_or(usize::MAX),
        );
        loop_options.system_message = Some(system_message);
        loop_options.compactor =
            Some(Arc::new(runtime.compactor.clone()) as Arc<dyn LoopCompactor>);
        loop_options.max_parallel_tool_calls =
            usize::try_from(config.limits.max_parallel_tool_calls).unwrap_or(usize::MAX);
        loop_options.breakpoint = create_policy(session.meta().mode, overlay).breakpoint;
        loop_options.on_text = options.on_text.clone();
        loop_options.on_reasoning = options.on_reasoning.clone();
        loop_options.on_retry = options.on_retry.clone();
        loop_options.on_input_consumed = options.on_input_consumed.clone();
        loop_options.todo_reminder = Some(TodoReminderOptions {
            interval_steps: 8,
            max_chars: Some(4096),
        });
        let committed_callback = options.on_input_committed.clone();
        let title_service = self.clone();
        let title_session = session.clone();
        let title_text = text.to_owned();
        let title_enabled = background_enabled && !options.subagent && !title_text.is_empty();
        loop_options.on_input_committed = Some(Arc::new(move || {
            if let Some(callback) = &committed_callback {
                callback();
            }
            if title_enabled {
                title_service.schedule_derived_title(title_session.clone(), title_text.clone());
            }
        }));
        let store_directory = session.directory().to_path_buf();
        loop_options.store_images = Some(Arc::new(
            move |images: Vec<SessionImageInput>| -> StoreImagesFuture {
                let directory = store_directory.clone();
                Box::pin(async move { store_images_for_session(&directory, &images).await })
            },
        ) as StoreImagesFn);
        let load_directory = session.directory().to_path_buf();
        let load_image: LoadImageFn = Arc::new(move |image: &UserInputImage| {
            let directory = load_directory.clone();
            let attachment_id = image.attachment_id.clone();
            Box::pin(async move {
                let bytes = AttachmentStore::new()
                    .get(&directory, &attachment_id)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(encode_base64(&bytes))
            }) as LoadImageFuture
        });
        loop_options.load_image = Some(load_image);
        let agent_loop = Arc::new(AgentLoop::new(loop_options));
        lock_unpoisoned(&self.session_loops).insert(session_id.clone(), Arc::clone(&agent_loop));
        lock_unpoisoned(&self.session_pipelines).insert(session_id.clone(), Arc::clone(&pipeline));
        let guard = LoopRegistrationGuard {
            service: self,
            session_id: session_id.clone(),
            agent_loop: Arc::clone(&agent_loop),
            pipeline: Arc::clone(&pipeline),
        };
        let listener = signal.as_ref().map(|signal| {
            let stop = CancellationToken::new();
            let wait_stop = stop.clone();
            let wait_signal = signal.clone();
            let weak = Arc::downgrade(&agent_loop);
            let handle = tokio::spawn(async move {
                tokio::select! {
                    _ = wait_signal.cancelled() => {
                        if let Some(agent_loop) = weak.upgrade() {
                            agent_loop.abort(Some(AbortReason::External));
                        }
                    }
                    _ = wait_stop.cancelled() => {}
                }
            });
            (stop, handle)
        });
        let outcome = agent_loop
            .run(text, &image_attachments, options.replaces_input_seq)
            .await;
        if let Some((stop, handle)) = listener {
            stop.cancel();
            let _ = handle.await;
        }
        if background_enabled && outcome.is_ok() && !options.subagent {
            self.schedule_memory_extraction(MemoryExtractionInput {
                session: session.clone(),
                llm: runtime.llm.clone(),
                request: runtime.request.clone(),
                trusted: trusted_project,
                enabled: memory_enabled && config.memory.mode == MemoryMode::Incremental,
                window_messages: config.memory.window_messages,
                explicit: memory_explicit_request(text),
            });
        }
        drop(guard);
        if let Err(error) = session.events().flush_durable().await
            && let Some(on_warning) = options.on_warning.as_ref().or(self.on_warning.as_ref())
        {
            on_warning(&format!("Failed to flush session events: {error}"));
        }
        outcome.map_err(SessionServiceError::Runtime)
    }

    async fn is_trust_gated(&self, root: &Path) -> Result<bool, SessionServiceError> {
        let root = resolve_project_path(root);
        if !requires_workspace_trust(&root).await {
            return Ok(false);
        }
        let global = self.load_raw_config(None).await?;
        let session_trusted = lock_unpoisoned(&self.session_trust).clone();
        Ok(
            resolve_workspace_trust(&global.config, &root, Some(&session_trusted)).await
                != Some(true),
        )
    }

    async fn create_review_command(
        &self,
        config: &AppConfig,
        providers: &ProvidersFile,
        project_root: &Path,
    ) -> Option<CommandReviewer> {
        let configured = config
            .review_model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let (provider, model) = match configured {
            Some(raw) => {
                let parsed = parse_model_ref(raw, |name| providers.providers.contains_key(name));
                (
                    parsed
                        .provider
                        .map(str::to_owned)
                        .or_else(|| config.provider.clone()),
                    parsed.model.to_owned(),
                )
            }
            None => (
                config.provider.clone(),
                config.model.clone().unwrap_or_default(),
            ),
        };
        let provider = provider?;
        if model.is_empty() {
            return None;
        }
        let mut aux_config = config.clone();
        aux_config.provider = Some(provider.clone());
        aux_config.model = Some(model.clone());
        let resolved = resolve_active_provider(
            &aux_config,
            providers,
            &ProviderResolutionOptions {
                env: self.env.as_ref(),
                cancel: None,
            },
        )
        .await;
        let active = match resolved {
            Ok(Some(active)) => active,
            Ok(None) => {
                if let Some(on_warning) = &self.on_warning {
                    on_warning(&format!(
                        "Reviewer model is unavailable: {provider}/{model}"
                    ));
                }
                return None;
            }
            Err(error) => {
                if let Some(on_warning) = &self.on_warning {
                    on_warning(&format!("Reviewer model is unavailable: {error}"));
                }
                return None;
            }
        };
        if configured.is_some()
            && Some(active.name.as_str()) == config.provider.as_deref()
            && Some(active.model_id.as_str()) == config.model.as_deref()
            && let Some(on_warning) = &self.on_warning
        {
            on_warning(
                "review_model resolves to the session model; the reviewer will grade its own work",
            );
        }
        let mut request = model_request(&active, config, Vec::new());
        request.max_tokens = 512;
        request.reasoning_effort = Some(ReasoningEffort::Off);
        let llm = LlmClient::new(LlmClientOptions {
            env: self.env.clone(),
            retry: RetryLimits {
                max_retries: Some(u32::try_from(config.retry.max_retries).unwrap_or(u32::MAX)),
                max_delay_ms: Some(config.retry.max_delay_ms),
            },
            ..LlmClientOptions::default()
        });
        Some(create_command_reviewer(CommandReviewerOptions {
            llm,
            request,
            model_label: format!("{}/{}", active.name, active.model_id),
            timeout_sec: config.limits.review_timeout_sec,
            project_root: project_root.to_string_lossy().into_owned(),
        }))
    }

    async fn create_run_pipeline(
        &self,
        input: RunPipelineInput<'_>,
    ) -> Result<Arc<ToolPipeline>, SessionServiceError> {
        let RunPipelineInput {
            session,
            runtime,
            workspace_root,
            roots,
            tools,
            overlay,
            options,
        } = input;
        let approval = approval_mode_from_policy(runtime.config.approval);
        let review_command = if approval == ApprovalMode::Auto {
            self.create_review_command(&runtime.config, &runtime.providers, workspace_root)
                .await
        } else {
            None
        };
        let session_id = session.meta().id.clone();
        let mut pipeline_options = PipelineOptions::new(
            session_id.clone(),
            workspace_root.to_path_buf(),
            session.meta().mode,
            approval,
            Arc::new(session.events().clone()) as Arc<dyn PipelineEventSink>,
            Arc::new(self.snapshots.clone()) as Arc<dyn SnapshotStore>,
            tools,
        );
        pipeline_options.roots = Some(roots);
        pipeline_options.attachments = Some(AttachmentStore::new());
        pipeline_options.session_directory = Some(session.directory().to_path_buf());
        pipeline_options.request_approval = self.request_approval.clone();
        pipeline_options.review_command = review_command;
        pipeline_options.session_approved = Some(self.approved_scopes_for(&session_id));
        pipeline_options.spill_threshold =
            Some(usize::try_from(runtime.config.limits.spill_threshold).unwrap_or(usize::MAX));
        pipeline_options.spill_directory = Some(std::env::temp_dir().join("moros-spill"));
        pipeline_options.plan = overlay;
        pipeline_options.on_tool_output = options.on_tool_output.clone();
        pipeline_options.hooks = Some(Arc::clone(&self.hooks) as Arc<dyn HookRunner>);
        pipeline_options.request_user_input = self.request_user_input.clone();
        Ok(Arc::new(ToolPipeline::new(pipeline_options)))
    }

    /// 从事件流末尾折叠最近一次实际请求的路由与档位；只补缺失覆盖，
    /// 旧格式（无 provider）终止折叠，失效模型不恢复。
    async fn restore_session_runtime(&self, session: &Session) -> Result<(), SessionServiceError> {
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.models.contains_key(&session_id)
                && overlays.efforts.contains_key(&session_id)
            {
                return Ok(());
            }
        }
        let events = session.events().load().await?;
        let project_root = session.meta().project_root.clone();
        for record in events.iter().rev() {
            let Event::LlmRequest { payload } = &record.event else {
                continue;
            };
            let Some(provider) = payload.provider.as_deref() else {
                break;
            };
            let loaded = self
                .load_config_for_project(Some(Path::new(&project_root)))
                .await?;
            if !is_registered_model(&loaded, provider, &payload.model) {
                return Ok(());
            }
            let mut overlays = lock_unpoisoned(&self.overlays);
            overlays
                .models
                .entry(session_id.clone())
                .or_insert_with(|| SelectedModel {
                    provider: provider.to_owned(),
                    model: payload.model.clone(),
                });
            if let Some(effort) = payload.reasoning_effort {
                overlays
                    .efforts
                    .entry(session_id)
                    .or_insert_with(|| event_reasoning_effort(effort));
            }
            return Ok(());
        }
        Ok(())
    }

    /// 只解析完整 ID 或唯一前缀，不读取事件流。
    pub async fn resolve_session_id(
        &self,
        session_spec: &str,
    ) -> Result<String, SessionServiceError> {
        Ok(self.sessions.resolve_id_for_mutation(session_spec).await?)
    }

    /// 按精确完整 ID 轻量打开会话：只读列表投影元数据，不加载或修复事件流。
    pub async fn open_session_for_mutation(
        &self,
        session_id: &str,
    ) -> Result<Session, SessionServiceError> {
        let session = self.sessions.open_for_mutation(session_id).await?;
        if session.meta().id != session_id {
            return Err(SessionServiceError::FullSessionIdRequired);
        }
        Ok(session)
    }

    /// 获取会话目录写租约；已持有且健康时幂等成功。心跳失败的租约视为需要重开：
    /// 先释放旧租约再重新获取，成功后清除失败标记。
    pub async fn acquire_session_lease(
        &self,
        session: &Session,
        force: bool,
    ) -> Result<(), SessionServiceError> {
        self.leases.acquire(session, force).await
    }

    /// 释放本服务持有的会话租约并删除 `session.lock`；未持有或重复释放静默返回。
    pub async fn release_session_lease(&self, session_id: &str) {
        self.leases.release(session_id).await;
    }

    /// 本服务当前是否登记持有该会话的租约。
    pub fn has_session_lease(&self, session_id: &str) -> bool {
        self.leases.has(session_id)
    }

    /// 返回绑定到本服务租约的会话句柄；未持租约时为 `None`。
    /// 克隆句柄与租约句柄共享事件流，元数据为最近一次服务内刷新/变更的快照。
    pub fn get_session_lease_session(&self, session_id: &str) -> Option<Session> {
        self.leases.session(session_id)
    }

    /// 取会话级放行作用域集合；同一会话的每条管线共享同一份，首次使用时懒创建。
    /// 集合仅保存在内存中，不落盘；会话删除/空会话清理成功后移除表项，
    /// `dispose` 清空整张表。调用方已持有的旧句柄不受移除或清空影响。
    pub fn approved_scopes_for(&self, session_id: &str) -> Arc<StdMutex<HashSet<String>>> {
        let mut scopes = lock_unpoisoned(&self.approved_scopes);
        Arc::clone(
            scopes
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(StdMutex::new(HashSet::new()))),
        )
    }

    /// 按项目根读取缓存的原始配置；`None` 表示仅全局层。
    async fn load_raw_config(
        &self,
        project_root: Option<&Path>,
    ) -> Result<Arc<LoadedConfig>, SessionServiceError> {
        let key = project_root
            .filter(|path| !path.as_os_str().is_empty())
            .map(resolve_project_path)
            .unwrap_or_default();
        if let Some(cached) = lock_unpoisoned(&self.loaded_configs).get(&key).cloned() {
            return Ok(cached);
        }
        let options = ConfigLoaderOptions {
            home_dir: self.home_dir.clone(),
            project_root: (!key.as_os_str().is_empty()).then(|| key.clone()),
        };
        let loaded = Arc::new(load_config(&options).await?);
        let mut configs = lock_unpoisoned(&self.loaded_configs);
        Ok(Arc::clone(
            configs.entry(key).or_insert_with(|| Arc::clone(&loaded)),
        ))
    }

    /// 清空配置装载缓存；配置写操作或外部修改配置后调用，使后续读取重新装载。
    pub fn invalidate_config_cache(&self) {
        lock_unpoisoned(&self.loaded_configs).clear();
    }

    /// 按 TS `#getConfig` 语义读取配置：存在受保护资源且未信任的项目只读全局层。
    async fn load_config_for_project(
        &self,
        project_root: Option<&Path>,
    ) -> Result<Arc<LoadedConfig>, SessionServiceError> {
        let project = project_root
            .filter(|path| !path.as_os_str().is_empty())
            .map(resolve_project_path);
        if let Some(project) = &project
            && requires_workspace_trust(project).await
        {
            let global = self.load_raw_config(None).await?;
            let session_trusted = lock_unpoisoned(&self.session_trust).clone();
            if resolve_workspace_trust(&global.config, project, Some(&session_trusted)).await
                != Some(true)
            {
                return Ok(global);
            }
        }
        self.load_raw_config(project.as_deref()).await
    }

    /// 放弃会话的放行作用域表项（删除/空会话清理成功后调用）。
    fn forget_approved_scopes(&self, session_id: &str) {
        lock_unpoisoned(&self.approved_scopes).remove(session_id);
    }

    /// 放弃会话的内存叠加层与覆盖状态（删除/空会话清理成功后调用）。
    fn forget_session_overlays(&self, session_id: &str) {
        let mut overlays = lock_unpoisoned(&self.overlays);
        overlays.plans.remove(session_id);
        overlays.specs.remove(session_id);
        overlays.models.remove(session_id);
        overlays.efforts.remove(session_id);
        overlays.approvals.remove(session_id);
    }

    /// 管理写操作前检查会话是否仍有运行中的后台 Shell 或子代理任务。
    fn ensure_no_running_tasks(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let running = self
            .background_tasks
            .as_ref()
            .is_some_and(|manager| manager.has_running(session_id))
            || self
                .subagent_tasks
                .as_ref()
                .is_some_and(|manager| manager.has_running(session_id));
        if running {
            Err(SessionServiceError::SessionHasRunningTasks)
        } else {
            Ok(())
        }
    }

    /// 丢弃会话已结算的后台/子代理任务记录（删除/空会话清理成功后调用）。
    fn forget_session_tasks(&self, session_id: &str) {
        if let Some(manager) = &self.background_tasks {
            manager.forget_session(session_id);
        }
        if let Some(manager) = &self.subagent_tasks {
            manager.forget_session(session_id);
        }
    }

    /// 有序关闭服务：标记 disposed 并拒绝新租约/写操作，等待活跃租约使用归零，
    /// 对租约句柄尽力刷盘并关闭事件写句柄，最后释放全部租约。
    /// 并发调用会等待同一次收尾完成；完成后重复调用立即返回。
    pub async fn dispose(&self) {
        let _guard = self.leases.dispose_lock.lock().await;
        if !self.leases.mark_disposed() {
            return;
        }
        self.wait_memory_tasks().await;
        if let Some(manager) = &self.background_tasks {
            manager.dispose().await;
        }
        if let Some(manager) = &self.subagent_tasks {
            manager.dispose().await;
        }
        let managers: Vec<Arc<McpManager>> = lock_unpoisoned(&self.mcp_managers)
            .values()
            .cloned()
            .collect();
        let mut closing = JoinSet::new();
        for manager in managers {
            closing.spawn(async move {
                manager.close().await;
            });
        }
        while closing.join_next().await.is_some() {}
        lock_unpoisoned(&self.mcp_managers).clear();
        self.lsp_managers.close_all().await;
        lock_unpoisoned(&self.session_loops).clear();
        lock_unpoisoned(&self.session_pipelines).clear();
        self.leases.wait_uses_idle().await;
        self.leases.wait_operation_gates().await;
        for session in self.leases.leased_sessions() {
            let _ = session.events().flush_durable().await;
            session.events().close().await;
        }
        for session_id in self.leases.leased_session_ids() {
            self.leases.release(&session_id).await;
        }
        lock_unpoisoned(&self.approved_scopes).clear();
        let mut overlays = lock_unpoisoned(&self.overlays);
        overlays.plans.clear();
        overlays.specs.clear();
        overlays.models.clear();
        overlays.efforts.clear();
        overlays.approvals.clear();
    }

    /// 在租约保护下执行异步写操作：已有长期租约时直接复用；否则临时获取租约、
    /// 先刷新会话快照再执行操作，结束后自动释放。多步或重叠操作由引用计数保护，
    /// 期间显式释放会延迟到最后一次使用结束；显式获取会取消延迟释放。
    /// 心跳失败或临时获取失败时不调用闭包。
    pub async fn with_session_lease<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        let (guard, existing) = self.leases.begin_use(&session_id)?;
        let outcome = async {
            if !existing {
                self.acquire_session_lease(session, force).await?;
                self.leases.mark_deferred(&session_id);
                self.sessions.refresh(session).await?;
                self.leases.sync_session(session);
            }
            operation(session).await
        }
        .await;
        guard.finish().await;
        outcome
    }

    /// 在互斥状态下执行一次会话运行：管理写操作进行中或该会话已有运行中的回合时
    /// 立即返回 `SessionBusy`；否则登记运行并在租约保护下执行闭包（无长期租约时
    /// 临时获取、刷新快照、结束后释放）。正常返回、错误或 Future 取消/丢弃时都自动
    /// 清除运行登记，不会遗留占用。
    pub async fn with_session_run<T, F>(
        &self,
        session: &mut Session,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let _run = self.activity.begin_run(&session.meta().id)?;
        self.with_session_lease(session, false, operation).await
    }

    /// 设置或取消会话的计划模式。开启时记录当前事件流最后序号（`planSinceSeq`），
    /// 若该会话有进行中的 Spec 则拒绝；关闭时仅移除登记并返回成功。
    pub fn set_session_plan(
        &self,
        session: &Session,
        enabled: bool,
    ) -> Result<(), SessionServiceError> {
        let session_id = &session.meta().id;
        let mut overlays = lock_unpoisoned(&self.overlays);
        if enabled {
            if overlays.specs.contains_key(session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Leave the spec before entering plan mode".to_owned(),
                ));
            }
            overlays
                .plans
                .insert(session_id.clone(), session.events().last_seq());
        } else {
            overlays.plans.remove(session_id);
        }
        Ok(())
    }

    /// 会话当前是否处于计划模式。
    pub fn is_session_plan(&self, session: &Session) -> bool {
        lock_unpoisoned(&self.overlays)
            .plans
            .contains_key(&session.meta().id)
    }

    /// 进入计划模式时的事件流最后序号，用于只接受进入后的计划提交。
    pub fn plan_since_seq(&self, session: &Session) -> Option<u64> {
        lock_unpoisoned(&self.overlays)
            .plans
            .get(&session.meta().id)
            .copied()
    }

    /// 批准当前待批准计划：取进入计划模式后的最后一次 `plan` 工具提交，写成
    /// Markdown 落盘、追加 `plan.approved` 事件并退出计划模式；写盘与追加都成功
    /// 才清除状态，失败保留计划模式可重试。运行中或并发管理操作时拒绝或串行等待。
    pub async fn approve_plan(
        &self,
        session: &mut Session,
    ) -> Result<ApprovePlanResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if !lock_unpoisoned(&self.overlays)
            .plans
            .contains_key(&session_id)
        {
            return Err(SessionServiceError::PlanSpec(
                "No plan is in progress".to_owned(),
            ));
        }
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        let since_seq = lock_unpoisoned(&self.overlays)
            .plans
            .get(&session_id)
            .copied()
            .ok_or_else(|| SessionServiceError::PlanSpec("No plan is in progress".to_owned()))?;
        let result = self
            .with_session_lease(session, false, async |current| {
                let events = current.events().load().await?;
                let submission =
                    latest_plan_submission(events.as_slice(), since_seq).ok_or_else(|| {
                        SessionServiceError::PlanSpec(
                            "Nothing has been submitted for approval yet".to_owned(),
                        )
                    })?;
                let stem = plan_file_stem(&submission.text, submission.seq);
                write_plan_document(
                    Path::new(&current.meta().project_root),
                    &stem,
                    &submission.text,
                )
                .await
                .map_err(SessionServiceError::PlanSpec)?;
                let path = plan_relative_path(&stem);
                current
                    .append(
                        NewEvent::new(Event::PlanApproved {
                            payload: PlanApprovedPayload {
                                tool_call_id: submission.tool_call_id.clone(),
                                path: path.clone(),
                            },
                        })
                        .with_corr(submission.tool_call_id.clone()),
                    )
                    .await?;
                Ok(ApprovePlanResult {
                    prompt: plan_implementation_prompt(&path, &submission.text),
                    path,
                })
            })
            .await?;
        lock_unpoisoned(&self.overlays).plans.remove(&session_id);
        Ok(result)
    }

    /// 为会话启动一个新的 Spec：分配唯一 slug、创建规格目录并登记 `requirements` 阶段。
    /// 计划模式开启或已有进行中 Spec 时拒绝，不写事件流。
    pub async fn start_spec(
        &self,
        session: &Session,
        goal: &str,
    ) -> Result<StartSpecResult, SessionServiceError> {
        if goal.trim().is_empty() {
            return Err(SessionServiceError::PlanSpec(
                "Spec goal is required".to_owned(),
            ));
        }
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.plans.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Exit plan mode before starting a spec".to_owned(),
                ));
            }
            if overlays.specs.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "A spec is already in progress; leave it first".to_owned(),
                ));
            }
        }
        let project_root = Path::new(&session.meta().project_root);
        let slug = allocate_spec_slug(project_root, goal)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        ensure_spec_directory(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        lock_unpoisoned(&self.overlays).specs.insert(
            session_id,
            ActiveSpec {
                slug: slug.clone(),
                stage: SpecStage::Requirements,
            },
        );
        Ok(StartSpecResult { slug })
    }

    /// 恢复已有 Spec：从磁盘三份文档推断进度；`implementation` 阶段直接返回实现指令且
    /// 不建立叠加层状态，其余阶段登记为进行中状态并返回对应阶段指令。
    pub async fn resume_spec(
        &self,
        session: &Session,
        name: &str,
    ) -> Result<ResumeSpecResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.plans.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Exit plan mode before resuming a spec".to_owned(),
                ));
            }
            if overlays.specs.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "A spec is already in progress; leave it first".to_owned(),
                ));
            }
        }
        let slug = assert_spec_slug(name).map_err(SessionServiceError::PlanSpec)?;
        let project_root = Path::new(&session.meta().project_root);
        if !spec_exists(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?
        {
            return Err(SessionServiceError::PlanSpec(format!(
                "Unknown spec: {slug}"
            )));
        }
        let stage = infer_spec_progress(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        let active_stage = match stage {
            SpecProgress::Requirements => SpecStage::Requirements,
            SpecProgress::Design => SpecStage::Design,
            SpecProgress::Tasks => SpecStage::Tasks,
            SpecProgress::Implementation => {
                return Ok(ResumeSpecResult {
                    slug: slug.clone(),
                    stage,
                    prompt: spec_implementation_prompt(&slug),
                });
            }
        };
        let prompt = spec_stage_prompt(&slug, active_stage);
        lock_unpoisoned(&self.overlays).specs.insert(
            session_id,
            ActiveSpec {
                slug: slug.clone(),
                stage: active_stage,
            },
        );
        Ok(ResumeSpecResult {
            slug,
            stage,
            prompt,
        })
    }

    /// 离开发起中的 Spec 叠加层状态，返回此前是否存在。
    pub fn leave_spec(&self, session: &Session) -> bool {
        lock_unpoisoned(&self.overlays)
            .specs
            .remove(&session.meta().id)
            .is_some()
    }

    /// 取会话当前进行中的 Spec 状态副本；未处于 Spec 工作流时为 `None`。
    pub fn get_active_spec(&self, session: &Session) -> Option<ActiveSpec> {
        lock_unpoisoned(&self.overlays)
            .specs
            .get(&session.meta().id)
            .cloned()
    }

    /// 批准当前 Spec 阶段：取事件流里该阶段最后一次 `spec` 工具提交，原子写入
    /// `<slug>/<stage>.md`；写盘成功后推进到下一阶段或关闭叠加层并返回实现指令。
    /// 写盘失败时阶段不动，可直接重试；与运行及管理写操作互斥。
    pub async fn approve_spec_stage(
        &self,
        session: &mut Session,
    ) -> Result<ApproveSpecStageResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if !lock_unpoisoned(&self.overlays)
            .specs
            .contains_key(&session_id)
        {
            return Err(SessionServiceError::PlanSpec(
                "No spec is in progress".to_owned(),
            ));
        }
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        let active = lock_unpoisoned(&self.overlays)
            .specs
            .get(&session_id)
            .cloned()
            .ok_or_else(|| SessionServiceError::PlanSpec("No spec is in progress".to_owned()))?;
        let (result, next) = self
            .with_session_lease(session, false, async |current| {
                let events = current.events().load().await?;
                let content =
                    latest_spec_submission(events.as_slice(), active.stage).ok_or_else(|| {
                        SessionServiceError::PlanSpec(format!(
                            "Nothing has been submitted for the {} stage yet",
                            active.stage.as_str()
                        ))
                    })?;
                write_spec_document(
                    Path::new(&current.meta().project_root),
                    &active.slug,
                    active.stage,
                    &content,
                )
                .await
                .map_err(SessionServiceError::PlanSpec)?;
                let next = next_spec_stage(active.stage);
                let result = match next {
                    Some(stage) => ApproveSpecStageResult {
                        slug: active.slug.clone(),
                        next_stage: SpecProgress::from(stage),
                        prompt: spec_stage_prompt(&active.slug, stage),
                    },
                    None => ApproveSpecStageResult {
                        slug: active.slug.clone(),
                        next_stage: SpecProgress::Implementation,
                        prompt: spec_implementation_prompt(&active.slug),
                    },
                };
                Ok((result, next))
            })
            .await?;
        let mut overlays = lock_unpoisoned(&self.overlays);
        if overlays.specs.get(&session_id) == Some(&active) {
            match next {
                Some(stage) => {
                    overlays.specs.insert(
                        session_id,
                        ActiveSpec {
                            slug: active.slug,
                            stage,
                        },
                    );
                }
                None => {
                    overlays.specs.remove(&session_id);
                }
            }
        }
        Ok(result)
    }

    /// 读取脱敏的模型目录与当前配置选择；指定项目根时合并该项目配置。
    pub async fn list_models(
        &self,
        project_root: Option<&Path>,
    ) -> Result<ModelCatalog, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let providers = loaded
            .providers
            .providers
            .iter()
            .map(|(name, provider)| ModelCatalogProvider {
                name: name.clone(),
                models: provider
                    .models
                    .iter()
                    .map(|model| ModelCatalogModel {
                        id: model.id.clone(),
                        name: model.name.clone().filter(|name| !name.is_empty()),
                        max_tokens: model.max_tokens,
                        context_window: model.context_window,
                        reasoning: model.reasoning,
                        reasoning_efforts: model.reasoning_efforts.clone(),
                        input: model.input.clone(),
                        capabilities: model.capabilities.clone(),
                    })
                    .collect(),
            })
            .collect();
        let selected = match (
            loaded.config.provider.as_deref(),
            loaded.config.model.as_deref(),
        ) {
            (Some(provider), Some(model)) if !provider.is_empty() && !model.is_empty() => {
                Some(SelectedModel {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                })
            }
            _ => None,
        };
        Ok(ModelCatalog {
            providers,
            selected,
        })
    }

    /// 选择会话后续请求使用的模型；仅存于当前进程，不写配置文件。
    pub async fn select_model(
        &self,
        session: &Session,
        provider: &str,
        model: &str,
    ) -> Result<(), SessionServiceError> {
        let project_root = session.meta().project_root.clone();
        let loaded = self
            .load_config_for_project(Some(Path::new(&project_root)))
            .await?;
        assert_registered_model(&loaded, provider, model)?;
        lock_unpoisoned(&self.overlays).models.insert(
            session.meta().id.clone(),
            SelectedModel {
                provider: provider.to_owned(),
                model: model.to_owned(),
            },
        );
        Ok(())
    }

    /// 读取会话当前模型：会话覆盖优先，否则回退配置默认；覆盖失效时清除并连带清除推理强度。
    pub async fn get_selected_model(
        &self,
        session: &Session,
    ) -> Result<Option<SelectedModel>, SessionServiceError> {
        let project_root = session.meta().project_root.clone();
        let loaded = self
            .load_config_for_project(Some(Path::new(&project_root)))
            .await?;
        let session_id = session.meta().id.clone();
        let override_model = lock_unpoisoned(&self.overlays)
            .models
            .get(&session_id)
            .cloned();
        if let Some(selected) = override_model {
            if is_registered_model(&loaded, &selected.provider, &selected.model) {
                return Ok(Some(selected));
            }
            let mut overlays = lock_unpoisoned(&self.overlays);
            if overlays.models.get(&session_id) == Some(&selected) {
                overlays.models.remove(&session_id);
                overlays.efforts.remove(&session_id);
            }
        }
        let Some(provider) = loaded
            .config
            .provider
            .as_deref()
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };
        let Some(model) = loaded
            .config
            .model
            .as_deref()
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };
        Ok(
            is_registered_model(&loaded, provider, model).then(|| SelectedModel {
                provider: provider.to_owned(),
                model: model.to_owned(),
            }),
        )
    }

    /// 把全局默认模型选择写回 `~/.moros/config.toml`（`provider` 与 `model` 键）。
    ///
    /// 校验规则与 `select_model` 一致，但只针对全局配置；会话内覆盖不受影响。
    /// 写回成功后清空配置缓存，后续读取立即可见。
    pub async fn set_default_model(
        &self,
        provider: &str,
        model: &str,
    ) -> Result<(), SessionServiceError> {
        self.with_settings_write(async || {
            let loaded = self.load_config_for_project(None).await?;
            assert_registered_model(&loaded, provider, model)?;
            update_global_config(
                &GlobalConfigPatch {
                    provider: Some(provider.to_owned()),
                    model: Some(model.to_owned()),
                    reasoning_effort: None,
                },
                &self.home_dir,
            )
            .await?;
            self.invalidate_config_cache();
            Ok(())
        })
        .await
    }

    /// 把全局默认推理强度写回 `~/.moros/config.toml`（`reasoning_effort` 键）。
    ///
    /// 会话内覆盖不受影响；写回成功后清空配置缓存。仅 `reasoning = true` 的模型实际生效。
    pub async fn set_default_effort(
        &self,
        effort: ReasoningEffort,
    ) -> Result<(), SessionServiceError> {
        self.with_settings_write(async || {
            let patch = GlobalConfigPatch {
                reasoning_effort: Some(effort.as_str().to_owned()),
                ..GlobalConfigPatch::default()
            };
            update_global_config(&patch, &self.home_dir).await?;
            self.invalidate_config_cache();
            Ok(())
        })
        .await
    }

    /// 返回脱敏的三层合并配置摘要；`project_root` 缺省时仅用全局层。
    /// 存在受保护资源且未信任的项目只返回全局层，与 `#getConfig` 口径一致。
    pub async fn get_config_summary(
        &self,
        project_root: Option<&Path>,
    ) -> Result<ConfigSummary, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let config = &loaded.config;
        Ok(ConfigSummary {
            provider: config.provider.clone(),
            model: config.model.clone(),
            approval: config.approval,
            reasoning_effort: config.reasoning_effort,
            shell_path: config.shell_path.clone(),
            http_proxy: config.http_proxy.clone(),
            memory: config.memory.clone(),
            limits: config.limits.clone(),
            retry: config.retry.clone(),
            compaction: config.compaction.clone(),
            ui: config.ui.clone(),
            providers: loaded.providers.providers.keys().cloned().collect(),
            mcp_servers: config
                .mcp_servers
                .iter()
                .map(|server| ConfigSummaryMcpServer {
                    name: server.name.clone(),
                    server_type: server.server_type,
                    enabled: !server.disabled,
                })
                .collect(),
            skipped: loaded.skipped.clone(),
        })
    }

    /// 读取全局设置快照（密钥脱敏），供设置页渲染；直接读盘，不受配置缓存影响。
    pub async fn get_settings(&self) -> Result<SettingsSnapshot, SessionServiceError> {
        Ok(read_settings(&self.home_dir).await?)
    }

    /// 加载并校验配置与供应商注册表；对外返回的供应商凭据一律脱敏。
    ///
    /// 与运行路径共用 `loaded_configs` 缓存及工作区信任门控；脱敏只作用于返回副本，
    /// 不修改缓存中的原始配置。仅 `providers` 经过 `redact_secrets` 并重新校验，
    /// `config` 与 `skipped` 保持装载结果原样（与 TS `loadConfig` 契约一致）。
    pub async fn load_config(
        &self,
        project_root: Option<&Path>,
    ) -> Result<LoadedConfig, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let providers_value = serde_json::to_value(&loaded.providers).map_err(|error| {
            SessionServiceError::Config(ConfigLoaderError::Schema(error.to_string()))
        })?;
        let providers = parse_providers_file(&redact_secrets(providers_value))
            .map_err(|error| SessionServiceError::Config(ConfigLoaderError::Schema(error)))?
            .providers;
        Ok(LoadedConfig {
            config: loaded.config.clone(),
            providers,
            skipped: loaded.skipped.clone(),
        })
    }

    /// 读取用户级个性化指令；等待在途保存落盘，避免保存后立即读取拿到旧内容。
    pub async fn get_user_instructions(
        &self,
    ) -> Result<UserInstructionsSnapshot, SessionServiceError> {
        let _guard = self.user_instructions_write.lock().await;
        Ok(read_user_instructions(&self.home_dir).await?)
    }

    /// 仅当文件仍匹配 `expected_revision` 时原子保存用户级指令；同一 Core 实例内串行执行。
    pub async fn save_user_instructions(
        &self,
        content: &str,
        expected_revision: Option<&str>,
    ) -> Result<UserInstructionsSnapshot, SessionServiceError> {
        let _guard = self.user_instructions_write.lock().await;
        Ok(write_user_instructions(&self.home_dir, content, expected_revision).await?)
    }

    /// 写回全局设置补丁并失效配置缓存；与默认模型/档位写回共用同一串行队列。
    pub async fn update_settings(
        &self,
        patch: &SettingsPatch,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = write_settings(&self.home_dir, patch).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 读取供应商原始密钥表达式（`${ENV}` / `!command` 原样返回）。
    pub async fn reveal_provider_secret(&self, name: &str) -> Result<String, SessionServiceError> {
        Ok(crate::config::reveal_provider_secret(&self.home_dir, name).await?)
    }

    /// 新增或更新供应商；`api_key: "***"` 保留原密钥，成功后失效配置缓存。
    pub async fn upsert_provider(
        &self,
        name: &str,
        draft: &ProviderDraft,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = crate::config::upsert_provider(&self.home_dir, name, draft).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 删除供应商；成功后失效配置缓存并返回最新设置快照。
    pub async fn delete_provider(
        &self,
        name: &str,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = crate::config::delete_provider(&self.home_dir, name).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 重命名供应商（保留原配置、密钥与 headers）；成功后失效配置缓存。
    pub async fn rename_provider(
        &self,
        from: &str,
        to: &str,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = crate::config::rename_provider(&self.home_dir, from, to).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 读取供应商 `/models` 接口的可用模型；未提供 API Key 时复用已保存供应商的密钥。
    pub async fn discover_models(
        &self,
        input: &DiscoverModelsRequest,
    ) -> Result<Vec<DiscoveredModel>, SessionServiceError> {
        let mut api_key = input.api_key.as_deref().unwrap_or("").trim().to_string();
        if api_key.is_empty() {
            let Some(provider_name) = input.provider_name.as_deref() else {
                return Err(DiscoverModelsError::MissingApiKey.into());
            };
            api_key = crate::config::reveal_provider_secret(&self.home_dir, provider_name)
                .await?
                .trim()
                .to_string();
            if api_key.is_empty() {
                return Err(DiscoverModelsError::MissingApiKey.into());
            }
        }
        let provider_input = DiscoverProviderModelsInput {
            api: input.api,
            base_url: input.base_url.clone(),
            api_key,
            timeout_ms: input.timeout_ms,
        };
        Ok(crate::config::discover_provider_models(
            &provider_input,
            &DiscoverProviderModelsOptions::default(),
        )
        .await?)
    }

    /// 按模型 ID 查询 models.dev 元数据；优先读本地缓存，缓存过期时后台刷新。
    pub async fn lookup_model_metadata(&self, id: &str) -> Option<ModelMetadata> {
        crate::config::model_catalog::lookup_model_metadata(
            id,
            &LookupCatalogOptions {
                cache_path: Some(self.home_dir.join("model-catalog.json")),
                ..LookupCatalogOptions::default()
            },
        )
        .await
    }

    /// 发起一次最小模型请求验证连通性；成功返回截断预览，失败返回已脱敏错误。
    pub async fn test_model(&self, input: &TestModelRequest) -> TestModelResult {
        let started = Instant::now();
        let mut api_key = input.api_key.as_deref().unwrap_or("").trim().to_string();
        if api_key.is_empty() {
            let Some(provider_name) = input.provider_name.as_deref() else {
                return test_model_failure(started, "请先填写 API Key");
            };
            match crate::config::reveal_provider_secret(&self.home_dir, provider_name).await {
                Ok(secret) => api_key = secret.trim().to_string(),
                Err(error) => return test_model_failure(started, error.to_string()),
            }
            if api_key.is_empty() {
                return test_model_failure(started, "请先填写 API Key");
            }
        }
        match resolve_secret(&api_key, &SecretResolverOptions::default()).await {
            Ok(resolved) => api_key = resolved,
            Err(error) => return test_model_failure(started, error.to_string()),
        }
        let loaded = match load_config(&ConfigLoaderOptions {
            home_dir: self.home_dir.clone(),
            project_root: None,
        })
        .await
        {
            Ok(loaded) => loaded,
            Err(error) => return test_model_failure(started, error.to_string()),
        };
        let mut provider_headers = BTreeMap::new();
        if let Some(provider_name) = input.provider_name.as_deref()
            && let Some(provider) = loaded.providers.providers.get(provider_name)
            && let Some(headers) = &provider.headers
        {
            for (name, value) in headers {
                match resolve_secret(value, &SecretResolverOptions::default()).await {
                    Ok(resolved) => {
                        provider_headers.insert(name.clone(), resolved);
                    }
                    Err(error) => return test_model_failure(started, error.to_string()),
                }
            }
        }
        let (proxy_mode, http_proxy) = test_model_proxy(input, &loaded.config);
        let request = ModelRequest {
            provider: input
                .provider_name
                .clone()
                .unwrap_or_else(|| "test".to_string()),
            model: input.model_id.clone(),
            api: input.api,
            base_url: input.base_url.clone(),
            proxy_mode,
            http_proxy,
            api_key,
            headers: request_client_headers(&provider_headers, loaded.config.client_identity),
            timeout_ms: input.timeout_ms,
            stream_idle_timeout_sec: None,
            max_tokens: 16,
            reasoning_effort: Some(ReasoningEffort::Off),
            messages: vec![CanonicalMessage::User {
                content: UserContent::Text("Reply with OK.".to_string()),
            }],
            tools: None,
        };
        let client = LlmClient::new(LlmClientOptions {
            retry: RetryLimits {
                max_retries: Some(0),
                max_delay_ms: Some(0),
            },
            ..LlmClientOptions::default()
        });
        match client.complete(&request, CompleteOptions::default()).await {
            Ok(response) => {
                let text: String = response.text.trim().chars().take(200).collect();
                TestModelResult {
                    ok: true,
                    duration_ms: elapsed_millis(started),
                    text: (!text.is_empty()).then_some(text),
                    error: None,
                }
            }
            Err(error) => test_model_failure(started, error.to_string()),
        }
    }

    /// 串行执行全局配置写操作，避免并发读-改-写丢失更新。
    async fn with_settings_write<T, F>(&self, operation: F) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce() -> Result<T, SessionServiceError>,
    {
        let _guard = self.settings_writes.lock().await;
        operation().await
    }

    /// 覆盖会话后续请求使用的推理强度；仅内存生效，不写配置。
    pub fn select_effort(&self, session: &Session, effort: ReasoningEffort) {
        lock_unpoisoned(&self.overlays)
            .efforts
            .insert(session.meta().id.clone(), effort);
    }

    /// 读取会话已覆盖的推理强度；未覆盖时回退配置默认值。
    pub fn get_selected_effort(&self, session: &Session) -> Option<ReasoningEffort> {
        lock_unpoisoned(&self.overlays)
            .efforts
            .get(&session.meta().id)
            .copied()
    }

    /// 覆盖会话后续工具调用使用的审批档位；仅内存生效，不写配置。
    pub fn set_session_approval(&self, session: &Session, mode: ApprovalMode) {
        self.set_session_approval_by_id(&session.meta().id, session.meta().mode, mode);
    }

    /// 按会话 ID 覆盖审批档位；供运行中回合（此时会话对象被 `run_session` 借用）动态切换策略。
    pub fn set_session_approval_by_id(
        &self,
        session_id: &str,
        session_mode: Mode,
        mode: ApprovalMode,
    ) {
        lock_unpoisoned(&self.overlays)
            .approvals
            .insert(session_id.to_owned(), mode);
        if let Some(pipeline) = lock_unpoisoned(&self.session_pipelines)
            .get(session_id)
            .cloned()
        {
            pipeline.set_policy(session_mode, mode);
        }
    }

    /// 读取会话已覆盖的审批档位；未覆盖时回退配置默认值。
    pub fn get_selected_approval(&self, session: &Session) -> Option<ApprovalMode> {
        lock_unpoisoned(&self.overlays)
            .approvals
            .get(&session.meta().id)
            .copied()
    }

    /// 在持有本服务租约的前提下从磁盘重新加载事件流并刷新会话快照；
    /// 未持租约或心跳失败时拒绝刷新（fail-closed）。
    pub async fn refresh_session_under_lease(
        &self,
        session: &mut Session,
    ) -> Result<(), SessionServiceError> {
        self.leases.verify_writable(&session.meta().id)?;
        self.sessions.refresh(session).await?;
        self.leases.sync_session(session);
        Ok(())
    }

    /// 读取会话最近一个可恢复检查点（最后一条非 `Before` 快照记录）；无记录返回 `None`。
    pub async fn latest_checkpoint(
        &self,
        session: &Session,
    ) -> Result<Option<CheckpointInfo>, SessionServiceError> {
        let records = self.read_checkpoint_records(session).await?;
        Ok(records
            .into_iter()
            .rev()
            .find(|record| record.phase != SnapshotPhase::Before)
            .map(|record| checkpoint_info(record, false)))
    }

    /// 列出会话全部可恢复检查点（按事件顺序，过滤 `Before` 记录）。
    pub async fn list_checkpoints(
        &self,
        session: &Session,
    ) -> Result<Vec<CheckpointInfo>, SessionServiceError> {
        let records = self.read_checkpoint_records(session).await?;
        Ok(records
            .into_iter()
            .filter(|record| record.phase != SnapshotPhase::Before)
            .map(|record| checkpoint_info(record, true))
            .collect())
    }

    /// 回滚会话最近一次文件变更（单步回滚）；回滚会追加反向快照，可再次回滚。
    pub async fn rollback_step(
        &self,
        session: &mut Session,
        dry_run: bool,
    ) -> Result<RollbackPlan, SessionServiceError> {
        self.with_session_lease(session, false, async |current| {
            let pipeline = self.checkpoint_pipeline(current);
            pipeline
                .rollback_step(dry_run)
                .await
                .map_err(SessionServiceError::Snapshot)
        })
        .await
    }

    /// 回滚会话全部文件变更（任务级回滚）；回滚会追加反向快照，可再次回滚。
    pub async fn rollback_task(
        &self,
        session: &mut Session,
        dry_run: bool,
    ) -> Result<RollbackPlan, SessionServiceError> {
        self.with_session_lease(session, false, async |current| {
            let pipeline = self.checkpoint_pipeline(current);
            pipeline
                .rollback_task(dry_run)
                .await
                .map_err(SessionServiceError::Snapshot)
        })
        .await
    }

    /// 恢复到指定检查点：把该记录涉及文件的 `before` 状态写回，并追加反向快照与事件。
    pub async fn restore_checkpoint(
        &self,
        session: &mut Session,
        id: &str,
        dry_run: bool,
    ) -> Result<CheckpointRestore, SessionServiceError> {
        self.with_session_lease(session, false, async |current| {
            let pipeline = self.checkpoint_pipeline(current);
            pipeline
                .restore_checkpoint(id, dry_run)
                .await
                .map_err(SessionServiceError::Snapshot)
        })
        .await
    }

    /// 读取指定 `seq` 的 `file.changed` 快照内容，供端侧渲染 Diff 预览。
    /// `seq` 不存在或对应事件不是 `file.changed` 时返回 `FileChange`；快照对象缺失/损坏返回 `Snapshot`。
    pub async fn read_file_change(
        &self,
        session: &Session,
        seq: u64,
    ) -> Result<FileChangeContent, SessionServiceError> {
        let events = session.events().load().await?;
        // 事件流按连续递增 `seq` 落盘与加载，二分查找 O(log n)（不再线性扫描整条事件流）。
        let payload = events
            .binary_search_by_key(&seq, |record| record.seq)
            .ok()
            .and_then(|index| events.get(index))
            .and_then(|record| match &record.event {
                Event::FileChanged { payload } => Some(payload),
                _ => None,
            })
            .ok_or_else(|| {
                SessionServiceError::FileChange(format!("No file change event at seq {seq}"))
            })?;
        let before = match payload.before.as_deref() {
            Some(hash) => Some(
                self.snapshots
                    .get(hash)
                    .await
                    .map_err(|error| SessionServiceError::Snapshot(error.to_string()))?,
            ),
            None => None,
        };
        let after = match payload.after.as_deref() {
            Some(hash) => Some(
                self.snapshots
                    .get(hash)
                    .await
                    .map_err(|error| SessionServiceError::Snapshot(error.to_string()))?,
            ),
            None => None,
        };
        Ok(FileChangeContent {
            seq,
            path: payload.path.clone(),
            op: payload.op,
            before,
            after,
        })
    }

    /// 计算指定 `file.changed` 事件的行级 Diff；二进制/超大内容按 `line_diff` 规则降级，不抛错。
    pub async fn diff_change(
        &self,
        session: &Session,
        seq: u64,
    ) -> Result<FileChangeDiff, SessionServiceError> {
        let change = self.read_file_change(session, seq).await?;
        let before = decode_diff_text(change.before.as_deref(), None);
        let after = decode_diff_text(change.after.as_deref(), None);
        let diff = diff_lines(
            before.text.as_deref(),
            after.text.as_deref(),
            DiffOptions {
                binary: before.binary || after.binary,
                before_bytes: Some(before.bytes),
                after_bytes: Some(after.bytes),
            },
        );
        Ok(FileChangeDiff {
            seq: change.seq,
            path: change.path,
            op: change.op,
            diff,
        })
    }

    /// 会话级文件变更汇总：只读一次事件流，按路径去重取首个 `before` 与末个 `after` 计算净增删行；
    /// 单个文件快照缺失/损坏时跳过，最终内容回到原样的文件不计入。
    pub async fn change_stats(
        &self,
        session: &Session,
    ) -> Result<ChangeSummary, SessionServiceError> {
        let events = session.events().load().await?;
        let entries: Vec<FileChangeEntry> = events
            .iter()
            .filter_map(|record| match &record.event {
                Event::FileChanged { payload } => Some(FileChangeEntry {
                    path: payload.path.clone(),
                    before: payload.before.clone(),
                    after: payload.after.clone(),
                }),
                _ => None,
            })
            .collect();
        let snapshots = &self.snapshots;
        Ok(summarize_change_stats(&entries, |hash| {
            Box::pin(async move {
                snapshots
                    .get(hash)
                    .await
                    .map_err(|error| std::io::Error::other(error.to_string()))
            })
        })
        .await)
    }

    /// 手动触发生命周期 hooks；CLI 用它包住会话启动与结束。
    ///
    /// `cwd` 缺省为 `project_root`，`timestamp` 缺省为当前 UTC ISO8601（毫秒）时间戳；
    /// 钩子失败、超时或输出非法只走告警回调并忽略，不返回错误（fail-open）。
    pub async fn run_hooks(
        &self,
        event: HookEventName,
        input: HookTriggerInput,
        signal: Option<CancellationToken>,
    ) -> HookOutcome {
        let input = input.into_input(event, current_iso8601());
        self.hooks.run(event, input, signal).await
    }

    /// 校验并读取本地图片为会话附件输入；不缩放、不转码。
    ///
    /// 相对路径基于 `project_root` 解析；文件缺失、格式不支持、边长超过 2000
    /// 或体积超过 8 MiB 时返回 `ImageFile` 错误。
    pub async fn prepare_image(
        &self,
        project_root: &Path,
        path: &Path,
    ) -> Result<SessionImageInput, SessionServiceError> {
        prepare_image_file(project_root, path)
            .await
            .map_err(SessionServiceError::ImageFile)
    }

    /// 抓取网络图片并校验（仅由用户显式粘贴/拖入 URL 时调用）。
    pub async fn prepare_image_url(
        &self,
        url: &str,
    ) -> Result<SessionImageInput, SessionServiceError> {
        fetch_image_url(url)
            .await
            .map_err(SessionServiceError::ImageUrl)
    }

    /// 校验内存图片字节（粘贴/拖拽），与文件入口共用格式与尺寸规则。
    pub fn prepare_image_bytes(
        &self,
        bytes: &[u8],
    ) -> Result<SessionImageInput, SessionServiceError> {
        prepare_image_buffer(bytes).map_err(SessionServiceError::ImageFile)
    }

    /// 读取历史输入图片附件，供界面渲染对话记录。
    ///
    /// 按事件流顺序查找首个引用该附件 ID 的 `user.input` / `tool.result` 元数据，
    /// 未找到返回 `Attachment`；附件缺失或 ID 非法由 `AttachmentStore` 透传。
    pub async fn read_attachment(
        &self,
        session: &Session,
        attachment_id: &str,
    ) -> Result<AttachmentContent, SessionServiceError> {
        let events = session.events().load().await?;
        let (media_type, width, height) = events
            .iter()
            .filter_map(|record| match &record.event {
                Event::UserInput { payload } => payload.images.as_deref(),
                Event::ToolResult { payload } => payload.images.as_deref(),
                _ => None,
            })
            .find_map(|images| {
                images
                    .iter()
                    .find(|image| image.attachment_id == attachment_id)
            })
            .map(|image| (image.media_type, image.width, image.height))
            .ok_or_else(|| {
                SessionServiceError::Attachment(format!("Unknown attachment: {attachment_id}"))
            })?;
        let bytes = AttachmentStore::new()
            .get(session.directory(), attachment_id)
            .await?;
        Ok(AttachmentContent {
            attachment_id: attachment_id.to_owned(),
            media_type,
            width,
            height,
            data: encode_base64(&bytes),
        })
    }

    /// 读取工作区信任状态与需要展示的资源清单。
    ///
    /// `decision` 为 `Some(true)` 已信任、`Some(false)` 明确拒绝、`None` 待询问；
    /// 多根按主根在前去重，资源与技能文件保持根顺序。
    pub async fn get_workspace_trust(
        &self,
        project_root: &Path,
        roots: Option<&[PathBuf]>,
    ) -> Result<WorkspaceTrustStatus, SessionServiceError> {
        let all_roots = unique_workspace_roots(Some(project_root), roots);
        let mut tasks = JoinSet::new();
        for (index, root) in all_roots.iter().cloned().enumerate() {
            tasks.spawn(async move {
                let resources = workspace_trust_resources(&root).await;
                let skill_files = match &resources.skills_directory {
                    Some(directory) => trust_prompt_skill_files(directory).await,
                    None => Vec::new(),
                };
                (index, resources, skill_files)
            });
        }
        let mut entries: Vec<Option<(WorkspaceTrustResources, Vec<PathBuf>)>> =
            (0..all_roots.len()).map(|_| None).collect();
        while let Some(joined) = tasks.join_next().await {
            if let Ok((index, resources, skill_files)) = joined {
                entries[index] = Some((resources, skill_files));
            }
        }

        let mut status = WorkspaceTrustStatus {
            required: false,
            decision: None,
            files: Vec::new(),
            skill_directories: Vec::new(),
        };
        for (resources, skill_files) in entries.into_iter().flatten() {
            status.required |= resources.project_config.is_some()
                || resources.skills_directory.is_some()
                || resources.agents_file.is_some();
            if let Some(path) = resources.project_config {
                status.files.push(path);
            }
            if let Some(path) = resources.agents_file {
                status.files.push(path);
            }
            status.files.extend(skill_files);
            if let Some(directory) = resources.skills_directory {
                status.skill_directories.push(directory);
            }
        }
        let global = self.load_raw_config(None).await?;
        let session_trusted = lock_unpoisoned(&self.session_trust).clone();
        status.decision =
            resolve_workspace_trust_for_roots(&global.config, &all_roots, Some(&session_trusted))
                .await;
        Ok(status)
    }

    /// 授予工作区信任：`remember == false` 仅当前服务进程有效，`true` 写入全局
    /// `config.toml` 的 `[trusts]` 表；成功后失效配置缓存。
    pub async fn accept_workspace_trust(
        &self,
        project_root: &Path,
        remember: bool,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        let all_roots = unique_workspace_roots(Some(project_root), roots);
        if !remember {
            let mut session_trust = lock_unpoisoned(&self.session_trust);
            for root in &all_roots {
                session_trust.insert(normalize_project_root(root));
            }
            drop(session_trust);
            self.invalidate_config_cache();
            return Ok(());
        }
        self.with_settings_write(async || self.persist_workspace_trust(&all_roots, true).await)
            .await
    }

    /// 拒绝工作区信任并持久化 `false`（下次启动不再询问）；成功后失效配置缓存。
    pub async fn deny_workspace_trust(
        &self,
        project_root: &Path,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        let all_roots = unique_workspace_roots(Some(project_root), roots);
        self.with_settings_write(async || self.persist_workspace_trust(&all_roots, false).await)
            .await
    }

    /// 列出可用技能：用户级技能总是可见；项目级技能仅在已信任时可见。
    ///
    /// `project_root` 为 `None` 且未提供 `roots` 时只列用户级技能；
    /// 项目根与会话级临时信任/持久信任共同决定是否扫描项目 `.moros/skills`。
    pub async fn list_skills(
        &self,
        project_root: Option<&Path>,
        roots: Option<&[PathBuf]>,
    ) -> Result<Vec<SkillSummary>, SessionServiceError> {
        let all_roots = unique_workspace_roots(project_root, roots);
        let trusted = if all_roots.is_empty() {
            false
        } else {
            let global = self.load_raw_config(None).await?;
            let session_trusted = lock_unpoisoned(&self.session_trust).clone();
            resolve_workspace_trust_for_roots(&global.config, &all_roots, Some(&session_trusted))
                .await
                == Some(true)
        };
        let options = ListSkillsOptions {
            home_dir: self.home_dir.clone(),
            project_root: None,
            roots: all_roots,
            trusted,
        };
        Ok(collect_skills(&options).await)
    }

    /// 用户级与项目级技能目录（供技能页展示实际扫描路径）。
    pub fn skills_directories(&self, project_root: Option<&Path>) -> SkillsDirectories {
        SkillsDirectories {
            user: user_skills_directory(&self.home_dir),
            all_user: user_skill_directories(&self.home_dir),
            project: project_root.map(project_skills_directory),
        }
    }

    /// 新建用户技能（仅 `~/.moros/skills` 可写）。
    pub async fn create_skill(
        &self,
        name: &str,
        draft: &SkillDraft,
    ) -> Result<SkillSummary, SessionServiceError> {
        create_user_skill(&self.home_dir, name, draft)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 更新用户技能；路径由调用方从 `SkillSummary.path` 传入，底层校验目录约束。
    pub async fn update_skill(
        &self,
        skill_path: &Path,
        draft: &SkillDraft,
    ) -> Result<SkillSummary, SessionServiceError> {
        update_user_skill(&self.home_dir, skill_path, draft)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 删除用户技能整个目录；目标不存在视为成功，拒绝越界与删除根目录。
    pub async fn delete_skill(&self, skill_path: &Path) -> Result<(), SessionServiceError> {
        delete_user_skill(&self.home_dir, skill_path)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 读取技能完整文档，供编辑表单回填。
    pub async fn get_skill_document(
        &self,
        skill_path: &Path,
    ) -> Result<SkillDocument, SessionServiceError> {
        read_skill_document(skill_path)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 从本地目录导入技能到 `~/.moros/skills`，复制源目录全部内容。
    pub async fn import_skill(
        &self,
        source_dir: &Path,
    ) -> Result<SkillSummary, SessionServiceError> {
        import_skill_from_folder(&self.home_dir, source_dir)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 导出会话为 JSON / Markdown / 自包含 HTML；格式按目标扩展名选择。
    ///
    /// 目标默认是主工作区根下的 `moros-<session.id>.md`；默认及相对路径都经过会话
    /// 全部工作区根的路径沙箱校验。仅当 `allow_outside_sandbox` 为真且显式传入绝对
    /// 路径时跳过沙箱。导出只读取事件快照，不占租约、不修改会话。
    pub async fn export_session(
        &self,
        session: &Session,
        target: Option<&str>,
        allow_outside_sandbox: bool,
    ) -> Result<SessionExportResult, SessionServiceError> {
        let meta = session.meta();
        let default_filename = format!("moros-{}.md", meta.id);
        let requested = target.unwrap_or(&default_filename);
        let path = if allow_outside_sandbox && target.is_some_and(is_absolute_export_target) {
            resolve_project_path(Path::new(requested))
        } else {
            let roots = session_workspace_roots(session);
            let options = PathSandboxOptions {
                allow_missing_leaf: true,
                ..PathSandboxOptions::default()
            };
            PathBuf::from(
                resolve_sandbox_path(&roots, requested, &options)
                    .await
                    .map_err(|error| SessionServiceError::Export(error.to_string()))?,
            )
        };
        let format = match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("json") => SessionExportFormat::Json,
            Some("html") | Some("htm") => SessionExportFormat::Html,
            _ => SessionExportFormat::Markdown,
        };
        let events = session.events().snapshot().await?;
        let export_meta = SessionExportMeta {
            id: meta.id.clone(),
            title: meta.title.clone(),
            project_root: meta.project_root.clone(),
            mode: meta.mode,
            created_at: meta.created_at.clone(),
        };
        let content = render_session_export(&export_meta, &events, format);
        let created = !path.exists();
        let path_string = path.to_string_lossy().into_owned();
        atomic_write_file(&path, content.as_bytes())
            .await
            .map_err(|error| SessionServiceError::Export(error.to_string()))?;
        Ok(SessionExportResult {
            path: path_string,
            format,
            bytes: content.len(),
            created,
        })
    }

    /// 校验事件并返回按事件顺序排列的原始回放记录；按完整会话 ID 只读打开，不占租约。
    pub async fn replay(&self, session_id: &str) -> Result<Vec<EventRecord>, SessionServiceError> {
        let session = self.sessions.open(session_id).await?;
        self.read_events(&session, EventReadOptions::default())
            .await
    }

    /// 聚合会话用量：上下文占用取最近一次请求的输入 token，缓存命中率取累计缓存读取 / 累计总输入。
    pub async fn get_session_metrics(
        &self,
        session: &Session,
    ) -> Result<SessionMetrics, SessionServiceError> {
        let events = session.events().snapshot().await?;
        let mut metrics = SessionMetrics::default();
        for record in events.as_slice() {
            let Event::LlmResponse { payload } = &record.event else {
                continue;
            };
            let usage = &payload.usage;
            metrics.input_tokens = metrics.input_tokens.saturating_add(usage.input_tokens);
            metrics.output_tokens = metrics.output_tokens.saturating_add(usage.output_tokens);
            metrics.cache_read_tokens = metrics
                .cache_read_tokens
                .saturating_add(usage.cache_read_tokens.unwrap_or(0));
            metrics.cache_write_tokens = metrics
                .cache_write_tokens
                .saturating_add(usage.cache_write_tokens.unwrap_or(0));
            metrics.context_used = usage.input_tokens;
        }
        metrics.cache_hit_rate = if metrics.input_tokens > 0 {
            (metrics.cache_read_tokens as f64 / metrics.input_tokens as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Ok(metrics)
    }

    /// 项目审计：按项目聚合全部会话事件，Creator 保留全部事件，Standard 仅保留错误/限流/审批拒绝；
    /// 可选正则匹配单条记录 JSON（`sid, seq, type, summary`）。只读打开会话，不占租约。
    pub async fn read_audit(
        &self,
        project_root: &Path,
        grep: Option<&str>,
    ) -> Result<Vec<AuditRecord>, SessionServiceError> {
        let root = resolve_project_path(project_root);
        let matcher = grep
            .map(|pattern| {
                Regex::new(pattern).map_err(|error| {
                    SessionServiceError::Audit(format!("Invalid regular expression: {error}"))
                })
            })
            .transpose()?;
        let metas = self.sessions.list(Some(&root)).await;
        let mut records = Vec::new();
        for meta in metas {
            let session = self.sessions.open(&meta.id).await?;
            let events = session.events().snapshot().await?;
            let full = meta.mode == Mode::Creator;
            for record in events.as_slice() {
                let kind = event_type(&record.event);
                if !full && !matches!(kind, "error" | "limit.blocked" | "approval.denied") {
                    continue;
                }
                let audit = AuditRecord {
                    sid: meta.id.clone(),
                    seq: record.seq,
                    event_type: kind.to_owned(),
                    summary: audit_summary(&record.event),
                };
                if let Some(matcher) = &matcher {
                    let text = serde_json::to_string(&audit)
                        .map_err(|error| SessionServiceError::Audit(error.to_string()))?;
                    if !matcher.is_match(&text) {
                        continue;
                    }
                }
                records.push(audit);
            }
        }
        Ok(records)
    }

    /// 环境诊断：只读聚合配置选择校验、供应商凭据可用性、MCP 配置与本机工具探测。
    /// 配置加载失败不抛出，错误文案进入 `errors`，仍返回环境探测结果。
    pub async fn doctor(&self, project_root: Option<&Path>) -> DiagnosticReport {
        let mut config_loaded = false;
        let mut providers = Vec::new();
        let mut mcp_servers = Vec::new();
        let mut errors = Vec::new();
        match self.load_config_for_project(project_root).await {
            Ok(loaded) => {
                config_loaded = true;
                if let Some(provider_name) = loaded
                    .config
                    .provider
                    .as_deref()
                    .filter(|name| !name.is_empty())
                {
                    match loaded.providers.providers.get(provider_name) {
                        None => {
                            errors.push(format!("Unknown provider configured: {provider_name}"))
                        }
                        Some(provider) => {
                            if let Some(model_id) = loaded
                                .config
                                .model
                                .as_deref()
                                .filter(|model| !model.is_empty())
                                && !provider.models.iter().any(|model| model.id == model_id)
                            {
                                errors.push(format!(
                                    "Unknown model configured: {provider_name}/{model_id}"
                                ));
                            }
                        }
                    }
                }
                for skip in &loaded.skipped {
                    errors.push(format!(
                        "Skipped invalid config entry at {}: {}",
                        skip.path, skip.reason
                    ));
                }
                let env = self.env.as_ref();
                providers = loaded
                    .providers
                    .providers
                    .iter()
                    .map(|(name, provider)| DiagnosticProvider {
                        name: name.clone(),
                        available: provider_has_configured_credential(provider, env),
                        model_count: provider.models.len(),
                    })
                    .collect();
                mcp_servers = loaded
                    .config
                    .mcp_servers
                    .iter()
                    .map(|server| DiagnosticMcpServer {
                        name: server.name.clone(),
                        server_type: server.server_type,
                        enabled: !server.disabled,
                    })
                    .collect();
            }
            Err(error) => errors.push(error.to_string()),
        }
        let environment = detect_environment(EnvironmentOptions {
            env: self.env.clone(),
            ..Default::default()
        })
        .await;
        DiagnosticReport {
            core_version: VERSION.to_owned(),
            config_loaded,
            providers,
            mcp_servers,
            environment,
            errors,
        }
    }

    /// 按全局/项目配置解析当前激活供应商；未选择 provider/model 返回 `None`，
    /// 解析失败返回结构化 `ProviderResolve` 错误。返回值含明文密钥，仅供调用方建立客户端。
    pub async fn resolve_provider(
        &self,
        project_root: Option<&Path>,
    ) -> Result<Option<ResolvedProvider>, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let options = ProviderResolutionOptions {
            env: self.env.as_ref(),
            cancel: None,
        };
        Ok(resolve_active_provider(&loaded.config, &loaded.providers, &options).await?)
    }

    /// 为项目准备 MCP 连接：装载配置并在后台启动全部启用的 server，不等待握手。
    /// MCP 配置只来自用户级 `config.toml`；配置损坏时告警并降级为无 MCP。
    pub async fn prepare_mcp(&self, project_root: impl AsRef<Path>, roots: Option<&[PathBuf]>) {
        if self.leases.is_disposed() {
            return;
        }
        if let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await {
            manager.start();
        }
    }

    /// 限时等待 MCP 启动收口；没有配置 server 时立即返回。
    pub async fn await_mcp_startup(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) {
        let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await else {
            return;
        };
        manager.start();
        manager.await_startup().await;
    }

    /// 当前项目的 MCP 连接状态；尚未准备时返回空数组。
    pub fn mcp_status(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) -> Vec<McpStatus> {
        let root = resolve_project_path(project_root.as_ref());
        let all_roots = unique_workspace_roots(Some(&root), roots);
        let key = mcp_manager_key(&root, &all_roots);
        lock_unpoisoned(&self.mcp_managers)
            .get(&key)
            .map(|manager| manager.status())
            .unwrap_or_default()
    }

    /// 手动重连指定 MCP server，返回可直接展示的结果说明；无配置或未知 server 返回错误。
    pub async fn reconnect_mcp(
        &self,
        project_root: impl AsRef<Path>,
        name: &str,
        roots: Option<&[PathBuf]>,
    ) -> Result<String, SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await else {
            return Err(SessionServiceError::Mcp(
                "No MCP servers are configured".to_string(),
            ));
        };
        manager.start();
        manager
            .reconnect(name)
            .await
            .map_err(|error| SessionServiceError::Mcp(error.to_string()))
    }

    /// 检查全部 MCP 连接，每个 server 一行结果；没有配置或已释放时返回空数组。
    pub async fn health_check_mcp(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) -> Vec<String> {
        let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await else {
            return Vec::new();
        };
        manager.start();
        manager.health_check().await
    }

    /// 新增或更新一个 MCP server：校验草稿 → 串行写回用户级 config.toml →
    /// 清配置缓存 → 增量替换目标连接（无缓存管理器时按新配置创建并启动）。
    /// 校验或写盘失败时，现有配置与连接均不受影响。
    pub async fn upsert_mcp_server(
        &self,
        project_root: impl AsRef<Path>,
        name: &str,
        draft: &McpServerDraft,
        roots: Option<&[PathBuf]>,
    ) -> Result<McpServerConfig, SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let config = validate_mcp_server_draft(name, draft).map_err(SessionServiceError::Mcp)?;
        let patch = McpServersPatch {
            set: vec![(name.to_string(), draft.clone())],
            remove: Vec::new(),
        };
        self.with_settings_write(async || {
            update_global_mcp_servers(&patch, &self.home_dir).await?;
            Ok(())
        })
        .await?;
        self.invalidate_config_cache();

        let project_root = project_root.as_ref();
        let (_, _, key) = mcp_manager_scope(project_root, roots);
        let existing = lock_unpoisoned(&self.mcp_managers).get(&key).cloned();
        if let Some(manager) = existing {
            manager.replace_server(config.clone()).await;
        } else if let Some((_, manager)) = self.ensure_mcp_manager(project_root, roots).await {
            manager.start();
        }
        Ok(config)
    }

    /// 删除一个 MCP server：串行写回用户级 config.toml 并清配置缓存；
    /// 已有管理器时只移除目标连接，删除最后一个 server 时一并摘除并关闭管理器。
    pub async fn remove_mcp_server(
        &self,
        project_root: impl AsRef<Path>,
        name: &str,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let patch = McpServersPatch {
            set: Vec::new(),
            remove: vec![name.to_string()],
        };
        self.with_settings_write(async || {
            update_global_mcp_servers(&patch, &self.home_dir).await?;
            Ok(())
        })
        .await?;
        self.invalidate_config_cache();

        let project_root = project_root.as_ref();
        let (_, _, key) = mcp_manager_scope(project_root, roots);
        let existing = lock_unpoisoned(&self.mcp_managers).get(&key).cloned();
        let Some(manager) = existing else {
            if let Some((_, manager)) = self.ensure_mcp_manager(project_root, roots).await {
                manager.start();
            }
            return Ok(());
        };
        manager.remove_server(name).await;
        if manager.status().is_empty() {
            let removed = {
                let _guard = self.mcp_prepare.lock().await;
                let mut managers = lock_unpoisoned(&self.mcp_managers);
                if managers
                    .get(&key)
                    .is_some_and(|current| Arc::ptr_eq(current, &manager))
                {
                    managers.remove(&key)
                } else {
                    None
                }
            };
            if let Some(removed) = removed {
                removed.close().await;
            }
        }
        Ok(())
    }

    /// 重新加载 MCP 配置并重建运行时连接（外部手改 config.toml 后调用）。
    pub async fn reload_mcp(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let project_root = project_root.as_ref();
        self.invalidate_mcp(project_root, roots).await;
        if let Some((_, manager)) = self.ensure_mcp_manager(project_root, roots).await {
            manager.start();
        }
        Ok(())
    }

    /// 清空配置缓存，并关闭、移除指定项目根的 MCP 管理器。
    async fn invalidate_mcp(&self, project_root: &Path, roots: Option<&[PathBuf]>) {
        let (_, _, key) = mcp_manager_scope(project_root, roots);
        let manager = {
            let _guard = self.mcp_prepare.lock().await;
            self.invalidate_config_cache();
            lock_unpoisoned(&self.mcp_managers).remove(&key)
        };
        if let Some(manager) = manager {
            manager.close().await;
        }
    }

    async fn ensure_mcp_manager(
        &self,
        project_root: &Path,
        roots: Option<&[PathBuf]>,
    ) -> Option<(String, Arc<McpManager>)> {
        if self.leases.is_disposed() {
            return None;
        }
        let (root, all_roots, key) = mcp_manager_scope(project_root, roots);
        if let Some(existing) = lock_unpoisoned(&self.mcp_managers).get(&key) {
            return Some((key, Arc::clone(existing)));
        }
        let _guard = self.mcp_prepare.lock().await;
        if self.leases.is_disposed() {
            return None;
        }
        if let Some(existing) = lock_unpoisoned(&self.mcp_managers).get(&key) {
            return Some((key, Arc::clone(existing)));
        }
        let loaded = match self.load_config_for_project(Some(&root)).await {
            Ok(loaded) => loaded,
            Err(error) => {
                if let Some(on_warning) = &self.on_warning {
                    on_warning(&format!("Cannot load MCP configuration: {error}"));
                }
                return None;
            }
        };
        if loaded.config.mcp_servers.is_empty() {
            return None;
        }
        let manager = Arc::new(McpManager::new(McpManagerOptions {
            project_root: root,
            roots: Some(all_roots),
            servers: loaded.config.mcp_servers.clone(),
            version: VERSION.to_owned(),
            env: self.env.clone(),
            transport_factory: None,
            reconnect_delays_ms: None,
            startup_settle_ms: None,
        }));
        lock_unpoisoned(&self.mcp_managers).insert(key.clone(), Arc::clone(&manager));
        Some((key, manager))
    }

    async fn persist_workspace_trust(
        &self,
        roots: &[PathBuf],
        trusted: bool,
    ) -> Result<(), SessionServiceError> {
        let set = roots
            .iter()
            .map(|root| {
                (
                    normalize_project_root(root).to_string_lossy().into_owned(),
                    trusted,
                )
            })
            .collect();
        let patch = TrustsPatch {
            set,
            remove: Vec::new(),
        };
        update_global_trusts(&patch, &self.home_dir).await?;
        self.invalidate_config_cache();
        Ok(())
    }

    async fn read_checkpoint_records(
        &self,
        session: &Session,
    ) -> Result<Vec<SnapshotRecord>, SessionServiceError> {
        self.snapshots
            .read_records(&session.meta().id)
            .await
            .map_err(|error| SessionServiceError::Snapshot(error.to_string()))
    }

    /// 回滚/检查点恢复只使用快照、事件与工作区根，不装配工具或解析模型配置，
    /// 因而配置损坏时仍可回滚；审批档位是未被回滚路径读取的占位值。
    fn checkpoint_pipeline(&self, session: &Session) -> ToolPipeline {
        let meta = session.meta();
        let project_root = meta.workspace_root.as_deref().unwrap_or(&meta.project_root);
        let events: Arc<dyn PipelineEventSink> = Arc::new(session.events().clone());
        let snapshots: Arc<dyn SnapshotStore> = Arc::new(self.snapshots.clone());
        let mut options = PipelineOptions::new(
            meta.id.clone(),
            PathBuf::from(project_root),
            meta.mode,
            ApprovalMode::Ask,
            events,
            snapshots,
            Vec::new(),
        );
        options.roots = meta
            .roots
            .as_ref()
            .map(|roots| roots.iter().map(PathBuf::from).collect());
        ToolPipeline::new(options)
    }

    /// 在源会话租约保护下分叉会话：复制事件前缀后，再把前缀内 `user.input` /
    /// `tool.result` 引用的图片附件复制到新会话目录；附件复制失败时删除已创建
    /// 的分叉会话并返回原错误。无长期租约时临时获取、刷新源快照并在结束后释放。
    pub async fn fork_session(
        &self,
        source: &mut Session,
        upto_seq: Option<u64>,
    ) -> Result<ForkResult, SessionServiceError> {
        self.with_session_lease(source, false, async |source| {
            let events = source.events().load().await?;
            let last_seq = events.last().map_or(0, |record| record.seq);
            let limit = upto_seq.map_or(last_seq, |seq| seq.min(last_seq));
            let mut attachment_ids = BTreeSet::new();
            for record in events
                .iter()
                .filter(|record| record.seq > 1 && record.seq <= limit)
            {
                let images = match &record.event {
                    Event::UserInput { payload } => payload.images.as_deref(),
                    Event::ToolResult { payload } => payload.images.as_deref(),
                    _ => None,
                };
                if let Some(images) = images {
                    for image in images {
                        attachment_ids.insert(image.attachment_id.clone());
                    }
                }
            }
            let ForkResult {
                session: forked,
                copied,
            } = self.sessions.fork(source, upto_seq).await?;
            let store = AttachmentStore::new();
            let copy_result: Result<(), AttachmentStoreError> = async {
                for attachment_id in &attachment_ids {
                    let content = store.get(source.directory(), attachment_id).await?;
                    store
                        .put(forked.directory(), attachment_id, content)
                        .await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = copy_result {
                let _ = self.sessions.delete(&forked.meta().id).await;
                return Err(SessionServiceError::AttachmentStore(error));
            }
            Ok(ForkResult {
                session: forked,
                copied,
            })
        })
        .await
    }

    /// 同会话管理操作串行执行：排队获取按会话 FIFO 锁，复用或临时获取租约，
    /// 在租约内刷新会话快照后调用闭包；错误和取消自动释放锁与临时租约。
    async fn with_session_management<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        self.with_session_management_locked(session, force, operation)
            .await
    }

    /// 已持有同会话管理锁时执行租约保护、刷新快照与闭包。
    async fn with_session_management_locked<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        self.with_session_lease(session, force, async |current| {
            // 取租约期间别的入口可能启动了回合，落盘前再确认一次。
            self.activity.assert_idle(&session_id)?;
            self.ensure_no_running_tasks(&session_id)?;
            self.sessions.refresh(current).await?;
            self.leases.sync_session(current);
            let outcome = operation(current).await;
            self.leases.sync_session(current);
            outcome
        })
        .await
    }

    /// 按完整会话 ID 串行执行管理操作：取得同会话管理锁后优先复用租约表中登记的句柄，
    /// 未持长期租约时轻量打开会话并校验精确 ID，在租约内刷新快照后调用闭包，
    /// 返回已打开会话句柄与闭包结果。
    async fn with_session_management_by_id<T, F>(
        &self,
        session_id: &str,
        force: bool,
        operation: F,
    ) -> Result<(Session, T), SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let gate = self.management.lock(session_id);
        let _guard = gate.lock().await;
        self.activity.assert_idle(session_id)?;
        let mut session = match self.leases.session(session_id) {
            Some(session) => {
                if session.meta().id != session_id {
                    return Err(SessionServiceError::FullSessionIdRequired);
                }
                session
            }
            None => self.open_session_for_mutation(session_id).await?,
        };
        let _active = self.activity.enter_management(session_id)?;
        let outcome = self
            .with_session_management_locked(&mut session, force, operation)
            .await?;
        Ok((session, outcome))
    }

    /// 修改会话标题：在同会话管理队列与租约保护下刷新快照，追加
    /// `session.renamed` 事件并更新 `state.json` 与调用方句柄元数据。
    pub async fn rename_session(
        &self,
        session: &mut Session,
        title: &str,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management(session, false, async |current| {
            self.sessions.rename(current, title).await?;
            Ok(())
        })
        .await
    }

    /// 归档或取消归档会话：在同会话管理队列与租约保护下刷新快照，追加
    /// `session.archived` 事件并更新 `state.json` 与调用方句柄元数据。
    pub async fn archive_session(
        &self,
        session: &mut Session,
        archived: bool,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management(session, false, async |current| {
            self.sessions.archive(current, archived).await?;
            Ok(())
        })
        .await
    }

    /// 恢复已归档会话：接受完整 ID 或唯一前缀，在同会话管理队列与租约内刷新快照，
    /// 确认仍处于归档状态后追加 `session.archived(false)` 并返回更新后的会话句柄。
    pub async fn restore_archived_session(
        &self,
        session_spec: &str,
    ) -> Result<Session, SessionServiceError> {
        let session_id = self.resolve_session_id(session_spec).await?;
        let (session, ()) = self
            .with_session_management_by_id(&session_id, false, async |current| {
                if !current.meta().archived {
                    return Err(SessionServiceError::SessionNotArchived);
                }
                self.sessions.archive(current, false).await?;
                Ok(())
            })
            .await?;
        Ok(session)
    }

    /// 删除已归档会话：接受完整 ID 或唯一前缀，在同会话管理队列与租约内刷新快照，
    /// 确认仍处于归档状态后销毁会话目录、释放租约，并返回删除前的会话句柄。
    pub async fn delete_archived_session(
        &self,
        session_spec: &str,
    ) -> Result<Session, SessionServiceError> {
        let session_id = self.resolve_session_id(session_spec).await?;
        let (session, ()) = self
            .with_session_management_by_id(&session_id, false, async |current| {
                if !current.meta().archived {
                    return Err(SessionServiceError::SessionNotArchived);
                }
                current.events().close().await;
                self.sessions.delete(&session_id).await?;
                self.forget_approved_scopes(&session_id);
                self.forget_session_overlays(&session_id);
                self.forget_session_tasks(&session_id);
                Ok(())
            })
            .await?;
        self.release_session_lease(&session_id).await;
        Ok(session)
    }

    /// 在同会话管理队列与租约内关闭事件句柄、销毁会话目录，并在成功后释放租约。
    async fn delete_managed_session(
        &self,
        session_id: &str,
        force: bool,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management_by_id(session_id, force, async |current| {
            current.events().close().await;
            self.sessions.delete(session_id).await?;
            self.forget_approved_scopes(session_id);
            self.forget_session_overlays(session_id);
            self.forget_session_tasks(session_id);
            Ok(())
        })
        .await?;
        self.release_session_lease(session_id).await;
        Ok(())
    }

    /// 删除会话：按完整会话 ID 排队、获取租约并刷新快照，关闭事件句柄后销毁目录，
    /// 成功后释放租约。空会话清理等调用方前置检查不在本方法内。
    pub async fn delete_session(&self, session_id: &str) -> Result<(), SessionServiceError> {
        self.delete_managed_session(session_id, false).await
    }

    /// 批量删除会话：按输入顺序逐个删除，单个失败不阻断其余删除；
    /// 返回成功 ID 与失败 ID/错误文案清单。`force` 透传给租约抢占逻辑。
    pub async fn delete_sessions(
        &self,
        session_ids: &[String],
        force: bool,
    ) -> DeleteSessionsResult {
        let mut result = DeleteSessionsResult::default();
        for session_id in session_ids {
            match self.delete_managed_session(session_id, force).await {
                Ok(()) => result.deleted.push(session_id.clone()),
                Err(error) => result.failed.push(DeleteSessionFailure {
                    id: session_id.clone(),
                    error: error.to_string(),
                }),
            }
        }
        result
    }

    /// 清理从未产生对话活动的新建会话：仅含 `session.created` / `mode.switched`
    /// 事件时在同会话管理队列与租约内关闭事件句柄、销毁目录并释放租约，返回 `true`；
    /// 出现其他事件（用户输入、改名、归档等）返回 `false` 并保留会话与原有长期租约。
    pub async fn discard_empty_session(
        &self,
        session_id: &str,
    ) -> Result<bool, SessionServiceError> {
        let (_, removed) = self
            .with_session_management_by_id(session_id, false, async |current| {
                let events = current.events().load().await?;
                let has_activity = events.iter().any(|record| {
                    !matches!(
                        record.event,
                        Event::SessionCreated { .. } | Event::ModeSwitched { .. }
                    )
                });
                if has_activity {
                    return Ok(false);
                }
                current.events().close().await;
                self.sessions.delete(session_id).await?;
                self.forget_approved_scopes(session_id);
                self.forget_session_overlays(session_id);
                self.forget_session_tasks(session_id);
                Ok(true)
            })
            .await?;
        if removed {
            self.release_session_lease(session_id).await;
        }
        Ok(removed)
    }

    /// 订阅会话实时事件流；回调在事件落盘后按追加顺序送达。
    /// 返回的 `EventSubscription` 调用 `unsubscribe()` 或 drop 即退订。
    pub fn subscribe_events<F>(&self, session: &Session, listener: F) -> EventSubscription
    where
        F: Fn(&EventRecord) + Send + Sync + 'static,
    {
        session.events().subscribe(listener)
    }

    /// 按序回读原始事件副本，可按 `seq` 闭区间过滤（`from_seq`/`to_seq`）。
    pub async fn read_events(
        &self,
        session: &Session,
        options: EventReadOptions,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read(options).await?)
    }

    /// 向上翻页回读原始事件：`before_seq` 不含该 `seq`，缺省为流末尾；
    /// limit 缺省 200、clamp 到 `1..=500`，返回页按 `seq` 升序。
    pub async fn read_events_page(
        &self,
        session: &Session,
        options: EventPageOptions,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read_page(options).await?)
    }

    /// 读取输入替换折叠后的生效对话事件（保留原始 `seq`，不返回水位）。
    pub async fn read_conversation_events(
        &self,
        session: &Session,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read_conversation().await?.events)
    }

    /// 先折叠整条对话，再按原始 `seq` 取 `before_seq` 之前最近 `limit` 条，
    /// 返回折叠事件页与 `revision_seq` / `last_seq` 水位；limit 缺省 200、clamp 到 `1..=500`。
    pub async fn read_conversation_events_page(
        &self,
        session: &Session,
        options: EventPageOptions,
    ) -> Result<ConversationEventsPage, SessionServiceError> {
        let folded = session.events().read_conversation().await?;
        let limit = options
            .limit
            .unwrap_or(DEFAULT_CONVERSATION_PAGE_LIMIT)
            .clamp(1, MAX_CONVERSATION_PAGE_LIMIT);
        let before_seq = options
            .before_seq
            .unwrap_or_else(|| folded.last_seq.saturating_add(1));
        let end = folded
            .events
            .partition_point(|record| record.seq < before_seq);
        let start = end.saturating_sub(limit);
        Ok(ConversationEventsPage {
            events: folded.events[start..end].to_vec(),
            revision_seq: folded.revision_seq,
            last_seq: folded.last_seq,
        })
    }

    /// 列出会话元数据；`project_root` 缺省列出所有项目，按 `(updatedAt, id)` 升序。
    pub async fn list_sessions(&self, project_root: Option<&Path>) -> Vec<SessionMeta> {
        self.sessions.list(project_root).await
    }

    /// 返回项目最近活动的会话 ID；没有会话时为 `None`。
    pub async fn latest_session_id(&self, project_root: &Path) -> Option<String> {
        self.list_sessions(Some(project_root))
            .await
            .last()
            .map(|meta| meta.id.clone())
    }

    /// 分页列出项目会话：按最后活动时间倒序，支持关键词与归档过滤。
    pub async fn list_sessions_page(
        &self,
        project_root: &Path,
        options: SessionListPageOptions,
    ) -> SessionListPage {
        let limit = clamp_limit(options.limit);
        let query = normalized_query(options.query.as_deref());
        let mut all = self.sessions.list(Some(project_root)).await;
        all.retain(|meta| {
            (options.include_archived || !meta.archived)
                && (query.is_empty() || meta.title.to_lowercase().contains(&query))
        });
        all.reverse();
        paginate(all, options.cursor, limit)
    }

    /// 分页列出跨项目归档会话：按最后活动时间倒序、同时间按 ID 升序。
    pub async fn list_archived_sessions_page(
        &self,
        options: ArchivedSessionsPageOptions,
    ) -> ArchivedSessionsPage {
        let archived = self
            .sessions
            .list(None)
            .await
            .into_iter()
            .filter(|meta| meta.archived)
            .collect::<Vec<_>>();
        let mut projects = archived
            .iter()
            .map(|meta| meta.project_root.clone())
            .collect::<Vec<_>>();
        projects.sort();
        projects.dedup();

        let query = normalized_query(options.query.as_deref());
        let normalized_project = options.project_root.as_deref().map(normalize_project_root);
        let mut filtered = archived
            .into_iter()
            .filter(|meta| {
                normalized_project.as_ref().is_none_or(|project| {
                    normalize_project_root(Path::new(&meta.project_root)) == *project
                })
            })
            .filter(|meta| query.is_empty() || meta.title.to_lowercase().contains(&query))
            .collect::<Vec<_>>();
        filtered.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        let page = paginate(filtered, options.cursor, clamp_limit(options.limit));
        ArchivedSessionsPage {
            items: page.items,
            projects,
            next_cursor: page.next_cursor,
        }
    }
}

/// 解析 MCP 管理器的根目录、去重工作区根与缓存键；所有 MCP 门面共用同一口径。
fn mcp_manager_scope(
    project_root: &Path,
    roots: Option<&[PathBuf]>,
) -> (PathBuf, Vec<PathBuf>, String) {
    let root = resolve_project_path(project_root);
    let all_roots = unique_workspace_roots(Some(&root), roots);
    let key = mcp_manager_key(&root, &all_roots);
    (root, all_roots, key)
}

/// MCP 管理器缓存键：规范化主根 + 全部去重工作区根，与 TS 拼接口径一致。
fn mcp_manager_key(root: &Path, all_roots: &[PathBuf]) -> String {
    let mut normalized = all_roots
        .iter()
        .map(|entry| normalize_project_root(entry).to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let primary = normalize_project_root(root).to_string_lossy().into_owned();
    if normalized.is_empty() {
        normalized.push(primary.clone());
    }
    format!("{primary}|{}", normalized.join("|"))
}

fn clamp_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_PAGE_LIMIT).clamp(1, MAX_PAGE_LIMIT)
}

fn normalized_query(query: Option<&str>) -> String {
    query.unwrap_or_default().trim().to_lowercase()
}

fn paginate(items: Vec<SessionMeta>, cursor: Option<usize>, limit: usize) -> SessionListPage {
    let offset = cursor.unwrap_or(0);
    let total = items.len();
    let page_items = items
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect::<Vec<_>>();
    let next = offset.saturating_add(page_items.len());
    SessionListPage {
        items: page_items,
        next_cursor: (next < total).then_some(next),
    }
}

fn elapsed_millis(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

fn test_model_failure(started: Instant, message: impl Into<String>) -> TestModelResult {
    TestModelResult {
        ok: false,
        duration_ms: elapsed_millis(started),
        text: None,
        error: Some(message.into()),
    }
}

/// 解析连通性测试的代理策略：显式 `httpProxy` 优先，否则继承全局代理配置。
fn test_model_proxy(
    input: &TestModelRequest,
    config: &AppConfig,
) -> (Option<ProxyMode>, Option<String>) {
    if let Some(proxy) = input
        .http_proxy
        .as_deref()
        .filter(|proxy| !proxy.is_empty())
    {
        return (None, Some(proxy.to_string()));
    }
    let configured_proxy = config
        .http_proxy
        .as_deref()
        .filter(|proxy| !proxy.is_empty());
    match config.proxy_mode {
        ProxyMode::Manual => match configured_proxy {
            Some(proxy) => (Some(ProxyMode::Manual), Some(proxy.to_string())),
            None => (Some(ProxyMode::Direct), None),
        },
        mode => (Some(mode), None),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::time::Duration;

    use tokio::sync::{mpsc, oneshot};

    use super::*;
    use crate::events::UserInputPayload;
    use crate::session::NewEvent;

    #[test]
    fn error_display_and_source_match_contract() {
        assert_eq!(
            SessionServiceError::FullSessionIdRequired.to_string(),
            "A full session ID is required"
        );
        assert!(
            SessionServiceError::FullSessionIdRequired
                .source()
                .is_none()
        );
        let error = SessionServiceError::SessionNotArchived;
        assert_eq!(error.to_string(), "Session is not archived");
        assert!(error.source().is_none());
        let error = SessionServiceError::from(SessionManagerError::InvalidSessionId);
        assert_eq!(error.to_string(), "Invalid session id");
        assert!(error.source().is_some());
        for (error, message) in [
            (
                SessionServiceError::LeaseRequired,
                "Session lease is required",
            ),
            (
                SessionServiceError::LeaseHeartbeatFailed,
                "Session lease heartbeat failed; reopen the session to continue",
            ),
        ] {
            assert_eq!(error.to_string(), message);
            assert!(error.source().is_none());
        }
        let error = SessionServiceError::from(SessionLeaseError::Io(std::io::Error::other("disk")));
        assert_eq!(error.to_string(), "disk");
        assert!(error.source().is_some());
        let error = SessionServiceError::from(AttachmentStoreError::InvalidAttachmentId);
        assert_eq!(error.to_string(), "Invalid attachment id");
        assert!(error.source().is_some());
        let error = SessionServiceError::SessionBusy;
        assert_eq!(error.to_string(), "Session is busy");
        assert!(error.source().is_none());
        let error = SessionServiceError::PlanSpec("Spec goal is required".to_owned());
        assert_eq!(error.to_string(), "Spec goal is required");
        assert!(error.source().is_none());
    }

    #[test]
    fn clamp_limit_defaults_and_clamps_to_contract_range() {
        assert_eq!(clamp_limit(None), 50);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(1)), 1);
        assert_eq!(clamp_limit(Some(100)), 100);
        assert_eq!(clamp_limit(Some(101)), 100);
        assert_eq!(clamp_limit(Some(usize::MAX)), 100);
    }

    #[test]
    fn test_model_proxy_prefers_input_and_inherits_manual_config() {
        let base = TestModelRequest {
            api: crate::config::ProviderApi::ChatCompletions,
            base_url: "http://127.0.0.1:1/v1".to_owned(),
            model_id: "m".to_owned(),
            api_key: None,
            provider_name: None,
            timeout_ms: None,
            http_proxy: None,
        };
        let mut config = AppConfig::default();
        assert_eq!(
            test_model_proxy(&base, &config),
            (Some(ProxyMode::System), None)
        );
        config.proxy_mode = ProxyMode::Manual;
        assert_eq!(
            test_model_proxy(&base, &config),
            (Some(ProxyMode::Direct), None)
        );
        config.http_proxy = Some("http://proxy.test:8080".to_owned());
        assert_eq!(
            test_model_proxy(&base, &config),
            (
                Some(ProxyMode::Manual),
                Some("http://proxy.test:8080".to_owned())
            )
        );
        let explicit = TestModelRequest {
            http_proxy: Some("http://input.test:3128".to_owned()),
            ..base
        };
        assert_eq!(
            test_model_proxy(&explicit, &config),
            (None, Some("http://input.test:3128".to_owned()))
        );
    }

    #[tokio::test]
    async fn management_queue_serializes_same_session_and_allows_other_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let service = Arc::new(SessionService::new(temp.path().join("data")));
        let project_root = temp.path().join("project");
        let mut first_handle = service
            .create_session(
                &project_root,
                CreateSessionOptions {
                    id: Some("queue-session".to_owned()),
                    title: Some("Queue".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let mut second_handle = service
            .open_session_for_mutation("queue-session")
            .await
            .unwrap();
        let mut other_handle = service
            .create_session(
                &project_root,
                CreateSessionOptions {
                    id: Some("other-session".to_owned()),
                    title: Some("Other".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let first_service = Arc::clone(&service);
        let first = tokio::spawn(async move {
            let result = first_service
                .with_session_management(&mut first_handle, false, async |session| {
                    session
                        .append(NewEvent::new(Event::UserInput {
                            payload: UserInputPayload {
                                text: "first".to_owned(),
                                images: None,
                                replaces_input_seq: None,
                            },
                        }))
                        .await?;
                    let _ = entered_tx.send(());
                    let _ = release_rx.await;
                    Ok(())
                })
                .await;
            result?;
            Ok::<Session, SessionServiceError>(first_handle)
        });
        tokio::time::timeout(Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();

        let (second_entered_tx, mut second_entered_rx) = mpsc::unbounded_channel();
        let second_service = Arc::clone(&service);
        let second = tokio::spawn(async move {
            let seen = second_service
                .with_session_management(&mut second_handle, false, async |session| {
                    let _ = second_entered_tx.send(());
                    Ok(session.events().load().await?.len())
                })
                .await?;
            Ok::<(Session, usize), SessionServiceError>((second_handle, seen))
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(80), second_entered_rx.recv())
                .await
                .is_err()
        );

        let (other_entered_tx, other_entered_rx) = oneshot::channel();
        let other_service = Arc::clone(&service);
        let other = tokio::spawn(async move {
            other_service
                .with_session_management(&mut other_handle, false, async |session| {
                    let _ = other_entered_tx.send(session.meta().id.clone());
                    Ok(())
                })
                .await?;
            Ok::<Session, SessionServiceError>(other_handle)
        });
        let other_id = tokio::time::timeout(Duration::from_secs(2), other_entered_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(other_id, "other-session");

        release_tx.send(()).unwrap();
        let first_session = first.await.unwrap().unwrap();
        assert_eq!(first_session.events().load().await.unwrap().len(), 2);
        let (second_session, seen) = second.await.unwrap().unwrap();
        assert_eq!(seen, 2);
        assert_eq!(second_session.events().load().await.unwrap().len(), 2);
        assert_eq!(second_entered_rx.try_recv().unwrap(), ());
        let other_session = other.await.unwrap().unwrap();
        assert_eq!(other_session.events().load().await.unwrap().len(), 1);
        assert!(
            service
                .management
                .queues
                .lock()
                .unwrap()
                .values()
                .all(|weak| weak.strong_count() == 0)
        );
    }

    #[tokio::test]
    async fn session_management_active_blocks_run_until_operation_finishes() {
        let temp = tempfile::tempdir().unwrap();
        let service = Arc::new(SessionService::new(temp.path().join("data")));
        let project_root = temp.path().join("project");
        let mut manage_session = service
            .create_session(
                &project_root,
                CreateSessionOptions {
                    id: Some("manage-active".to_owned()),
                    title: Some("Manage".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let mut run_session = service.open_session("manage-active").await.unwrap();
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let manage_service = Arc::clone(&service);
        let handle = tokio::spawn(async move {
            manage_service
                .with_session_management(&mut manage_session, false, async move |_| {
                    let _ = entered_tx.send(());
                    let _ = release_rx.await;
                    Ok(())
                })
                .await?;
            Ok::<Session, SessionServiceError>(manage_session)
        });
        tokio::time::timeout(Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();

        let called = Arc::new(StdMutex::new(false));
        let called_for_run = Arc::clone(&called);
        let error = service
            .with_session_run(&mut run_session, async move |_| {
                *lock_unpoisoned(&called_for_run) = true;
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(matches!(error, SessionServiceError::SessionBusy));
        assert_eq!(error.to_string(), "Session is busy");
        assert!(error.source().is_none());
        assert!(!*lock_unpoisoned(&called));

        release_tx.send(()).unwrap();
        let managed = handle.await.unwrap().unwrap();
        assert_eq!(managed.meta().id, "manage-active");
        let value = service
            .with_session_run(&mut run_session, async |_| Ok(7))
            .await
            .unwrap();
        assert_eq!(value, 7);
    }
}
