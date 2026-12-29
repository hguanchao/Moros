//! 可见对话流的链接命中、键盘轮跳与高亮。
//!
//! Grok Build 在渲染时把链接区域记入 `VisibleLinkMap`；Moros 的对话流最终以
//! ANSI 字符串交付，Markdown 链接和工具路径都已经带 OSC 8 序列，因此直接解析
//! 当前可见行里的 OSC 8 目标即可得到与画面一致的命中区，无需改动各渲染器。

use crate::render::transcript::selection::escape_length;
use crate::term::text::character_width;
use crate::term::theme::{LINK_ACTIVE, LINK_ACTIVE_OFF};

/// 一条可见链接的屏幕列范围：`row` 为 1 基屏幕行，`[start, end)` 为 0 基显示列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkSegment {
    pub row: usize,
    pub start: usize,
    pub end: usize,
}

/// 一条逻辑链接（同一目标跨软换行时合并为一个轮跳项）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleLink {
    pub target: String,
    pub segments: Vec<LinkSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RawSegment {
    row: usize,
    start: usize,
    end: usize,
    target: String,
}

/// 从可见的 ANSI 行解析 OSC 8 链接并合并软换行片段。
pub fn build_visible_links(lines: &[String]) -> Vec<VisibleLink> {
    let mut rows: Vec<Vec<RawSegment>> = Vec::with_capacity(lines.len());
    let mut row_widths: Vec<usize> = Vec::with_capacity(lines.len());
    for (row0, line) in lines.iter().enumerate() {
        rows.push(parse_row_links(line, row0 + 1));
        let plain = crate::term::text::strip_ansi(line);
        row_widths.push(crate::term::text::display_width_raw(plain.trim_end()));
    }
    group_visible_links(rows, &row_widths)
}

fn parse_row_links(line: &str, row: usize) -> Vec<RawSegment> {
    let mut segments = Vec::new();
    let mut active: Option<(usize, String)> = None;
    let mut cell = 0usize;
    let mut index = 0usize;
    let bytes = line.as_bytes();
    while index < line.len() {
        if bytes[index] == 0x1b {
            let length = escape_length(line, index);
            let sequence = &line[index..(index + length).min(line.len())];
            if let Some(uri) = osc8_uri(sequence) {
                let uri = uri.trim();
                if uri.is_empty() {
                    close_segment(&mut segments, &mut active, row, cell);
                } else if let Some((start, current)) = active.as_ref() {
                    if current != uri {
                        close_segment(&mut segments, &mut active, row, cell);
                        active = Some((cell, uri.to_owned()));
                    } else {
                        // 同一链接内的样式切换（例如重置 SGR）不影响 OSC 8 区间。
                        let _ = start;
                    }
                } else {
                    active = Some((cell, uri.to_owned()));
                }
            }
            index += length;
            continue;
        }
        let rest = &line[index..];
        let Some(grapheme) =
            unicode_segmentation::UnicodeSegmentation::graphemes(rest, true).next()
        else {
            break;
        };
        cell += character_width(grapheme);
        index += grapheme.len();
    }
    close_segment(&mut segments, &mut active, row, cell);
    segments
}

fn close_segment(
    segments: &mut Vec<RawSegment>,
    active: &mut Option<(usize, String)>,
    row: usize,
    end: usize,
) {
    let Some((start, target)) = active.take() else {
        return;
    };
    if end > start {
        segments.push(RawSegment {
            row,
            start,
            end,
            target,
        });
    }
}

fn osc8_uri(sequence: &str) -> Option<&str> {
    let body = sequence.strip_prefix("\x1b]8;")?;
    let body = body
        .strip_suffix("\x07")
        .or_else(|| body.strip_suffix("\x1b\\"))?;
    let (_params, uri) = body.split_once(';')?;
    Some(uri)
}

