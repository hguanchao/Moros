//! 输入框折行、光标几何与绘制，逐行对应 `kit/input.ts`。
//!
//! 所有偏移量统一用 Unicode 字符（`char`）下标，与 `App` 的 `InputBuffer.cursor` 一致。

use crate::term::text::{character_width, display_width, graphemes, truncate_to_width};
use crate::term::theme::{BORDER, RESET};

pub const PROMPT: &str = " › ";
pub const CONTINUATION: &str = "   ";
pub const DEFAULT_MAX_LINES: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputLineView {
    pub prefix: String,
    pub text: String,
    pub command_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputMetrics {
    pub prefix: String,
    pub text: String,
    pub column: usize,
    pub lines: Vec<InputLineView>,
    pub row: usize,
}

/// 相对整条输入字符串的字符起止区间 `[start, end)`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputRowSpan {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy)]
struct Segment {
    /// 相对本逻辑行的字符偏移。
    start: usize,
    end: usize,
    /// 字素簇下标。
    start_char: usize,
    end_char: usize,
}

pub fn input_metrics(
    value: &str,
    cursor: usize,
    width: usize,
    command_length: usize,
    max_lines: Option<usize>,
) -> InputMetrics {
    let columns = width;
    let max_lines = max_lines.unwrap_or(DEFAULT_MAX_LINES).max(1);
    let logical: Vec<&str> = value.split('\n').collect();
    let total_chars = value.chars().count();
    let mut cursor_at = cursor.min(total_chars);

    let mut line_index = 0usize;
    while line_index + 1 < logical.len() && cursor_at > logical[line_index].chars().count() {
        cursor_at -= logical[line_index].chars().count() + 1;
        line_index += 1;
    }
    offset_clamp(&mut cursor_at, logical[line_index].chars().count());

    let text_width = columns.saturating_sub(display_width(CONTINUATION) + 1);
    let mut lines: Vec<InputLineView> = Vec::new();
    let mut cursor_line = InputLineView {
        prefix: String::new(),
        text: String::new(),
        command_end: 0,
    };
    let mut cursor_row = 0usize;
    let mut cursor_prefix_width = 0usize;
    let mut cursor_width = 0usize;

    for (index, text) in logical.iter().enumerate() {
        let segments = wrap_line(text, text_width);
        let cursor_segment = if index == line_index {
            segment_at(&segments, cursor_at)
        } else {
            usize::MAX
        };
        let chars: Vec<char> = text.chars().collect();

        for (part, segment) in segments.iter().enumerate() {
            let raw_prefix = if lines.is_empty() {
                PROMPT
            } else {
                CONTINUATION
            };
            let prefix = truncate_to_width(raw_prefix, columns.saturating_sub(1));
            let prefix_width = display_width(&prefix);
            let seg_str: String = chars[segment.start..segment.end.min(chars.len())]
                .iter()
                .collect();
            let shown = truncate_to_width(&seg_str, text_width);
            let command_end = if index == 0 {
                command_length
                    .min(segment.end_char)
                    .saturating_sub(segment.start_char)
            } else {
                0
            };
            let line = InputLineView {
                prefix,
                text: shown,
                command_end,
            };
            if part == cursor_segment {
                cursor_line = line.clone();
                cursor_row = lines.len();
                cursor_prefix_width = prefix_width;
                cursor_width = if text_width == 0 {
                    0
                } else {
                    let sub: String = chars
                        [segment.start..cursor_at.min(segment.end).min(chars.len())]
                        .iter()
                        .collect();
                    display_width(&sub)
                };
            }
            lines.push(line);
        }
    }

    let start = cursor_row.saturating_sub(max_lines - 1);
    let end = (start + max_lines).min(lines.len());
    let visible_lines = lines[start..end].to_vec();
    let column = (cursor_prefix_width + cursor_width + 1).min(columns).max(1);
    let column = if columns == 0 { 1 } else { column };
    InputMetrics {
        prefix: cursor_line.prefix,
        text: cursor_line.text,
        column,
        lines: visible_lines,
        row: cursor_row.saturating_sub(start),
    }
}

fn offset_clamp(value: &mut usize, max: usize) {
    *value = (*value).min(max);
}

pub fn input_row_spans(value: &str, width: usize) -> Vec<InputRowSpan> {
    let text_width = width.saturating_sub(display_width(CONTINUATION) + 1);
    let mut rows = Vec::new();
    let mut offset = 0usize;
    for line in value.split('\n') {
        for seg in wrap_line(line, text_width) {
            rows.push(InputRowSpan {
                start: offset + seg.start,
                end: offset + seg.end,
            });
        }
        offset += line.chars().count() + 1;
    }
    rows
}

/// 沿可视行上下移动光标（`delta` 为 -1 或 1），对应 `widget/footer.ts` `moveInputRow`。
pub fn move_input_row(input: &str, cursor: usize, delta: isize, width: usize) -> Option<usize> {
    let rows = input_row_spans(input, width);
    if rows.is_empty() {
        return None;
    }
    let mut index = 0usize;
    for (row, span) in rows.iter().enumerate() {
        if span.start <= cursor {
            index = row;
        } else {
            break;
        }
    }
    let target_signed = index as isize + delta;
    if target_signed < 0 || target_signed >= rows.len() as isize {
        return None;
    }
    let target = target_signed as usize;
    let chars: Vec<char> = input.chars().collect();
    let current = rows[index];
    let start = current.start.min(chars.len());
    let end = cursor.min(current.end).min(chars.len());
    let slice: String = chars[start..end].iter().collect();
    let column = display_width(&slice);

    let row = rows[target];
    let r_start = row.start.min(chars.len());
    let r_end = row.end.min(chars.len());
    let r_str: String = chars[r_start..r_end].iter().collect();
    let mut offset = r_start;
    let mut used = 0usize;
    for g in graphemes(&r_str) {
        let w = character_width(g);
        if used + w > column {
            break;
        }
        used += w;
        offset += g.chars().count();
    }

    let next = rows.get(target + 1);
    if offset == row.end && offset > row.start && next.is_some_and(|n| n.start == row.end) {
        let last = graphemes(&r_str).last().map(|g| g.chars().count());
        if let Some(last_chars) = last {
            offset = offset.saturating_sub(last_chars);
        }
    }
    Some(offset.min(row.end))
}

pub fn input_height(value: &str, width: usize, max_lines: Option<usize>) -> usize {
    let limit = max_lines.unwrap_or(DEFAULT_MAX_LINES).max(1);
    let spans = input_row_spans(value, width).len();
    2 + limit.min(spans.max(1))
}

pub fn input_lines(
    value: &str,
    cursor: usize,
    focused: bool,
    command_length: usize,
    max_lines: Option<usize>,
    width: usize,
    frame_color: Option<&str>,
) -> Vec<String> {
    let default_frame = if focused {
        crate::term::theme::ACCENT
    } else {
        BORDER
    };
    let frame = frame_color.unwrap_or(default_frame);
    let metrics = input_metrics(value, cursor, width, command_length, max_lines);
    let rule = format!("{frame}{}{RESET}", "─".repeat(width));
    let mut out = Vec::with_capacity(metrics.lines.len() + 2);
    out.push(rule.clone());
    for line in &metrics.lines {
        let prefix = format!("{frame}{}\x1b[0m", line.prefix);
        let gs = graphemes(&line.text);
        let command: String = gs[..line.command_end.min(gs.len())].concat();
        let rest: String = gs[gs.len().min(line.command_end)..].concat();
        let body = if command.is_empty() {
            rest
        } else {
            format!("{frame}{command}{RESET}{rest}")
        };
        let used = display_width(&line.prefix) + display_width(&line.text);
        out.push(format!(
            "{prefix}{body}{}",
            " ".repeat(width.saturating_sub(used))
        ));
    }
    out.push(rule);
    out
}

fn wrap_line(text: &str, limit: usize) -> Vec<Segment> {
    let gs = graphemes(text);
    let total_chars = text.chars().count();
    if limit == 0 || gs.is_empty() {
        return vec![Segment {
            start: 0,
            end: total_chars,
            start_char: 0,
            end_char: gs.len(),
        }];
    }

    let mut segments = Vec::new();
    let mut start_g = 0usize;
    let mut start_c = 0usize;
    let mut used = 0usize;
    let mut char_unit = 0usize;

    for (index, g) in gs.iter().enumerate() {
        let w = character_width(g);
        if used + w > limit && index > start_g {
            segments.push(Segment {
                start: start_c,
                end: char_unit,
                start_char: start_g,
                end_char: index,
            });
            start_c = char_unit;
            start_g = index;
            used = 0;
        }
        used += w;
        char_unit += g.chars().count();
    }
    segments.push(Segment {
        start: start_c,
        end: total_chars,
        start_char: start_g,
        end_char: gs.len(),
    });
    segments
}

fn segment_at(segments: &[Segment], offset: usize) -> usize {
    let mut found = 0usize;
    for (index, seg) in segments.iter().enumerate() {
        if seg.start <= offset {
            found = index;
        } else {
            break;
        }
    }
    found
}
