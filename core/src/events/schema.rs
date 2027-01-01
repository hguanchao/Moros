//! 会话事件模型：`stream.jsonl` 每一行的 serde 类型。
//!
//! 字段名、可选字段省略规则、可空字段（`null`）与 TS 版 `events/schema.ts` 保持一致。
//! 事件 JSON 形态：`{ seq, ts, corr?, type, payload }`。

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

/// 全部事件类型（与 TS `EVENT_TYPES` 顺序一致）。
pub const EVENT_TYPES: [&str; 32] = [
    "session.created",
    "mode.switched",
    "message.feedback",
    "model.changed",
    "session.renamed",
    "session.archived",
    "user.input",
    "llm.request",
    "llm.response",
    "tool.call",
    "tool.result",
    "approval.requested",
    "approval.granted",
    "approval.denied",
    "approval.reviewed",
    "question.asked",
    "question.answered",
    "plan.approved",
    "file.changed",
    "rollback.done",
    "breakpoint.paused",
    "breakpoint.resumed",
    "run.aborted",
    "compaction.start",
    "compaction.done",
    "subagent.started",
    "subagent.finished",
    "subagent.event",
    "background-task.started",
    "background-task.finished",
    "limit.blocked",
    "error",
];

fn deserialize_positive_u64<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = u64::deserialize(deserializer)?;
    if value == 0 {
        return Err(de::Error::custom("expected a positive integer"));
    }
    Ok(value)
}

fn deserialize_positive_u64_opt<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<u64>::deserialize(deserializer)? {
        Some(0) => Err(de::Error::custom("expected a positive integer")),
        other => Ok(other),
    }
}

/// 一条持久化的事件：顶层元数据 + 事件本体。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventRecord {
    #[serde(deserialize_with = "deserialize_positive_u64")]
    pub seq: u64,
    pub ts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corr: Option<String>,
    #[serde(flatten)]
    pub event: Event,
}

