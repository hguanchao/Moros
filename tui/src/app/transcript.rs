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
    pub duration_ms: Option<u64>,
    pub total_tokens: Option<u64>,
    pub expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone)]
pub struct TodoItem {
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone)]
pub struct TranscriptTodo {
    pub items: Vec<TodoItem>,
    pub collapsed: bool,
    pub running: bool,
    pub task_started_at: Option<Instant>,
}

impl TranscriptTodo {
    pub fn is_finished(&self) -> bool {
        !self.items.is_empty()
            && self
                .items
                .iter()
                .all(|item| item.status == TodoStatus::Completed)
    }

    pub fn from_args(args: &Value) -> Option<Self> {
        let items = args.get("items")?.as_array()?;
        let mut parsed = Vec::new();
        for item in items {
            let content = item.get("content")?.as_str()?.to_owned();
            let status = match item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending")
            {
                "completed" => TodoStatus::Completed,
                "in_progress" => TodoStatus::InProgress,
                _ => TodoStatus::Pending,
            };
            parsed.push(TodoItem { content, status });
        }
        Some(Self {
            items: parsed,
            collapsed: false,
            running: false,
            task_started_at: None,
        })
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
    let mut output = String::new();
    let mut escape = false;
    for ch in value.chars() {
        if escape {
            if (ch.is_ascii_alphabetic() || ch == '[' || ch == ']')
                && (ch.is_ascii_alphabetic() || ch == ']')
            {
                escape = false;
            }
            continue;
        }
        if ch == '\u{1b}' {
            escape = true;
            continue;
        }
        if ch == '\n' || ch == '\r' || ch == '\t' {
            output.push(' ');
        } else if !ch.is_control() {
            output.push(ch);
        }
    }
    output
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

fn tool_group(tool: &str) -> Option<ToolGroupKind> {
    match tool {
        "read" => Some(ToolGroupKind::Read),
        "glob" => Some(ToolGroupKind::List),
        "grep" => Some(ToolGroupKind::Search),
        "bash" | "powershell" => Some(ToolGroupKind::Command),
        _ => None,
    }
}

fn text_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_owned()
}

fn shorten(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_owned();
    }
    let head: String = value.chars().take(limit.saturating_sub(1)).collect();
    format!("{head}…")
}

fn scope_modifiers(args: &Value) -> Vec<String> {
    let mut modifiers = Vec::new();
    if let Some(path) = text_arg(args, "path")
        && path != "."
    {
        modifiers.push(format!("in {path}"));
    }
    if let Some(glob) = text_arg(args, "glob") {
        modifiers.push(glob.to_owned());
    }
    modifiers
}

fn command_core(command: &str) -> String {
    let mut head = command.split('|').next().unwrap_or(command).trim();
    if let Some(rest) = head.strip_prefix("cd ")
        && let Some(index) = rest.find("&&")
    {
        head = rest[index + 2..].trim();
    }
    shorten(head, 120)
}

pub fn describe_tool_call(tool: &str, args: &Value) -> TranscriptTool {
    let name = display_tool_name(tool);
    let mut detail = if is_command_tool(tool) {
        command_core(&sanitize_line(
            text_arg(args, "command").unwrap_or("(no command)"),
        ))
    } else {
        match tool {
            "read" | "write" | "edit" => {
                basename(text_arg(args, "path").unwrap_or("(missing path)"))
            }
            "glob" => {
                let pattern = shorten(text_arg(args, "pattern").unwrap_or("(no pattern)"), 48);
                let modifiers = scope_modifiers(args);
                if modifiers.is_empty() {
                    pattern
                } else {
                    format!("{pattern} {}", modifiers.join(" · "))
                }
            }
            "grep" => {
                let pattern = shorten(text_arg(args, "pattern").unwrap_or("(no pattern)"), 48);
                let modifiers = scope_modifiers(args);
                if modifiers.is_empty() {
                    pattern
                } else {
                    format!("{pattern} {}", modifiers.join(" · "))
                }
            }
            _ => {
                let json = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_owned());
                if json == "{}" {
                    String::new()
                } else {
                    shorten(&sanitize_line(&json), 160)
                }
            }
        }
    };
    detail = sanitize_line(&detail);
    let full_detail = if is_command_tool(tool) {
        let full = sanitize_line(text_arg(args, "command").unwrap_or("(no command)"));
        (full != detail).then_some(full)
    } else if matches!(tool, "read" | "write" | "edit") {
        None
    } else if args.as_object().is_some_and(|object| !object.is_empty()) {
        serde_json::to_string_pretty(args)
            .ok()
            .map(|json| sanitize_detail(&json.chars().take(8 * 1024).collect::<String>()))
    } else {
        None
    };
    TranscriptTool {
        name,
        detail,
        full_detail,
        detail_kind: "text",
        link_target: None,
        detail_expanded: false,
        metric: None,
        is_error: false,
        duration_ms: None,
        started_at: None,
        call_id: String::new(),
        group: tool_group(tool),
        result: None,
        result_expanded: false,
    }
}

