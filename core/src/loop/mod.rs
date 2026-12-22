//! Agent 运行循环基础设施：事件重放、图片预算与后续的循环状态机。

#[allow(clippy::module_inception)]
pub mod agent_loop;
pub mod image_budget;
pub mod message_replay;

pub use agent_loop::{
    AgentLoop, AgentLoopInput, LoopCompactor, LoopErrorInfo, LoopInputConsumedCallback, LoopLlm,
    LoopOptions, LoopResult, LoopTextCallback, LoopToolExecutor, LoopVoidCallback, StoreImagesFn,
    StoreImagesFuture, TodoReminderOptions, ToolExecuteFuture, ToolOutcome,
};
pub use image_budget::{ImageBudget, apply_image_budget, plan_image_retention};
pub use message_replay::{
    DEFAULT_MAX_CONSECUTIVE_FAILURES, LoadImageFn, LoadImageFuture, PendingCall, ReplayedContext,
    ToolInvocation, create_user_message, parse_tool_calls, replay_messages,
    replay_messages_with_limit,
};
