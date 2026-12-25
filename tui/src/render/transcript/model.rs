//! 对话流工具行与分组的模型规则，逐行对应 `app/transcript/model.ts`（外加 `result-detail.ts` / `result-metric.ts`）。

use serde_json::Value;

use crate::render::copy::background_job;
use crate::render::describe::{describe_tool_call, is_command_tool, sanitize_line};
use crate::render::detail::{ResultDetailKind, detail_kind_as_str};
use crate::render::format::format_duration;
use crate::render::transcript::types::{
    NoteKind, SubagentStatus, TranscriptLine, TranscriptNote, TranscriptTool, TranscriptToolGroup,
    TranscriptTurn,
};

pub fn result_detail(tool: &str, content: &str) -> Option<(String, ResultDetailKind)> {
    if content.is_empty() {
        return None;
    }
    match tool {
        "read" | "write" | "edit" => Some((
            sanitize_line(content),
            if tool == "edit" {
                ResultDetailKind::Diff
            } else {
                ResultDetailKind::File
            },
        )),
        _ => None,
    }
}

pub fn result_metric(tool: &str, content: &str) -> Option<String> {
    if tool != "glob" && tool != "grep" {
        return None;
    }
    let lower = content.to_lowercase();
    if lower.starts_with("no files") || lower.starts_with("no matches") {
        return Some("0".to_string());
    }
    let count = content
        .split('\n')
        .filter(|line| {
            if line.is_empty() || !line.starts_with('[') {
                return !line.is_empty();
            }
            // 原版：!/^\[(?:truncated at \d+|.+ skipped\])/
            let rest = &line[1..];
            let is_trunc = rest
                .strip_prefix("truncated at ")
                .is_some_and(|d| d.bytes().next().is_some_and(|b| b.is_ascii_digit()));
            let is_skipped = rest.ends_with(" skipped]") && rest.len() > " skipped]".len();
            !(is_trunc || is_skipped)
        })
        .count();
    if count > 0 {
        Some(format!(
            "{count} {}",
            if tool == "glob" { "files" } else { "matches" }
        ))
    } else {
        None
    }
}

pub fn tool_line_of(
    name: &str,
    args: &Value,
    call_id: &str,
    workspace_root: Option<&str>,
) -> TranscriptTool {
    let described = describe_tool_call(name, args, workspace_root);
    TranscriptTool {
        name: described.name,
        detail: described.detail,
        full_detail: described.full_detail,
        detail_kind: None,
        link_target: described.link_target,
        detail_expanded: false,
        metric: None,
        is_error: false,
        duration_ms: None,
        started_at: None,
        call_id: Some(call_id.to_string()),
        group: described.group,
        result: None,
        result_expanded: false,
    }
}

pub fn describe_tool_line(
    name: &str,
    args: &Value,
    call_id: &str,
    workspace_root: Option<&str>,
) -> TranscriptTool {
    tool_line_of(name, args, call_id, workspace_root)
}

fn is_eager_group(group: Option<&str>) -> bool {
    matches!(group, Some("read" | "list" | "search" | "command"))
}

fn same_group_family(left: Option<&str>, right: Option<&str>) -> bool {
    (left == Some("command")) == (right == Some("command"))
}

/// 返回 `true` 表示把上一条普通工具行替换成了组对象。
pub fn append_tool_line(
    lines: &mut Vec<TranscriptLine>,
    tool: TranscriptTool,
    expanded: bool,
) -> bool {
    if !is_eager_group(tool.group.as_deref()) || tool.is_error {
        lines.push(TranscriptLine::Tool(tool));
        return false;
    }

    if let Some(last) = lines.last_mut() {
        match last {
            TranscriptLine::ToolGroup(g)
                if same_group_family(
                    g.members.first().and_then(|m| m.group.as_deref()),
                    tool.group.as_deref(),
                ) =>
            {
                g.members.push(tool);
                return false;
            }
            TranscriptLine::Tool(prev)
                if is_eager_group(prev.group.as_deref())
                    && !prev.is_error
                    && same_group_family(prev.group.as_deref(), tool.group.as_deref()) =>
            {
                let prev_tool = prev.clone();
                *last = TranscriptLine::ToolGroup(TranscriptToolGroup {
                    members: vec![prev_tool, tool],
                    expanded,
                });
                return true;
            }
            _ => {}
        }
    }
    lines.push(TranscriptLine::Tool(tool));
    false
}

fn collapse_tool_group(line: &mut TranscriptToolGroup) {
    line.expanded = false;
    for member in &mut line.members {
        member.detail_expanded = false;
        member.result_expanded = false;
    }
}

pub fn collapse_tool_groups(lines: &mut [TranscriptLine]) {
    for line in lines {
        if let TranscriptLine::ToolGroup(g) = line {
            collapse_tool_group(g);
        }
    }
}

pub fn is_running_tool(tool: &TranscriptTool) -> bool {
    tool.result.is_none() && !tool.is_error && tool.started_at.is_some()
}

