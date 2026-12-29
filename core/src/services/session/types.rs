use super::*;

pub(super) const DEFAULT_PAGE_LIMIT: usize = 50;
/// 分页条数上限，对齐 TS。
pub(super) const MAX_PAGE_LIMIT: usize = 100;
/// 对话投影分页默认条数，对齐 TS / `EventStore::read_page`。
pub(super) const DEFAULT_CONVERSATION_PAGE_LIMIT: usize = 200;
/// 对话投影分页条数上限，对齐 TS / `EventStore::read_page`。
pub(super) const MAX_CONVERSATION_PAGE_LIMIT: usize = 500;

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
