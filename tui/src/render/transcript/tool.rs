//! 工具行与工具组渲染，逐行对应 `app/transcript/tool.ts`。

use crate::render::copy::transcript as TRANSCRIPT;
use crate::render::copy::{hidden_lines, tool_group_summary};
use crate::render::describe::sanitize_line;
use crate::render::detail::{
    band_blank_line, banded_wrapped_lines, detail_band, expand_tabs, strip_trailing_blank,
};
use crate::render::format::format_duration;
use crate::render::transcript::model::is_running_tool;
use crate::render::transcript::style::*;
use crate::render::transcript::types::{TranscriptTool, TranscriptToolGroup};
use crate::term::text::{
    colored_line, display_width, fit_to_width, truncate_to_width, wrapped_lines,
};
use crate::term::theme::{PATH, WARNING};

pub struct ToolGroupRender {
    pub lines: Vec<String>,
    /// 每个成员在 `lines` 内的 `(start, end)` 相对区间（与 `group.members` 中展开的成员一一对应）
    pub member_indices: Vec<usize>,
    pub member_spans: Vec<(usize, usize)>,
}

pub fn tool_group_lines(group: &TranscriptToolGroup, width: usize, now_ms: f64) -> ToolGroupRender {
    let mut lines: Vec<String> = Vec::new();
    let mut member_indices: Vec<usize> = Vec::new();
    let mut member_spans: Vec<(usize, usize)> = Vec::new();

    if group.members.len() < 2 {
        let Some(tool) = group.members.first() else {
            return ToolGroupRender {
                lines,
                member_indices,
                member_spans,
            };
        };
        let start = lines.len();
        lines.extend(tool_lines(tool, width, now_ms, RESPONSE_INDENT));
        if tool.result_expanded && tool.result.is_some() {
            lines.extend(tool_result_lines(tool, width, RESPONSE_INDENT));
        }
        member_indices.push(0);
        member_spans.push((start, lines.len()));
        return ToolGroupRender {
            lines,
            member_indices,
            member_spans,
        };
    }

    let marker = if group.expanded {
        TOOL_GROUP_EXPANDED_MARKER
    } else {
        TOOL_MARKER
    };
    let prefix = format!("{RESPONSE_INDENT}{marker} ");
    let limit = width.saturating_sub(display_width(&prefix));
    let label = group_header_label(&group.members);
    lines.push(colored_line(
        &format!("{prefix}{}", fit_to_width(&label, limit)),
        width,
        TOOL_GROUP_COLOR,
    ));

    if group.expanded {
        for (mi, member) in group.members.iter().enumerate() {
            let start = lines.len();
            lines.extend(tool_lines(member, width, now_ms, TOOL_GROUP_MEMBER_INDENT));
            if member.result_expanded && member.result.is_some() {
                lines.extend(tool_result_lines(member, width, TOOL_GROUP_MEMBER_INDENT));
            }
            member_indices.push(mi);
            member_spans.push((start, lines.len()));
        }
    }
    ToolGroupRender {
        lines,
        member_indices,
        member_spans,
    }
}

pub fn tool_result_lines(tool: &TranscriptTool, width: usize, base_indent: &str) -> Vec<String> {
    let raw = tool.result.as_deref().unwrap_or("");
    let text = if raw.is_empty() {
        TRANSCRIPT::NO_OUTPUT
    } else {
        raw
    };
    let parts: Vec<&str> = text.split('\n').collect();
    let rows = strip_trailing_blank(&parts);
    let visible: Vec<String> = rows
        .iter()
        .take(TOOL_RESULT_PREVIEW_LINES)
        .map(|r| expand_tabs(r))
        .collect();
    let hidden = rows.len().saturating_sub(visible.len());
    let band_start = display_width(base_indent) + DETAIL_BAND_LEFT;

    let mut out = vec![band_blank_line(width, band_start)];
    for line in &visible {
        out.extend(banded_wrapped_lines(
            &sanitize_line(line),
            width,
            crate::term::theme::TEXT_SECONDARY,
            band_start,
            DETAIL_RIGHT_PADDING,
        ));
    }
    if hidden != 0 {
        out.extend(banded_wrapped_lines(
            &hidden_lines(hidden, Some("Ctrl+G")),
            width,
            crate::term::theme::TEXT_SUBTLE,
            band_start,
            DETAIL_RIGHT_PADDING,
        ));
    }
    out.push(band_blank_line(width, band_start));
    out
}

fn group_header_label(members: &[TranscriptTool]) -> String {
    let mut read = 0usize;
    let mut list = 0usize;
    let mut search = 0usize;
    let mut command = 0usize;
    for m in members {
        match m.group.as_deref() {
            Some("read") => read += 1,
            Some("list") => list += 1,
            Some("search") => search += 1,
            Some("command") => command += 1,
            _ => {}
        }
    }
    tool_group_summary(read, list, search, command)
}