fn is_eager_group(group: Option<ToolGroupKind>) -> bool {
    matches!(
        group,
        Some(
            ToolGroupKind::Read
                | ToolGroupKind::List
                | ToolGroupKind::Search
                | ToolGroupKind::Command
        )
    )
}

fn same_family(left: Option<ToolGroupKind>, right: Option<ToolGroupKind>) -> bool {
    left.map(ToolGroupKind::family) == right.map(ToolGroupKind::family)
}

pub fn append_tool_line(
    lines: &mut Vec<TranscriptLine>,
    tool: TranscriptTool,
    expanded: bool,
) -> bool {
    if !is_eager_group(tool.group) || tool.is_error {
        lines.push(TranscriptLine::Tool(tool));
        return false;
    }
    if let Some(TranscriptLine::ToolGroup { members, .. }) = lines.last_mut()
        && members
            .first()
            .is_some_and(|first| same_family(first.group, tool.group))
    {
        members.push(tool);
        return false;
    }
    if let Some(last) = lines.last()
        && let TranscriptLine::Tool(previous) = last
        && is_eager_group(previous.group)
        && !previous.is_error
        && same_family(previous.group, tool.group)
    {
        let previous = previous.clone();
        let index = lines.len() - 1;
        lines[index] = TranscriptLine::ToolGroup {
            members: vec![previous, tool],
            expanded,
        };
        return true;
    }
    lines.push(TranscriptLine::Tool(tool));
    false
}

pub fn collapse_tool_groups(lines: &mut [TranscriptLine]) {
    for line in lines {
        if let TranscriptLine::ToolGroup { members, expanded } = line {
            *expanded = false;
            for member in members {
                member.detail_expanded = false;
                member.result_expanded = false;
            }
        }
    }
}

