//! 终端控制序列与模式常量，与原版 `term/ansi.ts` 一一对应。

pub const ENTER_ALTERNATE_SCREEN: &str = "\x1b[?1049h";
pub const LEAVE_ALTERNATE_SCREEN: &str = "\x1b[?1049l";
pub const HIDE_CURSOR: &str = "\x1b[?25l";
pub const SHOW_CURSOR: &str = "\x1b[?25h";
/// 闪烁竖线光标；0 为恢复终端默认形状。
pub const CURSOR_BLINKING_BAR: &str = "\x1b[5 q";
pub const CURSOR_DEFAULT: &str = "\x1b[0 q";
pub const ENABLE_FOCUS_REPORTING: &str = "\x1b[?1004h";
pub const DISABLE_FOCUS_REPORTING: &str = "\x1b[?1004l";
pub const FOCUS_IN: &str = "\x1b[I";
pub const FOCUS_OUT: &str = "\x1b[O";
/// 1002 拖动 + 1003 任意移动（悬停）+ 1006 SGR 坐标。
pub const ENABLE_MOUSE: &str = "\x1b[?1002h\x1b[?1003h\x1b[?1006h";
pub const DISABLE_MOUSE: &str = "\x1b[?1006l\x1b[?1003l\x1b[?1002l";
pub const ENABLE_BRACKETED_PASTE: &str = "\x1b[?2004h";
pub const DISABLE_BRACKETED_PASTE: &str = "\x1b[?2004l";
/// Kitty 键盘协议 disambiguate 档压栈/出栈。
pub const ENABLE_KEYBOARD_PROTOCOL: &str = "\x1b[>1u";
pub const DISABLE_KEYBOARD_PROTOCOL: &str = "\x1b[<u";
/// DEC 2026 同步输出（原子呈现整帧）。
pub const BEGIN_SYNCHRONIZED_UPDATE: &str = "\x1b[?2026h";
pub const END_SYNCHRONIZED_UPDATE: &str = "\x1b[?2026l";
pub const RESET: &str = "\x1b[0m";
pub const ERASE_LINE: &str = "\x1b[K";
pub const ERASE_BELOW: &str = "\x1b[J";
pub const CLEAR_TERMINAL_TITLE: &str = "\x1b]0;\x07";
pub const DEFAULT_COLUMNS: usize = 80;
pub const DEFAULT_ROWS: usize = 24;
pub const CTRL_C: &str = "\x03";

/// 光标定位 CUP（1 基行列）。
pub fn move_cursor(row: usize, column: usize) -> String {
    format!("\x1b[{row};{column}H")
}

/// 编码 OSC 0 标题：剥离 C0/C1 控制字符防止提前终止转义。
pub fn set_title_sequence(title: &str) -> String {
    let mut cleaned = String::with_capacity(title.len());
    for ch in title.chars() {
        let code = ch as u32;
        if code <= 0x1f || (0x7f..=0x9f).contains(&code) {
            if !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
        } else {
            cleaned.push(ch);
        }
    }
    format!("\x1b]0;{cleaned}\x07")
}

pub fn terminal_height(rows: Option<usize>) -> usize {
    rows.unwrap_or(DEFAULT_ROWS).max(1)
}
