//! 状态行组件，对应 `kit/statusbar.ts`。

use crate::kit::sweep::swept;
use crate::term::text::{display_width, graphemes, truncate_to_width};
use crate::term::theme::{
    ACCENT, ACCENT_DIM, ERROR, RESET, SWEEP_HIGHLIGHT, TEXT_SECONDARY, TEXT_SUBTLE, WARNING,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Running,
    Warning,
    Error,
    Notice,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatusBarProps {
    pub symbol: String,
    pub text: String,
    pub phase: Option<String>,
    pub elapsed: Option<String>,
    pub tokens: Option<String>,
    pub tone: Option<StatusTone>,
    pub sweep: Option<f64>,
}

pub fn status_bar_line(props: &StatusBarProps, width: usize) -> String {
    let columns = width;
    let status_width = columns.saturating_sub(2);
    let activity = format!(" {} {}", props.symbol, props.text);
    let left = match &props.phase {
        Some(phase) if !phase.is_empty() => format!("{activity}  {phase}"),
        _ => activity.clone(),
    };
    let right_parts: Vec<&str> = [&props.elapsed, &props.tokens]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .filter(|part| !part.is_empty())
        .collect();
    let right = right_parts.join("  ");

    let line = if right.is_empty() {
        truncate_to_width(&left, status_width)
    } else if display_width(&left) + display_width(&right) + 2 <= status_width {
        let pad = status_width - display_width(&left) - display_width(&right);
        format!("{left}{}{right}", " ".repeat(pad))
    } else {
        truncate_to_width(&format!("{left}  {right}"), status_width)
    };

    let line_width = display_width(&line);
    let activity_width = display_width(&activity).min(line_width);
    let head = cut_by_width(&line, activity_width);
    let rest = &line[head.len()..];
    let tone_color = match props.tone {
        Some(StatusTone::Error) => ERROR,
        Some(StatusTone::Warning) => WARNING,
        _ => TEXT_SECONDARY,
    };
    let head_text = match props.tone {
        Some(tone) if tone != StatusTone::Running => format!("{tone_color}{head}{RESET}"),
        _ => match props.sweep {
            None => format!("{ACCENT}{head}{RESET}"),
            Some(phase) => swept(&head, phase, ACCENT_DIM, SWEEP_HIGHLIGHT, 6.0),
        },
    };
    let body = if !rest.is_empty() {
        format!("{TEXT_SUBTLE}{rest}{RESET}")
    } else {
        String::new()
    };
    format!(
        "{head_text}{body}{}",
        " ".repeat(columns.saturating_sub(line_width))
    )
}

fn cut_by_width(text: &str, width: usize) -> String {
    let mut used = 0usize;
    let mut out = String::new();
    for g in graphemes(text) {
        let next = used + display_width(g);
        if next > width {
            break;
        }
        out.push_str(g);
        used = next;
    }
    out
}
