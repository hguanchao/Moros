//! 审批卡，逐行对应 `app/panel/approval-panel.ts`。

use crate::render::copy::{
    APPROVAL_ALWAYS_SHORT, APPROVAL_DENY, APPROVAL_DENY_SHORT, APPROVAL_PROCEED,
    APPROVAL_PROCEED_SHORT, PANEL_DETAILS, PANEL_NO_ARGUMENTS, PANEL_PERMISSION_REQUIRED,
    always_allow_scope, risk_label,
};
use crate::render::describe::{display_tool_name, sanitize_line};
use crate::term::text::{
    character_width, display_width, fit_to_width, graphemes, sanitize_for_display,
    truncate_to_width,
};
use crate::term::theme::{
    ACCENT, BORDER, ERROR, PATH, RESET, SUCCESS, SURFACE, TEXT_PRIMARY, TEXT_SECONDARY,
    TEXT_SUBTLE, WARNING,
};

pub const APPROVAL_PANEL_BASE_HEIGHT: usize = 6;
const APPROVAL_MIN_MAIN_ROWS: usize = 3;
const ACTION_MARKER: &str = "› ";
const CARD_INDENT: &str = "    ";
const BOLD: &str = "\x1b[1m";
const BOLD_OFF_STR: &str = "\x1b[22m";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPromptData {
    pub tool: String,
    pub risk: String,
    pub detail: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub preview_label: Option<String>,
    #[serde(default)]
    pub save_short: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalAnswer {
    Once,
    Always,
    Deny,
}

pub fn approval_preview_lines(prompt: &ApprovalPromptData, width: usize) -> Vec<String> {
    let Some(preview) = &prompt.preview else {
        return Vec::new();
    };
    let columns = width.max(1);
    let body_width = columns.saturating_sub(CARD_INDENT.len()).max(1);
    let normalized = preview
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let text = sanitize_for_display(&normalized);
    if text.trim().is_empty() {
        return Vec::new();
    }

    let mut lines = vec![format!(
        "{}{}",
        CARD_INDENT,
        fit_to_width(
            prompt.preview_label.as_deref().unwrap_or(PANEL_DETAILS),
            body_width
        )
    )];
    for raw in text.split('\n') {
        if raw.is_empty() {
            lines.push(String::new());
        } else if display_width(raw) <= body_width {
            lines.push(format!("{CARD_INDENT}{raw}"));
        } else {
            for chunk in wrap_preview_line(raw, body_width) {
                lines.push(format!("{CARD_INDENT}{chunk}"));
            }
        }
    }
    lines
}

pub fn approval_panel_height(
    prompt: &ApprovalPromptData,
    expanded: bool,
    width: usize,
    rows: usize,
) -> usize {
    if !expanded {
        return APPROVAL_PANEL_BASE_HEIGHT;
    }
    let preview = approval_preview_lines(prompt, width).len();
    if preview == 0 {
        return APPROVAL_PANEL_BASE_HEIGHT;
    }
    let max_height =
        APPROVAL_PANEL_BASE_HEIGHT.max(rows.max(1).saturating_sub(APPROVAL_MIN_MAIN_ROWS));
    let capacity = max_height.saturating_sub(APPROVAL_PANEL_BASE_HEIGHT);
    APPROVAL_PANEL_BASE_HEIGHT + preview.min(capacity)
}

pub fn approval_preview_scroll_limit(
    prompt: &ApprovalPromptData,
    expanded: bool,
    width: usize,
    rows: usize,
) -> usize {
    let total = approval_preview_lines(prompt, width).len();
    let visible = approval_panel_height(prompt, expanded, width, rows)
        .saturating_sub(APPROVAL_PANEL_BASE_HEIGHT);
    total.saturating_sub(visible)
}

pub fn render_approval_panel(
    width: usize,
    rows: usize,
    prompt: &ApprovalPromptData,
    selected: ApprovalAnswer,
    expanded: bool,
    scroll_top: usize,
) -> Vec<String> {
    let columns = width.max(1);
    let height = approval_panel_height(prompt, expanded, columns, rows);
    let (tool_text, argument) = detail_lines(columns, prompt);
    let actions = action_row(columns, prompt, selected);

    let mut lines = vec![
        title_border(columns),
        tool_line(columns, prompt, &tool_text),
        argument_line(columns, prompt, &argument),
    ];
    let capacity = height.saturating_sub(APPROVAL_PANEL_BASE_HEIGHT);
    if capacity > 0 {
        let preview = approval_preview_lines(prompt, columns);
        let top = scroll_top.min(preview.len().saturating_sub(capacity));
        for index in 0..capacity {
            lines.push(preview_line(
                columns,
                preview.get(top + index).map(String::as_str),
            ));
        }
    }
    lines.push(styled_content("", 0, columns));
    lines.push(styled_content(
        &format!("  {}", actions.0),
        2 + actions.1,
        columns,
    ));
    lines.push(bottom_border(columns));
    lines
}

fn title_border(width: usize) -> String {
    let label = format!(" {PANEL_PERMISSION_REQUIRED} ");
    let label_width = display_width(&label);
    if label_width >= width {
        return format!("{BORDER}{}{RESET}", "─".repeat(width));
    }
    let left = (width - label_width) / 2;
    let right = width - label_width - left;
    format!(
        "{BORDER}{}{WARNING}{label}{BORDER}{}{RESET}",
        "─".repeat(left),
        "─".repeat(right)
    )
}

fn bottom_border(width: usize) -> String {
    format!("{BORDER}{}{RESET}", "─".repeat(width))
}

fn styled_content(styled: &str, plain_width: usize, width: usize) -> String {
    let padding = " ".repeat(width.saturating_sub(plain_width));
    let body = styled.replace(RESET, &format!("{RESET}{SURFACE}"));
    format!("{SURFACE}{body}{padding}{RESET}")
}

struct Argument {
    key: Option<String>,
    value: String,
}

fn approval_argument(prompt: &ApprovalPromptData) -> Argument {
    let raw = compact(prompt.summary.as_deref().unwrap_or(&prompt.detail));
    let duplicate = format!("{} · ", sanitize_line(&prompt.tool).to_lowercase());
    let body = if raw.to_lowercase().starts_with(&duplicate) {
        raw.chars()
            .skip(duplicate.chars().count())
            .collect::<String>()
            .trim()
            .to_owned()
    } else {
        raw.trim().to_owned()
    };

    if body.starts_with('{')
        && body.ends_with('}')
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&body)
        && let Some(map) = parsed.as_object()
        && let Some((key, value)) = map.iter().next()
    {
        let val_text = match value.as_str() {
            Some(s) => sanitize_line(s),
            None => serde_json::to_string(value).unwrap_or_default(),
        };
        return Argument {
            key: Some(sanitize_line(key)),
            value: val_text,
        };
    }
    Argument {
        key: None,
        value: if body.is_empty() {
            PANEL_NO_ARGUMENTS.to_owned()
        } else {
            body
        },
    }
}

