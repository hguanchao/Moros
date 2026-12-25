//! 子代理组渲染，逐行对应 `app/transcript/subagent.ts`。

use std::collections::HashMap;

use crate::kit::sweep::{AnimationFrame, SWEEP_RADIUS, swept};
use crate::render::copy::transcript as TRANSCRIPT;
use crate::render::copy::{Counts, count_segments, hidden_lines, subagent_label, subagent_metric};
use crate::render::describe::sanitize_line;
use crate::render::detail::{band_blank_line, banded_wrapped_lines};
use crate::render::format::{format_compact_tokens, format_duration};
use crate::render::transcript::style::*;
use crate::render::transcript::types::{
    LiveSubagentLine, SubagentMember, SubagentStatus, TranscriptSubagentGroup,
};
use crate::term::text::{display_width, sanitize_for_display, truncate_to_width};
use crate::term::theme::{ACCENT, ACCENT_DIM, ACCENT_RGB, RESET};

pub struct SubagentGroupRender {
    pub lines: Vec<String>,
    /// `(start, end, call_id)`，全部为相对对话流绝对行号（`start` 参数已加进去）
    pub failure_rows: Vec<(usize, usize, String)>,
}

pub fn subagent_group_lines(
    group: &TranscriptSubagentGroup,
    width: usize,
    live: &mut HashMap<usize, LiveSubagentLine>,
    start: usize,
    now_ms: f64,
) -> SubagentGroupRender {
    let mut lines = vec![subagent_group_head(group, width, now_ms)];
    let mut failure_rows = Vec::new();

    if !group.expanded {
        return SubagentGroupRender {
            lines,
            failure_rows,
        };
    }
    for (index, member) in group.members.iter().enumerate() {
        let member_start = start + lines.len();
        lines.extend(subagent_member_lines(member, width, index + 1));
        if member.run.status == SubagentStatus::Failed && member.run.failure.is_some() {
            failure_rows.push((member_start, start + lines.len(), member.call_id.clone()));
        }
        if member.run.status == SubagentStatus::Running {
            let budget = width.saturating_sub(display_width(SUBAGENT_ITEM_INDENT) + 2);
            live.insert(
                member_start,
                LiveSubagentLine {
                    indent: SUBAGENT_ITEM_INDENT.to_string(),
                    label: truncate_to_width(&subagent_label(index + 1), budget),
                    summary: truncate_to_width(&member.run.task, SUBAGENT_TASK_WIDTH.min(budget)),
                },
            );
        }
    }
    SubagentGroupRender {
        lines,
        failure_rows,
    }
}

pub fn animated_subagent_line(
    live: &LiveSubagentLine,
    frame: &AnimationFrame,
    width: usize,
) -> String {
    let budget = width.saturating_sub(display_width(&live.indent) + 2);
    let visible = truncate_to_width(
        &format!("{} {}  {}", frame.spinner, live.label, live.summary),
        budget,
    );
    let body = swept(
        &visible,
        frame.sweep_phase,
        ACCENT_DIM,
        ACCENT_RGB,
        SWEEP_RADIUS,
    );
    let padding = " ".repeat(budget.saturating_sub(display_width(&visible)));
    format!("{}{ACCENT}{SUBAGENT_BOLD}{body}{padding}", live.indent)
}

