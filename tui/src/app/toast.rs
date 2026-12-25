//! 独立 Toast 层：承接复制反馈、命令结果与短错误提示，与底部运行状态互不干扰。
//!
//! 对齐 Grok Build 的 `toast` / `sticky_toast` 双层结构：
//! - 瞬时 toast 有自己的超时，新瞬时 toast 覆盖旧瞬时 toast，不影响 sticky；
//! - sticky 是常驻提示，仅在瞬时 toast 不存在或过期后显示；
//! - 两者都只保存清洗后的单行文本；当前 TUI 不绘制 Toast 浮层，改由底部运行状态行内联展示。

use std::time::{Duration, Instant};

use crate::kit::toast::ToastTone;

/// 普通提示（命令结果、状态通知）约 3 秒，对齐 Grok 默认 90 ticks。
pub const TOAST_DEFAULT_MS: u64 = 3_000;
/// 复制成功约 1 秒，对齐 Grok 复制 toast 30 ticks。
pub const TOAST_COPY_MS: u64 = 1_000;
/// 警告与错误约 4 秒，对齐 Grok 复制失败/错误 toast 120 ticks。
pub const TOAST_ERROR_MS: u64 = 4_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastMessage {
    pub text: String,
    pub tone: ToastTone,
    /// `None` 表示 sticky 常驻；瞬时 toast 始终带截止时间。
    pub until: Option<Instant>,
}

impl ToastMessage {
    fn is_expired(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now >= until)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ToastState {
    pub transient: Option<ToastMessage>,
    pub sticky: Option<ToastMessage>,
}

impl ToastState {
    pub fn notice(&mut self, text: impl Into<String>) {
        self.show_transient(
            text,
            ToastTone::Info,
            Duration::from_millis(TOAST_DEFAULT_MS),
        );
    }

    pub fn notice_with_timeout(&mut self, text: impl Into<String>, delay: Duration) {
        self.show_transient(text, ToastTone::Info, delay);
    }

    pub fn success(&mut self, text: impl Into<String>) {
        self.show_transient(
            text,
            ToastTone::Success,
            Duration::from_millis(TOAST_DEFAULT_MS),
        );
    }

    /// 复制成功/已发往终端：独立 1 秒短提示。
    pub fn copy_success(&mut self, text: impl Into<String>) {
        self.show_transient(
            text,
            ToastTone::Success,
            Duration::from_millis(TOAST_COPY_MS),
        );
    }

    pub fn warning(&mut self, text: impl Into<String>) {
        self.show_transient(
            text,
            ToastTone::Warning,
            Duration::from_millis(TOAST_ERROR_MS),
        );
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.show_transient(
            text,
            ToastTone::Error,
            Duration::from_millis(TOAST_ERROR_MS),
        );
    }

    pub fn show_transient(&mut self, text: impl Into<String>, tone: ToastTone, timeout: Duration) {
        let cleaned = sanitize_toast_text(&text.into());
        if cleaned.is_empty() {
            return;
        }
        self.transient = Some(ToastMessage {
            text: cleaned,
            tone,
            until: Some(Instant::now() + timeout),
        });
    }

    /// 设置常驻提示；不打断当前瞬时 toast，等它过期后显示。
    pub fn sticky(&mut self, text: impl Into<String>) {
        self.sticky_with_tone(text, ToastTone::Info);
    }

    pub fn sticky_with_tone(&mut self, text: impl Into<String>, tone: ToastTone) {
        let cleaned = sanitize_toast_text(&text.into());
        if cleaned.is_empty() {
            return;
        }
        self.sticky = Some(ToastMessage {
            text: cleaned,
            tone,
            until: None,
        });
    }

    pub fn clear_sticky(&mut self) {
        self.sticky = None;
    }

    pub fn clear_transient(&mut self) -> bool {
        self.transient.take().is_some()
    }

    pub fn clear_transient_if(&mut self, text: &str) -> bool {
        if self
            .transient
            .as_ref()
            .is_some_and(|toast| toast.text == text)
        {
            self.transient = None;
            true
        } else {
            false
        }
    }

    /// 当前展示的 toast：瞬时优先，过期/不存在时回退 sticky。
    pub fn active(&self) -> Option<&ToastMessage> {
        self.transient.as_ref().or(self.sticky.as_ref())
    }

    pub fn active_text(&self) -> Option<&str> {
        self.active().map(|toast| toast.text.as_str())
    }

    pub fn active_tone(&self) -> Option<ToastTone> {
        self.active().map(|toast| toast.tone)
    }

    pub fn transient_until(&self) -> Option<Instant> {
        self.transient.as_ref().and_then(|toast| toast.until)
    }

    pub fn sticky_text(&self) -> Option<&str> {
        self.sticky.as_ref().map(|toast| toast.text.as_str())
    }

    pub fn has_transient(&self) -> bool {
        self.transient.is_some()
    }

