//! TUI 通知：终端响铃与系统桌面通知（对齐原 `runtime/run.ts::notify`）。

use std::io::Write;
use std::process::{Command, Stdio};

use moros_core::config::UiNotify;

pub const TITLE: &str = "Moros Harness";
pub const DONE: &str = "Done";
pub const FAILED: &str = "Failed";

pub fn approval_required(label: &str) -> String {
    format!("Approval required: {label}")
}

pub fn question_from_agent(header: &str) -> String {
    let header = header.trim();
    if header.is_empty() {
        "Question from agent".to_owned()
    } else {
        format!("Question from agent: {header}")
    }
}

pub fn command_finished(name: &str) -> String {
    format!("/{name} finished")
}

pub fn command_failed(name: &str) -> String {
    format!("/{name} failed")
}

pub fn run_end_message(aborted: bool, failed: bool) -> Option<&'static str> {
    if aborted {
        None
    } else if failed {
        Some(FAILED)
    } else {
        Some(DONE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyDelivery {
    Silent,
    Bell,
    Desktop,
}

/// 对应原版 `notify` 的模式判断：auto 失焦才提醒；desktop 在 Windows 回落为响铃。
pub fn delivery(mode: UiNotify, window_focused: bool, is_windows: bool) -> NotifyDelivery {
    match mode {
        UiNotify::Off => NotifyDelivery::Silent,
        UiNotify::Auto if window_focused => NotifyDelivery::Silent,
        UiNotify::Desktop if !is_windows => NotifyDelivery::Desktop,
        UiNotify::Auto | UiNotify::Bell | UiNotify::Desktop => NotifyDelivery::Bell,
    }
}

pub fn notify(app: &crate::app::state::App, message: &str) {
    match delivery(
        app.notify_mode,
        app.window_focused,
        cfg!(target_os = "windows"),
    ) {
        NotifyDelivery::Silent => {}
        NotifyDelivery::Bell => ring(),
        NotifyDelivery::Desktop => desktop_notify(message, TITLE),
    }
}

fn ring() {
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(b"\x07");
    let _ = stdout.flush();
}

fn desktop_notify(message: &str, title: &str) {
    let quoted = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
    let mut command = if cfg!(target_os = "macos") {
        let script = format!(
            "display notification {} with title {}",
            quoted(message),
            quoted(title)
        );
        let mut command = Command::new("osascript");
        command.arg("-e").arg(script);
        command
    } else {
        let mut command = Command::new("notify-send");
        command.arg(title).arg(message);
        command
    };
    let _ = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_matches_original_mode_focus_and_platform_rules() {
        assert_eq!(
            delivery(UiNotify::Off, false, false),
            NotifyDelivery::Silent
        );
        assert_eq!(
            delivery(UiNotify::Auto, true, false),
            NotifyDelivery::Silent
        );
        assert_eq!(delivery(UiNotify::Auto, false, false), NotifyDelivery::Bell);
        assert_eq!(delivery(UiNotify::Bell, true, false), NotifyDelivery::Bell);
        assert_eq!(
            delivery(UiNotify::Desktop, true, false),
            NotifyDelivery::Desktop
        );
        assert_eq!(
            delivery(UiNotify::Desktop, true, true),
            NotifyDelivery::Bell
        );
    }

    #[test]
    fn notification_copy_and_run_end_messages_match_original() {
        assert_eq!(TITLE, "Moros Harness");
        assert_eq!(approval_required("bash"), "Approval required: bash");
        assert_eq!(
            question_from_agent("  Scope  "),
            "Question from agent: Scope"
        );
        assert_eq!(question_from_agent("   "), "Question from agent");
        assert_eq!(command_finished("diff"), "/diff finished");
        assert_eq!(command_failed("new"), "/new failed");
        assert_eq!(run_end_message(true, false), None);
        assert_eq!(run_end_message(true, true), None);
        assert_eq!(run_end_message(false, false), Some(DONE));
        assert_eq!(run_end_message(false, true), Some(FAILED));
    }
}