fn group_visible_links(rows: Vec<Vec<RawSegment>>, row_widths: &[usize]) -> Vec<VisibleLink> {
    let mut links: Vec<VisibleLink> = Vec::new();
    // 上一行最后一个片段所属的链接、行号与列尾；下一行首片段同目标、首列开始且上一行
    // 链接恰好顶到行尾时，才视为软换行延续，避免相邻两行的独立同名链接被合并。
    let mut previous_row_last: Option<(usize, usize, usize)> = None;
    for (row0, spans) in rows.into_iter().enumerate() {
        let row = row0 + 1;
        let previous_row_width = row0.checked_sub(1).and_then(|i| row_widths.get(i)).copied();
        let mut current_row_last: Option<(usize, usize)> = None;
        let mut first_in_row = true;
        for span in spans {
            let continues_same_row = current_row_last.is_some_and(|(group, end)| {
                end == span.start && links[group].target == span.target
            });
            let continues_next_row = first_in_row
                && span.start == 0
                && previous_row_last.is_some_and(|(group, prev_row, prev_end)| {
                    prev_row + 1 == row
                        && previous_row_width == Some(prev_end)
                        && links[group].target == span.target
                });
            let group = if continues_same_row {
                let group = current_row_last.map(|(group, _)| group).unwrap_or(0);
                if let Some(segment) = links[group].segments.last_mut() {
                    segment.end = span.end;
                }
                group
            } else if continues_next_row {
                let group = previous_row_last.map(|(group, _, _)| group).unwrap_or(0);
                links[group].segments.push(LinkSegment {
                    row: span.row,
                    start: span.start,
                    end: span.end,
                });
                group
            } else {
                links.push(VisibleLink {
                    target: span.target.clone(),
                    segments: vec![LinkSegment {
                        row: span.row,
                        start: span.start,
                        end: span.end,
                    }],
                });
                links.len() - 1
            };
            current_row_last = Some((group, span.end));
            first_in_row = false;
        }
        previous_row_last = current_row_last.map(|(group, end)| (group, row, end));
    }
    links
}

impl VisibleLink {
    /// 1 基屏幕行、1 基终端列是否落在任一可见片段内。
    pub fn contains(&self, row: usize, column: usize) -> bool {
        if column == 0 {
            return false;
        }
        let cell = column - 1;
        self.segments
            .iter()
            .any(|segment| segment.row == row && cell >= segment.start && cell < segment.end)
    }
}

/// 在可见行上反显当前键盘高亮的链接；SGR 样式变化后重新应用反显。
pub fn highlight_link_segments(lines: &mut [String], segments: &[LinkSegment]) {
    for segment in segments {
        if segment.row == 0 || segment.row > lines.len() || segment.start >= segment.end {
            continue;
        }
        let line = &lines[segment.row - 1];
        lines[segment.row - 1] = highlight_range(line, segment.start, segment.end);
    }
}

