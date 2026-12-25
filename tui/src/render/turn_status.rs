//! 独立 Turn 状态行：活动、spinner、阶段计时、回合计时、token，以及 idle 后台任务 watcher cue。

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
pub struct TurnNotice {
    pub symbol: String,
    pub text: String,
    pub tone: Option<RuntimeTone>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnStatusView {
    pub symbol: String,
    pub label: String,
    pub phase_ms: Option<f64>,
    pub elapsed_ms: Option<f64>,
    pub tokens: Option<f64>,
    pub queued: usize,
    /// 大于 0 时渲染 idle 后台任务 watcher cue，忽略计时/token/queued。
    pub watchers: usize,
    pub tone: Option<RuntimeTone>,
    pub sweep: Option<f64>,
    /// 短提示优先占用状态行右侧，存在时隐藏耗时与 token。
    pub notice: Option<TurnNotice>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnStatusRender {
    pub line: String,
}

pub fn render_turn_status(view: &TurnStatusView, width: usize) -> Option<TurnStatusRender> {
    if width < TURN_STATUS_MIN_WIDTH {
        return None;
    }
    let symbol = one_line(&view.symbol);
    let label = one_line(&view.label);
    let prefix = format!(" {symbol} ");
    let prefix_width = display_width(&prefix);

    if view.watchers > 0 {
        let notice = view
            .notice
            .as_ref()
            .and_then(|notice| fit_notice(notice, width.saturating_sub(prefix_width + 2)));
        let (label_budget, notice_width) = match &notice {
            Some(notice) => (
                width.saturating_sub(prefix_width + notice.width + 1).max(1),
                notice.width,
            ),
            None => (width.saturating_sub(prefix_width).max(1), 0),
        };
        let label = truncate_label(&label, label_budget);
        let plain_width = prefix_width + display_width(&label);
        let gap = usize::from(notice.is_some());
        let pad = width.saturating_sub(plain_width + gap + notice_width);
        let line = match notice {
            Some(notice) => format!(
                "{ACCENT}{prefix}{RESET}{TEXT_SECONDARY}{label}{RESET}{}{}",
                " ".repeat(pad + gap),
                notice.styled
            ),
            None => format!(
                "{ACCENT}{prefix}{RESET}{TEXT_SECONDARY}{label}{RESET}{}",
                " ".repeat(pad)
            ),
        };
        return Some(TurnStatusRender { line });
    }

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

    // 短提示优先级高于耗时/token：占用右侧时直接隐藏它们。
    let notice = view
        .notice
        .as_ref()
        .and_then(|notice| fit_notice(notice, width.saturating_sub(prefix_width + 2)));
    // 先保证活动前缀 + 至少 1 列标签放得下；宽度极窄时依次放弃 token、回合计时。
    let mut timer = String::new();
    let mut right_width = 0usize;
    let mut notice_styled = None;
    if let Some(notice) = notice {
        right_width = notice.width;
        notice_styled = Some(notice.styled);
    } else {
        for (keep_elapsed, keep_tokens) in [(true, true), (true, false), (false, false)] {
            let mut parts: Vec<String> = Vec::new();
            if keep_elapsed && !elapsed_str.is_empty() {
                parts.push(elapsed_str.clone());
            }
            if keep_tokens && !tokens_str.is_empty() {
                parts.push(tokens_str.clone());
            }
            let candidate = parts.join(" ");
            let candidate_width = display_width(&candidate);
            let gap = usize::from(!candidate.is_empty());
            if prefix_width + 1 + gap + candidate_width <= width {
                timer = candidate;
                right_width = candidate_width;
                break;
            }
        }
    }
    let gap = if notice_styled.is_some() {
        1
    } else {
        usize::from(!timer.is_empty())
    };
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

    let right_styled = if let Some(styled) = notice_styled {
        styled
    } else if timer.is_empty() {
        String::new()
    } else {
        format!("{TEXT_SUBTLE}{timer}{RESET}")
    };
    let line = format!(
        "{head_styled}{suffix_styled}{}{right_styled}",
        " ".repeat(pad)
    );
    Some(TurnStatusRender { line })
}

struct FittedNotice {
    styled: String,
    width: usize,
}

fn fit_notice(notice: &TurnNotice, max_width: usize) -> Option<FittedNotice> {
    if max_width == 0 {
        return None;
    }
    let symbol = one_line(&notice.symbol);
    let text = one_line(&notice.text);
    let prefix = if symbol.is_empty() {
        String::new()
    } else if text.is_empty() {
        symbol
    } else {
        format!("{symbol} ")
    };
    let prefix_width = display_width(&prefix);
    let plain = if prefix_width >= max_width {
        truncate_to_width(&prefix, max_width)
    } else if text.is_empty() {
        prefix
    } else {
        format!(
            "{prefix}{}",
            truncate_label(&text, max_width.saturating_sub(prefix_width))
        )
    };
    if plain.trim().is_empty() {
        return None;
    }
    let width = display_width(&plain);
    let color = match notice.tone {
        Some(RuntimeTone::Warning) => WARNING,
        Some(RuntimeTone::Error) => ERROR,
        _ => TEXT_SECONDARY,
    };
    Some(FittedNotice {
        styled: format!("{color}{plain}{RESET}"),
        width,
    })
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
            watchers: 0,
            tone: None,
            sweep: None,
            notice: None,
        }
    }