fn subagent_group_head(group: &TranscriptSubagentGroup, width: usize, now_ms: f64) -> String {
    let marker = if group.expanded {
        TOOL_GROUP_EXPANDED_MARKER
    } else {
        TOOL_MARKER
    };
    let prefix = format!("{RESPONSE_INDENT}{marker} ");
    let counts = group_counts(group);
    let elapsed = if let Some(d) = group.duration_ms {
        Some(format_duration(d))
    } else if group.started_at > 0.0 {
        Some(format_duration((now_ms - group.started_at).max(0.0)))
    } else {
        None
    };
    let tokens = if group.duration_ms.is_some() {
        group
            .total_tokens
            .map(|t| format!(" · ⇣{}", format_compact_tokens(t)))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let full = match &elapsed {
        None => format!("  {counts}"),
        Some(e) => format!("  {counts} ({e}{tokens})"),
    };
    let brief = format!("  {counts}");
    let available = width.saturating_sub(display_width(&prefix));
    let rest = if display_width(&full) <= available {
        full
    } else if display_width(&brief) <= available {
        brief
    } else {
        String::new()
    };
    let label = truncate_to_width(
        SUBAGENT_GROUP_LABEL,
        available.saturating_sub(display_width(&rest)),
    );
    let padding =
        " ".repeat(available.saturating_sub(display_width(&label) + display_width(&rest)));
    format!(
        "{prefix}{SUBAGENT_HEAD_COLOR}{label}{RESET}{SUBAGENT_COUNT_COLOR}{rest}{RESET}{padding}"
    )
}

fn group_counts(group: &TranscriptSubagentGroup) -> String {
    let mut counts = Counts::default();
    for member in &group.members {
        match member.run.status {
            SubagentStatus::Running => counts.running += 1,
            SubagentStatus::Done => counts.done += 1,
            SubagentStatus::Failed => counts.failed += 1,
        }
    }
    count_segments(counts)
}

fn subagent_member_lines(member: &SubagentMember, width: usize, position: usize) -> Vec<String> {
    let indent = SUBAGENT_ITEM_INDENT;
    let label = subagent_label(position);
    let full_metric = subagent_metric(member.run.steps, member.run.duration_ms);
    let available = width.saturating_sub(display_width(indent) + 2 + display_width(&label) + 2);
    let metric_width = display_width(&full_metric);
    let summary_budget = SUBAGENT_TASK_WIDTH.min(available.saturating_sub(metric_width + 2));
    let summary = truncate_to_width(&sanitize_for_display(&member.run.task), summary_budget);
    let metric = if display_width(&summary) + metric_width + 2 <= available {
        full_metric
    } else {
        String::new()
    };
    let gap = available.saturating_sub(display_width(&summary) + display_width(&metric));

    match member.run.status {
        SubagentStatus::Running => {
            vec![format!(
                "{indent}{SUBAGENT_RUNNING_COLOR}{SUBAGENT_BOLD}◐ {label}  {summary}{RESET}"
            )]
        }
        SubagentStatus::Failed => {
            let failed_head = format!("{indent}{SUBAGENT_FAILED_COLOR}× {label}  {summary}{RESET}");
            if member.run.expanded {
                let mut out = vec![failed_head];
                out.extend(subagent_failure_band(&member.run.failure, width));
                out
            } else {
                vec![format!("{failed_head}{}{metric}", " ".repeat(gap))]
            }
        }
        SubagentStatus::Done => {
            let head = format!(
                "{indent}{SUBAGENT_RUNNING_COLOR}● {RESET}{SUBAGENT_RUNNING_COLOR}{SUBAGENT_BOLD}{label}{RESET}  {SUBAGENT_TEXT_COLOR}{summary}{RESET}"
            );
            vec![format!("{head}{}{metric}", " ".repeat(gap))]
        }
    }
}
fn subagent_failure_band(failure: &Option<String>, width: usize) -> Vec<String> {
    let band_start = display_width(SUBAGENT_ITEM_INDENT) + DETAIL_BAND_LEFT;
    let text = failure.as_deref().unwrap_or(TRANSCRIPT::UNKNOWN_FAILURE);
    let rows: Vec<&str> = text.split('\n').collect();
    let visible: Vec<&str> = rows.iter().take(DETAIL_BAND_MAX_LINES).copied().collect();
    let hidden = rows.len().saturating_sub(visible.len());
    let mut out = vec![band_blank_line(width, band_start)];
    for line in &visible {
        out.extend(banded_wrapped_lines(
            &sanitize_line(line),
            width,
            SUBAGENT_FAILED_COLOR,
            band_start,
            DETAIL_RIGHT_PADDING,
        ));
    }
    if hidden != 0 {
        out.extend(banded_wrapped_lines(
            &hidden_lines(hidden, None),
            width,
            crate::term::theme::TEXT_SUBTLE,
            band_start,
            DETAIL_RIGHT_PADDING,
        ));
    }
    out.push(band_blank_line(width, band_start));
    out
}