fn highlight_range(line: &str, start: usize, end: usize) -> String {
    let mut out = String::with_capacity(line.len() + 32);
    let mut cell = 0usize;
    let mut active = false;
    let mut index = 0usize;
    let bytes = line.as_bytes();
    while index < line.len() {
        if bytes[index] == 0x1b {
            let length = escape_length(line, index);
            let sequence = &line[index..(index + length).min(line.len())];
            out.push_str(sequence);
            if active && sequence.starts_with("\x1b[") && sequence.ends_with('m') {
                out.push_str(LINK_ACTIVE);
            }
            index += length;
            continue;
        }
        let rest = &line[index..];
        let Some(grapheme) =
            unicode_segmentation::UnicodeSegmentation::graphemes(rest, true).next()
        else {
            break;
        };
        let width = character_width(grapheme);
        let inside = cell >= start && cell < end;
        if inside != active {
            active = inside;
            out.push_str(if active { LINK_ACTIVE } else { LINK_ACTIVE_OFF });
        }
        out.push_str(grapheme);
        cell += width;
        index += grapheme.len();
    }
    if active {
        out.push_str(LINK_ACTIVE_OFF);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::theme::PATH;

    fn osc8(target: &str, text: &str) -> String {
        format!("\x1b]8;;{target}\x1b\\{text}\x1b]8;;\x1b\\")
    }

    #[test]
    fn parses_single_and_multiple_links_with_visible_columns() {
        let line = format!(
            "看 {} 和 {} 结束",
            osc8("https://a.test", "文档"),
            osc8("https://b.test", "spec")
        );
        let links = build_visible_links(&[line]);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].target, "https://a.test");
        // “看 ” 宽 3 列，“文档” 宽 4 列。
        assert_eq!(
            links[0].segments,
            vec![LinkSegment {
                row: 1,
                start: 3,
                end: 7
            }]
        );
        assert!(links[0].contains(1, 4));
        assert!(!links[0].contains(1, 8));
        assert_eq!(links[1].target, "https://b.test");
        assert_eq!(
            links[1].segments,
            vec![LinkSegment {
                row: 1,
                start: 11,
                end: 15
            }]
        );
    }

    #[test]
    fn merges_adjacent_per_character_osc8_spans_on_same_row() {
        // Markdown 渲染器给每个字素单独套 OSC 8，命中区必须合并为一个连续链接。
        let line = format!(
            "{}{}{}",
            osc8("https://a.test", "f"),
            osc8("https://a.test", "i"),
            osc8("https://a.test", "r")
        );
        let links = build_visible_links(&[line]);
        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0].segments,
            vec![LinkSegment {
                row: 1,
                start: 0,
                end: 3
            }]
        );
    }

    #[test]
    fn merges_wrapped_link_segments_across_rows() {
        let first = format!("前缀 {}", osc8("https://a.test", "文档"));
        let second = format!("{} 续", osc8("https://a.test", "后段"));
        let links = build_visible_links(&[first, second]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].segments.len(), 2);
        assert_eq!(links[0].segments[1].row, 2);
    }

    #[test]
    fn separate_same_target_links_on_consecutive_rows_stay_separate() {
        let first = format!("- {}", osc8("https://a.test", "docs"));
        let second = format!("- {}", osc8("https://a.test", "docs"));
        let links = build_visible_links(&[first, second]);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].segments.len(), 1);
        assert_eq!(links[1].segments.len(), 1);
    }

    #[test]
    fn separate_same_target_links_on_one_row_stay_separate() {
        let line = format!(
            "{} {}",
            osc8("https://a.test", "一"),
            osc8("https://a.test", "二")
        );
        let links = build_visible_links(&[line]);
        assert_eq!(links.len(), 2);
    }

    #[test]
    fn malformed_escape_before_multibyte_text_does_not_panic() {
        let links = build_visible_links(&["\x1b中文".to_string()]);
        assert!(links.is_empty());
    }

    #[test]
    fn links_survive_malformed_mixed_escape_input() {
        let pieces = [
            "\x1b",
            "[31m",
            "]8;;https://x\x1b\\",
            "中",
            "文",
            "😀",
            "a",
            "\x07",
            "\x1b[",
            "0m",
        ];
        let mut seed = 0x2545f4914f6cdd1du64;
        for _ in 0..100 {
            let mut line = String::new();
            for _ in 0..30 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                line.push_str(pieces[(seed as usize) % pieces.len()]);
            }
            let links = build_visible_links(std::slice::from_ref(&line));
            let mut lines = vec![line];
            for link in &links {
                highlight_link_segments(&mut lines, &link.segments);
            }
        }
    }

    #[test]
    fn ignores_non_osc8_escapes_and_tracks_sgr_width() {
        let line = format!("{PATH}前{}后\x1b[0m", osc8("https://a.test", "链接"));
        let links = build_visible_links(&[line]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].segments[0].start, 2);
        assert_eq!(links[0].segments[0].end, 6);
    }

    #[test]
    fn highlight_range_reverses_only_link_cells_and_preserves_osc8() {
        let line = format!("前{}后", osc8("https://a.test", "link"));
        let links = build_visible_links(std::slice::from_ref(&line));
        let mut lines = vec![line];
        highlight_link_segments(&mut lines, &links[0].segments);
        let highlighted = &lines[0];
        assert!(highlighted.contains(LINK_ACTIVE));
        assert!(highlighted.contains(LINK_ACTIVE_OFF));
        // OSC 8 保留，前后文本不进入高亮。
        assert!(highlighted.starts_with("前\x1b]8;;https://a.test\x1b\\\x1b[7mlink"));
        assert!(highlighted.ends_with("\x1b]8;;\x1b\\\x1b[27m后"));
    }

    #[test]
    fn highlight_survives_sgr_reset_inside_link() {
        let line = "\x1b]8;;https://a.test\x1b\\ab\x1b[0mcd\x1b]8;;\x1b\\";
        let links = build_visible_links(&[line.to_owned()]);
        let mut lines = vec![line.to_owned()];
        highlight_link_segments(&mut lines, &links[0].segments);
        let highlighted = &lines[0];
        // SGR 重置后重新开启反显，保证“cd”仍高亮。
        assert!(highlighted.contains("\x1b[0m\x1b[7mcd"));
        assert!(highlighted.ends_with("\x1b]8;;\x1b\\\x1b[27m"));
    }
}
