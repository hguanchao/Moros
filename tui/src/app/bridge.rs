//! `app` 业务模型与 `render` 纯渲染模型之间的双向桥接。
//!
//! `app::transcript` 用 `Instant` 记录单调时钟便于测试注入，渲染层用 epoch 毫秒（与 `Date.now()` 对齐）；
//! 桥接负责时间基准换算与字段形状映射，所有排版、工具摘要、分组与结果挂载规则均由 `render` 单点实现。

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::app::transcript as at;
use crate::render::detail::{detail_kind_as_str, detail_kind_from_str};
use crate::render::todo::{
    TranscriptTodo as RngTodo, TranscriptTodoItem as RngTodoItem,
    TranscriptTodoStatus as RngTodoStatus,
};
use crate::render::transcript::types as rt;
use crate::render::transcript::types::LineLoc;

/// 单调时钟与 epoch 毫秒的对应关系快照；一帧内所有行共用同一个 Clock，保证相对耗时一致。
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub instant: Instant,
    pub now_ms: f64,
}

impl Clock {
    pub fn now() -> Self {
        Self {
            instant: Instant::now(),
            now_ms: epoch_now_ms(),
        }
    }

    pub fn to_epoch(&self, t: Instant) -> f64 {
        if t >= self.instant {
            self.now_ms + t.duration_since(self.instant).as_secs_f64() * 1000.0
        } else {
            self.now_ms - self.instant.duration_since(t).as_secs_f64() * 1000.0
        }
    }

    pub fn from_epoch(&self, ms: f64) -> Instant {
        let delta_ms = (self.now_ms - ms).max(0.0);
        self.instant
            .checked_sub(Duration::from_secs_f64(delta_ms / 1000.0))
            .unwrap_or(self.instant)
    }

    pub fn duration(&self, ms: Option<u64>) -> Option<f64> {
        ms.map(|d| d as f64)
    }
}

pub fn epoch_now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

pub fn group_key(group: Option<at::ToolGroupKind>) -> Option<String> {
    group.map(|g| {
        match g {
            at::ToolGroupKind::Read => "read",
            at::ToolGroupKind::List => "list",
            at::ToolGroupKind::Search => "search",
            at::ToolGroupKind::Command => "command",
        }
        .to_string()
    })
}

pub fn group_from_key(key: Option<&str>) -> Option<at::ToolGroupKind> {
    match key? {
        "read" => Some(at::ToolGroupKind::Read),
        "list" => Some(at::ToolGroupKind::List),
        "search" => Some(at::ToolGroupKind::Search),
        "command" => Some(at::ToolGroupKind::Command),
        _ => None,
    }
}

pub fn tool_to_render(tool: &at::TranscriptTool, clock: &Clock) -> rt::TranscriptTool {
    rt::TranscriptTool {
        name: tool.name.clone(),
        detail: tool.detail.clone(),
        full_detail: tool.full_detail.clone(),
        detail_kind: if tool.detail_kind.is_empty() {
            None
        } else {
            Some(detail_kind_from_str(tool.detail_kind))
        },
        link_target: tool.link_target.clone(),
        detail_expanded: tool.detail_expanded,
        metric: tool.metric.clone(),
        is_error: tool.is_error,
        duration_ms: tool.duration_ms.map(|d| d as f64),
        started_at: tool.started_at.map(|t| clock.to_epoch(t)),
        call_id: if tool.call_id.is_empty() {
            None
        } else {
            Some(tool.call_id.clone())
        },
        group: group_key(tool.group),
        result: tool.result.clone(),
        result_expanded: tool.result_expanded,
    }
}

pub fn tool_from_render(tool: &rt::TranscriptTool, clock: &Clock) -> at::TranscriptTool {
    at::TranscriptTool {
        name: tool.name.clone(),
        detail: tool.detail.clone(),
        full_detail: tool.full_detail.clone(),
        detail_kind: tool.detail_kind.map(detail_kind_as_str).unwrap_or(""),
        link_target: tool.link_target.clone(),
        detail_expanded: tool.detail_expanded,
        metric: tool.metric.clone(),
        is_error: tool.is_error,
        duration_ms: tool.duration_ms.map(|d| d.max(0.0) as u64),
        started_at: tool.started_at.map(|ms| clock.from_epoch(ms)),
        call_id: tool.call_id.clone().unwrap_or_default(),
        group: group_from_key(tool.group.as_deref()),
        result: tool.result.clone(),
        result_expanded: tool.result_expanded,
    }
}

pub fn thinking_to_render(b: &at::TranscriptThinking, clock: &Clock) -> rt::TranscriptThinking {
    rt::TranscriptThinking {
        header: b.header.clone(),
        started_at: b.started_at.map(|t| clock.to_epoch(t)),
        body: b.body.clone(),
        partial: b.partial.clone(),
        running: b.running,
        expanded: b.expanded,
    }
}

pub fn thinking_from_render(b: &rt::TranscriptThinking, clock: &Clock) -> at::TranscriptThinking {
    at::TranscriptThinking {
        header: b.header.clone(),
        started_at: b.started_at.map(|ms| clock.from_epoch(ms)),
        body: b.body.clone(),
        partial: b.partial.clone(),
        running: b.running,
        expanded: b.expanded,
    }
}

