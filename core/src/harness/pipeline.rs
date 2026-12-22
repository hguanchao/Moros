//! 单次工具调用管线（对应原 `packages/core/src/harness/pipeline.ts`）。
//!
//! 把工具调用从 `tool.call` 事件开始，到参数校验、PreToolUse 钩子、路径沙箱、风险与
//! denylist、策略访问、审批/复审、写入前快照、执行与输出收尾、PostToolUse 钩子、写入后
//! 快照，再到最终 `tool.result` 事件串成一条可审计的顺序；并负责按步骤/任务/检查点回滚。
//!
//! 事件存储与快照对象库通过 [`PipelineEventSink`] / [`SnapshotStore`] 端口注入：
//! 后续 `session/event-store` 与 `session/snapshot-store` 迁移时直接实现接口即可，本模块
//! 不绑定磁盘格式。工具失败与安全拦截一律返回 `Ok(PipelineResult { is_error: true, .. })`，
//! 只有事件追加、输出存储等基础设施错误才返回 `Err(String)`。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::{Future, pending};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::events::{
    ApprovalDeniedPayload, ApprovalGrantedPayload, ApprovalRequestedPayload,
    ApprovalReviewedPayload, Event, EventRecord, FileChangeOp, FileChangedPayload,
    LimitBlockedPayload, LimitRule, Mode, QuestionAnsweredPayload, QuestionAskedPayload,
    ReviewDecision, RollbackDonePayload, RollbackScope, ToolCallPayload, ToolResultPayload,
    UserInputImage,
};
use crate::harness::approval_broker::{
    ApprovalDecision, ApprovalRequest, DEFAULT_APPROVAL_TIMEOUT_MS,
};
use crate::harness::approval_scope::approval_scope;
use crate::harness::command_text::{split_command_segments, tokenize_command_segment};
use crate::harness::hooks::{HookEventName, HookInput, HookRunner};
use crate::harness::path_sandbox::{
    PathPlatform, PathSandboxOptions, is_inside_spill_directory, qualify_workspace_path,
    resolve_sandbox_path, unqualify_workspace_path,
};
use crate::harness::policy::{AccessDecision, PolicyOverlay, create_policy};
use crate::harness::review::{CommandReviewer, ReviewRequest, ReviewVerdict};
use crate::harness::risk::{
    FILE_TOOL_RISK, RiskAssessment, RiskLevel, assess_command_risk, is_auto_approved,
};
use crate::session::AttachmentStore;
use crate::support::fs_error::is_missing_path;
use crate::tools::builtins::ask_user::RequestUserInput;
use crate::tools::output_collector::{
    DEFAULT_SPILL_THRESHOLD, OutputCollector, OutputCollectorOptions, SPILL_READBACK_MAX_BYTES,
};
use crate::tools::tool_images::{ToolImageInput, store_tool_images};
use crate::tools::{
    Tool, ToolContext, ToolError, ToolResource, ToolResult, ToolRiskLevel, WriteOutput,
};

const DENYLIST: [&str; 8] = [
    "rm -rf /",
    "rm -rf /*",
    "mkfs*",
    "format *",
    "dd if=* of=/dev/*",
    "reg delete *",
    "shutdown*",
    ":(){:|:&};:*",
];

const PRINT_COMMANDS: [&str; 2] = ["echo", "printf"];

static DENYLIST_TOKENS: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| {
    DENYLIST
        .iter()
        .map(|pattern| {
            tokenize_command_segment(pattern)
                .into_iter()
                .map(|token| token.to_lowercase())
                .collect()
        })
        .collect()
});

static ESCAPED_BACKSLASHES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\\\[\s\S]").expect("escaped backslash regex is valid"));
static LINE_CONTINUATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\\r?\n").expect("line continuation regex is valid"));
static SHELL_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#[^\r\n]*").expect("shell comment regex is valid"));
static SECRET_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(api[_-]?key|token|password)=\S+").expect("secret assignment regex is valid")
});
static SECRET_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)api.?key|secret|token|password").expect("key regex is valid")
});

/// 审批档位（对应 TS `ApprovalMode = "ask" | "auto" | "yolo"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalMode {
    Ask,
    Auto,
    Yolo,
}

/// 回滚/审批等待时使用的单调毫秒时钟。
pub type MonotonicClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// 工具流式输出回调：`(toolCallId, chunk)`。
pub type ToolOutputCallback = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// 事件追加结果 future（借用 sink）。
pub type PipelineEventFuture<'a> =
    Pin<Box<dyn Future<Output = Result<EventRecord, String>> + Send + 'a>>;

/// 管线的事件存储端口：自动分配连续 `seq` 与 `ts`，返回落库记录。
pub trait PipelineEventSink: Send + Sync {
    /// 当前最后一条事件的 `seq`（空会话为 `0`）。
    fn last_seq(&self) -> u64;

    /// 追加事件；`corr` 为关联 id（回滚、文件变更回滚等事件可为 `None`）。
    fn append<'a>(&'a self, corr: Option<String>, event: Event) -> PipelineEventFuture<'a>;
}

/// 快照对象库端口与快照记录类型归 `session::snapshot_store` 所有，这里重导出保持管线 API。
pub use crate::session::snapshot_store::{
    SnapshotFile, SnapshotFuture, SnapshotPhase, SnapshotRecord, SnapshotStore,
};

/// 回滚计划（与并发冲突检查通过后返回）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackPlan {
    pub files: Vec<String>,
    pub restored: usize,
    pub removed: usize,
}

/// 恢复检查点的结果（对齐 TS `restoreCheckpoint` 只返回这两个计数）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRestore {
    pub restored: usize,
    pub removed: usize,
}

/// 一次工具调用的最终结果。
#[derive(Debug, Clone, Default)]
pub struct PipelineResult {
    pub content: String,
    pub is_error: bool,
    pub changed_paths: Vec<String>,
    pub paused: bool,
    /// 工具原始返回的图片输入。
    pub images: Vec<ToolImageInput>,
    /// 已落盘并写入 `tool.result` 事件的图片元数据。
    pub stored_images: Vec<UserInputImage>,
}

/// 审批请求回调的输出 future。
pub type RequestApprovalFuture =
    Pin<Box<dyn Future<Output = Result<ApprovalDecision, String>> + Send + 'static>>;

type RequestApprovalCallback = Arc<
    dyn Fn(ApprovalRequest, String, Option<CancellationToken>) -> RequestApprovalFuture
        + Send
        + Sync,
