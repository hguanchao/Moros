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
    FileChangeOp, ImageMediaType, Mode, PlanApprovedPayload, SubagentEventPayload,
    SubagentFinishedPayload, SubagentStartedPayload, SubagentStatus, UserInputImage,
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
mod types;
pub use types::*;

mod coordinators;
use coordinators::*;

mod records;
pub use records::*;

mod runtime;
pub use runtime::*;

mod config;
mod derived;
mod diagnostics;
mod lifecycle;
mod management;
mod mcp;
mod plan;
mod run;
mod workspace;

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