pub fn todo_to_render(t: &at::TranscriptTodo, clock: &Clock) -> RngTodo {
    RngTodo {
        items: t
            .items
            .iter()
            .map(|i| RngTodoItem {
                content: i.content.clone(),
                status: match i.status {
                    at::TodoStatus::Pending => RngTodoStatus::Pending,
                    at::TodoStatus::InProgress => RngTodoStatus::InProgress,
                    at::TodoStatus::Completed => RngTodoStatus::Completed,
                    at::TodoStatus::Failed => RngTodoStatus::Failed,
                },
            })
            .collect(),
        explanation: t.explanation.clone(),
        running: t.running,
        collapsed: t.collapsed,
        task_started_at: t.task_started_at.map(|t| clock.to_epoch(t)),
    }
}

pub fn todo_from_render(t: &RngTodo, clock: &Clock) -> at::TranscriptTodo {
    at::TranscriptTodo {
        items: t
            .items
            .iter()
            .map(|i| at::TodoItem {
                content: i.content.clone(),
                status: match i.status {
                    RngTodoStatus::Pending => at::TodoStatus::Pending,
                    RngTodoStatus::InProgress => at::TodoStatus::InProgress,
                    RngTodoStatus::Completed => at::TodoStatus::Completed,
                    RngTodoStatus::Failed => at::TodoStatus::Failed,
                },
            })
            .collect(),
        explanation: t.explanation.clone(),
        collapsed: t.collapsed,
        running: t.running,
        task_started_at: t.task_started_at.map(|ms| clock.from_epoch(ms)),
    }
}

fn subagent_status_to_render(s: at::SubagentStatus) -> rt::SubagentStatus {
    match s {
        at::SubagentStatus::Running => rt::SubagentStatus::Running,
        at::SubagentStatus::Done => rt::SubagentStatus::Done,
        at::SubagentStatus::Failed => rt::SubagentStatus::Failed,
    }
}

fn subagent_status_from_render(s: rt::SubagentStatus) -> at::SubagentStatus {
    match s {
        rt::SubagentStatus::Running => at::SubagentStatus::Running,
        rt::SubagentStatus::Done => at::SubagentStatus::Done,
        rt::SubagentStatus::Failed => at::SubagentStatus::Failed,
    }
}

pub fn subagent_group_to_render(
    g: &at::TranscriptSubagentGroup,
    clock: &Clock,
) -> rt::TranscriptSubagentGroup {
    rt::TranscriptSubagentGroup {
        members: g
            .members
            .iter()
            .map(|m| rt::SubagentMember {
                call_id: m.call_id.clone(),
                run: rt::SubagentRunView {
                    task: m.task.clone(),
                    status: subagent_status_to_render(m.status),
                    duration_ms: m.duration_ms.map(|d| d as f64),
                    steps: m.steps,
                    total_tokens: m.total_tokens.map(|t| t as f64),
                    failure: m.failure.clone(),
                    expanded: m.expanded,
                },
            })
            .collect(),
        started_at: g
            .started_at_epoch
            .unwrap_or_else(|| clock.to_epoch(g.started_at)),
        duration_ms: g.duration_ms.map(|d| d as f64),
        total_tokens: g.total_tokens.map(|t| t as f64),
        expanded: g.expanded,
    }
}

pub fn subagent_group_from_render(
    g: &rt::TranscriptSubagentGroup,
    clock: &Clock,
) -> at::TranscriptSubagentGroup {
    at::TranscriptSubagentGroup {
        members: g
            .members
            .iter()
            .map(|m| at::SubagentRunView {
                call_id: m.call_id.clone(),
                task: m.run.task.clone(),
                status: subagent_status_from_render(m.run.status),
                duration_ms: m.run.duration_ms.map(|d| d.max(0.0) as u64),
                steps: m.run.steps,
                total_tokens: m.run.total_tokens.map(|t| t.max(0.0) as u64),
                failure: m.run.failure.clone(),
                expanded: m.run.expanded,
            })
            .collect(),
        started_at: clock.from_epoch(g.started_at),
        started_at_epoch: Some(g.started_at),
        duration_ms: g.duration_ms.map(|d| d.max(0.0) as u64),
        total_tokens: g.total_tokens.map(|t| t.max(0.0) as u64),
        expanded: g.expanded,
    }
}