fn find_tool_mut<'a>(
    lines: &'a mut [TranscriptLine],
    call_id: &str,
) -> Option<&'a mut TranscriptTool> {
    for line in lines {
        match line {
            TranscriptLine::Tool(tool) if tool.call_id == call_id => return Some(tool),
            TranscriptLine::ToolGroup { members, .. } => {
                if let Some(tool) = members.iter_mut().find(|member| member.call_id == call_id) {
                    return Some(tool);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn attach_tool_result(
    lines: &mut [TranscriptLine],
    call_id: &str,
    name: &str,
    content: &str,
    duration_ms: Option<u64>,
    details: Option<&Value>,
) {
    let detail_payload = content.to_owned();
    let job_id = details
        .and_then(|value| value.get("jobId"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let metric = if let Some(job) = job_id {
        Some(format!("background job {job}"))
    } else if is_command_tool(name) {
        duration_ms.map(format_duration)
    } else if let Some(details) = details {
        let read = details.get("read").and_then(Value::as_u64);
        let added = details.get("linesAdded").and_then(Value::as_u64);
        let removed = details.get("linesRemoved").and_then(Value::as_u64);
        if let (Some(added), Some(removed)) = (added, removed) {
            Some(format!("+{added} -{removed}"))
        } else {
            read.map(|count| format!("{count} lines"))
        }
    } else if !content.trim().is_empty() {
        let count = content.lines().count();
        if count > 1 {
            Some(format!("{count} lines"))
        } else {
            None
        }
    } else {
        None
    };
    if let Some(tool) = find_tool_mut(lines, call_id) {
        tool.result = Some(content.to_owned());
        if let Some(metric) = metric {
            tool.metric = Some(metric);
        }
        if matches!(name, "read" | "write" | "edit" | "glob" | "grep") {
            tool.full_detail = Some(sanitize_detail(&detail_payload));
            tool.detail_kind = if matches!(name, "edit" | "write") {
                "diff"
            } else {
                "text"
            };
        } else if tool.full_detail.is_none() && !content.trim().is_empty() {
            tool.full_detail = Some(sanitize_detail(&detail_payload));
        }
        tool.duration_ms = duration_ms;
        tool.started_at = None;
    }
}

pub fn take_tool_for_failure(lines: &mut Vec<TranscriptLine>, call_id: &str) -> Option<usize> {
    if let Some(index) = lines
        .iter()
        .position(|line| matches!(line, TranscriptLine::Tool(tool) if tool.call_id == call_id))
    {
        return Some(index);
    }
    for index in 0..lines.len() {
        let (member_index, only_one) = match &lines[index] {
            TranscriptLine::ToolGroup { members, .. } => (
                members.iter().position(|m| m.call_id == call_id),
                members.len() <= 2,
            ),
            _ => continue,
        };
        let Some(member_index) = member_index else {
            continue;
        };
        let mut group = match std::mem::replace(
            &mut lines[index],
            TranscriptLine::Note {
                text: String::new(),
                kind: NoteKind::Info,
            },
        ) {
            TranscriptLine::ToolGroup { members, .. } => members,
            _ => unreachable!(),
        };
        let mut tool = group.remove(member_index);
        lines.remove(index);
        if group.len() == 1 {
            let remaining = group.remove(0);
            lines.insert(index, TranscriptLine::Tool(remaining));
        } else if group.len() >= 2 {
            lines.insert(
                index,
                TranscriptLine::ToolGroup {
                    members: group,
                    expanded: false,
                },
            );
        }
        let insert_at = if member_index == 0 || only_one {
            index
        } else {
            (index + 1).min(lines.len())
        };
        tool.is_error = true;
        lines.insert(insert_at, TranscriptLine::Tool(tool));
        return Some(insert_at);
    }
    None
}

pub fn attach_tool_failure(
    lines: &mut Vec<TranscriptLine>,
    call_id: &str,
    name: &str,
    error_text: &str,
    duration_ms: Option<u64>,
) {
    if let Some(index) = take_tool_for_failure(lines, call_id) {
        let Some(TranscriptLine::Tool(tool)) = lines.get_mut(index) else {
            return;
        };
        tool.is_error = true;
        tool.started_at = None;
        tool.duration_ms = duration_ms;
        tool.detail_kind = "text";
        let command = tool
            .full_detail
            .clone()
            .unwrap_or_else(|| tool.detail.clone());
        tool.full_detail = Some(if error_text.is_empty() {
            command
        } else {
            format!("{command}\n\n{error_text}")
        });
        return;
    }
    if let Some(tool) = find_tool_mut(lines, call_id) {
        tool.is_error = true;
        tool.duration_ms = duration_ms;
        tool.full_detail = Some(sanitize_detail(error_text));
        return;
    }
    let mut tool = describe_tool_call(name, &Value::Null);
    tool.call_id = call_id.to_owned();
    tool.detail = sanitize_line(error_text);
    tool.full_detail = Some(sanitize_detail(error_text));
    tool.is_error = true;
    tool.duration_ms = duration_ms;
    tool.started_at = None;
    lines.push(TranscriptLine::Tool(tool));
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
    for turn in turns.iter_mut().rev() {
        for line in turn.response.iter_mut().rev() {
            match line {
                TranscriptLine::Thinking(block) => {
                    block.expanded = !block.expanded;
                    return true;
                }
                TranscriptLine::Todo(todo) => {
                    todo.collapsed = !todo.collapsed;
                    return true;
                }
                TranscriptLine::SubagentGroup(group) => {
                    group.expanded = !group.expanded;
                    return true;
                }
                TranscriptLine::ToolGroup { members, expanded } if members.len() >= 2 => {
                    *expanded = !*expanded;
                    if !*expanded {
                        for member in members {
                            member.detail_expanded = false;
                            member.result_expanded = false;
                        }
                    }
                    return true;
                }
                _ => {}
            }
        }
    }
    false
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
}
