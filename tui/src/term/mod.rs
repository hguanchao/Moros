//! 终端适配层（对应原版 `src/tui/term`）。

pub mod ansi;
pub mod color;
pub mod keys;
pub mod screen;
pub mod text;
pub mod theme;
pub mod utf8_stream;
#[cfg(windows)]
pub mod win_input;
