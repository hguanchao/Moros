//! 独立 Turn 状态行：活动、spinner、阶段计时、回合计时、token 与可点击 `[stop]`。

use crate::kit::sweep::swept;
use crate::render::footer::RuntimeTone;
use crate::render::format::{format_compact_tokens, format_duration};
use crate::term::text::{display_width, truncate_to_width};
use crate::term::theme::{
    ACCENT, ACCENT_DIM, ERROR, RESET, SWEEP_HIGHLIGHT, TEXT_SECONDARY, TEXT_SUBTLE, WARNING,
};

/// 小于该宽度时整行不显示（与 footer 高度公式共用）。
pub const TURN_STATUS_MIN_WIDTH: usize = 16;
/// 窄于该宽度时隐藏阶段计时，只保留活动标签与回合耗时。
pub const PHASE_TIMER_MIN_WIDTH: usize = 60;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnStatusView {
    pub symbol: String,
    pub label: String,
    pub phase_ms: Option<f64>,
    pub elapsed_ms: Option<f64>,
    pub tokens: Option<f64>,
    pub queued: usize,
    pub can_stop: bool,
    pub tone: Option<RuntimeTone>,
    pub sweep: Option<f64>,
    pub hovered_stop: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopButtonHit {
    /// 0 基显示列。
    pub col0: usize,
    pub width: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnStatusRender {
    pub line: String,
    pub stop: Option<StopButtonHit>,
}

pub fn render_turn_status(view: &TurnStatusView, width: usize) -> Option<TurnStatusRender> {
    if width < TURN_STATUS_MIN_WIDTH {
        return None;
    }
    let symbol = one_line(&view.symbol);
    let label = one_line(&view.label);
    let prefix = format!(" {symbol} ");
    let prefix_width = display_width(&prefix);
    let stop_text = if view.can_stop { "[stop]" } else { "" };
    let stop_width = display_width(stop_text);
    let tokens_str = view
        .tokens
        .filter(|tokens| *tokens > 0.0)
        .map(|tokens| format!("⇣{}", format_compact_tokens(tokens)))
        .unwrap_or_default();
    let elapsed_str = view
        .elapsed_ms
        .filter(|ms| ms.is_finite() && *ms >= 0.0)
        .map(format_duration)
        .unwrap_or_default();

    // 先保证活动前缀 + 至少 1 列标签与 `[stop]` 放得下；宽度极窄时依次放弃 token、回合计时。
    let mut timer = String::new();
    let mut right_plain = String::new();
    let mut right_width = 0usize;
    for (keep_elapsed, keep_tokens) in [(true, true), (true, false), (false, false)] {
        let mut parts: Vec<String> = Vec::new();
        if keep_elapsed && !elapsed_str.is_empty() {
            parts.push(elapsed_str.clone());
        }
        if keep_tokens && !tokens_str.is_empty() {
            parts.push(tokens_str.clone());
        }
        let timer_candidate = parts.join(" ");
        let candidate = match (timer_candidate.is_empty(), stop_text.is_empty()) {
            (true, true) => String::new(),
            (true, false) => stop_text.to_owned(),
            (false, true) => timer_candidate.clone(),
            (false, false) => format!("{timer_candidate} {stop_text}"),
        };
        let candidate_width = display_width(&candidate);
        let gap = usize::from(!candidate.is_empty());
        if prefix_width + 1 + gap + candidate_width <= width {
            timer = timer_candidate;
            right_plain = candidate;
            right_width = candidate_width;
            break;
        }
    }
    if right_plain.is_empty() && !stop_text.is_empty() {
        right_plain = stop_text.to_owned();
        right_width = stop_width;
    }
    let gap = usize::from(!right_plain.is_empty());
    let left_budget = width.saturating_sub(right_width + gap).max(prefix_width);
    let suffix_budget = left_budget.saturating_sub(prefix_width);
    let phase_hint = if width >= PHASE_TIMER_MIN_WIDTH {
        view.phase_ms
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .map(|ms| format!(" {}", format_duration(ms)))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let queued_hint = if view.queued > 0 {
        format!(" · {} queued, Enter to send now", view.queued)
    } else {
        String::new()
    };

    let label_width = display_width(&label);
    let phase_width = display_width(&phase_hint);
    let queued_width = display_width(&queued_hint);
    let mut chosen_suffix = String::new();
    let mut chosen_label = label.clone();
    let candidates: [(bool, bool); 4] =
        [(true, true), (false, true), (true, false), (false, false)];
    let mut matched = false;
    for (with_phase, with_queue) in candidates {
        if (with_phase && phase_hint.is_empty()) || (with_queue && queued_hint.is_empty()) {
            continue;
        }
        let suffix_width =
            usize::from(with_phase) * phase_width + usize::from(with_queue) * queued_width;
        if label_width + suffix_width <= suffix_budget {
            if with_phase {
                chosen_suffix.push_str(&phase_hint);
            }
            if with_queue {
                chosen_suffix.push_str(&queued_hint);
            }
            matched = true;
            break;
        }
    }
    if !matched {
        let keep_suffix = if !queued_hint.is_empty() && queued_width < suffix_budget {
            queued_hint.clone()
        } else if !phase_hint.is_empty() && phase_width < suffix_budget {
            phase_hint.clone()
        } else {
            String::new()
        };
        let max_label = suffix_budget.saturating_sub(display_width(&keep_suffix));
        chosen_label = truncate_label(&label, max_label);
        chosen_suffix = keep_suffix;
    }

    let head_plain = format!("{prefix}{chosen_label}");
    let head_styled = match view.tone {
        Some(RuntimeTone::Warning) => format!("{WARNING}{head_plain}{RESET}"),
        Some(RuntimeTone::Error) => format!("{ERROR}{head_plain}{RESET}"),
        Some(RuntimeTone::Notice) => format!("{TEXT_SECONDARY}{head_plain}{RESET}"),
        None => match view.sweep {
            Some(phase) => swept(&head_plain, phase, ACCENT_DIM, SWEEP_HIGHLIGHT, 6.0),
            None => format!("{ACCENT}{head_plain}{RESET}"),
        },
    };
    let suffix_styled = if chosen_suffix.is_empty() {
        String::new()
    } else {
        format!("{TEXT_SUBTLE}{chosen_suffix}{RESET}")
    };
    let left_width = display_width(&head_plain) + display_width(&chosen_suffix);
    let pad = width.saturating_sub(left_width + right_width);

    let timer_styled = if timer.is_empty() {
        String::new()
    } else {
        format!("{TEXT_SUBTLE}{timer}{RESET}")
    };
    let stop_styled = if stop_text.is_empty() {
        String::new()
    } else {
        let color = if view.hovered_stop {
            ERROR
        } else {
            TEXT_SUBTLE
        };
        format!("{color}{stop_text}{RESET}")
    };
    let right_styled = match (timer_styled.is_empty(), stop_styled.is_empty()) {
        (true, true) => String::new(),
        (true, false) => stop_styled,
        (false, true) => timer_styled,
        (false, false) => format!("{timer_styled} {stop_styled}"),
    };
    let line = format!(
        "{head_styled}{suffix_styled}{}{right_styled}",
        " ".repeat(pad)
    );
    let stop = (!stop_text.is_empty()).then(|| StopButtonHit {
        col0: width - stop_width,
        width: stop_width,
    });
    Some(TurnStatusRender { line, stop })
}

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_control() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out.trim().to_owned()
}

fn truncate_label(label: &str, max_width: usize) -> String {
    if display_width(label) <= max_width {
        return label.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let head = truncate_to_width(label, max_width.saturating_sub(1));
    let mut out = head.trim_end().to_owned();
    if display_width(&out) < max_width {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::text::strip_ansi;

    fn base() -> TurnStatusView {
        TurnStatusView {
            symbol: "⠋".to_owned(),
            label: "Thinking…".to_owned(),
            phase_ms: Some(200.0),
            elapsed_ms: Some(80_000.0),
            tokens: Some(12_000.0),
            queued: 0,
            can_stop: true,
            tone: None,
            sweep: None,
            hovered_stop: false,
        }
    }

    #[test]
    fn full_row_left_right_layout_and_stop_hit() {
        let mut view = base();
        view.queued = 2;
        let out = render_turn_status(&view, 80).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), 80);
        assert!(plain.starts_with(" ⠋ Thinking… 0.2s · 2 queued, Enter to send now"));
        assert!(plain.ends_with("1m20s ⇣12K [stop]"), "got {plain:?}");
        let hit = out.stop.unwrap();
        assert_eq!(hit.width, 6);
        assert_eq!(hit.col0, 74);
        let chars: Vec<char> = plain.chars().collect();
        let hit_text: String = chars[hit.col0..hit.col0 + hit.width].iter().collect();
        assert_eq!(hit_text, "[stop]");
        assert_eq!(hit.col0 + hit.width, 80);
    }

    #[test]
    fn phase_timer_hidden_below_60_columns_but_turn_timer_kept() {
        let view = base();
        let narrow = strip_ansi(&render_turn_status(&view, 59).unwrap().line);
        assert!(
            !narrow.contains("0.2s"),
            "phase timer hidden at 59: {narrow:?}"
        );
        assert!(narrow.contains("1m20s"), "turn timer kept: {narrow:?}");
        assert!(narrow.contains("⇣12K"));
        assert!(narrow.ends_with("[stop]"));
        assert_eq!(display_width(&narrow), 59);

        let wide = strip_ansi(&render_turn_status(&view, 60).unwrap().line);
        assert!(
            wide.contains("Thinking… 0.2s"),
            "phase shown at 60: {wide:?}"
        );
        assert_eq!(display_width(&wide), 60);
    }

    #[test]
    fn long_label_truncates_and_keeps_queue_hint_and_stop() {
        let mut view = base();
        view.label =
            "Running a very long tool activity label that cannot fit on one single terminal row"
                .to_owned();
        view.queued = 3;
        let out = render_turn_status(&view, 80).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), 80);
        assert!(plain.contains('…'), "label should truncate: {plain:?}");
        assert!(
            plain.contains("· 3 queued, Enter to send now"),
            "queued hint kept: {plain:?}"
        );
        assert!(plain.ends_with("[stop]"));
        assert!(out.stop.is_some());
    }

    #[test]
    fn narrow_width_keeps_stop_clickable_and_exact_width() {
        let view = base();
        let out = render_turn_status(&view, TURN_STATUS_MIN_WIDTH).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), TURN_STATUS_MIN_WIDTH);
        assert!(plain.ends_with("[stop]"), "got {plain:?}");
        let hit = out.stop.unwrap();
        assert_eq!(hit.col0 + hit.width, TURN_STATUS_MIN_WIDTH);
        assert!(render_turn_status(&view, TURN_STATUS_MIN_WIDTH - 1).is_none());
    }

    #[test]
    fn no_stop_or_tokens_or_queue_omits_them() {
        let mut view = base();
        view.can_stop = false;
        view.tokens = Some(0.0);
        view.queued = 0;
        let out = render_turn_status(&view, 80).unwrap();
        let plain = strip_ansi(&out.line);
        assert!(!plain.contains("[stop]"));
        assert!(!plain.contains('⇣'));
        assert!(!plain.contains("queued"));
        assert!(plain.contains("1m20s"));
        assert!(out.stop.is_none());
    }

    #[test]
    fn hovered_stop_uses_error_color_and_sanitizes_label() {
        let mut view = base();
        view.label = "Line one\nline\ttwo".to_owned();
        view.hovered_stop = true;
        let out = render_turn_status(&view, 80).unwrap();
        assert!(
            out.line.contains(ERROR),
            "hovered stop should use error color"
        );
        let plain = strip_ansi(&out.line);
        assert!(plain.contains("Line one line two"));
        assert!(!plain.contains('\n'));
        view.hovered_stop = false;
        let normal = render_turn_status(&view, 80).unwrap();
        assert!(!normal.line.contains(ERROR));
        assert!(normal.line.contains(ACCENT));
    }

    #[test]
    fn warning_and_notice_tones_are_applied_to_label() {
        let mut view = base();
        view.tone = Some(RuntimeTone::Warning);
        let warning = render_turn_status(&view, 80).unwrap();
        assert!(warning.line.contains(WARNING));
        view.tone = Some(RuntimeTone::Notice);
        let notice = render_turn_status(&view, 80).unwrap();
        assert!(notice.line.contains(TEXT_SECONDARY));
    }
}
