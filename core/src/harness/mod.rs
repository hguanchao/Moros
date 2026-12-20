//! 审批与安全：命令文本切分、确定性风险分级、路径沙箱与高危动作模型审查等 harness 领域能力。
//!
//! 后续迁移的 `pipeline`、`policy`、`hooks` 等也归入本模块。

pub mod command_text;
pub mod path_sandbox;
pub mod review;
pub mod risk;

pub use command_text::{split_command_segments, tokenize_command_segment};
pub use path_sandbox::{
    PathPlatform, PathSandboxError, PathSandboxOptions, RealpathFn, RealpathFuture,
    is_inside_spill_directory, qualify_workspace_path, resolve_sandbox_path,
    unqualify_workspace_path, validate_windows_path,
};
pub use review::{
    CommandReviewer, CommandReviewerOptions, ReviewRequest, ReviewVerdict, create_command_reviewer,
    parse_review_verdict,
};
pub use risk::{FILE_TOOL_RISK, RiskAssessment, RiskLevel, assess_command_risk, is_auto_approved};