fn tool_line(width: usize, prompt: &ApprovalPromptData, detail_tool: &str) -> String {
    let text = format!("{CARD_INDENT}{detail_tool}");
    let plain = display_width(&text);
    let badge = risk_label(&prompt.risk);
    let Some(badge_text) = badge else {
        return styled_content(&format!("{ACCENT}{text}{RESET}"), plain, width);
    };
    let badge_color = if prompt.risk == "high" {
        ERROR
    } else {
        WARNING
    };
    let gap = width as isize
        - plain as isize
        - display_width(badge_text) as isize
        - CARD_INDENT.len() as isize;
    if gap < 2 {
        return styled_content(&format!("{ACCENT}{text}{RESET}"), plain, width);
    }
    let styled = format!(
        "{ACCENT}{text}{RESET}{}{badge_color}{badge_text}{RESET}",
        " ".repeat(gap as usize)
    );
    styled_content(&styled, width - CARD_INDENT.len(), width)
}

fn argument_line(width: usize, prompt: &ApprovalPromptData, argument: &Argument) -> String {
    let prefix = format!(
        "{CARD_INDENT}{}",
        argument
            .key
            .as_deref()
            .map(|k| format!("{k}  "))
            .unwrap_or_default()
    );
    let limit = width.saturating_sub(display_width(&prefix)).max(1);
    let shown = truncate_to_width(&argument.value, limit);
    let detail_color = if prompt.tool == "edit" || prompt.tool == "write" {
        PATH
    } else {
        TEXT_PRIMARY
    };
    let styled = format!("{TEXT_SUBTLE}{prefix}{RESET}{detail_color}{shown}{RESET}");
    styled_content(
        &styled,
        display_width(&prefix) + display_width(&shown),
        width,
    )
}

fn detail_lines(width: usize, prompt: &ApprovalPromptData) -> (String, Argument) {
    let max_tool = (width / 3).max(1);
    let tool = fit_to_width(&sanitize_line(&display_tool_name(&prompt.tool)), max_tool);
    (tool, approval_argument(prompt))
}

fn preview_line(width: usize, line: Option<&str>) -> String {
    let Some(line) = line else {
        return styled_content("", 0, width);
    };
    let head = line.trim_start();
    let color = if head.starts_with("+ ") {
        SUCCESS
    } else if head.starts_with("- ") {
        ERROR
    } else if head.starts_with("@@") {
        TEXT_SUBTLE
    } else {
        TEXT_SECONDARY
    };
    styled_content(&format!("{color}{line}{RESET}"), display_width(line), width)
}

fn wrap_preview_line(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0usize;
    for g in graphemes(text) {
        let w = character_width(g);
        if used + w > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        line.push_str(g);
        used += w;
    }
    lines.push(line);
    lines
}

