//! 对话流模型：对齐原 `app/transcript` 的类型、工具分组与展开规则。

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::app::copy::{format_compact_tokens, format_duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecStage {
    Requirements,
    Design,
    Tasks,
}

impl SpecStage {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "requirements" => Some(Self::Requirements),
            "design" => Some(Self::Design),
            "tasks" => Some(Self::Tasks),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Requirements => "Requirements",
            Self::Design => "Design",
            Self::Tasks => "Tasks",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Requirements => "requirements",
            Self::Design => "design",
            Self::Tasks => "tasks",
        }
    }

    pub fn action_label(self) -> &'static str {
        match self {
            Self::Requirements | Self::Design => "approve & continue",
            Self::Tasks => "approve & implement",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroupKind {
    Read,
    List,
    Search,
    Command,
}

impl ToolGroupKind {
    pub fn family(self) -> bool {
        matches!(self, Self::Command)
    }
}

#[derive(Debug, Clone)]
pub struct TranscriptTool {
    pub name: String,
    pub detail: String,
    pub full_detail: Option<String>,
    pub detail_kind: &'static str,
    pub link_target: Option<String>,
    pub detail_expanded: bool,
    pub metric: Option<String>,
    pub is_error: bool,
    pub duration_ms: Option<u64>,
    pub started_at: Option<Instant>,
    pub call_id: String,
    pub group: Option<ToolGroupKind>,
    pub result: Option<String>,
    pub result_expanded: bool,
}

impl TranscriptTool {
    pub fn is_running(&self) -> bool {
        self.result.is_none() && !self.is_error && self.started_at.is_some()
    }

    pub fn elapsed_ms(&self) -> Option<u64> {
        self.started_at
            .map(|start| start.elapsed().as_millis() as u64)
    }
}

#[derive(Debug, Clone)]
pub struct SubagentRunView {
    pub call_id: String,
    pub task: String,
    pub status: SubagentStatus,
    pub duration_ms: Option<u64>,
    pub steps: Option<u64>,
    pub total_tokens: Option<u64>,
    pub failure: Option<String>,
    pub expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStatus {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
pub struct TranscriptSubagentGroup {
    pub members: Vec<SubagentRunView>,
    pub started_at: Instant,
    /// 历史回放组置 `Some(0.0)`：原版 `startedAt: 0` 表示不显示组耗时。
    pub started_at_epoch: Option<f64>,
    pub duration_ms: Option<u64>,
    pub total_tokens: Option<u64>,
    pub expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone)]
pub struct TodoItem {
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone)]
pub struct TranscriptTodo {
    pub items: Vec<TodoItem>,
    pub explanation: Option<String>,
    pub collapsed: bool,
    pub running: bool,
    pub task_started_at: Option<Instant>,
}

impl TranscriptTodo {
    pub fn is_finished(&self) -> bool {
        crate::render::todo::todo_card_finished(&crate::app::bridge::todo_to_render(
            self,
            &crate::app::bridge::Clock::now(),
        ))
    }

    pub fn from_args(args: &Value) -> Option<Self> {
        let card = crate::render::todo::todo_card_from_args(args)?;
        Some(crate::app::bridge::todo_from_render(
            &card,
            &crate::app::bridge::Clock::now(),
        ))
    }
}

#[derive(Debug, Clone)]
pub struct TranscriptThinking {
    pub header: String,
    pub started_at: Option<Instant>,
    pub body: Vec<String>,
    pub partial: String,
    pub running: bool,
    pub expanded: bool,
}

impl TranscriptThinking {
    pub fn text(&self) -> String {
        let mut lines = self.body.clone();
        if !self.partial.is_empty() {
            lines.push(self.partial.clone());
        }
        lines.join("\n")
    }
}

#[derive(Debug, Clone)]
pub struct TranscriptPlan {
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct TranscriptSpec {
    pub stage: SpecStage,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub enum TranscriptLine {
    /// 原版对话流里的纯字符串行（插件命令输出）：不参与 Markdown 排版。
    Plain(String),
    Markdown {
        text: String,
        streaming: bool,
    },
    Note {
        text: String,
        kind: NoteKind,
    },
    Thinking(TranscriptThinking),
    Tool(TranscriptTool),
    ToolGroup {
        members: Vec<TranscriptTool>,
        expanded: bool,
    },
    SubagentGroup(TranscriptSubagentGroup),
    Todo(TranscriptTodo),
    Plan(TranscriptPlan),
    Spec(TranscriptSpec),
}

#[derive(Debug, Clone)]
pub struct TranscriptTurn {
    pub prompt: String,
    pub response: Vec<TranscriptLine>,
    pub started_at: Instant,
    pub tokens_used: u64,
    pub outcome: TurnOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Running,
    Done,
    Error,
    Aborted,
}

pub fn sanitize_line(value: &str) -> String {
    crate::term::text::strip_ansi(value)
        .chars()
        .filter_map(|ch| match ch {
            '\n' | '\r' | '\t' => Some(' '),
            ch if !ch.is_control() => Some(ch),
            _ => None,
        })
        .collect()
}

pub fn sanitize_detail(value: &str) -> String {
    value
        .lines()
        .map(sanitize_line)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn display_tool_name(tool: &str) -> String {
    if tool.is_empty() || tool.contains("__") || tool.contains(':') {
        return tool.to_owned();
    }
    match tool {
        "glob" => "Glob".to_owned(),
        "grep" => "Grep".to_owned(),
        "bash" => "Bash".to_owned(),
        "powershell" => "PowerShell".to_owned(),
        _ => {
            let mut chars = tool.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        }
    }
}

pub fn is_command_tool(tool: &str) -> bool {
    tool == "bash" || tool == "powershell"
}

pub fn describe_tool_call(tool: &str, args: &Value) -> TranscriptTool {
    describe_tool_line(tool, args, "", None)
}

pub fn describe_tool_line(
    tool: &str,
    args: &Value,
    call_id: &str,
    workspace_root: Option<&str>,
) -> TranscriptTool {
    let clock = crate::app::bridge::Clock::now();
    let rendered =
        crate::render::transcript::model::describe_tool_line(tool, args, call_id, workspace_root);
    crate::app::bridge::tool_from_render(&rendered, &clock)
}

pub fn append_tool_line(
    lines: &mut Vec<TranscriptLine>,
    tool: TranscriptTool,
    expanded: bool,
) -> bool {
    let clock = crate::app::bridge::Clock::now();
    let mut rendered = crate::app::bridge::response_to_render(lines, &clock);
    let merged = crate::render::transcript::model::append_tool_line(
        &mut rendered,
        crate::app::bridge::tool_to_render(&tool, &clock),
        expanded,
    );
    *lines = crate::app::bridge::response_from_render(&rendered, &clock);
    merged
}

pub fn collapse_tool_groups(lines: &mut [TranscriptLine]) {
    let clock = crate::app::bridge::Clock::now();
    let mut rendered = crate::app::bridge::response_to_render(lines, &clock);
    crate::render::transcript::model::collapse_tool_groups(&mut rendered);
    lines.clone_from_slice(&crate::app::bridge::response_from_render(&rendered, &clock));
}

pub fn attach_tool_result(
    lines: &mut [TranscriptLine],
    call_id: &str,
    name: &str,
    content: &str,
    duration_ms: Option<u64>,
    details: Option<&Value>,
) {
    let clock = crate::app::bridge::Clock::now();
    let mut rendered = crate::app::bridge::response_to_render(lines, &clock);
    if let Some(handle) = crate::render::transcript::model::find_tool_by_call_id(&rendered, call_id)
        && let Some(tool) = crate::render::transcript::model::tool_at_mut(&mut rendered, handle)
    {
        crate::render::transcript::model::attach_tool_result(
            tool,
            name,
            content,
            duration_ms.map(|d| d as f64),
            details,
        );
        let updated = crate::app::bridge::response_from_render(&rendered, &clock);
        lines.clone_from_slice(&updated);
    }
}

pub fn take_tool_for_failure(lines: &mut Vec<TranscriptLine>, call_id: &str) -> Option<usize> {
    let clock = crate::app::bridge::Clock::now();
    let mut rendered = crate::app::bridge::response_to_render(lines, &clock);
    let index = crate::render::transcript::model::take_tool_for_failure(&mut rendered, call_id)?;
    *lines = crate::app::bridge::response_from_render(&rendered, &clock);
    Some(index)
}

/// 对齐原版 `turn.ts` 的 `tool_end` 失败分支：失败行从组里摘出并保留命令与耗时，找不到调用行时补一条错误工具行。
pub fn attach_tool_failure(
    lines: &mut Vec<TranscriptLine>,
    call_id: &str,
    name: &str,
    error_text: &str,
    duration_ms: Option<u64>,
    summary: &str,
) {
    if let Some(index) = take_tool_for_failure(lines, call_id) {
        let clock = crate::app::bridge::Clock::now();
        let mut rendered = crate::app::bridge::response_to_render(lines, &clock);
        if let Some(item) = rendered.get_mut(index) {
            match item {
                crate::render::transcript::types::TranscriptLine::Tool(tool) => {
                    crate::render::transcript::model::attach_tool_failure(
                        tool,
                        error_text,
                        duration_ms.map(|d| d as f64),
                    );
                }
                other => {
                    let mut t = crate::app::bridge::tool_to_render(
                        &describe_tool_line(name, &Value::Null, call_id, None),
                        &clock,
                    );
                    t.detail = summary.to_string();
                    t.is_error = true;
                    t.duration_ms = duration_ms.map(|d| d as f64);
                    *other = crate::render::transcript::types::TranscriptLine::Tool(t);
                }
            }
        }
        *lines = crate::app::bridge::response_from_render(&rendered, &clock);
        return;
    }

    lines.push(TranscriptLine::Tool(TranscriptTool {
        name: crate::render::describe::display_tool_name(name),
        detail: summary.to_string(),
        full_detail: None,
        detail_kind: "",
        link_target: None,
        detail_expanded: false,
        metric: None,
        is_error: true,
        duration_ms,
        started_at: None,
        call_id: call_id.to_string(),
        group: None,
        result: None,
        result_expanded: false,
    }));
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptHitTarget {
    Plan {
        turn: usize,
        line: usize,
    },
    Spec {
        turn: usize,
        line: usize,
    },
    Thinking {
        turn: usize,
        line: usize,
    },
    ToolGroup {
        turn: usize,
        line: usize,
    },
    Tool {
        turn: usize,
        line: usize,
    },
    ToolMember {
        turn: usize,
        line: usize,
        member: usize,
    },
    Todo {
        turn: usize,
        line: usize,
    },
    SubagentGroup {
        turn: usize,
        line: usize,
    },
    SubagentMember {
        turn: usize,
        line: usize,
        member: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptHit {
    pub target: TranscriptHitTarget,
    /// 该视觉行若是工具标题行，记录其 call_id 作为 Ctrl+G 查看目标。
    pub tool_header: Option<String>,
}

impl TranscriptHit {
    pub fn new(target: TranscriptHitTarget) -> Self {
        Self {
            target,
            tool_header: None,
        }
    }

    pub fn with_tool_header(mut self, call_id: &str) -> Self {
        if !call_id.is_empty() {
            self.tool_header = Some(call_id.to_owned());
        }
        self
    }
}

#[derive(Debug, Clone)]
pub enum TranscriptToggle {
    Ignored,
    Handled,
    OpenPlan(TranscriptPlan),
    OpenSpec(TranscriptSpec),
}

fn hit_tool_mut(line: &mut TranscriptLine, member: Option<usize>) -> Option<&mut TranscriptTool> {
    match (line, member) {
        (TranscriptLine::Tool(tool), None) => Some(tool),
        (TranscriptLine::ToolGroup { members, .. }, Some(index)) => members.get_mut(index),
        _ => None,
    }
}

fn toggle_tool_expansion(tool: &mut TranscriptTool) {
    let open = tool.detail_expanded || tool.result_expanded;
    tool.detail_expanded = !open;
    tool.result_expanded = !open && tool.full_detail.is_none() && tool.result.is_some();
}

/// 按渲染行命中目标精确切换可展开块或返回需要打开的页面。
pub fn toggle_transcript_at(
    turns: &mut [TranscriptTurn],
    target: TranscriptHitTarget,
) -> TranscriptToggle {
    let Some(TranscriptTurn { response, .. }) = turns.get_mut(match target {
        TranscriptHitTarget::Plan { turn, .. }
        | TranscriptHitTarget::Spec { turn, .. }
        | TranscriptHitTarget::Thinking { turn, .. }
        | TranscriptHitTarget::ToolGroup { turn, .. }
        | TranscriptHitTarget::Tool { turn, .. }
        | TranscriptHitTarget::Todo { turn, .. }
        | TranscriptHitTarget::SubagentGroup { turn, .. } => turn,
        TranscriptHitTarget::ToolMember { turn, .. }
        | TranscriptHitTarget::SubagentMember { turn, .. } => turn,
    }) else {
        return TranscriptToggle::Ignored;
    };
    match target {
        TranscriptHitTarget::Plan { line, .. } => match response.get(line) {
            Some(TranscriptLine::Plan(plan)) => TranscriptToggle::OpenPlan(plan.clone()),
            _ => TranscriptToggle::Ignored,
        },
        TranscriptHitTarget::Spec { line, .. } => match response.get(line) {
            Some(TranscriptLine::Spec(spec)) => TranscriptToggle::OpenSpec(spec.clone()),
            _ => TranscriptToggle::Ignored,
        },
        TranscriptHitTarget::Thinking { line, .. } => match response.get_mut(line) {
            Some(TranscriptLine::Thinking(block)) => {
                block.expanded = !block.expanded;
                TranscriptToggle::Handled
            }
            _ => TranscriptToggle::Ignored,
        },
        TranscriptHitTarget::ToolGroup { line, .. } => match response.get_mut(line) {
            Some(TranscriptLine::ToolGroup { members, expanded }) => {
                *expanded = !*expanded;
                if !*expanded {
                    for member in members {
                        member.detail_expanded = false;
                        member.result_expanded = false;
                    }
                }
                TranscriptToggle::Handled
            }
            _ => TranscriptToggle::Ignored,
        },
        TranscriptHitTarget::Tool { line, .. } => {
            let Some(line) = response.get_mut(line) else {
                return TranscriptToggle::Ignored;
            };
            match hit_tool_mut(line, None) {
                Some(tool) => {
                    toggle_tool_expansion(tool);
                    TranscriptToggle::Handled
                }
                None => TranscriptToggle::Ignored,
            }
        }
        TranscriptHitTarget::ToolMember { line, member, .. } => {
            let Some(line) = response.get_mut(line) else {
                return TranscriptToggle::Ignored;
            };
            match hit_tool_mut(line, Some(member)) {
                Some(tool) => {
                    toggle_tool_expansion(tool);
                    TranscriptToggle::Handled
                }
                None => TranscriptToggle::Ignored,
            }
        }
        TranscriptHitTarget::Todo { line, .. } => match response.get_mut(line) {
            Some(TranscriptLine::Todo(todo)) => {
                todo.collapsed = !todo.collapsed;
                TranscriptToggle::Handled
            }
            _ => TranscriptToggle::Ignored,
        },
        TranscriptHitTarget::SubagentGroup { line, .. } => match response.get_mut(line) {
            Some(TranscriptLine::SubagentGroup(group)) => {
                group.expanded = !group.expanded;
                if !group.expanded {
                    for member in &mut group.members {
                        member.expanded = false;
                    }
                }
                TranscriptToggle::Handled
            }
            _ => TranscriptToggle::Ignored,
        },
        TranscriptHitTarget::SubagentMember { line, member, .. } => match response.get_mut(line) {
            Some(TranscriptLine::SubagentGroup(group)) => match group.members.get_mut(member) {
                Some(entry) => {
                    entry.expanded = !entry.expanded;
                    TranscriptToggle::Handled
                }
                None => TranscriptToggle::Ignored,
            },
            _ => TranscriptToggle::Ignored,
        },
    }
}

pub fn toggle_last_expandable(turns: &mut [TranscriptTurn]) -> bool {
    toggle_last_expandable_in_turns(turns)
}

pub fn toggle_last_expandable_in_turns(turns: &mut [TranscriptTurn]) -> bool {
    let clock = crate::app::bridge::Clock::now();
    let mut rendered = crate::app::bridge::turns_to_render(turns, &clock);
    let toggled = crate::render::transcript::model::toggle_last_expandable(&mut rendered);
    for (app_turn, r_turn) in turns.iter_mut().zip(rendered.iter()) {
        app_turn.response = crate::app::bridge::response_from_render(&r_turn.response, &clock);
    }
    toggled
}

pub fn has_running_subagent(lines: &[TranscriptLine]) -> bool {
    lines.iter().any(|line| match line {
        TranscriptLine::SubagentGroup(group) => group
            .members
            .iter()
            .any(|member| member.status == SubagentStatus::Running),
        _ => false,
    })
}

pub fn freeze_subagent_groups(lines: &mut [TranscriptLine], done: bool) {
    for line in lines {
        if let TranscriptLine::SubagentGroup(group) = line {
            for member in &mut group.members {
                if member.status == SubagentStatus::Running {
                    member.status = if done {
                        SubagentStatus::Done
                    } else {
                        SubagentStatus::Failed
                    };
                    member.duration_ms = Some(group.started_at.elapsed().as_millis() as u64);
                    if member.status == SubagentStatus::Failed {
                        member.failure =
                            Some("the subagent stopped without reporting a result".to_owned());
                    }
                }
            }
            group.duration_ms = Some(group.started_at.elapsed().as_millis() as u64);
        }
    }
}

pub fn subagent_metric(steps: Option<u64>, duration_ms: Option<u64>) -> String {
    let mut parts = Vec::new();
    if let Some(steps) = steps {
        parts.push(format!(
            "{steps} {}",
            if steps == 1 { "step" } else { "steps" }
        ));
    }
    if let Some(duration) = duration_ms {
        parts.push(format_duration(duration));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(" · "))
    }
}

pub fn tokens_label(tokens: u64) -> String {
    format!("{} tokens", format_compact_tokens(tokens))
}

pub fn format_age(age: Duration) -> String {
    let seconds = age.as_secs();
    if seconds < 60 {
        "just now".to_owned()
    } else if seconds < 3600 {
        format!("{} min ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{} hours ago", seconds / 3600)
    } else {
        format!("{} days ago", seconds / 86_400)
    }
}

pub fn attach_tool_result_render(
    lines: &mut [crate::render::transcript::types::TranscriptLine],
    call_id: &str,
    name: &str,
    content: &str,
    duration_ms: Option<f64>,
    details: Option<&serde_json::Value>,
) {
    let handle = crate::render::transcript::model::find_tool_by_call_id(lines, call_id);
    if let Some(handle) = handle
        && let Some(tool) = crate::render::transcript::model::tool_at_mut(lines, handle)
    {
        crate::render::transcript::model::attach_tool_result(
            tool,
            name,
            content,
            duration_ms,
            details,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(call_id: &str, result: &str) -> TranscriptTool {
        TranscriptTool {
            name: "read_file".to_owned(),
            detail: "src/main.rs".to_owned(),
            full_detail: None,
            detail_kind: "path",
            link_target: None,
            detail_expanded: false,
            metric: None,
            is_error: false,
            duration_ms: None,
            started_at: None,
            call_id: call_id.to_owned(),
            group: None,
            result: Some(result.to_owned()),
            result_expanded: false,
        }
    }

    fn turn(response: Vec<TranscriptLine>) -> TranscriptTurn {
        TranscriptTurn {
            prompt: "prompt".to_owned(),
            response,
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: TurnOutcome::Done,
        }
    }

    #[test]
    fn precise_toggle_expands_clicked_tool_only() {
        let mut turns = vec![turn(vec![
            TranscriptLine::Tool(tool("a", "first")),
            TranscriptLine::Tool(tool("b", "second")),
        ])];
        let clicked =
            toggle_transcript_at(&mut turns, TranscriptHitTarget::Tool { turn: 0, line: 0 });
        assert!(matches!(clicked, TranscriptToggle::Handled));
        let TranscriptLine::Tool(first) = &turns[0].response[0] else {
            unreachable!()
        };
        let TranscriptLine::Tool(second) = &turns[0].response[1] else {
            unreachable!()
        };
        assert!(first.detail_expanded);
        assert!(first.result_expanded);
        assert!(!second.detail_expanded);
        assert!(!second.result_expanded);

        toggle_transcript_at(&mut turns, TranscriptHitTarget::Tool { turn: 0, line: 0 });
        let TranscriptLine::Tool(first) = &turns[0].response[0] else {
            unreachable!()
        };
        assert!(!first.detail_expanded);
        assert!(!first.result_expanded);
    }

    #[test]
    fn collapsing_tool_group_resets_member_expansion() {
        let mut first = tool("a", "first");
        first.detail_expanded = true;
        first.result_expanded = true;
        let mut turns = vec![turn(vec![TranscriptLine::ToolGroup {
            members: vec![first],
            expanded: true,
        }])];
        toggle_transcript_at(
            &mut turns,
            TranscriptHitTarget::ToolGroup { turn: 0, line: 0 },
        );
        let TranscriptLine::ToolGroup { members, expanded } = &turns[0].response[0] else {
            unreachable!()
        };
        assert!(!*expanded);
        assert!(!members[0].detail_expanded);
        assert!(!members[0].result_expanded);
    }

    #[test]
    fn plan_hit_returns_clicked_plan() {
        let mut turns = vec![turn(vec![
            TranscriptLine::Plan(TranscriptPlan {
                text: "first plan".to_owned(),
            }),
            TranscriptLine::Plan(TranscriptPlan {
                text: "second plan".to_owned(),
            }),
        ])];
        let outcome =
            toggle_transcript_at(&mut turns, TranscriptHitTarget::Plan { turn: 0, line: 0 });
        match outcome {
            TranscriptToggle::OpenPlan(plan) => assert_eq!(plan.text, "first plan"),
            _ => panic!("expected clicked plan"),
        }
    }

    #[test]
    fn sanitize_line_strips_full_vt_sequences_without_eating_following_text() {
        assert_eq!(sanitize_line("\x1b[31mred\x1b[0m \x1b[2~tail"), "red tail");
        assert_eq!(
            sanitize_line("\x1b]8;;https://example.com\x07label\x1b]8;;\x07"),
            "label"
        );
        assert_eq!(sanitize_line("tab\there\nnext"), "tab here next");
    }
}
