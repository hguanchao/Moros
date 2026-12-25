//! 应用调色板，数值与原版 `app/render/theme.ts` 完全一致。

use crate::term::color::Rgb;

pub const SURFACE: &str = "\x1b[48;2;22;25;29m";
pub const HOVER_BG: &str = "\x1b[48;2;28;32;37m";
pub const SELECTION_BG: &str = "\x1b[48;2;242;242;242m";
pub const SELECTION_FG: &str = "\x1b[38;2;22;25;29m";
pub const CODE_BG: &str = "\x1b[48;2;17;20;24m";
pub const DETAIL_BG: &str = "\x1b[48;2;22;25;29m";
pub const TEXT_PRIMARY: &str = "\x1b[38;2;230;233;237m";
pub const TEXT_SECONDARY: &str = "\x1b[38;2;167;176;186m";
pub const TEXT_SUBTLE: &str = "\x1b[38;2;107;117;128m";
pub const TEXT_DISABLED: &str = "\x1b[38;2;74;83;93m";
pub const ACCENT: &str = "\x1b[38;2;78;201;176m";
pub const ACCENT_RGB: Rgb = Rgb::new(78, 201, 176);
pub const PATH: &str = "\x1b[38;2;97;175;239m";
pub const IMAGE: &str = "\x1b[38;2;97;175;239m";
pub const ACCENT_DIM: Rgb = Rgb::new(47, 125, 109);
pub const SWEEP_HIGHLIGHT: Rgb = Rgb::new(255, 255, 255);
pub const SELECTED_TEXT: &str = "\x1b[1;38;2;255;255;255m";
/// 键盘轮跳当前链接时的反显开关，关闭后恢复链接原有颜色/下划线。
pub const LINK_ACTIVE: &str = "\x1b[7m";
pub const LINK_ACTIVE_OFF: &str = "\x1b[27m";
pub const BOLD_OFF: &str = "\x1b[22m";
pub const BORDER: &str = "\x1b[38;2;42;49;56m";
pub const SCROLLBAR: &str = "\x1b[38;2;58;67;76m";
pub const WARNING: &str = "\x1b[38;2;224;175;104m";
pub const ERROR: &str = "\x1b[38;2;224;108;117m";
pub const SUCCESS: &str = "\x1b[38;2;152;195;121m";
pub const DIFF_INSERT_BG: &str = "\x1b[48;5;22m";
pub const DIFF_DELETE_BG: &str = "\x1b[48;5;52m";
pub const SYNTAX_KEYWORD: &str = "\x1b[38;2;199;146;234m";
pub const SYNTAX_STRING: &str = "\x1b[38;2;152;195;121m";
pub const SYNTAX_NUMBER: &str = "\x1b[38;2;224;175;104m";
pub const SYNTAX_COMMENT: &str = "\x1b[3;38;2;107;117;128m";
pub const SYNTAX_FUNCTION: &str = "\x1b[38;2;97;175;239m";
pub const SYNTAX_TYPE: &str = "\x1b[38;2;78;201;176m";
pub const SYNTAX_OPERATOR: &str = "\x1b[38;2;167;176;186m";
pub const RESET: &str = "\x1b[0m";

pub const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// 后台任务 watcher cue 的脉冲图标帧，单列宽，对齐 Grok Build `monitor_icon_frames`。
pub const MONITOR_FRAMES: [&str; 4] = ["○", "◎", "◉", "◎"];

pub fn spinner_frame(frame: usize) -> &'static str {
    SPINNER_FRAMES[frame % SPINNER_FRAMES.len()]
}
