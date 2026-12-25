//! 整屏帧模型与写入器，严格对应原版 `term/screen.ts` 与 `kit/overlay.ts`。

use std::io::{self, Write};

use crate::term::ansi::{
    BEGIN_SYNCHRONIZED_UPDATE, CLEAR_TERMINAL_TITLE, CURSOR_BLINKING_BAR, CURSOR_DEFAULT,
    DISABLE_BRACKETED_PASTE, DISABLE_FOCUS_REPORTING, DISABLE_KEYBOARD_PROTOCOL, DISABLE_MOUSE,
    ENABLE_BRACKETED_PASTE, ENABLE_FOCUS_REPORTING, ENABLE_KEYBOARD_PROTOCOL, ENABLE_MOUSE,
    END_SYNCHRONIZED_UPDATE, ENTER_ALTERNATE_SCREEN, ERASE_BELOW, ERASE_LINE, HIDE_CURSOR,
    LEAVE_ALTERNATE_SCREEN, RESET, SHOW_CURSOR, move_cursor,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCell {
    /// 1 基行。
    pub row: usize,
    /// 1 基列。
    pub column: usize,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorPosition {
    pub row: usize,
    pub column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFrame {
    pub columns: usize,
    pub rows: usize,
    pub lines: Vec<String>,
    pub cells: Vec<ScreenCell>,
    pub cursor: Option<CursorPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPlacement {
    pub row: usize,
    pub column: usize,
    pub width: usize,
    pub hit_column: usize,
    pub hit_width: usize,
}

pub fn place_bottom_center(
    columns: usize,
    rows: usize,
    label_width: usize,
    hit_slop: usize,
) -> Option<OverlayPlacement> {
    if rows == 0 || columns < label_width + 2 {
        return None;
    }
    let content_width = columns - 1;
    let column = (content_width.saturating_sub(label_width)) / 2 + 1;
    let hit_column = column.saturating_sub(hit_slop).max(1);
    let hit_end = (column + label_width - 1 + hit_slop).min(content_width);
    Some(OverlayPlacement {
        row: rows,
        column,
        width: label_width,
        hit_column,
        hit_width: hit_end.saturating_sub(hit_column) + 1,
    })
}

pub fn overlay_hit(placement: &OverlayPlacement, row: usize, column: usize) -> bool {
    row == placement.row
        && column >= placement.hit_column
        && column < placement.hit_column + placement.hit_width
}

pub fn overlay_cells(lines: &[String], row: usize, column: usize) -> Vec<ScreenCell> {
    lines
        .iter()
        .enumerate()
        .map(|(index, text)| ScreenCell {
            row: row + index,
            column,
            text: text.clone(),
        })
        .collect()
}

pub fn enter_sequence() -> String {
    format!(
        "{ENTER_ALTERNATE_SCREEN}{CURSOR_BLINKING_BAR}{HIDE_CURSOR}{ENABLE_FOCUS_REPORTING}{ENABLE_MOUSE}{ENABLE_BRACKETED_PASTE}{ENABLE_KEYBOARD_PROTOCOL}"
    )
}

/// 与原版 `lifecycle.ts` 退出清理序列一致（末尾清标题）。
pub fn leave_sequence() -> String {
    format!(
        "{DISABLE_KEYBOARD_PROTOCOL}{DISABLE_BRACKETED_PASTE}{DISABLE_MOUSE}{DISABLE_FOCUS_REPORTING}{CURSOR_DEFAULT}{SHOW_CURSOR}{LEAVE_ALTERNATE_SCREEN}{CLEAR_TERMINAL_TITLE}"
    )
}

/// 把一帧编码成与原版 `Screen.paint` 完全相同的字节序列。
pub fn paint_sequence(frame: &ScreenFrame) -> String {
    let mut out = String::with_capacity(frame.columns * frame.rows + 128);
    out.push_str(HIDE_CURSOR);
    out.push_str(BEGIN_SYNCHRONIZED_UPDATE);
    for (row, line) in frame.lines.iter().enumerate() {
        out.push_str(&move_cursor(row + 1, 1));
        out.push_str(RESET);
        out.push_str(ERASE_LINE);
        out.push_str(line);
    }
    for cell in &frame.cells {
        out.push_str(&move_cursor(cell.row, cell.column));
        out.push_str(&cell.text);
    }
    if frame.lines.len() < frame.rows {
        out.push_str(&move_cursor(frame.lines.len() + 1, 1));
        out.push_str(RESET);
        out.push_str(ERASE_BELOW);
    }
    if let Some(cursor) = frame.cursor {
        out.push_str(&move_cursor(cursor.row, cursor.column));
        out.push_str(SHOW_CURSOR);
    }
    out.push_str(END_SYNCHRONIZED_UPDATE);
    out
}

pub fn paint_to<W: Write>(writer: &mut W, frame: &ScreenFrame) -> io::Result<()> {
    writer.write_all(paint_sequence(frame).as_bytes())?;
    writer.flush()
}

/// 终端进/退会话封装：Drop 或显式 leave 都会恢复终端默认状态。
pub struct TerminalGuard {
    entered: bool,
}

impl TerminalGuard {
    pub fn enter<W: Write>(out: &mut W) -> io::Result<Self> {
        out.write_all(enter_sequence().as_bytes())?;
        out.flush()?;
        Ok(Self { entered: true })
    }

    pub fn leave<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        if self.entered {
            self.entered = false;
            out.write_all(leave_sequence().as_bytes())?;
            out.flush()?;
        }
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.entered {
            use std::io::Write as _;
            let mut out = io::stdout().lock();
            let _ = out.write_all(leave_sequence().as_bytes());
            let _ = out.flush();
            self.entered = false;
        }
    }
}