>;

/// 人工审批回调包装（对应 TS `PipelineOptions.requestApproval`）。
#[derive(Clone)]
pub struct RequestApproval(RequestApprovalCallback);

impl RequestApproval {
    pub fn new<F, Fut>(handler: F) -> Self
    where
        F: Fn(ApprovalRequest, String, Option<CancellationToken>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ApprovalDecision, String>> + Send + 'static,
    {
        Self(Arc::new(move |request, session_id, signal| {
            Box::pin(handler(request, session_id, signal))
        }))
    }

    pub async fn request(
        &self,
        request: ApprovalRequest,
        session_id: String,
        signal: Option<CancellationToken>,
    ) -> Result<ApprovalDecision, String> {
        (self.0)(request, session_id, signal).await
    }
}

impl fmt::Debug for RequestApproval {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RequestApproval")
    }
}

/// 管线构造选项；公开字段便于测试与宿主直接注入依赖。
#[derive(Clone)]
pub struct PipelineOptions {
    pub session_id: String,
    pub project_root: PathBuf,
    /// 工作区根列表；`None` 时使用 `[project_root]`。
    pub roots: Option<Vec<PathBuf>>,
    pub mode: Mode,
    pub approval: ApprovalMode,
    pub events: Arc<dyn PipelineEventSink>,
    pub snapshots: Arc<dyn SnapshotStore>,
    pub attachments: Option<AttachmentStore>,
    pub session_directory: Option<PathBuf>,
    pub tools: Vec<Arc<dyn Tool>>,
    pub request_approval: Option<RequestApproval>,
    pub review_command: Option<CommandReviewer>,
    /// 共享的会话放行集合；`None` 时由管线自己创建。
    pub session_approved: Option<Arc<Mutex<HashSet<String>>>>,
    /// 自定义单调毫秒时钟（测试用）；`None` 时使用 `Instant`。
    pub monotonic_now: Option<MonotonicClock>,
    pub spill_threshold: Option<usize>,
    pub spill_directory: Option<PathBuf>,
    pub plan: PolicyOverlay,
    pub on_tool_output: Option<ToolOutputCallback>,
    pub hooks: Option<Arc<dyn HookRunner>>,
    pub request_user_input: Option<RequestUserInput>,
}