pub fn tool_lines(
    tool: &TranscriptTool,
    width: usize,
    now_ms: f64,
    base_indent: &str,
) -> Vec<String> {
    let interactive = tool.link_target.is_some() || has_expandable_detail(tool);
    let finished = tool.result.is_some() || tool.full_detail.is_some() || tool.is_error;
    let marker = if tool.is_error {
        ERROR_MARKER
    } else if !finished || interactive {
        TOOL_MARKER
    } else {
        ""
    };
    let prefix = if marker.is_empty() {
        base_indent.to_string()
    } else {
        format!("{base_indent}{marker} ")
    };
    let limit = width.saturating_sub(display_width(&prefix));
    let metric = tool.metric.clone().or_else(|| {
        if is_running_tool(tool) {
            tool.started_at
                .map(|s| format_duration((now_ms - s).max(0.0)))
        } else {
            None
        }
    });

    if tool.is_error {
        let duration = tool
            .duration_ms
            .map(|d| format!(" ({})", format_duration(d)))
            .unwrap_or_default();
        let reason = sanitize_line(&tool.detail);
        let reason_trim = reason.trim();
        let body = if reason_trim.is_empty() {
            tool.name.clone()
        } else {
            format!("{}  {}", tool.name, reason_trim)
        };
        let failed = wrapped_lines(&format!("{body}{duration}"), &prefix, width, ERROR_COLOR);
        if tool.detail_expanded && tool.full_detail.is_some() {
            let mut out = failed;
            out.extend(detail_band(tool, base_indent, width));
            return out;
        }
        return failed;
    }

    if tool.full_detail.is_some() && tool.detail_expanded {
        let mut out = vec![expanded_tool_head(tool, base_indent, width)];
        out.extend(detail_band(tool, base_indent, width));
        return out;
    }

    if tool.result_expanded && tool.full_detail.is_none() {
        return vec![expanded_tool_head(tool, base_indent, width)];
    }

    if tool.detail.is_empty() && metric.is_none() {
        return vec![colored_line(
            &format!("{prefix}{}", fit_to_width(&tool.name, limit)),
            width,
            TOOL_NAME_COLOR,
        )];
    }

    vec![tool_summary_line(
        &prefix,
        &tool.name,
        &tool.detail,
        metric.as_deref(),
        tool.link_target.as_deref(),
        width,
        interactive,
    )]
}

#[allow(clippy::too_many_arguments)]
fn tool_summary_line(
    prefix: &str,
    name: &str,
    detail: &str,
    metric: Option<&str>,
    link_target: Option<&str>,
    width: usize,
    interactive: bool,
) -> String {
    let head = fit_to_width(&format!("{prefix}{name}"), width);
    let head_width = display_width(&head);
    let available = width.saturating_sub(head_width);
    let metric_text = metric
        .filter(|m| !m.is_empty())
        .map(|m| format!(" ({m})"))
        .unwrap_or_default();
    let metric_width = display_width(&metric_text);
    let metric_fits = metric_width <= available
        && (detail.is_empty() || available.saturating_sub(metric_width) >= 8);
    let shown_metric = if metric_fits {
        metric_text.as_str()
    } else {
        ""
    };
    let detail_budget = available.saturating_sub(display_width(shown_metric));
    let tail = if detail.is_empty() {
        String::new()
    } else {
        fit_to_width(&format!("  {detail}"), detail_budget)
    };
    let shown_tail = match link_target {
        None => tail.clone(),
        Some(target) => link_tail(&tail, target),
    };
    let padding =
        " ".repeat(available.saturating_sub(display_width(&tail) + display_width(shown_metric)));
    let metric_part = if shown_metric.is_empty() {
        String::new()
    } else {
        format!("{TOOL_NAME_COLOR}{shown_metric}{RESET}")
    };
    let tail_part = if link_target.is_none() && interactive && shown_tail.len() > 2 {
        format!(
            "{}{TOOL_NAME_COLOR}{UNDERLINE}{}",
            &shown_tail[..2],
            &shown_tail[2..]
        )
    } else {
        format!("{TOOL_NAME_COLOR}{shown_tail}")
    };
    format!("{TOOL_NAME_COLOR}{head}{RESET}{tail_part}{RESET}{metric_part}{padding}")
}

fn link_tail(tail: &str, target: &str) -> String {
    if tail.len() <= 2 {
        return tail.to_string();
    }
    format!("{}{}", &tail[..2], osc8_link(target, &tail[2..]))
}

fn osc8_link(target: &str, text: &str) -> String {
    format!("\x1b]8;;{target}\x1b\\{text}\x1b]8;;\x1b\\")
}

fn expanded_tool_head(tool: &TranscriptTool, base_indent: &str, width: usize) -> String {
    let prefix = truncate_to_width(&format!("{base_indent}{TOOL_EXPANDED_MARKER} "), width);
    let mut used = display_width(&prefix);

    let name = truncate_to_width(&tool.name, width.saturating_sub(used));
    used += display_width(&name);

    let separator = if tool.detail.is_empty() { "" } else { "  " };
    let gap = truncate_to_width(separator, width.saturating_sub(used));
    used += display_width(&gap);

    let detail = truncate_to_width(&tool.detail, width.saturating_sub(used));
    let command = tool.group.as_deref() == Some("command");
    let detail_color = if command { WARNING } else { PATH };
    let detail_part = if detail.is_empty() {
        String::new()
    } else {
        format!("{UNDERLINE}{detail}")
    };
    let padding = " ".repeat(width.saturating_sub(used + display_width(&detail)));

    format!(
        "{MESSAGE_TEXT_COLOR}{prefix}{name}{RESET}{gap}{detail_color}{detail_part}{RESET}{padding}"
    )
}

pub fn has_expandable_detail(tool: &TranscriptTool) -> bool {
    if tool.full_detail.is_some() {
        return true;
    }
    tool.result.as_deref().is_some_and(|r| !r.trim().is_empty())
}