pub fn line_to_render(line: &at::TranscriptLine, clock: &Clock) -> rt::TranscriptLine {
    match line {
        at::TranscriptLine::Plain(s) => rt::TranscriptLine::Plain(s.clone()),
        at::TranscriptLine::Markdown { text, streaming } => {
            rt::TranscriptLine::Markdown(rt::TranscriptMarkdown {
                text: text.clone(),
                streaming: *streaming,
            })
        }
        at::TranscriptLine::Note { text, kind } => rt::TranscriptLine::Note(rt::TranscriptNote {
            text: text.clone(),
            kind: match kind {
                at::NoteKind::Error => rt::NoteKind::Error,
                at::NoteKind::Warning => rt::NoteKind::Warning,
                at::NoteKind::Info => rt::NoteKind::Info,
            },
        }),
        at::TranscriptLine::Thinking(b) => {
            rt::TranscriptLine::Thinking(thinking_to_render(b, clock))
        }
        at::TranscriptLine::Tool(t) => rt::TranscriptLine::Tool(tool_to_render(t, clock)),
        at::TranscriptLine::ToolGroup { members, expanded } => {
            rt::TranscriptLine::ToolGroup(rt::TranscriptToolGroup {
                members: members.iter().map(|t| tool_to_render(t, clock)).collect(),
                expanded: *expanded,
            })
        }
        at::TranscriptLine::SubagentGroup(g) => {
            rt::TranscriptLine::SubagentGroup(subagent_group_to_render(g, clock))
        }
        at::TranscriptLine::Todo(t) => rt::TranscriptLine::Todo(todo_to_render(t, clock)),
        at::TranscriptLine::Plan(p) => rt::TranscriptLine::Plan(rt::TranscriptPlan {
            text: p.text.clone(),
        }),
        at::TranscriptLine::Spec(s) => rt::TranscriptLine::Spec(rt::TranscriptSpec {
            stage: s.stage.slug().to_string(),
            text: s.text.clone(),
        }),
    }
}

pub fn line_from_render(line: &rt::TranscriptLine, clock: &Clock) -> at::TranscriptLine {
    match line {
        rt::TranscriptLine::Plain(s) => at::TranscriptLine::Plain(s.clone()),
        rt::TranscriptLine::Markdown(m) => at::TranscriptLine::Markdown {
            text: m.text.clone(),
            streaming: m.streaming,
        },
        rt::TranscriptLine::Note(n) => at::TranscriptLine::Note {
            text: n.text.clone(),
            kind: match n.kind {
                rt::NoteKind::Error => at::NoteKind::Error,
                rt::NoteKind::Warning => at::NoteKind::Warning,
                rt::NoteKind::Info => at::NoteKind::Info,
            },
        },
        rt::TranscriptLine::Thinking(b) => {
            at::TranscriptLine::Thinking(thinking_from_render(b, clock))
        }
        rt::TranscriptLine::Tool(t) => at::TranscriptLine::Tool(tool_from_render(t, clock)),
        rt::TranscriptLine::ToolGroup(g) => at::TranscriptLine::ToolGroup {
            members: g
                .members
                .iter()
                .map(|t| tool_from_render(t, clock))
                .collect(),
            expanded: g.expanded,
        },
        rt::TranscriptLine::SubagentGroup(g) => {
            at::TranscriptLine::SubagentGroup(subagent_group_from_render(g, clock))
        }
        rt::TranscriptLine::Todo(t) => at::TranscriptLine::Todo(todo_from_render(t, clock)),
        rt::TranscriptLine::Plan(p) => at::TranscriptLine::Plan(at::TranscriptPlan {
            text: p.text.clone(),
        }),
        rt::TranscriptLine::Spec(s) => at::TranscriptLine::Spec(at::TranscriptSpec {
            stage: at::SpecStage::parse(&s.stage).unwrap_or(at::SpecStage::Tasks),
            text: s.text.clone(),
        }),
    }
}

pub fn turns_to_render(turns: &[at::TranscriptTurn], clock: &Clock) -> Vec<rt::TranscriptTurn> {
    turns
        .iter()
        .map(|t| rt::TranscriptTurn {
            prompt: t.prompt.clone(),
            response: t
                .response
                .iter()
                .map(|l| line_to_render(l, clock))
                .collect(),
        })
        .collect()
}

pub fn response_to_render(lines: &[at::TranscriptLine], clock: &Clock) -> Vec<rt::TranscriptLine> {
    lines.iter().map(|l| line_to_render(l, clock)).collect()
}

pub fn response_from_render(
    lines: &[rt::TranscriptLine],
    clock: &Clock,
) -> Vec<at::TranscriptLine> {
    lines.iter().map(|l| line_from_render(l, clock)).collect()
}

/// 按 `render::model::ToolHandle` 找到 `app` 行中的工具（只读）。
pub fn find_tool_in_turns<'a>(
    turns: &'a [at::TranscriptTurn],
    call_id: &str,
) -> Option<&'a at::TranscriptTool> {
    for turn in turns {
        for line in &turn.response {
            match line {
                at::TranscriptLine::Tool(t) if t.call_id == call_id => return Some(t),
                at::TranscriptLine::ToolGroup { members, .. } => {
                    if let Some(t) = members.iter().find(|m| m.call_id == call_id) {
                        return Some(t);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// 按绝对行定位 `LineLoc` 对应的工具文本（用于 Ctrl+G 查看器）。
pub fn tool_call_id_at(turns: &[at::TranscriptTurn], loc: LineLoc) -> Option<String> {
    match turns.get(loc.turn)?.response.get(loc.line)? {
        at::TranscriptLine::Tool(t) if !t.call_id.is_empty() => Some(t.call_id.clone()),
        _ => None,
    }
}
