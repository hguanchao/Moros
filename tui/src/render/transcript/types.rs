//! 对话流数据类型，对应 `app/transcript/types.ts`。

use std::collections::HashMap;

use crate::render::detail::ResultDetailKind;
use crate::render::todo::TranscriptTodo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStatus {
    Running,
    Done,
    Failed,
}

impl SubagentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubagentRunView {
    pub task: String,
    pub status: SubagentStatus,
    pub duration_ms: Option<f64>,
    pub steps: Option<u64>,
    pub total_tokens: Option<f64>,
    pub failure: Option<String>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubagentMember {
    pub call_id: String,
    pub run: SubagentRunView,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptSubagentGroup {
    pub members: Vec<SubagentMember>,
    pub started_at: f64,
    pub duration_ms: Option<f64>,
    pub total_tokens: Option<f64>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptTurn {
    pub prompt: String,
    pub response: Vec<TranscriptLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptPlan {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptSpec {
    pub stage: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptMarkdown {
    pub text: String,
    pub streaming: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptNote {
    pub text: String,
    pub kind: NoteKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptTool {
    pub name: String,
    pub detail: String,
    pub full_detail: Option<String>,
    pub detail_kind: Option<ResultDetailKind>,
    pub link_target: Option<String>,
    pub detail_expanded: bool,
    pub metric: Option<String>,
    pub is_error: bool,
    pub duration_ms: Option<f64>,
    pub started_at: Option<f64>,
    pub call_id: Option<String>,
    pub group: Option<String>,
    pub result: Option<String>,
    pub result_expanded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptToolGroup {
    pub members: Vec<TranscriptTool>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptThinking {
    pub header: String,
    pub started_at: Option<f64>,
    pub body: Vec<String>,
    pub partial: String,
    pub running: bool,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptLine {
    Plain(String),
    Note(TranscriptNote),
    Thinking(TranscriptThinking),
    Tool(TranscriptTool),
    ToolGroup(TranscriptToolGroup),
    SubagentGroup(TranscriptSubagentGroup),
    Todo(TranscriptTodo),
    Plan(TranscriptPlan),
    Spec(TranscriptSpec),
    Markdown(TranscriptMarkdown),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PromptRange {
    pub start: usize,
    pub height: usize,
    pub response_start: usize,
    /// 吸顶展示用的提示块变体，下标为内容行预算 1..=3（各自含上下留白）。
    pub sticky_variants: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineMeta {
    pub content_start: usize,
    pub soft_wrap: bool,
    /// Markdown 预折行逻辑行分组；同一组的行由渲染器软换行产生。
    pub wrap_group: Option<u32>,
    /// 该行作为同一 wrap 组续行时，上一行与它之间是否吞掉了一个空格。
    pub join_space_before: bool,
}

pub const PLAIN_LINE_META: LineMeta = LineMeta {
    content_start: 0,
    soft_wrap: false,
    wrap_group: None,
    join_space_before: false,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineMetaState {
    pub content_start: usize,
    pub in_detail: bool,
    pub diff_band: bool,
}

pub const EMPTY_LINE_META_STATE: LineMetaState = LineMetaState {
    content_start: 0,
    in_detail: false,
    diff_band: false,
};

/// 定位到对话流中的某个可交互对象（回合下标 + response 行下标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineLoc {
    pub turn: usize,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RangeSpan {
    pub start: usize,
    pub end: usize,
    pub loc: LineLoc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeaderSpan {
    pub start: usize,
    pub loc: LineLoc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolHeaderSpan {
    pub start: usize,
    pub end: usize,
    pub loc: LineLoc,
    /// 组成员时指向 `ToolGroup.members` 的下标
    pub member_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubagentFailureSpan {
    pub start: usize,
    pub end: usize,
    pub loc: LineLoc,
    pub call_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveSubagentLine {
    pub indent: String,
    pub label: String,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct TranscriptView {
    pub width: usize,
    pub lines: Vec<String>,
    pub line_meta: Vec<LineMeta>,
    pub line_meta_state: LineMetaState,
    pub prompts: Vec<PromptRange>,
    pub thinking_headers: Vec<RangeSpan>,
    pub group_headers: Vec<HeaderSpan>,
    pub tool_headers: Vec<ToolHeaderSpan>,
    pub live_lines: HashMap<usize, LiveSubagentLine>,
    pub todo_headers: Vec<HeaderSpan>,
    pub plan_headers: Vec<HeaderSpan>,
    pub spec_headers: Vec<HeaderSpan>,
    pub subagent_headers: Vec<HeaderSpan>,
    pub subagent_failure_rows: Vec<SubagentFailureSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptMetrics {
    pub total_lines: usize,
    pub scroll_lines: usize,
    pub last_prompt_start: usize,
}
