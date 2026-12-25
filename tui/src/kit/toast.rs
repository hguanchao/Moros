//! Toast 组件，对应 `kit/toast.ts`。

use crate::term::text::{display_width, fit_to_width};
use crate::term::theme::{ACCENT, ERROR, RESET, SUCCESS, WARNING};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTone {
    Info,
    Success,
    Warning,
    Error,
}

pub fn toast_text(text: &str, tone: ToastTone) -> String {
    let color = match tone {
        ToastTone::Success => SUCCESS,
        ToastTone::Warning => WARNING,
        ToastTone::Error => ERROR,
        ToastTone::Info => ACCENT,
    };
    format!("{color}{text}{RESET}")
}

pub fn toast_line(text: &str, tone: ToastTone, width: usize, align_right: bool) -> String {
    let fitted = fit_to_width(text, width.saturating_sub(2));
    let room = width.saturating_sub(display_width(&fitted));
    let left = if align_right { room } else { 0 };
    format!(
        "{}{}{}",
        " ".repeat(left),
        toast_text(&fitted, tone),
        " ".repeat(room - left)
    )
}
