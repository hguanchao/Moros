//! 语义选区（对齐 Grok Build `text_selection.rs` 的 word_select 模式，默认常开）：
//! 双击选词/URL、三击选整段（预折行逻辑行），表格内三击选单元格、边框三击选整表 TSV。

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::render::transcript::selection::{SelectionPoint, strip_terminal_styles};
use crate::render::transcript::table::{CellRef, TableGeometry, slice_display_cols};
use crate::render::transcript::types::{LineMeta, PLAIN_LINE_META, TranscriptView};
use crate::term::text::{character_width, display_width, graphemes};

/// 与 tmux 默认 word-separators 一致：除下划线外的所有可打印 ASCII 标点。
pub const DEFAULT_WORD_SEPARATORS: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^`{|}~";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticSelection {
    pub anchor: SelectionPoint,
    pub focus: SelectionPoint,
    pub text: String,
}

pub fn semantic_selection(
    view: &TranscriptView,
    hit: SelectionPoint,
    click_count: u8,
) -> Option<SemanticSelection> {
    match click_count {
        0 | 1 => None,
        2 => select_word(view, hit),
        _ => select_cell(view, hit).or_else(|| select_paragraph(view, hit)),
    }
}

// ── 词 / URL 边界 ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Whitespace,
    Separator,
}

fn classify_grapheme(grapheme: &str, separators: &str) -> CharClass {
    match grapheme.chars().next() {
        Some(c) if c.is_whitespace() => CharClass::Whitespace,
        Some(c) if separators.contains(c) => CharClass::Separator,
        _ => CharClass::Word,
    }
}

/// 按 tmux 三分类（空白 / 分隔符 / 词）求显示列处的词边界。
pub fn word_boundaries_at_col(text: &str, col: usize, separators: &str) -> Range<usize> {
    let mut segments: Vec<(usize, usize, CharClass)> = Vec::new();
    let mut current_col = 0usize;
    for grapheme in graphemes(text) {
        let width = character_width(grapheme);
        if width == 0 {
            continue;
        }
        let next_col = current_col + width;
        segments.push((
            current_col,
            next_col,
            classify_grapheme(grapheme, separators),
        ));
        current_col = next_col;
    }
    if segments.is_empty() {
        return 0..0;
    }
    let target_idx = segments
        .iter()
        .position(|(start, end, _)| col >= *start && col < *end)
        .unwrap_or(segments.len() - 1);
    let Some(&(_, _, target_class)) = segments.get(target_idx) else {
        return 0..0;
    };
    let mut left = target_idx;
    while left > 0
        && segments
            .get(left - 1)
            .is_some_and(|(_, _, class)| *class == target_class)
    {
        left -= 1;
    }
    let mut right = target_idx;
    while right + 1 < segments.len()
        && segments
            .get(right + 1)
            .is_some_and(|(_, _, class)| *class == target_class)
    {
        right += 1;
    }
    match (segments.get(left), segments.get(right)) {
        (Some(&(start, _, _)), Some(&(_, end, _))) => start..end,
        _ => 0..0,
    }
}

static URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:https?|ftp|file)://[^\s\x{00}-\x{1f}]+").expect("URL regex must compile")
});

const TRAILING_URL_PUNCT: &[char] = &['.', ',', ':', ';', '!', '?', ')', ']', '}', '>', '"', '\''];

fn strip_trailing_url_punctuation(url: &str) -> &str {
    let mut end = url.len();
    while let Some(prefix) = url.get(..end) {
        let last = match prefix.chars().next_back() {
            Some(c) if TRAILING_URL_PUNCT.contains(&c) => c,
            _ => break,
        };
        if let Some(open) = match last {
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            '>' => Some('<'),
            _ => None,
        } {
            let opens = prefix.chars().filter(|&c| c == open).count();
            let closes = prefix.chars().filter(|&c| c == last).count();
            if opens >= closes {
                break;
            }
        }
        end -= last.len_utf8();
    }
    url.get(..end).unwrap_or("")
}

/// 命中显示列处的 URL 区间（剥离尾部标点，保留配对的右括号）。
pub fn url_range_at_col(text: &str, col: usize) -> Option<Range<usize>> {
    for m in URL_RE.find_iter(text) {
        let Some(prefix) = text.get(..m.start()) else {
            continue;
        };
        let col_start = display_width(prefix);
        let url = strip_trailing_url_punctuation(m.as_str());
        if url
            .find("://")
            .and_then(|i| url.get(i + 3..))
            .is_some_and(str::is_empty)
        {
            continue;
        }
        let col_end = col_start + display_width(url);
        if col >= col_start && col < col_end {
            return Some(col_start..col_end);
        }
    }
    None
}

fn word_or_url_slice(text: &str, col: usize) -> Option<(Range<usize>, String)> {
    let range = url_range_at_col(text, col)
        .unwrap_or_else(|| word_boundaries_at_col(text, col, DEFAULT_WORD_SEPARATORS));
    if range.is_empty() {
        return None;
    }
    let sliced = slice_display_cols(text, range.start, range.end);
    if sliced.is_empty() {
        None
    } else {
        Some((range, sliced))
    }
}

// ── 逻辑行分组与片段拼接 ─────────────────────────────────────────────────────

fn meta_at(view: &TranscriptView, line: usize) -> LineMeta {
    view.line_meta.get(line).copied().unwrap_or(PLAIN_LINE_META)
}

fn line_continues_from(view: &TranscriptView, prev: usize, cur: usize) -> bool {
    let prev_meta = meta_at(view, prev);
    let cur_meta = meta_at(view, cur);
    cur_meta.soft_wrap
        || (cur_meta.wrap_group.is_some() && cur_meta.wrap_group == prev_meta.wrap_group)
}

fn line_group_bounds(view: &TranscriptView, line: usize) -> (usize, usize) {
    let mut start = line;
    while start > 0 && line_continues_from(view, start - 1, start) {
        start -= 1;
    }
    let mut end = line;
    while end + 1 < view.lines.len() && line_continues_from(view, end, end + 1) {
        end += 1;
    }
    (start, end)
}

struct Fragment {
    line: usize,
    start_cell: usize,
    text: String,
    joiner_before: &'static str,
    concat_start: usize,
    concat_end: usize,
}

impl Fragment {
    fn width(&self) -> usize {
        self.concat_end.saturating_sub(self.concat_start)
    }
}

fn first_non_space_cell(text: &str) -> Option<usize> {
    let mut col = 0usize;
    for grapheme in graphemes(text) {
        if !grapheme.trim().is_empty() {
            return Some(col);
        }
        col += character_width(grapheme);
    }
    None
}

fn build_fragments(view: &TranscriptView, first: usize, last: usize) -> Vec<Fragment> {
    let mut fragments = Vec::new();
    for line in first..=last {
        let raw = view.lines.get(line).map(String::as_str).unwrap_or("");
        let plain = strip_terminal_styles(raw);
        let visible_end = display_width(plain.trim_end());
        if visible_end == 0 {
            continue;
        }
        let meta = meta_at(view, line);
        let start_cell = if line == first {
            meta.content_start.min(visible_end.saturating_sub(1))
        } else if meta.wrap_group.is_some() {
            first_non_space_cell(&plain).unwrap_or(visible_end)
        } else {
            meta.content_start.min(visible_end.saturating_sub(1))
        };
        if start_cell >= visible_end {
            continue;
        }
        let text = slice_display_cols(&plain, start_cell, visible_end);
        if text.is_empty() {
            continue;
        }
        let joiner_before = if fragments.is_empty() {
            ""
        } else if meta.wrap_group.is_some() && meta.join_space_before {
            " "
        } else {
            ""
        };
        fragments.push(Fragment {
            line,
            start_cell,
            text,
            joiner_before,
            concat_start: 0,
            concat_end: 0,
        });
    }
    fragments
}

fn layout_concat(fragments: &mut [Fragment]) -> String {
    let mut concat = String::new();
    let mut col = 0usize;
    for fragment in fragments {
        if !concat.is_empty() {
            concat.push_str(fragment.joiner_before);
            col += display_width(fragment.joiner_before);
        }
        fragment.concat_start = col;
        concat.push_str(&fragment.text);
        col += display_width(&fragment.text);
        fragment.concat_end = col;
    }
    concat
}

fn fragment_cell_for_offset(fragment: &Fragment, offset: usize) -> SelectionPoint {
    SelectionPoint {
        line: fragment.line,
        cell: fragment.start_cell + offset,
    }
}

fn fragment_endpoint(fragment: &Fragment) -> Option<SelectionPoint> {
    let width = fragment.width();
    (width > 0).then(|| fragment_cell_for_offset(fragment, width - 1))
}

fn map_start_endpoint(fragments: &[Fragment], col: usize) -> Option<SelectionPoint> {
    for fragment in fragments {
        if fragment.width() == 0 {
            continue;
        }
        if col < fragment.concat_end {
            if col < fragment.concat_start {
                return Some(SelectionPoint {
                    line: fragment.line,
                    cell: fragment.start_cell,
                });
            }
            return Some(fragment_cell_for_offset(
                fragment,
                col - fragment.concat_start,
            ));
        }
    }
    None
}

fn map_end_endpoint(fragments: &[Fragment], last_col: usize) -> Option<SelectionPoint> {
    for (index, fragment) in fragments.iter().enumerate() {
        if fragment.width() == 0 {
            continue;
        }
        if last_col < fragment.concat_end {
            if last_col < fragment.concat_start {
                return fragments
                    .get(index.checked_sub(1)?)
                    .and_then(fragment_endpoint);
            }
            return Some(fragment_cell_for_offset(
                fragment,
                last_col - fragment.concat_start,
            ));
        }
    }
    fragments.iter().rev().find_map(fragment_endpoint)
}

// ── 表格辅助 ────────────────────────────────────────────────────────────────

fn stripped_line(view: &TranscriptView, line: usize) -> Option<String> {
    let raw = view.lines.get(line)?;
    Some(strip_terminal_styles(raw).trim_end().to_string())
}

fn table_at(view: &TranscriptView, line: usize) -> Option<TableGeometry> {
    let plain = stripped_line(view, line)?;
    if !plain.chars().any(|c| matches!(c, '┌' | '├' | '└' | '│')) {
        return None;
    }
    TableGeometry::detect(|index| stripped_line(view, index), line)
}

fn select_table_word(
    view: &TranscriptView,
    geometry: &TableGeometry,
    hit: SelectionPoint,
) -> Option<SemanticSelection> {
    let cell = geometry.cell_at(hit.line, hit.cell)?;
    let band = geometry.band(cell.col);
    if band.is_empty() {
        return None;
    }
    let line = stripped_line(view, hit.line)?;
    let local = slice_display_cols(&line, band.start, band.end);
    let trimmed = local.trim_end();
    let width = display_width(trimmed);
    if width == 0 {
        return None;
    }
    let local_col = hit
        .cell
        .saturating_sub(band.start)
        .min(width.saturating_sub(1));
    let (range, text) = word_or_url_slice(trimmed, local_col)?;
    Some(SemanticSelection {
        anchor: SelectionPoint {
            line: hit.line,
            cell: band.start + range.start,
        },
        focus: SelectionPoint {
            line: hit.line,
            cell: band.start + range.end.saturating_sub(1),
        },
        text,
    })
}

fn select_cell(view: &TranscriptView, hit: SelectionPoint) -> Option<SemanticSelection> {
    let geometry = table_at(view, hit.line)?;
    let text_at = |line: usize| stripped_line(view, line);
    if let Some(cell) = geometry.cell_at(hit.line, hit.cell) {
        let band = geometry.band(cell.col);
        let lines = geometry.row_lines(cell.row);
        if band.is_empty() || lines.is_empty() {
            return None;
        }
        let text = geometry.cell_text(cell, text_at);
        return Some(SemanticSelection {
            anchor: SelectionPoint {
                line: lines.start,
                cell: band.start,
            },
            focus: SelectionPoint {
                line: lines.end - 1,
                cell: band.end - 1,
            },
            text,
        });
    }
    // 边框/分隔行三击：整表 TSV 快捷方式。
    let last = CellRef {
        row: geometry.n_rows().checked_sub(1)?,
        col: geometry.n_cols().checked_sub(1)?,
    };
    let text = geometry.grid_tsv(CellRef { row: 0, col: 0 }, last, text_at);
    let first_lines = geometry.row_lines(0);
    let last_lines = geometry.row_lines(last.row);
    let first_band = geometry.band(0);
    let last_band = geometry.band(last.col);
    if first_lines.is_empty()
        || last_lines.is_empty()
        || first_band.is_empty()
        || last_band.is_empty()
    {
        return None;
    }
    Some(SemanticSelection {
        anchor: SelectionPoint {
            line: first_lines.start,
            cell: first_band.start,
        },
        focus: SelectionPoint {
            line: last_lines.end - 1,
            cell: last_band.end - 1,
        },
        text,
    })
}

// ── 双击选词 / 三击选整段 ──────────────────────────────────────────────────

fn select_word(view: &TranscriptView, hit: SelectionPoint) -> Option<SemanticSelection> {
    if let Some(geometry) = table_at(view, hit.line) {
        if geometry.cell_at(hit.line, hit.cell).is_some() {
            return select_table_word(view, &geometry, hit);
        }
        return None;
    }
    let (first, last) = line_group_bounds(view, hit.line);
    let mut fragments = build_fragments(view, first, last);
    if fragments.is_empty() {
        return None;
    }
    let concat = layout_concat(&mut fragments);
    let fragment = fragments.iter().find(|f| f.line == hit.line)?;
    let width = fragment.width();
    if width == 0 {
        return None;
    }
    let local_col = hit
        .cell
        .saturating_sub(fragment.start_cell)
        .min(width.saturating_sub(1));
    let hit_col = fragment.concat_start + local_col;
    let (range, text) = word_or_url_slice(&concat, hit_col)?;
    let anchor = map_start_endpoint(&fragments, range.start)?;
    let focus = map_end_endpoint(&fragments, range.end.saturating_sub(1))?;
    if (anchor.line, anchor.cell) > (focus.line, focus.cell) {
        return None;
    }
    Some(SemanticSelection {
        anchor,
        focus,
        text,
    })
}

fn select_paragraph(view: &TranscriptView, hit: SelectionPoint) -> Option<SemanticSelection> {
    let (first, last) = line_group_bounds(view, hit.line);
    let mut fragments = build_fragments(view, first, last);
    let concat = layout_concat(&mut fragments);
    if concat.trim().is_empty() {
        return None;
    }
    let first_fragment = fragments.first()?;
    let last_fragment = fragments.last()?;
    let anchor = SelectionPoint {
        line: first_fragment.line,
        cell: first_fragment.start_cell,
    };
    let focus = fragment_endpoint(last_fragment)?;
    Some(SemanticSelection {
        anchor,
        focus,
        text: concat,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::transcript::types::{TranscriptLine, TranscriptMarkdown, TranscriptTurn};
    use crate::render::transcript::view::build_transcript_view;

    fn view_with_markdown(text: &str, terminal_width: usize) -> TranscriptView {
        let turn = TranscriptTurn {
            prompt: String::new(),
            response: vec![TranscriptLine::Markdown(TranscriptMarkdown {
                text: text.to_owned(),
                streaming: false,
            })],
        };
        build_transcript_view(terminal_width, &[turn], None, 0.0)
    }

    fn find_point(view: &TranscriptView, needle: &str) -> SelectionPoint {
        for (line, raw) in view.lines.iter().enumerate() {
            let plain = strip_terminal_styles(raw);
            if let Some(byte_idx) = plain.find(needle) {
                let cell = display_width(&plain[..byte_idx]);
                return SelectionPoint { line, cell };
            }
        }
        panic!("missing text {needle:?} in {:?}", view.lines);
    }

    fn find_line_containing(view: &TranscriptView, needle: &str) -> usize {
        view.lines
            .iter()
            .position(|raw| strip_terminal_styles(raw).contains(needle))
            .unwrap_or_else(|| panic!("missing line {needle:?}"))
    }

    #[test]
    fn word_boundaries_follow_tmux_classes() {
        assert_eq!(
            word_boundaries_at_col("hello-world", 0, DEFAULT_WORD_SEPARATORS),
            0..5
        );
        assert_eq!(
            word_boundaries_at_col("hello-world", 6, DEFAULT_WORD_SEPARATORS),
            6..11
        );
        assert_eq!(
            word_boundaries_at_col("hello_world", 0, DEFAULT_WORD_SEPARATORS),
            0..11
        );
        assert_eq!(
            word_boundaries_at_col("a/b", 0, DEFAULT_WORD_SEPARATORS),
            0..1
        );
        assert_eq!(
            word_boundaries_at_col("user@host", 0, DEFAULT_WORD_SEPARATORS),
            0..4
        );
        assert_eq!(
            word_boundaries_at_col("user@host", 5, DEFAULT_WORD_SEPARATORS),
            5..9
        );
        assert_eq!(
            word_boundaries_at_col("你好，世界", 0, DEFAULT_WORD_SEPARATORS),
            0..10
        );
    }

    #[test]
    fn url_range_strips_trailing_punctuation_and_keeps_balanced_brackets() {
        let text = "see (https://example.com/path).";
        let range = url_range_at_col(text, 6).expect("url hit");
        assert_eq!(
            slice_display_cols(text, range.start, range.end),
            "https://example.com/path"
        );
        assert!(url_range_at_col("no links here", 0).is_none());
    }

    #[test]
    fn double_click_selects_word_and_full_wrapped_identifier() {
        let view = view_with_markdown("alpha beta supercalifragilisticexpialidocious omega", 20);
        let beta = find_point(&view, "beta");
        let selection = semantic_selection(&view, beta, 2).expect("word selection");
        assert_eq!(selection.text, "beta");

        let hit = find_point(&view, "expiali");
        let selection = semantic_selection(&view, hit, 2).expect("wrapped word selection");
        assert_eq!(selection.text, "supercalifragilisticexpialidocious");
    }

    #[test]
    fn double_click_prefers_url_over_word_chunks() {
        let view = view_with_markdown("visit https://example.com/docs now", 60);
        let hit = find_point(&view, "example");
        let selection = semantic_selection(&view, hit, 2).expect("url selection");
        assert_eq!(selection.text, "https://example.com/docs");
    }

    #[test]
    fn triple_click_selects_wrapped_paragraph_but_not_next_paragraph() {
        let view = view_with_markdown(
            "alpha beta gamma delta epsilon zeta eta theta\n\nsecond paragraph here",
            22,
        );
        let hit = find_point(&view, "epsilon");
        let selection = semantic_selection(&view, hit, 3).expect("paragraph selection");
        assert_eq!(
            selection.text,
            "alpha beta gamma delta epsilon zeta eta theta"
        );
    }

    #[test]
    fn triple_click_on_bullet_selects_only_that_item() {
        let view = view_with_markdown(
            "- first item wraps across several rows for testing\n- second item",
            22,
        );
        let hit = find_point(&view, "wraps");
        let selection = semantic_selection(&view, hit, 3).expect("item selection");
        assert!(selection.text.starts_with("• first item"));
        assert!(!selection.text.contains("second item"));
    }

    const TABLE_MD: &str = "| Name | Role |\n| --- | --- |\n| Alice | Eng |\n| Bob | Design |";

    #[test]
    fn table_double_click_selects_word_inside_cell_only() {
        let view = view_with_markdown(TABLE_MD, 60);
        let hit = find_point(&view, "Alice");
        let selection = semantic_selection(&view, hit, 2).expect("table word");
        assert_eq!(selection.text, "Alice");
        assert_eq!(selection.anchor.line, selection.focus.line);
    }

    #[test]
    fn triple_click_selects_table_cell_and_border_selects_whole_table_tsv() {
        let view = view_with_markdown(TABLE_MD, 60);
        let hit = find_point(&view, "Eng");
        let cell = semantic_selection(&view, hit, 3).expect("cell selection");
        assert_eq!(cell.text, "Eng");

        let divider = find_line_containing(&view, "├");
        let border_hit = SelectionPoint {
            line: divider,
            cell: view.line_meta[divider].content_start,
        };
        let whole = semantic_selection(&view, border_hit, 3).expect("whole table");
        assert_eq!(whole.text, "Name\tRole\nAlice\tEng\nBob\tDesign");
    }
}
