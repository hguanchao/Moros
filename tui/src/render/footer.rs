//! 页脚渲染，逐行对应 `app/widget/footer.ts`。

use crate::kit::input::{
    InputLineView, input_metrics, input_row_spans, move_input_row as kit_move_input_row,
};
use crate::kit::statusbar::{StatusBarProps, StatusTone as BarTone, status_bar_line};
use crate::render::copy::queue_more;
use crate::render::format::{format_compact_tokens, format_duration};
use crate::render::markers::decorate_input_body;
use crate::term::text::{display_width, graphemes, truncate_to_width};
use crate::term::theme::{
    ACCENT, BORDER, ERROR, PATH, RESET, TEXT_SECONDARY, TEXT_SUBTLE, WARNING,
};

pub const QUEUE_MAX_VISIBLE: usize = 3;
pub const QUEUE_PREFIX: &str = " ↳ ";
const INFO_RIGHT_MARGIN: usize = 2;
const BADGE_INNER_GAP: usize = 2;
const BADGE_GAP: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeTone {
    Warning,
    Error,
    Notice,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub symbol: String,
    pub text: String,
    #[serde(default)]
    pub phase_ms: Option<f64>,
    #[serde(default)]
    pub elapsed_ms: Option<f64>,
    #[serde(default)]
    pub tokens: Option<f64>,
    #[serde(default)]
    pub token_label: Option<String>,
    #[serde(default)]
    pub sweep: Option<f64>,
    #[serde(default)]
    pub tone: Option<RuntimeTone>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FooterInfo {
    pub project: String,
    #[serde(default)]
    pub branch: Option<String>,
    pub model: String,
    pub effort: String,
    pub context_used: f64,
    #[serde(default)]
    pub context_window: Option<f64>,
    pub cache_hit_rate: f64,
    #[serde(default)]
    pub approval: Option<String>,
    #[serde(default)]
    pub plan_mode: bool,
    #[serde(default)]
    pub spec: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FooterLayout {
    #[serde(default)]
    pub leading_gap: Option<bool>,
    #[serde(default)]
    pub show_status: Option<bool>,
    #[serde(default)]
    pub cursor: Option<usize>,
    #[serde(default)]
    pub command_length: usize,
    #[serde(default)]
    pub queued: Vec<String>,
}

pub fn queue_height(count: usize) -> usize {
    if count == 0 {
        0
    } else {
        count.min(QUEUE_MAX_VISIBLE) + usize::from(count > QUEUE_MAX_VISIBLE)
    }
}

pub fn move_input_row(input: &str, cursor: usize, delta: isize, width: usize) -> Option<usize> {
    kit_move_input_row(input, cursor, delta, width)
}

pub fn input_view_lines(
    input: &str,
    width: usize,
    cursor: usize,
    command_length: usize,
) -> Vec<InputLineView> {
    input_metrics(input, cursor, width, command_length, None).lines
}

pub fn input_row_spans_of(input: &str, width: usize) -> Vec<crate::kit::input::InputRowSpan> {
    input_row_spans(input, width)
}

pub fn render_footer(
    width: usize,
    input: &str,
    focused: bool,
    status: Option<&RuntimeStatus>,
    info: Option<&FooterInfo>,
    layout: &FooterLayout,
) -> Vec<String> {
    let columns = width;
    let cursor = layout.cursor.unwrap_or_else(|| input.chars().count());
    let view = input_metrics(input, cursor, columns, layout.command_length, None);
    let mut lines = Vec::new();
    let frame = frame_color(focused, info.and_then(|i| i.approval.as_deref()));
    if layout.leading_gap != Some(false) {
        lines.push(String::new());
    }
    if layout.show_status != Some(false) {
        lines.push(status_line(columns, status));
        lines.extend(queue_lines(columns, &layout.queued));
    }
    lines.push(colored(&"─".repeat(columns), frame));
    for line in &view.lines {
        lines.push(format!(
            "{}{}",
            colored(&line.prefix, frame),
            command_text(line, frame)
        ));
    }
    lines.push(colored(&"─".repeat(columns), frame));
    lines.push(info_line(columns, info));
    lines
}

fn queue_lines(width: usize, queued: &[String]) -> Vec<String> {
    if queued.is_empty() {
        return Vec::new();
    }
    let prefix_width = display_width(QUEUE_PREFIX);
    let text_width = width.saturating_sub(prefix_width + 1).max(1);
    let mut lines: Vec<String> = queued
        .iter()
        .take(QUEUE_MAX_VISIBLE)
        .map(|text| {
            format!(
                "{TEXT_SUBTLE}{QUEUE_PREFIX}{}{RESET}",
                truncate_to_width(&one_line(text), text_width)
            )
        })
        .collect();
    let hidden = queued.len().saturating_sub(QUEUE_MAX_VISIBLE);
    if hidden > 0 {
        lines.push(format!(
            "{TEXT_SUBTLE}{}{}{RESET}",
            " ".repeat(prefix_width),
            queue_more(hidden)
        ));
    }
    lines
}

fn one_line(text: &str) -> String {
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

fn command_text(line: &InputLineView, color: &str) -> String {
    let end = line.command_end;
    if end == 0 {
        return decorated(&line.text);
    }
    let chars = graphemes(&line.text);
    if end >= chars.len() {
        return format!("{color}{}{RESET}", line.text);
    }
    let head = chars[..end].join("");
    let rest = chars[end..].join("");
    format!("{color}{head}{RESET}{}", decorated(&rest))
}

fn decorated(text: &str) -> String {
    decorate_input_body(text)
}

fn info_line(width: usize, info: Option<&FooterInfo>) -> String {
    let Some(info) = info else {
        return String::new();
    };
    let mut owned: Vec<(String, &str)> = Vec::new();
    if info.plan_mode {
        owned.push(("PLAN".to_owned(), PATH));
    }
    if info.spec.is_some() {
        owned.push(("SPEC".to_owned(), PATH));
    }
    if let Some(approval) = &info.approval {
        let color = match approval.as_str() {
            "auto" => WARNING,
            "yolo" => ERROR,
            _ => ACCENT,
        };
        owned.push((approval.to_uppercase(), color));
    }

    let mut shown = owned.clone();
    let mut badge_width = badges_width(&shown);
    if badge_width > 0
        && (width as isize - INFO_RIGHT_MARGIN as isize - badge_width as isize) < 1
        && shown.len() > 1
    {
        shown.retain(|(text, _)| text == "PLAN" || text == "SPEC");
        badge_width = badges_width(&shown);
    }
    let mut show_badges = !shown.is_empty()
        && (width as isize - INFO_RIGHT_MARGIN as isize - badge_width as isize) >= 1;
    if !show_badges {
        shown.clear();
        badge_width = 0;
        show_badges = false;
    }
    let badge_column =
        (width as isize - INFO_RIGHT_MARGIN as isize - badge_width as isize).max(0) as usize;
    let available = width.saturating_sub(
        INFO_RIGHT_MARGIN
            + if show_badges {
                badge_width + BADGE_GAP
            } else {
                0
            },
    );

    let location = match &info.branch {
        None => format!("📁 {}", info.project),
        Some(branch) => format!("📁 {} · 🌿 {branch}", info.project),
    };
    let model = format!("🤖 {} · 🧠 {}", info.model, info.effort);
    let context = format!(
        "📊 {}",
        format_context(info.context_used, info.context_window)
    );
    let cache = format!("⚡ {}%", js_round(info.cache_hit_rate * 100.0) as i64);

    let mut text = String::new();
    let groups: [&[&str]; 4] = [
        &[
            location.as_str(),
            model.as_str(),
            context.as_str(),
            cache.as_str(),
        ],
        &[model.as_str(), context.as_str(), cache.as_str()],
        &[context.as_str(), cache.as_str()],
        &[context.as_str()],
    ];
    for group in groups {
        let candidate = group.join(" | ");
        if display_width(&candidate) <= available {
            text = candidate;
            break;
        }
    }
    if text.is_empty() && available > 0 {
        text = truncate_to_width(&context, available).trim_end().to_owned();
    }

    let body = if text.is_empty() {
        String::new()
    } else {
        format!("{TEXT_SECONDARY}{text}{RESET}")
    };
    if !show_badges {
        return body;
    }
    let gap = badge_column.saturating_sub(display_width(&text)).max(1);
    let styled = shown
        .iter()
        .map(|(t, c)| format!("{c}{t}{RESET}"))
        .collect::<Vec<_>>()
        .join(&" ".repeat(BADGE_INNER_GAP));
    format!("{body}{}{styled}", " ".repeat(gap))
}

fn badges_width(badges: &[(String, &str)]) -> usize {
    badges.iter().map(|(t, _)| display_width(t)).sum::<usize>()
        + if badges.is_empty() {
            0
        } else {
            (badges.len() - 1) * BADGE_INNER_GAP
        }
}

fn format_context(used: f64, total: Option<f64>) -> String {
    let current = format_compact_tokens(used);
    match total {
        None => current,
        Some(t) => format!("{current} / {}", format_compact_tokens(t)),
    }
}

fn status_line(width: usize, status: Option<&RuntimeStatus>) -> String {
    let Some(status) = status else {
        return String::new();
    };
    let tokens = match &status.token_label {
        Some(label) => Some(label.clone()),
        None => status
            .tokens
            .map(|t| format!("⇣{}", format_compact_tokens(t))),
    };
    let tone = match status.tone {
        None => None,
        Some(RuntimeTone::Warning) => Some(BarTone::Warning),
        Some(RuntimeTone::Error) => Some(BarTone::Error),
        Some(RuntimeTone::Notice) => Some(BarTone::Notice),
    };
    let props = StatusBarProps {
        symbol: status.symbol.clone(),
        text: status.text.clone(),
        phase: status.phase_ms.map(format_duration),
        elapsed: status.elapsed_ms.map(format_duration),
        tokens,
        tone,
        sweep: status.sweep,
    };
    status_bar_line(&props, width)
}

fn colored(text: &str, color: &str) -> String {
    format!("{color}{text}{RESET}")
}

fn frame_color(focused: bool, approval: Option<&str>) -> &'static str {
    if !focused {
        return BORDER;
    }
    match approval {
        Some("auto") => WARNING,
        Some("yolo") => ERROR,
        _ => ACCENT,
    }
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}