    /// 瞬时 toast 到点清除；返回是否发生状态变化（用于触发重绘）。
    pub fn expire(&mut self) -> bool {
        let now = Instant::now();
        if self
            .transient
            .as_ref()
            .is_some_and(|toast| toast.is_expired(now))
        {
            self.transient = None;
            return true;
        }
        false
    }
}

/// 去掉 ANSI 序列并把换行/制表/控制字符折叠为单个空格，保证 toast 始终单行。
pub fn sanitize_toast_text(text: &str) -> String {
    let raw = crate::term::text::strip_ansi(text);
    let mut cleaned = String::with_capacity(raw.len());
    let mut in_ws = false;
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' || ch.is_control() {
            if !in_ws {
                cleaned.push(' ');
                in_ws = true;
            }
        } else {
            cleaned.push(ch);
            in_ws = false;
        }
    }
    cleaned.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elapsed_ms(until: Instant, before: Instant) -> u64 {
        until.duration_since(before).as_millis() as u64
    }

    fn assert_duration(until: Instant, before: Instant, expected_ms: u64) {
        let elapsed = elapsed_ms(until, before);
        assert!(
            (expected_ms.saturating_sub(50)..=expected_ms + 50).contains(&elapsed),
            "expected ~{expected_ms}ms, got {elapsed}ms"
        );
    }

    #[test]
    fn transient_takes_priority_and_expiry_restores_sticky() {
        let mut toast = ToastState::default();
        toast.sticky_with_tone("Reconnecting…", ToastTone::Warning);
        assert_eq!(toast.active_text(), Some("Reconnecting…"));
        assert_eq!(toast.active_tone(), Some(ToastTone::Warning));

        let before = Instant::now();
        toast.notice("Copied!");
        assert_eq!(toast.active_text(), Some("Copied!"));
        assert_eq!(toast.active_tone(), Some(ToastTone::Info));
        assert_duration(toast.transient_until().unwrap(), before, TOAST_DEFAULT_MS);
        assert!(!toast.expire());

        toast.transient.as_mut().unwrap().until = Some(Instant::now() - Duration::from_millis(1));
        assert!(toast.expire());
        assert_eq!(toast.active_text(), Some("Reconnecting…"));
        assert_eq!(toast.sticky_text(), Some("Reconnecting…"));

        toast.clear_sticky();
        assert_eq!(toast.active_text(), None);
    }

    #[test]
    fn durations_match_grok_alignment() {
        let mut toast = ToastState::default();
        let before = Instant::now();
        toast.notice("notice");
        assert_duration(toast.transient_until().unwrap(), before, TOAST_DEFAULT_MS);

        let before = Instant::now();
        toast.copy_success("Copied!");
        assert_eq!(toast.active_tone(), Some(ToastTone::Success));
        assert_duration(toast.transient_until().unwrap(), before, TOAST_COPY_MS);

        let before = Instant::now();
        toast.warning("warn");
        assert_eq!(toast.active_tone(), Some(ToastTone::Warning));
        assert_duration(toast.transient_until().unwrap(), before, TOAST_ERROR_MS);

        let before = Instant::now();
        toast.error("error");
        assert_eq!(toast.active_tone(), Some(ToastTone::Error));
        assert_duration(toast.transient_until().unwrap(), before, TOAST_ERROR_MS);

        let before = Instant::now();
        toast.notice_with_timeout("custom", Duration::from_millis(4500));
        assert_duration(toast.transient_until().unwrap(), before, 4500);
    }

    #[test]
    fn new_transient_replaces_old_without_touching_sticky() {
        let mut toast = ToastState::default();
        toast.sticky("sticky");
        toast.notice("first");
        toast.error("second");
        assert_eq!(toast.active_text(), Some("second"));
        assert_eq!(toast.active_tone(), Some(ToastTone::Error));
        assert_eq!(toast.sticky_text(), Some("sticky"));
        assert!(toast.clear_transient_if("second"));
        assert!(!toast.clear_transient_if("missing"));
        assert_eq!(toast.active_text(), Some("sticky"));
    }

    #[test]
    fn sanitize_strips_ansi_and_collapses_controls_to_single_line() {
        assert_eq!(
            sanitize_toast_text("\x1b[31mError:\x1b[0m bad\nline\there\r\n  "),
            "Error: bad line here"
        );
        assert_eq!(sanitize_toast_text("  \x1b[1m \n\t \x1b[0m"), "");
        let mut toast = ToastState::default();
        toast.notice("   \n\t ");
        assert!(toast.active().is_none(), "blank toast must be ignored");
    }

    #[test]
    fn sticky_accepts_custom_tone_and_does_not_expire() {
        let mut toast = ToastState::default();
        toast.sticky_with_tone("Offline", ToastTone::Error);
        assert_eq!(toast.active_text(), Some("Offline"));
        assert_eq!(toast.active_tone(), Some(ToastTone::Error));
        assert!(!toast.expire());
        assert!(!toast.has_transient());
    }
}
