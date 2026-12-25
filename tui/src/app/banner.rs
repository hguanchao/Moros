//! 输入框上方 Banner 行：模式切换 Banner 与单槽 ephemeral tip。
//!
//! 对齐 Grok Build 的 `mode_switch_banner` + `EphemeralTipState`：
//! - 模式切换 Banner 优先于提示；默认显示 69 ticks（约 2.3s），最后 9 ticks 渐隐；
//! - ephemeral tip 单槽，按 key 去重刷新 TTL，按会话 seen cap 限次；
//! - ambient tip（小屏提示）在提交/编辑输入时不 retired，其余提示随输入或提交清除；
//! - 渲染与布局由 `render::footer` / `app::view_bridge` 负责，本模块只维护状态和单行 ANSI 文本。

use std::collections::HashMap;

use crate::term::text::{display_width, fit_to_width, truncate_to_width};
use crate::term::theme::{RESET, TEXT_SECONDARY, TEXT_SUBTLE};

/// 模式切换 Banner 总时长（33ms tick 下约 2.3s），对齐 Grok Build `MODE_BANNER_TOTAL_TICKS`。
pub const MODE_BANNER_TOTAL_TICKS: u16 = 69;
/// 模式切换 Banner 末尾渐隐时长（约 0.3s），对齐 Grok Build `MODE_BANNER_FADE_TICKS`。
pub const MODE_BANNER_FADE_TICKS: u16 = 9;
/// 普通 ephemeral tip 时长（33ms tick 下约 3s），对齐 Grok Build `DEFAULT_TIP_TICKS`。
pub const DEFAULT_TIP_TICKS: u16 = 90;
/// 小屏提示只在这个行数区间（含端点）首次绘制时触发，对齐 Grok Build `small_screen_band_contains`。
pub const SMALL_SCREEN_MIN_ROWS: usize = 21;
pub const SMALL_SCREEN_MAX_ROWS: usize = 28;

const BANNER_LEFT_PAD: usize = 2;
const SURFACE_RGB: (u8, u8, u8) = (22, 25, 29);
const TEXT_SECONDARY_RGB: (u8, u8, u8) = (167, 176, 186);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TipKind {
    WordSelect,
    Undo,
    SendNow,
    SmallScreen,
}

