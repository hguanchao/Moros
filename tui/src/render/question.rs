//! 问卷面板（ask_user），逐行对应 `app/panel/question-panel.ts`。

use crate::render::copy::{
    QUESTION_HINT_DECLINE, QUESTION_HINT_EDIT, QUESTION_HINT_MOVE, QUESTION_HINT_NEXT,
    QUESTION_HINT_SELECT_FIRST, QUESTION_HINT_SKIP, QUESTION_HINT_SUBMIT, QUESTION_HINT_TOGGLE,
    QUESTION_OTHER, QUESTION_OTHER_PLACEHOLDER, QUESTION_TITLE,
};
use crate::render::describe::sanitize_line;
use crate::term::text::{
    character_width, display_width, graphemes, sanitize_for_display, truncate_to_width,
};
use crate::term::theme::{
    ACCENT, BORDER, RESET, SURFACE, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_SUBTLE,
};

const BOLD: &str = "\x1b[1m";
const BOLD_OFF_STR: &str = "\x1b[22m";
const QUESTION_MAX_LINES: usize = 4;
const EDIT_CURSOR: &str = "▏";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuestionItem {
    pub header: String,
    pub question: String,
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multiple: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuestionRequestData {
    pub questions: Vec<QuestionItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuestionDraft {
    pub selected: Vec<String>,
    pub custom: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionPromptState {
    pub id: String,
    pub request: QuestionRequestData,
    pub index: usize,
    pub selection: usize,
    pub editing: bool,
    pub drafts: Vec<QuestionDraft>,
}

pub fn question_panel_height(width: usize, state: &QuestionPromptState) -> usize {
    render_question_panel(width, state).len()
}

pub fn render_question_panel(width: usize, state: &QuestionPromptState) -> Vec<String> {
    let columns = width.max(1);
    let total = state.request.questions.len();
    let Some(item) = state.request.questions.get(state.index) else {
        return vec![
            title_border(columns, state.index + 1, total, ""),
            bottom_border(columns),
        ];
    };
    let default_draft = QuestionDraft::default();
    let draft = state.drafts.get(state.index).unwrap_or(&default_draft);
    let mut lines = vec![title_border(
        columns,
        state.index + 1,
        total,
        &sanitize_line(&item.header),
    )];

    let body_width = columns.saturating_sub(4).max(1);
    let normalized = collapse_ws(&item.question);
    let question_text = wrap_chars(&sanitize_for_display(&normalized), body_width);
    for line in question_text.iter().take(QUESTION_MAX_LINES) {
        lines.push(styled_content(
            &format!("{TEXT_PRIMARY}  {line}{RESET}"),
            2 + display_width(line),
            columns,
        ));
    }
    lines.push(styled_content("", 0, columns));

    for (index, option) in item.options.iter().enumerate() {
        let checked = draft.selected.contains(&option.label);
        lines.push(option_row(
            columns,
            &option.label,
            option.description.as_deref(),
            index,
            checked,
            state.selection == index,
        ));
    }
    let other_checked = !draft.custom.trim().is_empty();
    lines.push(other_row(
        columns,
        item.options.len(),
        &draft.custom,
        other_checked,
        state.selection == item.options.len(),
        state.editing,
    ));

    lines.push(styled_content("", 0, columns));
    let hint = truncate_to_width(&hint_text(state, total), columns.saturating_sub(2).max(1));
    lines.push(styled_content(
        &format!("{TEXT_SUBTLE}  {hint}{RESET}"),
        2 + display_width(&hint),
        columns,
    ));
    lines.push(bottom_border(columns));
    lines
}

fn option_row(
    width: usize,
    label: &str,
    description: Option<&str>,
    index: usize,
    checked: bool,
    cursor: bool,
) -> String {
    let slot = if cursor { "› " } else { "  " };
    let box_str = if checked { "[x]" } else { "[ ]" };
    let safe_label = sanitize_line(label);
    let safe_desc = description
        .map(sanitize_line)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let suffix = if safe_desc.is_empty() {
        String::new()
    } else {
        format!("  — {safe_desc}")
    };
    let plain = format!("  {slot}{box_str} {}. {safe_label}{suffix}", index + 1);
    let clipped = truncate_to_width(&plain, width.max(1));
    let color = if cursor {
        format!("{BOLD}{ACCENT}")
    } else if checked {
        TEXT_PRIMARY.to_owned()
    } else {
        TEXT_SECONDARY.to_owned()
    };
    let styled = format!(
        "{color}{clipped}{}{RESET}",
        if cursor { BOLD_OFF_STR } else { "" }
    );
    styled_content(&styled, display_width(&clipped), width)
}

fn other_row(
    width: usize,
    option_count: usize,
    custom: &str,
    checked: bool,
    cursor: bool,
    editing: bool,
) -> String {
    let slot = if cursor { "› " } else { "  " };
    let box_str = if checked { "[x]" } else { "[ ]" };
    let safe_custom = sanitize_line(custom);
    let value = if editing {
        format!("{safe_custom}{EDIT_CURSOR}")
    } else if !safe_custom.is_empty() {
        safe_custom
    } else {
        QUESTION_OTHER_PLACEHOLDER.to_owned()
    };
    let plain = format!(
        "  {slot}{box_str} {}. {QUESTION_OTHER}: {value}",
        option_count + 1
    );
    let clipped = truncate_to_width(&plain, width.max(1));
    let color = if cursor {
        format!("{BOLD}{ACCENT}")
    } else if checked {
        TEXT_PRIMARY.to_owned()
    } else {
        TEXT_SECONDARY.to_owned()
    };
    let styled = format!(
        "{color}{clipped}{}{RESET}",
        if cursor { BOLD_OFF_STR } else { "" }
    );
    styled_content(&styled, display_width(&clipped), width)
}

fn hint_text(state: &QuestionPromptState, total: usize) -> String {
    if state.editing {
        return format!("{QUESTION_HINT_EDIT}  ·  Esc cancel edit");
    }
    let last = state.index >= total.saturating_sub(1);
    let answered = state
        .drafts
        .iter()
        .any(|d| !d.selected.is_empty() || !d.custom.trim().is_empty());
    let mut parts = vec![QUESTION_HINT_MOVE, QUESTION_HINT_TOGGLE];
    if !last {
        parts.push(QUESTION_HINT_NEXT);
    } else if answered {
        parts.push(QUESTION_HINT_SUBMIT);
    } else {
        parts.push(QUESTION_HINT_SELECT_FIRST);
    }
    if !last && total > 1 {
        parts.push(QUESTION_HINT_SKIP);
    }
    parts.push(QUESTION_HINT_DECLINE);
    parts.join("  ·  ")
}

fn title_border(width: usize, index: usize, total: usize, header: &str) -> String {
    let base = format!("{QUESTION_TITLE} {index}/{total}");
    let label = if !header.is_empty() {
        format!(" {base} · {header} ")
    } else {
        format!(" {base} ")
    };
    let label_width = display_width(&label);
    if label_width >= width {
        return format!("{BORDER}{}{RESET}", "─".repeat(width));
    }
    let left = (width - label_width) / 2;
    let right = width - label_width - left;
    format!(
        "{BORDER}{}{ACCENT}{label}{BORDER}{}{RESET}",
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

fn wrap_chars(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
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
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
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
    out.trim().to_owned()
}
