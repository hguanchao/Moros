//! 对话流文本选区与复制，逐行对应 `app/transcript/selection.ts`。

use crate::render::transcript::style::{RESET, RESPONSE_INDENT};
use crate::render::transcript::types::{LineMeta, PLAIN_LINE_META, TranscriptView};
use crate::term::text::{character_width, display_width, graphemes};
use crate::term::theme::{SELECTION_BG, SELECTION_FG};

const DEFAULT_FG: &str = "\x1b[39m";
const DEFAULT_BG: &str = "\x1b[49m";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionPoint {
    pub line: usize,
    pub cell: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionRegion {
    pub anchor: SelectionPoint,
    pub focus: SelectionPoint,
}

pub fn selection_point(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
    column: usize,
) -> Option<SelectionPoint> {
    let line = super::scroll::line_index_at_row(view, height, scroll_top, row)?;
    if line >= view.lines.len() {
        return None;
    }
    let raw = view.lines.get(line).map(String::as_str).unwrap_or("");
    let width = visible_text_width(raw);
    let content_start = view
        .line_meta
        .get(line)
        .map(|m| m.content_start)
        .unwrap_or(0)
        .min(width.saturating_sub(1));
    let target = column.saturating_sub(1).min(width.saturating_sub(1));
    let cell = content_start.max(snap_to_grapheme(&strip_terminal_styles(raw), target));
    Some(SelectionPoint { line, cell })
}

pub fn snap_to_grapheme(plain: &str, column: usize) -> usize {
    let mut cell = 0usize;
    for ch in graphemes(plain) {
        let width = character_width(ch);
        if column < cell + width.max(1) {
            return cell;
        }
        cell += width;
    }
    cell
}

pub fn visible_text_width(line: &str) -> usize {
    display_width(strip_terminal_styles(line).trim_end())
}

pub fn selection_spans(selection: &SelectionRegion) -> bool {
    selection.anchor.line != selection.focus.line || selection.anchor.cell != selection.focus.cell
}

pub fn ordered_selection(selection: &SelectionRegion) -> (SelectionPoint, SelectionPoint) {
    let SelectionRegion { anchor, focus } = *selection;
    let reversed =
        anchor.line > focus.line || (anchor.line == focus.line && anchor.cell > focus.cell);
    if reversed {
        (focus, anchor)
    } else {
        (anchor, focus)
    }
}

pub fn selection_text(view: &TranscriptView, selection: &SelectionRegion) -> String {
    let (start, end) = ordered_selection(selection);
    let mut lines: Vec<String> = Vec::new();
    let last = end.line.min(view.lines.len().saturating_sub(1));
    for index in start.line..=last {
        if view.lines.is_empty() || start.line >= view.lines.len() {
            break;
        }
        let meta = view
            .line_meta
            .get(index)
            .copied()
            .unwrap_or(PLAIN_LINE_META);
        let raw = view.lines.get(index).map(String::as_str).unwrap_or("");
        let plain = strip_terminal_styles(raw);
        let width = visible_text_width(raw);
        let from = if index == start.line {
            start.cell.max(meta.content_start.min(width))
        } else {
            meta.content_start
        };
        let to = (if index == end.line {
            end.cell
        } else {
            width.saturating_sub(1)
        })
        .min(width.saturating_sub(1));
        let piece = if from > to {
            String::new()
        } else {
            slice_cells(&plain, from, to)
        };
        if meta.soft_wrap && !lines.is_empty() {
            if let Some(last) = lines.last_mut() {
                last.push_str(&piece);
            }
        } else {
            lines.push(piece);
        }
    }
    lines
        .iter()
        .map(|l| l.trim_end_matches([' ', '\t']).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionRange {
    pub from: usize,
    pub to: usize,
}

pub fn selection_range(
    line: usize,
    selection: &SelectionRegion,
    text_width: usize,
    content_start: usize,
) -> Option<SelectionRange> {
    let (start, end) = ordered_selection(selection);
    if line < start.line || line > end.line {
        return None;
    }
    if text_width <= content_start {
        return None;
    }
    let limit = text_width - 1;
    let from_cell = if line == start.line {
        start.cell.min(limit)
    } else {
        content_start
    };
    let from = from_cell.max(content_start);
    let to = (if line == end.line { end.cell } else { limit }).min(limit);
    if from > to {
        None
    } else {
        Some(SelectionRange { from, to })
    }
}

pub fn highlight_selection(line: &str, range: &SelectionRange) -> String {
    let mut out = String::with_capacity(line.len() + 64);
    let mut cell = 0usize;
    let mut active = false;
    let mut foreground = DEFAULT_FG.to_string();
    let mut background = DEFAULT_BG.to_string();

    let bytes = line.as_bytes();
    let mut index = 0usize;
    while index < line.len() {
        if bytes[index] == 0x1b {
            let length = escape_length(line, index);
            let sequence = &line[index..(index + length).min(line.len())];
            out.push_str(sequence);
            let (fg, bg) = sgr_colors(sequence);
            if let Some(f) = fg {
                foreground = f;
            }
            if let Some(b) = bg {
                background = b;
            }
            if active {
                out.push_str(SELECTION_FG);
                out.push_str(SELECTION_BG);
            }
            index += length;
            continue;
        }
        // 从当前字节位置取下一个完整字素
        let rest = &line[index..];
        let Some(ch) = unicode_segmentation::UnicodeSegmentation::graphemes(rest, true).next()
        else {
            break;
        };
        let width = character_width(ch);
        let selected = cell >= range.from && cell <= range.to;
        if selected != active {
            active = selected;
            if active {
                out.push_str(SELECTION_FG);
                out.push_str(SELECTION_BG);
            } else {
                out.push_str(&foreground);
                out.push_str(&background);
            }
        }
        out.push_str(ch);
        cell += width;
        index += ch.len();
    }
    if active {
        out.push_str(&foreground);
        out.push_str(&background);
    }
    out
}

fn sgr_colors(sequence: &str) -> (Option<String>, Option<String>) {
    if !sequence.starts_with("\x1b[") || !sequence.ends_with('m') {
        return (None, None);
    }
    let body = &sequence[2..sequence.len() - 1];
    if body.is_empty() {
        return (Some(DEFAULT_FG.to_string()), Some(DEFAULT_BG.to_string()));
    }
    let params: Vec<&str> = body.split(';').collect();
    let mut foreground: Option<String> = None;
    let mut background: Option<String> = None;
    let mut index = 0usize;
    while index < params.len() {
        let param = params[index];
        match param {
            "0" => {
                foreground = Some(DEFAULT_FG.to_string());
                background = Some(DEFAULT_BG.to_string());
            }
            "39" => foreground = Some(DEFAULT_FG.to_string()),
            "49" => background = Some(DEFAULT_BG.to_string()),
            "38" | "48" => {
                let mode = params.get(index + 1).copied();
                let mut color: Option<String> = None;
                if mode == Some("5") && params.get(index + 2).is_some() {
                    color = Some(format!("\x1b[{param};5;{}m", params[index + 2]));
                    index += 2;
                } else if mode == Some("2") && params.get(index + 4).is_some() {
                    color = Some(format!(
                        "\x1b[{param};2;{};{};{}m",
                        params[index + 2],
                        params[index + 3],
                        params[index + 4]
                    ));
                    index += 4;
                }
                if let Some(c) = color {
                    if param == "38" {
                        foreground = Some(c);
                    } else {
                        background = Some(c);
                    }
                }
            }
            _ => {
                if let Ok(code) = param.parse::<u32>() {
                    if (30..=37).contains(&code) || (90..=97).contains(&code) {
                        foreground = Some(format!("\x1b[{code}m"));
                    } else if (40..=47).contains(&code) || (100..=107).contains(&code) {
                        background = Some(format!("\x1b[{code}m"));
                    }
                }
            }
        }
        index += 1;
    }
    (foreground, background)
}

pub fn strip_terminal_styles(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut index = 0usize;
    while index < line.len() {
        if line.as_bytes()[index] != 0x1b {
            let ch = line[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
            continue;
        }
        index += escape_length(line, index);
    }
    out
}

pub(super) fn escape_length(line: &str, index: usize) -> usize {
    let bytes = line.as_bytes();
    let next = bytes.get(index + 1).copied();
    if next == Some(b'[') {
        let mut cursor = index + 2;
        while cursor < bytes.len() {
            let code = bytes[cursor];
            if (0x40..=0x7e).contains(&code) {
                return cursor - index + 1;
            }
            cursor += 1;
        }
        return line.len() - index;
    }
    if next == Some(b']') {
        let mut cursor = index + 2;
        while cursor < bytes.len() {
            if bytes[cursor] == 0x07 {
                return cursor - index + 1;
            }
            if bytes[cursor] == 0x1b && bytes.get(cursor + 1) == Some(&b'\\') {
                return cursor - index + 2;
            }
            cursor += 1;
        }
        return line.len() - index;
    }
    // 未识别的 ESC 序列：后随 ASCII 时沿用吞两字节旧行为；后随 UTF-8 多字节字符时只吞 ESC，
    // 否则步进会落到字符中间，后续 `&line[index..]` 切片直接 panic。
    if bytes.get(index + 1).is_some_and(|b| b.is_ascii()) {
        2
    } else {
        1
    }
}

fn slice_cells(text: &str, from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut cell = 0usize;
    for ch in graphemes(text) {
        let width = character_width(ch);
        if cell >= from && cell <= to {
            out.push_str(ch);
        }
        cell += width;
        if cell > to {
            break;
        }
    }
    out
}

#[allow(dead_code)]
fn _keep(_m: LineMeta) {
    let _ = (RESET, RESPONSE_INDENT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_escape_before_multibyte_text_does_not_panic() {
        let line = "\x1b中\x1b[31m红\x1b[0m";
        assert_eq!(strip_terminal_styles(line), "中红");
        assert_eq!(visible_text_width(line), 4);
    }

    #[test]
    fn highlight_selection_handles_escape_before_multibyte_text() {
        let out = highlight_selection("\x1b中文", &SelectionRange { from: 0, to: 3 });
        assert!(out.contains('中'));
        assert!(out.contains('文'));
    }

    #[test]
    fn escape_length_stays_on_char_boundaries_for_malformed_mixed_input() {
        let pieces = [
            "\x1b",
            "[31m",
            "]",
            "8;;https://x\x1b\\",
            "中",
            "文",
            "😀",
            "a",
            "\x07",
            "\x1b[",
            "0m",
        ];
        let mut seed = 0x9e3779b97f4a7c15u64;
        for _ in 0..200 {
            let mut line = String::new();
            for _ in 0..40 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                line.push_str(pieces[(seed as usize) % pieces.len()]);
            }
            let mut index = 0usize;
            while index < line.len() {
                if line.as_bytes()[index] == 0x1b {
                    let length = escape_length(&line, index);
                    assert!(length >= 1);
                    assert!(index + length <= line.len());
                    assert!(
                        line.is_char_boundary(index + length),
                        "escape_length left index inside a UTF-8 char: index={index} len={length} line={line:?}"
                    );
                    index += length;
                } else {
                    index += line[index..].chars().next().unwrap().len_utf8();
                }
            }
            let _ = strip_terminal_styles(&line);
            let _ = visible_text_width(&line);
            let _ = highlight_selection(&line, &SelectionRange { from: 0, to: 8 });
        }
    }
}