    #[test]
    fn notice_takes_priority_over_elapsed_and_tokens() {
        let mut view = base();
        view.notice = Some(TurnNotice {
            symbol: "·".to_owned(),
            text: "Copied!".to_owned(),
            tone: Some(RuntimeTone::Notice),
        });
        let out = render_turn_status(&view, 80).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), 80);
        assert!(plain.starts_with(" ⠋ Thinking… 0.2s"));
        assert!(plain.ends_with("· Copied!"), "got {plain:?}");
        assert!(!plain.contains("1m20s"), "elapsed hidden: {plain:?}");
        assert!(!plain.contains('⇣'), "tokens hidden: {plain:?}");
        assert!(out.line.contains(TEXT_SECONDARY));
    }

    #[test]
    fn notice_truncates_on_narrow_rows_and_watcher_keeps_right_alignment() {
        let mut view = base();
        view.notice = Some(TurnNotice {
            symbol: "!".to_owned(),
            text: "x".repeat(80),
            tone: Some(RuntimeTone::Error),
        });
        let out = render_turn_status(&view, 24).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), 24);
        assert!(plain.starts_with(" ⠋ "), "got {plain:?}");
        assert!(plain.contains("! xxx"), "notice symbol kept: {plain:?}");
        assert!(
            plain.ends_with('…'),
            "notice truncates with ellipsis: {plain:?}"
        );
        assert!(out.line.contains(ERROR));

        let watcher = TurnStatusView {
            symbol: "○".to_owned(),
            label: "1 command still running".to_owned(),
            watchers: 1,
            notice: Some(TurnNotice {
                symbol: "·".to_owned(),
                text: "Copied!".to_owned(),
                tone: Some(RuntimeTone::Notice),
            }),
            ..Default::default()
        };
        let plain = strip_ansi(&render_turn_status(&watcher, 48).unwrap().line);
        assert_eq!(display_width(&plain), 48);
        assert!(plain.starts_with(" ○ 1 command"), "got {plain:?}");
        assert!(plain.ends_with("· Copied!"), "got {plain:?}");
    }

    #[test]
    fn full_row_left_right_layout_without_stop() {
        let mut view = base();
        view.queued = 2;
        let out = render_turn_status(&view, 80).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), 80);
        assert!(plain.starts_with(" ⠋ Thinking… 0.2s · 2 queued, Enter to send now"));
        assert!(plain.ends_with("1m20s ⇣12K"), "got {plain:?}");
        assert!(!plain.contains("[stop]"));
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
        assert!(narrow.ends_with("1m20s ⇣12K"), "got {narrow:?}");
        assert_eq!(display_width(&narrow), 59);

        let wide = strip_ansi(&render_turn_status(&view, 60).unwrap().line);
        assert!(
            wide.contains("Thinking… 0.2s"),
            "phase shown at 60: {wide:?}"
        );
        assert_eq!(display_width(&wide), 60);
    }

    #[test]
    fn long_label_truncates_and_keeps_queue_hint() {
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
        assert!(plain.ends_with("1m20s ⇣12K"));
    }

    #[test]
    fn narrow_width_is_exact_and_hides_below_minimum() {
        let view = base();
        let out = render_turn_status(&view, TURN_STATUS_MIN_WIDTH).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), TURN_STATUS_MIN_WIDTH);
        assert!(plain.contains('…'), "got {plain:?}");
        assert!(render_turn_status(&view, TURN_STATUS_MIN_WIDTH - 1).is_none());
    }

    #[test]
    fn zero_tokens_and_empty_queue_are_omitted() {
        let mut view = base();
        view.tokens = Some(0.0);
        view.queued = 0;
        let out = render_turn_status(&view, 80).unwrap();
        let plain = strip_ansi(&out.line);
        assert!(!plain.contains("[stop]"));
        assert!(!plain.contains('⇣'));
        assert!(!plain.contains("queued"));
        assert!(plain.contains("1m20s"));
    }

    #[test]
    fn sanitizes_label_and_uses_accent_by_default() {
        let mut view = base();
        view.label = "Line one\nline\ttwo".to_owned();
        let out = render_turn_status(&view, 80).unwrap();
        let plain = strip_ansi(&out.line);
        assert!(plain.contains("Line one line two"));
        assert!(!plain.contains('\n'));
        assert!(out.line.contains(ACCENT));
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

    #[test]
    fn watcher_cue_renders_accent_symbol_and_secondary_label() {
        let view = TurnStatusView {
            symbol: "○".to_owned(),
            label: "1 command still running".to_owned(),
            watchers: 1,
            ..Default::default()
        };
        let out = render_turn_status(&view, 40).unwrap();
        let plain = strip_ansi(&out.line);
        assert_eq!(display_width(&plain), 40);
        assert!(
            plain.starts_with(" ○ 1 command still running"),
            "got {plain:?}"
        );
        assert!(out.line.contains(ACCENT));
        assert!(out.line.contains(TEXT_SECONDARY));
        assert!(!plain.contains("[stop]"));

        let two = TurnStatusView {
            symbol: "◎".to_owned(),
            label: "2 commands still running".to_owned(),
            watchers: 2,
            ..Default::default()
        };
        let plain = strip_ansi(
            &render_turn_status(&two, TURN_STATUS_MIN_WIDTH)
                .unwrap()
                .line,
        );
        assert_eq!(display_width(&plain), TURN_STATUS_MIN_WIDTH);
        assert!(
            plain.contains('…'),
            "narrow watcher truncates cleanly: {plain:?}"
        );
    }
}