impl PipelineOptions {
    pub fn new(
        session_id: impl Into<String>,
        project_root: impl Into<PathBuf>,
        mode: Mode,
        approval: ApprovalMode,
        events: Arc<dyn PipelineEventSink>,
        snapshots: Arc<dyn SnapshotStore>,
        tools: Vec<Arc<dyn Tool>>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            project_root: project_root.into(),
            roots: None,
            mode,
            approval,
            events,
            snapshots,
            attachments: None,
            session_directory: None,
            tools,
            request_approval: None,
            review_command: None,
            session_approved: None,
            monotonic_now: None,
            spill_threshold: None,
            spill_directory: None,
            plan: PolicyOverlay::None,
            on_tool_output: None,
            hooks: None,
            request_user_input: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PolicyState {
    mode: Mode,
    approval: ApprovalMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureEvent {
    Error,
    LimitBlocked,
}

#[derive(Debug, Clone)]
struct ApprovalOutcome {
    approved: bool,
    message: String,
    snapshot_id: String,
}

#[derive(Debug, Clone)]
struct SnapshotTarget {
    absolute_path: String,
    relative_path: String,
    before: Option<String>,
}

#[derive(Debug, Clone)]
struct RollbackEntry {
    path: String,
    target: Option<String>,
    current: Option<String>,
}

struct PreparedRollback {
    entry: RollbackEntry,
    path: PathBuf,
    temporary: Option<PathBuf>,
    current: Option<String>,
}

/// 工具调用管线：持有工具表、事件/快照端口、共享审批放行集合与可变策略档位。
pub struct ToolPipeline {
    options: PipelineOptions,
    tools: HashMap<String, Arc<dyn Tool>>,
    clock: MonotonicClock,
    session_approved: Arc<Mutex<HashSet<String>>>,
    policy: Mutex<PolicyState>,
}

impl ToolPipeline {
    pub fn new(options: PipelineOptions) -> Self {
        let clock: MonotonicClock = match options.monotonic_now.clone() {
            Some(clock) => clock,
            None => {
                let start = Instant::now();
                Arc::new(move || u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
            }
        };
        let tools = options
            .tools
            .iter()
            .map(|tool| (tool.name().to_owned(), Arc::clone(tool)))
            .collect();
        let session_approved = options
            .session_approved
            .clone()
            .unwrap_or_else(|| Arc::new(Mutex::new(HashSet::new())));
        let policy = Mutex::new(PolicyState {
            mode: options.mode,
            approval: options.approval,
        });
        Self {
            options,
            tools,
            clock,
            session_approved,
            policy,
        }
    }

    /// 替换后续调用的模式与审批档位；已经开始的调用使用自己启动时的档位快照。
    pub fn set_policy(&self, mode: Mode, approval: ApprovalMode) {
        let mut policy = self
            .policy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        policy.mode = mode;
        policy.approval = approval;
    }

    fn current_policy(&self) -> PolicyState {
        *self
            .policy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    async fn append(&self, corr: Option<&str>, event: Event) -> Result<EventRecord, String> {
        self.options
            .events
            .append(corr.map(str::to_owned), event)
            .await
    }

    fn effective_roots(&self) -> Vec<PathBuf> {
        self.options
            .roots
            .clone()
            .unwrap_or_else(|| vec![self.options.project_root.clone()])
    }

    fn is_session_approved(&self, key: &str) -> bool {
        self.session_approved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(key)
    }

    fn mark_session_approved(&self, key: String) {
        self.session_approved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key);
    }

    /// 执行一次工具调用；工具自身失败与安全拦截返回 `is_error = true` 的正常结果。
    pub async fn run(
        &self,
        name: &str,
        raw_args: Value,
        corr: &str,
        signal: Option<CancellationToken>,
        tool_call_id: Option<&str>,
    ) -> Result<PipelineResult, String> {
        let roots = self.effective_roots();
        let policy_state = self.current_policy();
        let call_id = tool_call_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let call_event = self
            .append(
                Some(corr),
                Event::ToolCall {
                    payload: ToolCallPayload {
                        tool: name.to_owned(),
                        args: redact_arguments(&raw_args, ""),
                        tool_call_id: call_id.clone(),
                    },
                },
            )
            .await?;

        let Some(tool) = self.tools.get(name).cloned() else {
            return self
                .failure(
                    name,
                    "tool-not-found",
                    format!("Unknown tool: {name}"),
                    corr,
                    FailureEvent::Error,
                    None,
                    &call_id,
                )
                .await;
        };

        if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return self
                .failure(
                    name,
                    "aborted",
                    "Tool call was cancelled".to_owned(),
                    corr,
                    FailureEvent::Error,
                    None,
                    &call_id,
                )
                .await;
        }

        let args = match raw_args.as_object() {
            Some(object) => match tool.parse_arguments(object) {
                Ok(parsed) => parsed,
                Err(message) => {
                    return self
                        .failure(
                            name,
                            "invalid-arguments",
                            message,
                            corr,
                            FailureEvent::Error,
                            None,
                            &call_id,
                        )
                        .await;
                }
            },
            None => {
                return self
                    .failure(
                        name,
                        "invalid-arguments",
                        "Invalid arguments: expected an object".to_owned(),
                        corr,
                        FailureEvent::Error,
                        None,
                        &call_id,
                    )
                    .await;
            }
        };

        let project_root = self.options.project_root.clone();
        if let Some(hooks) = &self.options.hooks {
            let input = HookInput {
                event: HookEventName::PreToolUse,
                session_id: self.options.session_id.clone(),
                project_root: project_root.clone(),
                cwd: project_root.clone(),
                timestamp: current_iso8601(),
                prompt: None,
                tool: Some(name.to_owned()),
                tool_input: Some(Value::Object(args.clone())),
                tool_result: None,
                is_error: None,
                reason: None,
                final_text: None,
            };
            let outcome = hooks
                .run(HookEventName::PreToolUse, input, signal.clone())
                .await;
            if outcome.denied {
                let message = outcome
                    .reason
                    .unwrap_or_else(|| format!("Tool {name} blocked by hook"));
                return self
                    .failure(
                        name,
                        "hook",
                        message,
                        corr,
                        FailureEvent::LimitBlocked,
                        None,
                        &call_id,
                    )
                    .await;
            }
        }

        let resource = tool.resource();
        let mut resolved_paths = Vec::new();
        for path in tool.paths(&args) {
            let mut sandbox_options = PathSandboxOptions {
                allow_missing_leaf: resource == ToolResource::Write,
                ..PathSandboxOptions::default()
            };
            if resource == ToolResource::Read
                && let Some(spill_directory) = &self.options.spill_directory
            {
                sandbox_options.spill_directory =
                    Some(spill_directory.to_string_lossy().into_owned());
            }
            match resolve_sandbox_path(&roots, &path, &sandbox_options).await {
                Ok(resolved) => resolved_paths.push(resolved),
                Err(error) => {
                    let message = if error.missing {
                        format!("Path does not exist: {path}")
                    } else {
                        error.message
                    };
                    let kind = if error.missing {
                        "not-found"
                    } else {
                        "sandbox"
                    };
                    return self
                        .failure(
                            name,
                            kind,
                            message,
                            corr,
                            FailureEvent::Error,
                            None,
                            &call_id,
                        )
                        .await;
                }
            }
        }

        let executed_args = tool.apply_resolved_paths(&args, &resolved_paths);
        let command = tool.command(&args);
        let policy = create_policy(policy_state.mode, self.options.plan);
        let risk = match tool.risk() {
            Some(fixed) => RiskAssessment {
                level: tool_risk_level(fixed.level),
                rule: fixed.rule,
            },
            None => match &command {
                Some(command) => assess_command_risk(command),
                None => FILE_TOOL_RISK,
            },
        };

        if let Some(command) = &command
            && is_denied_command(command)
        {
            let command_for_event = if matches!(name, "background_start" | "background_send") {
                None
            } else {
                Some(redact_command(command))
            };
            return self
                .failure(
                    name,
                    "denylist",
                    "Command blocked by built-in denylist".to_owned(),
                    corr,
                    FailureEvent::LimitBlocked,
                    command_for_event,
                    &call_id,
                )
                .await;
        }

        let access = match resource {
            ToolResource::Read => policy.access.read,
            ToolResource::Write => policy.access.write,
            ToolResource::Shell => policy.access.shell,
        };
        if access == AccessDecision::Deny {
            return self
                .failure(
                    name,
                    "policy",
                    format!("Tool {name} is not allowed in {} mode", policy.id.as_str()),
                    corr,
                    FailureEvent::Error,
                    None,
                    &call_id,
                )
                .await;
        }

        let approval = self
            .approve_if_required(
                &tool,
                &args,
                access,
                risk,
                command.as_deref(),
                corr,
                signal.clone(),
                policy_state.approval,
            )
            .await?;
        if !approval.approved {
            return self
                .failure(
                    name,
                    "approval",
                    approval.message,
                    corr,
                    FailureEvent::Error,
                    None,
                    &call_id,
                )
                .await;
        }

        let mut snapshots = Vec::new();
        if !resolved_paths.is_empty() && resource == ToolResource::Write && policy.snapshot {
            match self.snapshot_before(&roots, &resolved_paths).await {
                Ok(targets) => {
                    let files = targets
                        .iter()
                        .map(|target| SnapshotFile {
                            path: target.relative_path.clone(),
                            op: if target.before.is_none() {
                                FileChangeOp::Create
                            } else {
                                FileChangeOp::Modify
                            },
                            before: target.before.clone(),
                            after: None,
                        })
                        .collect();
                    if let Err(error) = self
                        .options
                        .snapshots
                        .append_record(
                            &self.options.session_id,
                            SnapshotRecord {
                                id: approval.snapshot_id.clone(),
                                phase: SnapshotPhase::Before,
                                seq: call_event.seq,
                                files,
                                ts: None,
                            },
                        )
                        .await
                    {
                        return self
                            .failure(
                                name,
                                "snapshot",
                                error,
                                corr,
                                FailureEvent::Error,
                                None,
                                &call_id,
                            )
                            .await;
                    }
                    snapshots = targets;
                }
                Err(error) => {
                    return self
                        .failure(
                            name,
                            "snapshot",
                            error,
                            corr,
                            FailureEvent::Error,
                            None,
                            &call_id,
                        )
                        .await;
                }
            }
        }

        let started_at = self.now();
        let spill_directory = self
            .options
            .spill_directory
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("moros-spill"));
        let spill_directory_text = spill_directory.to_string_lossy().into_owned();
        let reading_spill = resolved_paths.iter().any(|path| {
            is_inside_spill_directory(&spill_directory_text, path, PathPlatform::host())
        });
        let transient_output = name == "background_logs";
        let threshold = if reading_spill || transient_output {
            0
        } else {
            self.options
                .spill_threshold
                .unwrap_or(DEFAULT_SPILL_THRESHOLD)
        };
        let collector = Arc::new(AsyncMutex::new(OutputCollector::new(
            OutputCollectorOptions {
                threshold,
                directory: Some(spill_directory),
                name: format!("{}-{name}", call_event.seq),
                max_bytes: reading_spill.then_some(SPILL_READBACK_MAX_BYTES),
            },
        )));
        let streamed_output = Arc::new(AtomicBool::new(false));
        let write_error = Arc::new(Mutex::new(None::<String>));

        let on_tool_output = self.options.on_tool_output.clone();
        let write_call_id = call_id.clone();
        let write_collector = Arc::clone(&collector);
        let write_streamed = Arc::clone(&streamed_output);
        let write_error_slot = Arc::clone(&write_error);
        let write_output = WriteOutput::new(move |chunk: String| {
            write_streamed.store(true, Ordering::SeqCst);
            if let Some(callback) = &on_tool_output {
                callback(&write_call_id, &chunk);
            }
            let collector = Arc::clone(&write_collector);
            let write_error = Arc::clone(&write_error_slot);
            async move {
                let mut guard = collector.lock().await;
                if let Err(error) = guard.write(&chunk).await {
                    let mut slot = write_error
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if slot.is_none() {
                        *slot = Some(error.to_string());
                    }
                }
            }
        });

        let request_user_input = self.options.request_user_input.clone().map(|inner| {
            let events = Arc::clone(&self.options.events);
            let corr = corr.to_owned();
            let clock = Arc::clone(&self.clock);
            RequestUserInput::new(move |request, request_session_id, request_signal| {
                let inner = inner.clone();
                let events = Arc::clone(&events);
                let corr = corr.clone();
                let clock = Arc::clone(&clock);
                async move {
                    let asked_at = clock();
                    let questions = request.questions.clone();
                    events
                        .append(
                            Some(corr.clone()),
                            Event::QuestionAsked {
                                payload: QuestionAskedPayload {
                                    id: request.id.clone(),
                                    tool_call_id: request.tool_call_id.clone(),
                                    questions,
                                },
                            },
                        )
                        .await
                        .map_err(ToolError::new)?;
                    let answer = inner
                        .request(request, request_session_id, request_signal)
                        .await?;
                    let duration_ms = clock().saturating_sub(asked_at);
                    events
                        .append(
                            Some(corr),
                            Event::QuestionAnswered {
                                payload: QuestionAnsweredPayload {
                                    id: answer.id.clone(),
                                    outcome: answer.outcome,
                                    answers: answer.answers.clone(),
                                    duration_ms,
                                },
                            },
                        )
                        .await
                        .map_err(ToolError::new)?;
                    Ok(answer)
                }
            })
        });

        let context = ToolContext {
            tool_call_id: Some(call_id.clone()),
            session_id: self.options.session_id.clone(),
            project_root: project_root.clone(),
            roots: Some(roots.clone()),
            signal: signal.clone(),
            write_output: Some(write_output),
            request_user_input,
        };

        let execution = tool.execute(executed_args, &context).await;
        let result = match execution {
            Ok(result) => result,
            Err(error) => ToolResult::error(error.message),
        };

        if let Some(hooks) = &self.options.hooks {
            let input = HookInput {
                event: HookEventName::PostToolUse,
                session_id: self.options.session_id.clone(),
                project_root: project_root.clone(),
                cwd: project_root,
                timestamp: current_iso8601(),
                prompt: None,
                tool: Some(name.to_owned()),
                tool_input: Some(Value::Object(args)),
                tool_result: Some(Value::String(result.content.clone())),
                is_error: result.is_error.then_some(true),
                reason: None,
                final_text: None,
            };
            let _ = hooks.run(HookEventName::PostToolUse, input, signal).await;
        }

        match self
            .finalize_tool_result(
                name,
                corr,
                &call_id,
                result,
                collector,
                streamed_output,
                write_error,
                &snapshots,
                &approval.snapshot_id,
                &roots,
                started_at,
            )
            .await
        {
            Ok(result) => Ok(result),
            Err(error) => {
                self.failure(
                    name,
                    "tool-finalization",
                    error,
                    corr,
                    FailureEvent::Error,
                    None,
                    &call_id,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_tool_result(
        &self,
        name: &str,
        corr: &str,
        call_id: &str,
        result: ToolResult,
        collector: Arc<AsyncMutex<OutputCollector>>,
        streamed_output: Arc<AtomicBool>,
        write_error: Arc<Mutex<Option<String>>>,
        snapshots: &[SnapshotTarget],
        snapshot_id: &str,
        roots: &[PathBuf],
        started_at: u64,
    ) -> Result<PipelineResult, String> {
        let collected = {
            let mut guard = collector.lock().await;
            let write_failure = write_error
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(error) = write_failure {
                let _ = guard.finish().await;
                return Err(error);
            }
            if !result.content.is_empty() {
                let chunk = if streamed_output.load(Ordering::SeqCst) {
                    format!("\n{}", result.content)
                } else {
                    result.content.clone()
                };
                guard
                    .write(&chunk)
                    .await
                    .map_err(|error| error.to_string())?;
            }
            guard.finish().await.map_err(|error| error.to_string())?
        };

        let stored_images = store_tool_images(
            &result.images,
            self.options.attachments.as_ref(),
            self.options.session_directory.as_deref(),
        )
        .await
        .map_err(|error| error.to_string())?;

        if !snapshots.is_empty() {
            self.record_snapshot_after(roots, snapshots, &result.changed_paths, corr, snapshot_id)
                .await?;
        }

        let elapsed_ms = self.now().saturating_sub(started_at);
        let spill_path = collected
            .spill_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let images = if stored_images.is_empty() {
            None
        } else {
            Some(stored_images.clone())
        };
        self.append(
            Some(corr),
            Event::ToolResult {
                payload: ToolResultPayload {
                    tool: name.to_owned(),
                    result: collected.text.clone(),
                    is_error: result.is_error,
                    tool_call_id: call_id.to_owned(),
                    elapsed_ms: Some(elapsed_ms),
                    spill_path,
                    truncated: collected.truncated.then_some(true),
                    images,
                },
            },
        )
        .await?;

        Ok(PipelineResult {
            content: collected.text,
            is_error: result.is_error,
            changed_paths: result.changed_paths,
            paused: result.paused,
            images: result.images,
            stored_images,
        })
    }

    async fn snapshot_before(
        &self,
        roots: &[PathBuf],
        paths: &[String],
    ) -> Result<Vec<SnapshotTarget>, String> {
        let mut snapshots = Vec::with_capacity(paths.len());
        for absolute_path in paths {
            let relative_path = qualify_workspace_path(roots, absolute_path, PathPlatform::host())
                .map_err(|error| error.message)?;
            let before = match fs::read(absolute_path).await {
                Ok(bytes) => Some(self.options.snapshots.put(&bytes).await?),
                Err(error) if is_missing_path(&error) => None,
                Err(error) => return Err(error.to_string()),
            };
            snapshots.push(SnapshotTarget {
                absolute_path: absolute_path.clone(),
                relative_path,
                before,
            });
        }
        Ok(snapshots)
    }

    async fn record_snapshot_after(
        &self,
        roots: &[PathBuf],
        snapshots: &[SnapshotTarget],
        changed_paths: &[String],
        corr: &str,
        snapshot_id: &str,
    ) -> Result<(), String> {
        let allowed: HashMap<&str, &SnapshotTarget> = snapshots
            .iter()
            .map(|target| (target.absolute_path.as_str(), target))
            .collect();
        let mut files = Vec::new();
        for changed_path in changed_paths {
            let absolute_path = resolve_sandbox_path(
                roots,
                changed_path,
                &PathSandboxOptions {
                    allow_missing_leaf: true,
                    ..PathSandboxOptions::default()
                },
            )
            .await
            .map_err(|error| error.message)?;
            let Some(before_snapshot) = allowed.get(absolute_path.as_str()) else {
                return Err(
                    "A write tool reported a path that was not snapshotted before execution"
                        .to_owned(),
                );
            };
            let after = match fs::read(&absolute_path).await {
                Ok(bytes) => Some(self.options.snapshots.put(&bytes).await?),
                Err(error) if is_missing_path(&error) => None,
                Err(error) => return Err(error.to_string()),
            };
            if after == before_snapshot.before {
                continue;
            }
            let op = if before_snapshot.before.is_none() {
                FileChangeOp::Create
            } else if after.is_none() {
                FileChangeOp::Delete
            } else {
                FileChangeOp::Modify
            };
            self.append(
                Some(corr),
                Event::FileChanged {
                    payload: FileChangedPayload {
                        path: before_snapshot.relative_path.clone(),
                        op,
                        before: before_snapshot.before.clone(),
                        after: after.clone(),
                        snapshot_id: snapshot_id.to_owned(),
                    },
                },
            )
            .await?;
            files.push(SnapshotFile {
                path: before_snapshot.relative_path.clone(),
                op,
                before: before_snapshot.before.clone(),
                after,
            });
        }
        if !files.is_empty() {
            self.options
                .snapshots
                .append_record(
                    &self.options.session_id,
                    SnapshotRecord {
                        id: snapshot_id.to_owned(),
                        phase: SnapshotPhase::After,
                        seq: self.options.events.last_seq(),
                        files,
                        ts: None,
                    },
                )
                .await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn approve_if_required(
        &self,
        tool: &Arc<dyn Tool>,
        args: &Map<String, Value>,
        access: AccessDecision,
        risk: RiskAssessment,
        command: Option<&str>,
        corr: &str,
        signal: Option<CancellationToken>,
        approval_mode: ApprovalMode,
    ) -> Result<ApprovalOutcome, String> {
        let id = Uuid::new_v4().to_string();
        if access != AccessDecision::Approve {
            return Ok(ApprovalOutcome {
                approved: access == AccessDecision::Allow,
                message: "Tool access denied".to_owned(),
                snapshot_id: id,
            });
        }
        if approval_mode == ApprovalMode::Yolo {
            return Ok(ApprovalOutcome {
                approved: true,
                message: String::new(),
                snapshot_id: id,
            });
        }
        if approval_mode == ApprovalMode::Auto && is_auto_approved(risk.level) {
            self.append(
                Some(corr),
                Event::ApprovalGranted {
                    payload: ApprovalGrantedPayload {
                        id: Some(id.clone()),
                        tool: tool.name().to_owned(),
                        automatic: Some(true),
                        session_approved: None,
                        reviewed: None,
                        risk: Some(risk.level),
                        decision_ms: 0,
                    },
                },
            )
            .await?;
            return Ok(ApprovalOutcome {
                approved: true,
                message: String::new(),
                snapshot_id: id,
            });
        }

        let mut review_note: Option<String> = None;
        if approval_mode == ApprovalMode::Auto
            && let Some(reviewer) = &self.options.review_command
        {
            let verdict = self
                .review(
                    reviewer,
                    tool.name(),
                    command,
                    args,
                    risk,
                    corr,
                    signal.clone(),
                )
                .await?;
            if verdict.decision == ReviewDecision::Allow {
                self.append(
                    Some(corr),
                    Event::ApprovalGranted {
                        payload: ApprovalGrantedPayload {
                            id: Some(id.clone()),
                            tool: tool.name().to_owned(),
                            automatic: Some(true),
                            session_approved: None,
                            reviewed: Some(true),
                            risk: Some(risk.level),
                            decision_ms: 0,
                        },
                    },
                )
                .await?;
                return Ok(ApprovalOutcome {
                    approved: true,
                    message: String::new(),
                    snapshot_id: id,
                });
            }
            review_note = Some(verdict.reason);
        }

        let scope_key = approval_scope(tool.name(), &Value::Object(args.clone())).key;
        if self.is_session_approved(&scope_key) {
            self.append(
                Some(corr),
                Event::ApprovalGranted {
                    payload: ApprovalGrantedPayload {
                        id: Some(id.clone()),
                        tool: tool.name().to_owned(),
                        automatic: Some(true),
                        session_approved: Some(true),
                        reviewed: None,
                        risk: Some(risk.level),
                        decision_ms: 0,
                    },
                },
            )
            .await?;
            return Ok(ApprovalOutcome {
                approved: true,
                message: String::new(),
                snapshot_id: id,
            });
        }

        let base_reason = format!(
            "Tool requires approval: {} ({} risk · {})",
            tool.name(),
            risk_label(risk.level),
            risk.rule
        );
        let reason = match &review_note {
            Some(note) => format!("{base_reason}; reviewer: {note}"),
            None => base_reason,
        };
        let request = ApprovalRequest {
            id: id.clone(),
            tool: tool.name().to_owned(),
            args: redact_arguments(&Value::Object(args.clone()), ""),
            reason,
            risk: risk.level,
        };
        self.append(
            Some(corr),
            Event::ApprovalRequested {
                payload: ApprovalRequestedPayload {
                    id: request.id.clone(),
                    tool: request.tool.clone(),
                    args: request.args.clone(),
                    reason: request.reason.clone(),
                    risk: Some(request.risk),
                },
            },
        )
        .await?;

        let started_at = self.now();
        let decision = request_approval_with_timeout(
            self.options.request_approval.as_ref(),
            &self.options.session_id,
            request,
            signal,
        )
        .await;
        let session_approved = decision == ApprovalDecision::AllowSession;
        if session_approved {
            self.mark_session_approved(scope_key);
        }
        let approved = session_approved || decision == ApprovalDecision::Allow;
        let decision_ms = self.now().saturating_sub(started_at);
        if approved {
            self.append(
                Some(corr),
                Event::ApprovalGranted {
                    payload: ApprovalGrantedPayload {
                        id: Some(id.clone()),
                        tool: tool.name().to_owned(),
                        automatic: None,
                        session_approved: session_approved.then_some(true),
                        reviewed: None,
                        risk: Some(risk.level),
                        decision_ms,
                    },
                },
            )
            .await?;
        } else {
            self.append(
                Some(corr),
                Event::ApprovalDenied {
                    payload: ApprovalDeniedPayload {
                        id: id.clone(),
                        tool: tool.name().to_owned(),
                        risk: Some(risk.level),
                        decision_ms,
                    },
                },
            )
            .await?;
        }
        Ok(ApprovalOutcome {
            approved,
            message: format!("Approval denied for {}", tool.name()),
            snapshot_id: id,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn review(
        &self,
        reviewer: &CommandReviewer,
        tool: &str,
        command: Option<&str>,
        args: &Map<String, Value>,
        risk: RiskAssessment,
        corr: &str,
        signal: Option<CancellationToken>,
    ) -> Result<ReviewVerdict, String> {
        let started_at = self.now();
        let request = ReviewRequest {
            tool: tool.to_owned(),
            command: command.unwrap_or_default().to_owned(),
            risk,
            args: Some(Value::Object(args.clone())),
        };
        let verdict = reviewer(request, signal).await;
        let latency_ms = self.now().saturating_sub(started_at);
        self.append(
            Some(corr),
            Event::ApprovalReviewed {
                payload: ApprovalReviewedPayload {
                    tool: tool.to_owned(),
                    risk: risk.level,
                    decision: verdict.decision,
                    reason: verdict.reason.clone(),
                    model: verdict.model.clone(),
                    latency_ms: Some(latency_ms),
                },
            },
        )
        .await?;
        Ok(verdict)
    }

    #[allow(clippy::too_many_arguments)]
    async fn failure(
        &self,
        tool_name: &str,
        kind: &str,
        message: String,
        corr: &str,
        event_type: FailureEvent,
        command: Option<String>,
        tool_call_id: &str,
    ) -> Result<PipelineResult, String> {
        if event_type == FailureEvent::LimitBlocked {
            let rule = if kind == "denylist" {
                LimitRule::Denylist
            } else {
                LimitRule::RateLimit
            };
            self.append(
                Some(corr),
                Event::LimitBlocked {
                    payload: LimitBlockedPayload {
                        rule: Some(rule),
                        kind: Some(kind.to_owned()),
                        message: Some(message.clone()),
                        command,
                    },
                },
            )
            .await?;
        }
        self.append(
            Some(corr),
            Event::ToolResult {
                payload: ToolResultPayload {
                    tool: tool_name.to_owned(),
                    result: message.clone(),
                    is_error: true,
                    tool_call_id: tool_call_id.to_owned(),
                    elapsed_ms: Some(0),
                    spill_path: None,
                    truncated: None,
                    images: None,
                },
            },
        )
        .await?;
        Ok(PipelineResult {
            content: message,
            is_error: true,
            ..PipelineResult::default()
        })
    }

    /// 回滚最近一次写入步骤（读取最后一条非 `Before` 快照记录）。
    pub async fn rollback_step(&self, dry_run: bool) -> Result<RollbackPlan, String> {
        let records = self
            .options
            .snapshots
            .read_records(&self.options.session_id)
            .await?;
        let Some(record) = records
            .iter()
            .rev()
            .find(|record| record.phase != SnapshotPhase::Before)
        else {
            return Ok(RollbackPlan::default());
        };
        let entries = record
            .files
            .iter()
            .map(|file| RollbackEntry {
                path: file.path.clone(),
                target: file.before.clone(),
                current: file.after.clone(),
            })
            .collect::<Vec<_>>();
        self.rollback(&entries, RollbackScope::Step, dry_run).await
    }

    /// 按快照记录 id 恢复检查点；不存在时报错。
    pub async fn restore_checkpoint(
        &self,
        id: &str,
        dry_run: bool,
    ) -> Result<CheckpointRestore, String> {
        let records = self
            .options
            .snapshots
            .read_records(&self.options.session_id)
            .await?;
        // 真实快照记录的 Before/After 共享同一 id；优先取非 Before 记录，
        // 否则会拿 Before 的 `after: None` 当期望当前状态，导致恢复必冲突。
        let Some(record) = records
            .iter()
            .rev()
            .find(|record| record.id == id && record.phase != SnapshotPhase::Before)
            .or_else(|| records.iter().rev().find(|record| record.id == id))
        else {
            return Err(format!("Checkpoint {id} does not exist"));
        };
        let entries = record
            .files
            .iter()
            .map(|file| RollbackEntry {
                path: file.path.clone(),
                target: file.before.clone(),
                current: file.after.clone(),
            })
            .collect::<Vec<_>>();
        let plan = self
            .rollback(&entries, RollbackScope::Checkpoint, dry_run)
            .await?;
        Ok(CheckpointRestore {
            restored: plan.restored,
            removed: plan.removed,
        })
    }

    /// 回滚整个任务：每条路径取首次出现的 `Before` 快照，回到任务开始前。
    ///
    /// 冲突预检的“期望当前状态”取该路径最后一条 `After`/`Rollback` 记录的 `after`
    /// （从未写入后记录时取初始 `before`）。原 TS 直接传 `current: null`，会让任何已存在的
    /// 被改文件都被判成冲突，导致任务级回滚实际不可用；这里独立修正为按最新落盘状态预检。
    pub async fn rollback_task(&self, dry_run: bool) -> Result<RollbackPlan, String> {
        let records = self
            .options
            .snapshots
            .read_records(&self.options.session_id)
            .await?;
        let mut entries: Vec<RollbackEntry> = Vec::new();
        let mut index_by_path: HashMap<String, usize> = HashMap::new();
        for record in &records {
            if record.phase == SnapshotPhase::Before {
                for file in &record.files {
                    if !index_by_path.contains_key(&file.path) {
                        index_by_path.insert(file.path.clone(), entries.len());
                        entries.push(RollbackEntry {
                            path: file.path.clone(),
                            target: file.before.clone(),
                            current: file.before.clone(),
                        });
                    }
                }
            } else {
                for file in &record.files {
                    if let Some(index) = index_by_path.get(&file.path) {
                        entries[*index].current = file.after.clone();
                    }
                }
            }
        }
        self.rollback(&entries, RollbackScope::Task, dry_run).await
    }

    async fn rollback(
        &self,
        entries: &[RollbackEntry],
        scope: RollbackScope,
        dry_run: bool,
    ) -> Result<RollbackPlan, String> {
        let roots = self.effective_roots();
        let mut prepared = Vec::with_capacity(entries.len());
        let mut conflicts = Vec::new();
        for entry in entries {
            match self.prepare_rollback_entry(&roots, entry).await {
                Ok((item, conflict)) => {
                    if conflict {
                        conflicts.push(entry.path.clone());
                    }
                    prepared.push(item);
                }
                Err(error) => {
                    cleanup_rollback_temporaries(&prepared).await;
                    return Err(error);
                }
            }
        }
        if !conflicts.is_empty() {
            cleanup_rollback_temporaries(&prepared).await;
            return Err(format!("Rollback conflicts: {}", conflicts.join(", ")));
        }
        let plan = RollbackPlan {
            files: entries.iter().map(|entry| entry.path.clone()).collect(),
            restored: entries
                .iter()
                .filter(|entry| entry.target.is_some())
                .count(),
            removed: entries
                .iter()
                .filter(|entry| entry.target.is_none())
                .count(),
        };
        if dry_run {
            cleanup_rollback_temporaries(&prepared).await;
            return Ok(plan);
        }

        let rollback_snapshot_id = Uuid::new_v4().to_string();
        let mut inverse_files = Vec::with_capacity(prepared.len());
        let execute_result: Result<(), String> = async {
            for item in &prepared {
                if item.entry.target.is_none() {
                    match fs::remove_file(&item.path).await {
                        Ok(()) => {}
                        Err(error) if is_missing_path(&error) => {}
                        Err(error) => return Err(error.to_string()),
                    }
                } else if let Some(temporary) = &item.temporary {
                    fs::rename(temporary, &item.path)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                let op = if item.current.is_none() {
                    FileChangeOp::Create
                } else if item.entry.target.is_none() {
                    FileChangeOp::Delete
                } else {
                    FileChangeOp::Modify
                };
                inverse_files.push(SnapshotFile {
                    path: item.entry.path.clone(),
                    op,
                    before: item.current.clone(),
                    after: item.entry.target.clone(),
                });
                self.append(
                    None,
                    Event::FileChanged {
                        payload: FileChangedPayload {
                            path: item.entry.path.clone(),
                            op,
                            before: item.current.clone(),
                            after: item.entry.target.clone(),
                            snapshot_id: rollback_snapshot_id.clone(),
                        },
                    },
                )
                .await?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = execute_result {
            cleanup_rollback_temporaries(&prepared).await;
            return Err(error);
        }

        if !inverse_files.is_empty() {
            self.options
                .snapshots
                .append_record(
                    &self.options.session_id,
                    SnapshotRecord {
                        id: rollback_snapshot_id,
                        phase: SnapshotPhase::Rollback,
                        seq: self.options.events.last_seq(),
                        files: inverse_files,
                        ts: None,
                    },
                )
                .await?;
        }
        self.append(
            None,
            Event::RollbackDone {
                payload: RollbackDonePayload {
                    scope,
                    files: plan.files.clone(),
                },
            },
        )
        .await?;
        Ok(plan)
    }

    async fn prepare_rollback_entry(
        &self,
        roots: &[PathBuf],
        entry: &RollbackEntry,
    ) -> Result<(PreparedRollback, bool), String> {
        let target = match &entry.target {
            Some(hash) => Some(self.options.snapshots.get(hash).await?),
            None => None,
        };
        let relative = unqualify_workspace_path(roots, &entry.path, PathPlatform::host())
            .map_err(|error| error.message)?;
        let absolute = resolve_sandbox_path(
            roots,
            &relative,
            &PathSandboxOptions {
                allow_missing_leaf: true,
                ..PathSandboxOptions::default()
            },
        )
        .await
        .map_err(|error| error.message)?;
        let path = PathBuf::from(absolute);
        let current = match fs::read(&path).await {
            Ok(bytes) => Some(self.options.snapshots.put(&bytes).await?),
            Err(error) if is_missing_path(&error) => None,
            Err(error) => return Err(error.to_string()),
        };
        let conflict = current != entry.current;
        let temporary = match &target {
            Some(bytes) => Some(stage_rollback_file(&path, bytes).await?),
            None => None,
        };
        Ok((
            PreparedRollback {
                entry: entry.clone(),
                path,
                temporary,
                current,
            },
            conflict,
        ))
    }
}

async fn request_approval_with_timeout(
    callback: Option<&RequestApproval>,
    session_id: &str,
    request: ApprovalRequest,
    signal: Option<CancellationToken>,
) -> ApprovalDecision {
    let Some(callback) = callback else {
        return ApprovalDecision::Deny;
    };
    if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
        return ApprovalDecision::Deny;
    }
    let future = callback.request(request, session_id.to_owned(), signal.clone());
    tokio::pin!(future);
    let timeout = tokio::time::sleep(Duration::from_millis(DEFAULT_APPROVAL_TIMEOUT_MS));
    tokio::pin!(timeout);
    let cancelled = async {
        match signal {
            Some(token) => token.cancelled().await,
            None => pending::<()>().await,
        }
    };
    tokio::pin!(cancelled);
    tokio::select! {
        result = &mut future => result.unwrap_or(ApprovalDecision::Deny),
        () = &mut timeout => ApprovalDecision::Deny,
        () = &mut cancelled => ApprovalDecision::Deny,
    }
}

async fn stage_rollback_file(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|error| error.to_string())?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let temporary = path.with_file_name(format!("{file_name}.{}.rollback", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .await
        .map_err(|error| error.to_string())?;
    if let Err(error) = file.write_all(bytes).await {
        drop(file);
        let _ = fs::remove_file(&temporary).await;
        return Err(error.to_string());
    }
    Ok(temporary)
}

async fn cleanup_rollback_temporaries(prepared: &[PreparedRollback]) {
    for item in prepared {
        if let Some(temporary) = &item.temporary {
            let _ = fs::remove_file(temporary).await;
        }
    }
}

fn tool_risk_level(level: ToolRiskLevel) -> RiskLevel {
    match level {
        ToolRiskLevel::Low => RiskLevel::Low,
        ToolRiskLevel::Medium => RiskLevel::Medium,
        ToolRiskLevel::High => RiskLevel::High,
    }
}

fn risk_label(risk: RiskLevel) -> &'static str {
    match risk {
        RiskLevel::Low => "low",
        RiskLevel::Medium => "medium",
        RiskLevel::High => "high",
    }
}

fn normalize_command(command: &str) -> String {
    let escaped = ESCAPED_BACKSLASHES.replace_all(command, " ");
    let continued = LINE_CONTINUATION.replace_all(&escaped, " ");
    SHELL_COMMENT.replace_all(&continued, " ").into_owned()
}

fn is_denied_command(command: &str) -> bool {
    let normalized = normalize_command(command);
    split_command_segments(&normalized)
        .iter()
        .any(|segment| matches_denylist(segment))
}

fn matches_denylist(segment: &str) -> bool {
    let tokens: Vec<String> = tokenize_command_segment(segment)
        .into_iter()
        .flat_map(|token| {
            token
                .split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        })
        .filter(|token| !token.is_empty())
        .collect();
    let patterns: &[Vec<String>] = &DENYLIST_TOKENS;
    patterns.iter().any(|pattern| {
        if pattern.is_empty() || pattern.len() > tokens.len() {
            return false;
        }
        (0..=tokens.len() - pattern.len()).any(|start| {
            if start > 0 && PRINT_COMMANDS.contains(&tokens[start - 1].as_str()) {
                return false;
            }
            pattern
                .iter()
                .enumerate()
                .all(|(offset, expected)| token_matches(&tokens[start + offset], expected))
        })
    })
}

fn token_matches(token: &str, pattern: &str) -> bool {
    token == pattern || wildcard_match(token, pattern)
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    let text_chars: Vec<char> = text.chars().collect();
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let (mut text_index, mut pattern_index) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut retry_text = 0usize;
    while text_index < text_chars.len() {
        if pattern_index < pattern_chars.len()
            && pattern_chars[pattern_index] == text_chars[text_index]
        {
            text_index += 1;
            pattern_index += 1;
        } else if pattern_index < pattern_chars.len() && pattern_chars[pattern_index] == '*' {
            star = Some(pattern_index);
            retry_text = text_index;
            pattern_index += 1;
        } else if let Some(star_index) = star {
            pattern_index = star_index + 1;
            retry_text += 1;
            text_index = retry_text;
        } else {
            return false;
        }
    }
    while pattern_index < pattern_chars.len() && pattern_chars[pattern_index] == '*' {
        pattern_index += 1;
    }
    pattern_index == pattern_chars.len()
}

fn redact_command(command: &str) -> String {
    SECRET_ASSIGNMENT
        .replace_all(command, "${1}=***")
        .into_owned()
}

fn redact_arguments(value: &Value, key: &str) -> Value {
    match value {
        Value::String(text) => {
            if SECRET_KEY.is_match(key) {
                Value::String("***".to_owned())
            } else {
                Value::String(redact_command(text))
            }
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_arguments(item, ""))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(child_key, child)| (child_key.clone(), redact_arguments(child, child_key)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn current_iso8601() -> String {
    format_iso8601(SystemTime::now())
}

fn format_iso8601(now: SystemTime) -> String {
    let elapsed = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = elapsed.as_secs();
    let milliseconds = elapsed.subsec_millis();
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milliseconds:03}Z")
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denylist_blocks_equivalent_command_forms_without_false_positives() {
        for command in [
            "rm -rf /",
            "rm -rf \"/\"",
            "rm -rf '/'",
            "rm -rf / --no-preserve-root",
            "rm -rf \\\n/",
            "FOO=1 rm -rf /",
            "sudo rm -rf /",
            "sudo -u root rm -rf /",
            "env A=1 rm -rf /",
            "xargs rm -rf /",
            "timeout 5 rm -rf /",
            "bash -c \"rm -rf /\"",
            "bash -lc \"rm -rf /\"",
            "SHUTDOWN /s",
            "mkfs.ext4 /dev/sda1",
        ] {
            assert!(is_denied_command(command), "expected denied: {command:?}");
        }
        assert!(!is_denied_command("bash -c \"echo rm -rf /\""));
        assert!(!is_denied_command("rm -rf ./build"));
    }

    #[test]
    fn wildcard_match_supports_shutdown_and_mkfs_patterns() {
        assert!(wildcard_match("shutdown", "shutdown*"));
        assert!(wildcard_match("shutdown-now", "shutdown*"));
        assert!(wildcard_match("/dev/sda", "/dev/*"));
        assert!(!wildcard_match("/tmp/sda", "/dev/*"));
    }

    #[test]
    fn redaction_masks_secret_assignments_and_keys() {
        assert_eq!(
            redact_command("curl https://example.test api_key=secret password=pw token=abc"),
            "curl https://example.test api_key=*** password=*** token=***"
        );
        let redacted = redact_arguments(
            &serde_json::json!({
                "apiKey": "secret",
                "password": "pw",
                "url": "https://example.test token=abc",
                "nested": {"token": "t", "items": ["echo api_key=x"]}
            }),
            "",
        );
        assert_eq!(redacted["apiKey"], "***");
        assert_eq!(redacted["password"], "***");
        assert_eq!(redacted["url"], "https://example.test token=***");
        assert_eq!(redacted["nested"]["token"], "***");
        assert_eq!(redacted["nested"]["items"][0], "echo api_key=***");
    }

    #[test]
    fn iso8601_formats_unix_epoch() {
        assert_eq!(format_iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_iso8601(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
            "2023-11-14T22:13:20.123Z"
        );
    }
}
