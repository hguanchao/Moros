//! 审批与安全：命令文本切分、确定性风险分级、路径沙箱与高危动作模型审查等 harness 领域能力。
//!
//! 后续迁移的 `pipeline`、`policy`、`hooks` 等也归入本模块。

pub mod approval_broker;
pub mod approval_scope;
pub mod command_text;
pub mod hooks;
pub mod path_sandbox;
pub mod pipeline;
pub mod policy;
pub mod question_broker;
pub mod review;
pub mod risk;

pub use approval_broker::{
    ApprovalAnswer, ApprovalBroker, ApprovalBrokerError, ApprovalBrokerOptions, ApprovalDecision,
    ApprovalPrompt, ApprovalRequest, ApprovalRequestFuture, ApprovalSubscription,
    DEFAULT_APPROVAL_TIMEOUT_MS, approval_prompt, create_approval_broker,
};
pub use approval_scope::{ApprovalScope, approval_scope, is_shell_tool};
pub use command_text::{split_command_segments, tokenize_command_segment};
pub use hooks::{
    HOOK_EVENT_NAMES, HookConfigError, HookDecision, HookDecisionKind, HookEventName, HookEvents,
    HookHandlerConfig, HookInput, HookManager, HookManagerOptions, HookOutcome, HookRunFuture,
    HookRunner, HookTriggerInput, HookTrustChecker, HookWarningCallback, HooksFile,
    hook_file_paths, parse_hooks_file,
};
pub use path_sandbox::{
    PathPlatform, PathSandboxError, PathSandboxOptions, RealpathFn, RealpathFuture,
    is_inside_spill_directory, qualify_workspace_path, resolve_sandbox_path,
    unqualify_workspace_path, validate_windows_path,
};
pub use pipeline::{
    ApprovalMode, CheckpointRestore, MonotonicClock, PipelineEventFuture, PipelineEventSink,
    PipelineOptions, PipelineResult, RequestApproval, RequestApprovalFuture, RollbackPlan,
    SnapshotFile, SnapshotFuture, SnapshotPhase, SnapshotRecord, SnapshotStore, ToolOutputCallback,
    ToolPipeline,
};
pub use policy::{
    AccessDecision, PolicyId, PolicyOverlay, PolicyProfile, ResourceAccess, ToolRateLimit,
    create_policy,
};
pub use question_broker::{
    DEFAULT_QUESTION_TIMEOUT_MS, QuestionAnswer, QuestionBroker, QuestionBrokerError,
    QuestionBrokerOptions, QuestionItem, QuestionOption, QuestionOutcome, QuestionRequest,
    QuestionRequestFuture, QuestionResult, create_question_broker,
};
pub use review::{
    CommandReviewer, CommandReviewerOptions, ReviewRequest, ReviewVerdict, create_command_reviewer,
    parse_review_verdict,
};
pub use risk::{FILE_TOOL_RISK, RiskAssessment, RiskLevel, assess_command_risk, is_auto_approved};