/// 事件本体；JSON 里以 `type` 字段区分，`payload` 为对应事件的数据。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Event {
    #[serde(rename = "session.created")]
    SessionCreated { payload: SessionCreatedPayload },
    #[serde(rename = "mode.switched")]
    ModeSwitched { payload: ModeSwitchedPayload },
    #[serde(rename = "message.feedback")]
    MessageFeedback { payload: MessageFeedbackPayload },
    #[serde(rename = "model.changed")]
    ModelChanged { payload: ModelChangedPayload },
    #[serde(rename = "session.renamed")]
    SessionRenamed { payload: SessionRenamedPayload },
    #[serde(rename = "session.archived")]
    SessionArchived { payload: SessionArchivedPayload },
    #[serde(rename = "user.input")]
    UserInput { payload: UserInputPayload },
    #[serde(rename = "llm.request")]
    LlmRequest { payload: LlmRequestPayload },
    #[serde(rename = "llm.response")]
    LlmResponse { payload: LlmResponsePayload },
    #[serde(rename = "tool.call")]
    ToolCall { payload: ToolCallPayload },
    #[serde(rename = "tool.result")]
    ToolResult { payload: ToolResultPayload },
    #[serde(rename = "approval.requested")]
    ApprovalRequested { payload: ApprovalRequestedPayload },
    #[serde(rename = "approval.granted")]
    ApprovalGranted { payload: ApprovalGrantedPayload },
    #[serde(rename = "approval.denied")]
    ApprovalDenied { payload: ApprovalDeniedPayload },
    #[serde(rename = "approval.reviewed")]
    ApprovalReviewed { payload: ApprovalReviewedPayload },
    #[serde(rename = "question.asked")]
    QuestionAsked { payload: QuestionAskedPayload },
    #[serde(rename = "question.answered")]
    QuestionAnswered { payload: QuestionAnsweredPayload },
    #[serde(rename = "plan.approved")]
    PlanApproved { payload: PlanApprovedPayload },
    #[serde(rename = "file.changed")]
    FileChanged { payload: FileChangedPayload },
    #[serde(rename = "rollback.done")]
    RollbackDone { payload: RollbackDonePayload },
    #[serde(rename = "breakpoint.paused")]
    BreakpointPaused { payload: BreakpointPausedPayload },
    #[serde(rename = "breakpoint.resumed")]
    BreakpointResumed { payload: BreakpointResumedPayload },
    #[serde(rename = "run.aborted")]
    RunAborted { payload: RunAbortedPayload },
    #[serde(rename = "compaction.start")]
    CompactionStart { payload: CompactionStartPayload },
    #[serde(rename = "compaction.done")]
    CompactionDone { payload: CompactionDonePayload },
    #[serde(rename = "subagent.started")]
    SubagentStarted { payload: SubagentStartedPayload },
    #[serde(rename = "subagent.finished")]
    SubagentFinished { payload: SubagentFinishedPayload },
    /// 子代理临时会话内发生的一条原始事件（`payload.event` 为子会话的完整事件记录），
    /// 用 `payload.toolCallId` 归属到父会话中对应的 task 工具调用。
    #[serde(rename = "subagent.event")]
    SubagentEvent { payload: SubagentEventPayload },
    #[serde(rename = "background-task.started")]
    BackgroundTaskStarted {
        payload: BackgroundTaskStartedPayload,
    },
    #[serde(rename = "background-task.finished")]
    BackgroundTaskFinished {
        payload: BackgroundTaskFinishedPayload,
    },
    #[serde(rename = "limit.blocked")]
    LimitBlocked { payload: LimitBlockedPayload },
    #[serde(rename = "error")]
    Error { payload: ErrorPayload },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Standard,
    Creator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rating {
    Up,
    Down,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Allow,
    Deny,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionOutcome {
    Answered,
    Declined,
    Timeout,
    NoUi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeOp {
    Create,
    Modify,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackScope {
    Step,
    Task,
    Checkpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakpointReason {
    User,
    #[serde(rename = "circuit-break")]
    CircuitBreak,
    #[serde(rename = "turn-limit")]
    TurnLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbortReason {
    User,
    Session,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Exited,
    Stopped,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundTaskStatus {
    Exited,
    Stopped,
    Timeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitRule {
    Denylist,
    #[serde(rename = "rate-limit")]
    RateLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageMediaType {
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/webp")]
    Webp,
    #[serde(rename = "image/gif")]
    Gif,
}

/// `user.input` 中持久化的图片附件元数据；二进制数据单独存储。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputImage {
    pub attachment_id: String,
    pub media_type: ImageMediaType,
    pub width: u32,
    pub height: u32,
    pub bytes: u32,
    /// 网络图片的来源；本地上传的附件没有该字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCreatedPayload {
    pub title: String,
    pub project_root: String,
    /// 文件 / 沙箱根目录；缺省等于 `project_root`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    /// 全部文件 / 沙箱根；首个为主根。旧事件缺省时等价于只有 `project_root`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<String>>,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeSwitchedPayload {
    pub from: Mode,
    pub to: Mode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackPayload {
    /// 被评价的 `llm.response` 事件 seq。
    #[serde(deserialize_with = "deserialize_positive_u64")]
    pub target_seq: u64,
    pub rating: Rating,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChangedPayload {
    pub from: String,
    pub to: String,
    pub from_model: String,
    pub to_model: String,
    pub applies_next_turn: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRenamedPayload {
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionArchivedPayload {
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputPayload {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<UserInputImage>>,
    /// 被替换的当前用户输入在原始事件流中的 seq。
    #[serde(
        default,
        deserialize_with = "deserialize_positive_u64_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub replaces_input_seq: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmRequestPayload {
    pub endpoint: String,
    pub model: String,
    /// 发起请求的路由供应商。旧事件缺失。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// 请求使用的推理档位。缺失（旧事件或未配置）时不恢复会话级档位覆盖。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    pub message_count: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmResponsePayload {
    pub text: String,
    /// 模型推理链全文；供应商未回传或缺省时界面不渲染推理块。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    pub tool_calls: Vec<JsonValue>,
    /// 随响应原子确认，失败或中止的请求不消耗任务通知。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_task_ids: Option<Vec<String>>,
    pub usage: Usage,
    pub stop_reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallPayload {
    pub tool: String,
    pub args: JsonValue,
    pub tool_call_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResultPayload {
    pub tool: String,
    pub result: String,
    pub is_error: bool,
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spill_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<UserInputImage>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequestedPayload {
    pub id: String,
    pub tool: String,
    pub args: JsonValue,
    pub reason: String,
    /// 引入风险分级之前的历史会话没有这个字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<Risk>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalGrantedPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_approved: Option<bool>,
    /// 由模型审查放行（auto 档 high 风险走的路径）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<Risk>,
    pub decision_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalDeniedPayload {
    pub id: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<Risk>,
    pub decision_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalReviewedPayload {
    pub tool: String,
    pub risk: Risk,
    pub decision: ReviewDecision,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub header: String,
    pub question: String,
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAskedPayload {
    pub id: String,
    pub tool_call_id: String,
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    pub question: String,
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnsweredPayload {
    pub id: String,
    pub outcome: QuestionOutcome,
    pub answers: Vec<QuestionAnswer>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanApprovedPayload {
    pub tool_call_id: String,
    /// 落盘后的计划文档项目相对路径。
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangedPayload {
    pub path: String,
    pub op: FileChangeOp,
    /// 可空字段：值为 `null` 时也要写出键。
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    pub snapshot_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackDonePayload {
    pub scope: RollbackScope,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BreakpointPausedPayload {
    pub reason: BreakpointReason,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BreakpointResumedPayload {
    pub reason: BreakpointReason,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunAbortedPayload {
    /// user=用户主动停止；session=会话关闭；external=宿主退出等其他外部中止。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AbortReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionStartPayload {
    /// 压缩前的消息条数。
    pub message_count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionDonePayload {
    pub from_seq: u64,
    pub to_seq: u64,
    pub summary_chars: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacted_tokens: Option<u64>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentStartedPayload {
    pub tool_call_id: String,
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentFinishedPayload {
    pub tool_call_id: String,
    pub steps: u64,
    pub total_tokens: u64,
    pub duration_ms: u64,
    pub ok: bool,
    pub paused: bool,
    pub preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<SubagentStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentEventPayload {
    pub tool_call_id: String,
    /// 子会话的完整事件记录：`{ seq, ts, corr?, type, payload }`。
    pub event: JsonValue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundTaskStartedPayload {
    pub task_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundTaskFinishedPayload {
    pub task_id: String,
    pub status: BackgroundTaskStatus,
    pub exit_code: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitBlockedPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<LimitRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorPayload {
    pub kind: String,
    pub message: String,
    pub recoverable: bool,
    /// 上游 HTTP 状态码；非 HTTP 错误不设置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<i32>,
    /// 上游 error.type / error.code。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
}