pub fn attach_tool_result(
    tool: &mut TranscriptTool,
    name: &str,
    content: &str,
    duration_ms: Option<f64>,
    details: Option<&Value>,
) {
    tool.result = Some(content.to_string());
    let job_id = details
        .and_then(|d| d.get("jobId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let metric = if let Some(id) = job_id {
        Some(background_job(id))
    } else if is_command_tool(name) && duration_ms.is_some() {
        Some(format_duration(duration_ms.unwrap_or(0.0)))
    } else {
        result_metric(name, content)
    };
    if let Some(m) = metric {
        tool.metric = Some(m);
    }
    if let Some((text, kind)) = result_detail(name, content) {
        tool.full_detail = Some(text);
        tool.detail_kind = Some(kind);
    } else if (name == "glob" || name == "grep") && !content.trim().is_empty() {
        tool.full_detail = Some(crate::render::markdown::sanitize_detail(content));
        tool.detail_kind = Some(ResultDetailKind::Text);
    }
}

pub fn attach_tool_failure(tool: &mut TranscriptTool, error_text: &str, duration_ms: Option<f64>) {
    tool.is_error = true;
    if duration_ms.is_some() {
        tool.duration_ms = duration_ms;
    }
    tool.detail_kind = Some(ResultDetailKind::Text);
    let command = tool
        .full_detail
        .clone()
        .unwrap_or_else(|| tool.detail.clone());
    tool.full_detail = Some(if !error_text.is_empty() {
        format!("{command}\n\n{error_text}")
    } else {
        command
    });
}

/// 工具在 `TranscriptLine` 中的句柄（成员在组内时用 `member_index` 标识）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolHandle {
    pub line: usize,
    pub member_index: Option<usize>,
}

pub fn tool_at(lines: &[TranscriptLine], handle: ToolHandle) -> Option<&TranscriptTool> {
    match lines.get(handle.line)? {
        TranscriptLine::Tool(t) if handle.member_index.is_none() => Some(t),
        TranscriptLine::ToolGroup(g) => g.members.get(handle.member_index?),
        _ => None,
    }
}

pub fn tool_at_mut(
    lines: &mut [TranscriptLine],
    handle: ToolHandle,
) -> Option<&mut TranscriptTool> {
    match lines.get_mut(handle.line)? {
        TranscriptLine::Tool(t) if handle.member_index.is_none() => Some(t),
        TranscriptLine::ToolGroup(g) => g.members.get_mut(handle.member_index?),
        _ => None,
    }
}

pub fn find_tool_by_call_id(lines: &[TranscriptLine], call_id: &str) -> Option<ToolHandle> {
    for (i, line) in lines.iter().enumerate() {
        match line {
            TranscriptLine::Tool(t) if t.call_id.as_deref() == Some(call_id) => {
                return Some(ToolHandle {
                    line: i,
                    member_index: None,
                });
            }
            TranscriptLine::ToolGroup(g) => {
                if let Some(mi) = g
                    .members
                    .iter()
                    .position(|m| m.call_id.as_deref() == Some(call_id))
                {
                    return Some(ToolHandle {
                        line: i,
                        member_index: Some(mi),
                    });
                }
            }
            _ => {}
        }
    }
    None
}

pub fn find_top_level_tool_by_call_id(lines: &[TranscriptLine], call_id: &str) -> Option<usize> {
    lines
        .iter()
        .position(|l| matches!(l, TranscriptLine::Tool(t) if t.call_id.as_deref() == Some(call_id)))
}

/// 返回顶层工具所在行下标；若从组中摘出，返回它在顶层的新位置。
pub fn take_tool_for_failure(lines: &mut Vec<TranscriptLine>, call_id: &str) -> Option<usize> {
    if let Some(idx) = find_top_level_tool_by_call_id(lines, call_id) {
        return Some(idx);
    }
    for index in 0..lines.len() {
        let member_pos = match &lines[index] {
            TranscriptLine::ToolGroup(g) => g
                .members
                .iter()
                .position(|m| m.call_id.as_deref() == Some(call_id)),
            _ => None,
        };
        let Some(member_index) = member_pos else {
            continue;
        };
        let removed = match &mut lines[index] {
            TranscriptLine::ToolGroup(g) => g.members.remove(member_index),
            _ => unreachable!(),
        };
        let too_short =
            matches!(&lines[index], TranscriptLine::ToolGroup(g) if g.members.len() < 2);
        if too_short {
            let replacement = match &lines[index] {
                TranscriptLine::ToolGroup(g) => g.members.first().cloned(),
                _ => None,
            };
            match replacement {
                Some(rem) => lines[index] = TranscriptLine::Tool(rem),
                None => {
                    lines.remove(index);
                }
            }
        }
        let insert_at = if member_index == 0 { index } else { index + 1 };
        let insert_at = insert_at.min(lines.len());
        lines.insert(insert_at, TranscriptLine::Tool(removed));
        return Some(insert_at);
    }
    None
}

pub fn toggle_last_expandable(turns: &mut [TranscriptTurn]) -> bool {
    for turn in turns.iter_mut().rev() {
        for line in turn.response.iter_mut().rev() {
            match line {
                TranscriptLine::Thinking(b) => {
                    b.expanded = !b.expanded;
                    return true;
                }
                TranscriptLine::Todo(c) => {
                    c.collapsed = !c.collapsed;
                    return true;
                }
                TranscriptLine::SubagentGroup(g) => {
                    g.expanded = !g.expanded;
                    return true;
                }
                TranscriptLine::ToolGroup(g) if g.members.len() >= 2 => {
                    g.expanded = !g.expanded;
                    if !g.expanded {
                        collapse_tool_group(g);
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
    lines.iter().any(|l| matches!(l, TranscriptLine::SubagentGroup(g) if g.members.iter().any(|m| m.run.status == SubagentStatus::Running)))
}

pub fn is_subagent_call(lines: &[TranscriptLine], call_id: &str) -> bool {
    lines.iter().any(|l| matches!(l, TranscriptLine::SubagentGroup(g) if g.members.iter().any(|m| m.call_id == call_id)))
}

#[allow(dead_code)]
fn unused_note_helper(kind: NoteKind, text: &str) -> TranscriptLine {
    TranscriptLine::Note(TranscriptNote {
        text: text.to_string(),
        kind,
    })
}

#[allow(dead_code)]
fn detail_kind_name(k: ResultDetailKind) -> &'static str {
    detail_kind_as_str(k)
}