impl TipKind {
    pub fn key(self) -> &'static str {
        match self {
            TipKind::WordSelect => "word_select_tip",
            TipKind::Undo => "undo_tip",
            TipKind::SendNow => "send_now_tip",
            TipKind::SmallScreen => "small_screen_tip",
        }
    }

    /// 同一会话内最多展示次数；由 `BannerState::seen_counts` 计数，不落盘。
    pub fn seen_cap(self) -> u32 {
        match self {
            TipKind::WordSelect | TipKind::Undo | TipKind::SendNow => 3,
            TipKind::SmallScreen => 1,
        }
    }

    pub fn ticks(self) -> u16 {
        DEFAULT_TIP_TICKS
    }

    /// Ambient tip 与当前草稿无关，提交/编辑输入时不消失。
    pub fn ambient(self) -> bool {
        matches!(self, TipKind::SmallScreen)
    }

    pub fn spans(self) -> Vec<BannerSpan> {
        let span = |text: &str, strong: bool| BannerSpan {
            text: text.to_owned(),
            strong,
        };
        match self {
            TipKind::WordSelect => vec![
                span("Word selected · ", false),
                span("triple-click", true),
                span(" selects a paragraph or table cell · ", false),
                span("Esc", true),
                span(" clears", false),
            ],
            TipKind::Undo => vec![
                span("Input cleared · ", false),
                span("Ctrl+Z", true),
                span(" to undo", false),
            ],
            TipKind::SendNow => vec![
                span("Queued · ", false),
                span("Enter", true),
                span(" to send now", false),
            ],
            TipKind::SmallScreen => vec![
                span("Tight on space? ", false),
                span("Maximize the terminal or zoom out", true),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerSpan {
    pub text: String,
    pub strong: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeBanner {
    pub text: String,
    pub remaining: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTip {
    pub kind: TipKind,
    pub spans: Vec<BannerSpan>,
    pub remaining: u16,
}

#[derive(Debug, Default)]
pub struct BannerState {
    pub mode: Option<ModeBanner>,
    pub tip: Option<ActiveTip>,
    seen_counts: HashMap<TipKind, u32>,
    small_screen_evaluated: bool,
}

impl BannerState {
    /// Shift+Tab 切模式时在输入框上方显示 `Switched to mode: ...`，覆盖 tip 但不清掉 tip。
    pub fn show_mode_switch(&mut self, mode_name: &str) {
        let name = crate::app::toast::sanitize_toast_text(mode_name);
        if name.is_empty() {
            return;
        }
        self.mode = Some(ModeBanner {
            text: format!("Switched to mode: {name}"),
            remaining: MODE_BANNER_TOTAL_TICKS,
        });
    }

    pub fn show_word_select_tip(&mut self) -> bool {
        self.show_tip(TipKind::WordSelect)
    }

    pub fn show_undo_tip(&mut self) -> bool {
        self.show_tip(TipKind::Undo)
    }

    pub fn show_send_now_tip(&mut self) -> bool {
        self.show_tip(TipKind::SendNow)
    }

    pub fn show_small_screen_tip(&mut self) -> bool {
        self.show_tip(TipKind::SmallScreen)
    }

    /// 展示单槽 tip；同一 key 已在屏时只刷新 TTL，不重复累加 seen count。
    /// 返回是否最终有 tip 在屏（达到 seen cap 时返回 false）。
    pub fn show_tip(&mut self, kind: TipKind) -> bool {
        if self.tip.as_ref().is_some_and(|tip| tip.kind == kind) {
            if let Some(tip) = self.tip.as_mut() {
                tip.remaining = kind.ticks();
            }
            return true;
        }
        let seen = self.seen_counts.get(&kind).copied().unwrap_or(0);
        if seen >= kind.seen_cap() {
            return false;
        }
        self.seen_counts.insert(kind, seen.saturating_add(1));
        self.tip = Some(ActiveTip {
            kind,
            spans: kind.spans(),
            remaining: kind.ticks(),
        });
        true
    }

    /// 仅清除指定 key 的 tip（例如接受 send-now、撤销恢复草稿）。
    pub fn clear_tip(&mut self, kind: TipKind) -> bool {
        if self.tip.as_ref().is_some_and(|tip| tip.kind == kind) {
            self.tip = None;
            true
        } else {
            false
        }
    }

    pub fn clear_all_tips(&mut self) -> bool {
        self.tip.take().is_some()
    }

    /// 提交提示词时清除与草稿相关的 tip；ambient tip 不受影响。
    pub fn clear_on_submit(&mut self) -> bool {
        self.clear_non_ambient_tip()
    }

    /// 用户编辑输入框时清除与草稿相关的 tip；ambient tip 不受影响。
    pub fn clear_on_input_edit(&mut self) -> bool {
        self.clear_non_ambient_tip()
    }

    fn clear_non_ambient_tip(&mut self) -> bool {
        if self.tip.as_ref().is_some_and(|tip| !tip.kind.ambient()) {
            self.tip = None;
            true
        } else {
            false
        }
    }

    /// 每次 draw 的 33ms tick：推进 mode banner 与 tip 倒计时；有活动内容时返回 true 以触发重绘。
    pub fn tick(&mut self) -> bool {
        if self.mode.is_none() && self.tip.is_none() {
            return false;
        }
        if let Some(mode) = self.mode.as_mut() {
            if mode.remaining <= 1 {
                self.mode = None;
            } else {
                mode.remaining -= 1;
            }
        }
        if let Some(tip) = self.tip.as_mut() {
            if tip.remaining <= 1 {
                self.tip = None;
            } else {
                tip.remaining -= 1;
            }
        }
        true
    }

    pub fn has_active(&self) -> bool {
        self.mode.is_some() || self.tip.is_some()
    }

    pub fn has_visible(&self, width: usize) -> bool {
        width > BANNER_LEFT_PAD && self.has_active()
    }

    pub fn active_tip_kind(&self) -> Option<TipKind> {
        self.tip.as_ref().map(|tip| tip.kind)
    }

    pub fn mode_text(&self) -> Option<&str> {
        self.mode.as_ref().map(|mode| mode.text.as_str())
    }

    pub fn mode_remaining(&self) -> Option<u16> {
        self.mode.as_ref().map(|mode| mode.remaining)
    }

    pub fn tip_remaining(&self) -> Option<u16> {
        self.tip.as_ref().map(|tip| tip.remaining)
    }

    /// 首次稳定绘制时评估一次小屏提示：命中 21..=28 行显示一次，否则本次运行不再评估。
    pub fn maybe_trigger_small_screen_tip(&mut self, rows: usize, can_show: bool) -> bool {
        if self.small_screen_evaluated || !can_show {
            return false;
        }
        self.small_screen_evaluated = true;
        if (SMALL_SCREEN_MIN_ROWS..=SMALL_SCREEN_MAX_ROWS).contains(&rows) {
            self.show_small_screen_tip()
        } else {
            false
        }
    }

    /// 生成输入框上方一行；`width` 含 2 列左内边距，超宽按显示宽度截断并加省略号。
    pub fn render_line(&self, width: usize) -> Option<String> {
        let available = width.checked_sub(BANNER_LEFT_PAD)?;
        if available == 0 {
            return None;
        }
        if let Some(mode) = self.mode.as_ref() {
            return Some(render_mode_line(&mode.text, mode.remaining, available));
        }
        let tip = self.tip.as_ref()?;
        Some(render_tip_line(&tip.spans, available))
    }
}

fn render_mode_line(text: &str, remaining: u16, available: usize) -> String {
    let opacity = if remaining > MODE_BANNER_FADE_TICKS {
        1.0
    } else {
        remaining as f32 / MODE_BANNER_FADE_TICKS as f32
    };
    let color = fade_color(opacity);
    let display = fit_to_width(text, available);
    format!("{}{color}{display}{RESET}", " ".repeat(BANNER_LEFT_PAD))
}

fn fade_color(opacity: f32) -> String {
    let opacity = opacity.clamp(0.0, 1.0);
    let mix = |base: u8, peak: u8| -> u8 {
        (base as f32 + (peak as f32 - base as f32) * opacity)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    format!(
        "\x1b[38;2;{};{};{}m",
        mix(SURFACE_RGB.0, TEXT_SECONDARY_RGB.0),
        mix(SURFACE_RGB.1, TEXT_SECONDARY_RGB.1),
        mix(SURFACE_RGB.2, TEXT_SECONDARY_RGB.2)
    )
}

fn render_tip_line(spans: &[BannerSpan], available: usize) -> String {
    let fitted = fit_spans(spans, available);
    let mut out = " ".repeat(BANNER_LEFT_PAD);
    for span in fitted {
        if span.strong {
            out.push_str("\x1b[1m");
            out.push_str(TEXT_SECONDARY);
        } else {
            out.push_str(TEXT_SUBTLE);
        }
        out.push_str(&span.text);
        out.push_str(RESET);
    }
    out
}

fn fit_spans(spans: &[BannerSpan], max_width: usize) -> Vec<BannerSpan> {
    if max_width == 0 || spans.is_empty() {
        return Vec::new();
    }
    let total: usize = spans.iter().map(|span| display_width(&span.text)).sum();
    if total <= max_width {
        return spans.to_vec();
    }
    let mut budget = max_width.saturating_sub(1);
    let mut out: Vec<BannerSpan> = Vec::new();
    for span in spans {
        if budget == 0 {
            break;
        }
        let text = truncate_to_width(&span.text, budget);
        let width = display_width(&text);
        if width > 0 {
            out.push(BannerSpan {
                text,
                strong: span.strong,
            });
            budget = budget.saturating_sub(width);
        }
        if width < display_width(&span.text) {
            break;
        }
    }
    if let Some(last) = out.last_mut() {
        last.text.push('…');
    } else {
        out.push(BannerSpan {
            text: "…".to_owned(),
            strong: false,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::text::strip_ansi;

    #[test]
    fn mode_switch_prefers_over_tip_fades_and_expires() {
        let mut banner = BannerState::default();
        assert!(banner.show_undo_tip());
        banner.show_mode_switch("AUTO");
        assert_eq!(banner.mode_text(), Some("Switched to mode: AUTO"));
        let line = strip_ansi(&banner.render_line(80).unwrap());
        assert!(line.trim() == "Switched to mode: AUTO", "got {line:?}");
        assert!(!line.contains("Input cleared"));

        // 60 ticks 后 remaining=9，仍为完全不透明；再走 1 tick 进入渐隐，颜色应不同。
        for _ in 0..60 {
            assert!(banner.tick());
        }
        assert_eq!(banner.mode_remaining(), Some(9));
        let full = banner.render_line(80).unwrap();
        banner.tick();
        assert_eq!(banner.mode_remaining(), Some(8));
        let fading = banner.render_line(80).unwrap();
        assert_ne!(
            full.split("\x1b[38;2;").nth(1).unwrap().split('m').next(),
            fading.split("\x1b[38;2;").nth(1).unwrap().split('m').next(),
            "fade color must change during final ticks"
        );

        // 走完剩余 8 ticks，mode 移除并回退到仍存活的 tip。
        for _ in 0..8 {
            assert!(banner.tick());
        }
        assert_eq!(banner.mode_text(), None);
        let line = strip_ansi(&banner.render_line(80).unwrap());
        assert!(line.contains("Input cleared"), "got {line:?}");
    }

    #[test]
    fn tip_ttl_refreshes_same_key_and_expires_after_ticks() {
        let mut banner = BannerState::default();
        assert!(banner.show_undo_tip());
        assert_eq!(banner.tip_remaining(), Some(DEFAULT_TIP_TICKS));
        for _ in 0..10 {
            banner.tick();
        }
        assert_eq!(banner.tip_remaining(), Some(DEFAULT_TIP_TICKS - 10));
        assert!(banner.show_undo_tip(), "same key refreshes TTL");
        assert_eq!(banner.tip_remaining(), Some(DEFAULT_TIP_TICKS));
        assert_eq!(banner.seen_counts.get(&TipKind::Undo), Some(&1));

        for _ in 0..DEFAULT_TIP_TICKS {
            assert!(banner.tick());
        }
        assert_eq!(banner.active_tip_kind(), None);
        assert!(!banner.has_active());
        assert!(!banner.tick(), "empty banner has no tick cost");
    }

    #[test]
    fn seen_cap_limits_non_ambient_tips_and_reports_fallback() {
        let mut banner = BannerState::default();
        for expected in 1..=TipKind::Undo.seen_cap() {
            assert!(banner.show_undo_tip());
            assert_eq!(banner.seen_counts.get(&TipKind::Undo), Some(&expected));
            assert!(banner.clear_tip(TipKind::Undo));
        }
        assert!(
            !banner.show_undo_tip(),
            "seen cap must suppress the 4th undo tip so caller can fall back to toast"
        );
        assert_eq!(banner.active_tip_kind(), None);
    }

    #[test]
    fn ambient_small_screen_tip_survives_edit_and_submit() {
        let mut banner = BannerState::default();
        assert!(banner.show_small_screen_tip());
        assert!(!banner.clear_on_input_edit());
        assert!(!banner.clear_on_submit());
        assert_eq!(banner.active_tip_kind(), Some(TipKind::SmallScreen));

        assert!(banner.show_send_now_tip());
        assert_eq!(banner.active_tip_kind(), Some(TipKind::SendNow));
        assert!(banner.clear_on_input_edit());
        assert_eq!(banner.active_tip_kind(), None);
    }

    #[test]
    fn small_screen_triggers_once_only_in_row_band() {
        let mut low = BannerState::default();
        assert!(!low.maybe_trigger_small_screen_tip(20, true));
        assert_eq!(low.active_tip_kind(), None);
        assert!(
            !low.maybe_trigger_small_screen_tip(24, true),
            "already evaluated once; later resize must not re-trigger"
        );

        let mut blocked = BannerState::default();
        assert!(!blocked.maybe_trigger_small_screen_tip(24, false));
        assert_eq!(blocked.active_tip_kind(), None);
        assert!(
            blocked.maybe_trigger_small_screen_tip(24, true),
            "occluded first draw must not consume the one-shot evaluation"
        );
        assert_eq!(blocked.active_tip_kind(), Some(TipKind::SmallScreen));

        let mut high = BannerState::default();
        assert!(!high.maybe_trigger_small_screen_tip(29, true));
        assert_eq!(high.active_tip_kind(), None);
    }

    #[test]
    fn render_truncates_to_width_and_keeps_two_column_pad() {
        let mut banner = BannerState::default();
        assert!(banner.show_word_select_tip());
        let line = banner.render_line(24).expect("banner line");
        let plain = strip_ansi(&line);
        assert!(plain.starts_with("  "));
        assert!(display_width(&plain) <= 24, "plain={plain:?}");
        assert!(plain.ends_with('…'), "expected ellipsis, got {plain:?}");
        assert_eq!(banner.render_line(2), None);
    }
}