struct OptionItem {
    action: ApprovalAnswer,
    label: String,
}

fn action_row(
    width: usize,
    prompt: &ApprovalPromptData,
    selected: ApprovalAnswer,
) -> (String, usize) {
    let options = layout_actions(width, prompt);
    let plain = options
        .iter()
        .map(|o| o.label.as_str())
        .collect::<Vec<_>>()
        .join("   ");
    let bare = options.iter().all(|o| !o.label.starts_with(ACTION_MARKER));
    let slot = if bare { "" } else { "  " };
    let styled = options
        .iter()
        .map(|option| {
            if option.action != selected {
                let label = option
                    .label
                    .strip_prefix(ACTION_MARKER)
                    .unwrap_or(&option.label);
                format!("{slot}{label}")
            } else {
                let color = if option.action == ApprovalAnswer::Deny {
                    ERROR
                } else {
                    ACCENT
                };
                format!("{BOLD}{color}{}{BOLD_OFF_STR}{TEXT_PRIMARY}", option.label)
            }
        })
        .collect::<Vec<_>>()
        .join("   ");
    (styled, display_width(&plain))
}

pub fn approval_action_at(
    width: usize,
    prompt: &ApprovalPromptData,
    column: usize,
) -> Option<ApprovalAnswer> {
    let options = layout_actions(width.max(1), prompt);
    let bare = options.iter().all(|o| !o.label.starts_with(ACTION_MARKER));
    let mut start = if bare { 0 } else { 2 };
    for option in &options {
        let end = start + display_width(&option.label);
        if column >= start && column < end {
            return Some(option.action);
        }
        start = end + 3;
    }
    None
}

fn always_text(prompt: &ApprovalPromptData) -> Option<String> {
    let raw = prompt.save_short.as_deref()?;
    let short = sanitize_line(raw).trim().to_owned();
    if short.is_empty() {
        None
    } else {
        Some(always_allow_scope(&short))
    }
}

fn layout_actions(width: usize, prompt: &ApprovalPromptData) -> Vec<OptionItem> {
    let available = width as isize - 2;
    let once = OptionItem {
        action: ApprovalAnswer::Once,
        label: format!("{ACTION_MARKER}[y] {APPROVAL_PROCEED}"),
    };
    let deny = OptionItem {
        action: ApprovalAnswer::Deny,
        label: format!("{ACTION_MARKER}[n] {APPROVAL_DENY}"),
    };
    let row_width = |options: &[OptionItem]| -> usize {
        display_width(
            &options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>()
                .join("   "),
        )
    };

    let Some(remember) = always_text(prompt) else {
        let full = vec![once, deny];
        return if row_width(&full) as isize <= available {
            full
        } else {
            vec![
                OptionItem {
                    action: ApprovalAnswer::Once,
                    label: format!("{ACTION_MARKER}[y] {APPROVAL_PROCEED_SHORT}"),
                },
                OptionItem {
                    action: ApprovalAnswer::Deny,
                    label: format!("{ACTION_MARKER}[n] {APPROVAL_DENY_SHORT}"),
                },
            ]
        };
    };

    let full = vec![
        once,
        OptionItem {
            action: ApprovalAnswer::Always,
            label: format!("{ACTION_MARKER}[a] {remember}"),
        },
        OptionItem {
            action: ApprovalAnswer::Deny,
            label: format!("{ACTION_MARKER}[n] {APPROVAL_DENY}"),
        },
    ];
    if row_width(&full) as isize <= available {
        return full;
    }

    let compact = vec![
        OptionItem {
            action: ApprovalAnswer::Once,
            label: format!("{ACTION_MARKER}[y] {APPROVAL_PROCEED_SHORT}"),
        },
        OptionItem {
            action: ApprovalAnswer::Always,
            label: format!("{ACTION_MARKER}[a] {APPROVAL_ALWAYS_SHORT}"),
        },
        OptionItem {
            action: ApprovalAnswer::Deny,
            label: format!("{ACTION_MARKER}[n] {APPROVAL_DENY_SHORT}"),
        },
    ];
    if row_width(&compact) as isize <= available {
        return compact;
    }

    vec![
        OptionItem {
            action: ApprovalAnswer::Once,
            label: "[y]".to_owned(),
        },
        OptionItem {
            action: ApprovalAnswer::Always,
            label: "[a]".to_owned(),
        },
        OptionItem {
            action: ApprovalAnswer::Deny,
            label: "[n]".to_owned(),
        },
    ]
}

fn compact(detail: &str) -> String {
    let clean = sanitize_line(detail);
    let mut out = String::with_capacity(clean.len());
    let mut in_ws = false;
    for ch in clean.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        PANEL_NO_ARGUMENTS.to_owned()
    } else {
        trimmed.to_owned()
    }
}
