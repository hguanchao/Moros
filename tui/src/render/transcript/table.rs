//! 框线表格网格检测（对齐 Grok Build `scrollback/table_geometry.rs`）：
//! 三击时按单元格/整表复制，检测失败回退线性段落选择。

use std::ops::Range;

use crate::term::text::{character_width, display_width, graphemes};

/// 表格内单元格坐标：`row` 为逻辑行（表头为第 0 行），`col` 从左到右。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRef {
    pub row: usize,
    pub col: usize,
}

/// 一张框线表格的网格几何；行号为视图逻辑行，列号为显示列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableGeometry {
    line_range: Range<usize>,
    junction_cols: Vec<usize>,
    rows: Vec<Range<usize>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BorderKind {
    Top,
    Divider,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GridLine {
    Border { kind: BorderKind },
    Content,
    Other,
}

const BAR: char = '\u{2502}';

fn is_prefix_char(c: char) -> bool {
    c == ' ' || c == BAR
}

fn grapheme_cols(text: &str) -> Vec<(usize, char)> {
    let mut col = 0usize;
    let mut out = Vec::new();
    for grapheme in graphemes(text) {
        let width = character_width(grapheme);
        if width == 0 {
            continue;
        }
        out.push((col, grapheme.chars().next().unwrap_or(' ')));
        col += width;
    }
    out
}

/// 切片：取显示列 `[from, to)` 覆盖的字素。
pub fn slice_display_cols(text: &str, from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    for grapheme in graphemes(text) {
        let width = character_width(grapheme);
        if width == 0 {
            continue;
        }
        if col >= from && col < to {
            out.push_str(grapheme);
        }
        col += width;
        if col >= to {
            break;
        }
    }
    out
}

fn parse_border_row(text: &str) -> Option<(Vec<usize>, BorderKind)> {
    const TOP: (char, char, char) = ('\u{250C}', '\u{252C}', '\u{2510}');
    const DIVIDER: (char, char, char) = ('\u{251C}', '\u{253C}', '\u{2524}');
    const BOTTOM: (char, char, char) = ('\u{2514}', '\u{2534}', '\u{2518}');
    const H: char = '\u{2500}';

    let mut junctions = Vec::new();
    let mut family: Option<BorderKind> = None;
    let mut closed = false;

    for (col, c) in grapheme_cols(text) {
        match family {
            None => {
                let found = if c == TOP.0 {
                    Some(BorderKind::Top)
                } else if c == DIVIDER.0 {
                    Some(BorderKind::Divider)
                } else if c == BOTTOM.0 {
                    Some(BorderKind::Bottom)
                } else if is_prefix_char(c) {
                    None
                } else {
                    return None;
                };
                if let Some(kind) = found {
                    family = Some(kind);
                    junctions.push(col);
                }
            }
            Some(kind) => {
                if closed {
                    return None;
                }
                let (middle, close) = match kind {
                    BorderKind::Top => (TOP.1, TOP.2),
                    BorderKind::Divider => (DIVIDER.1, DIVIDER.2),
                    BorderKind::Bottom => (BOTTOM.1, BOTTOM.2),
                };
                if c == middle {
                    junctions.push(col);
                } else if c == close {
                    junctions.push(col);
                    closed = true;
                } else if c != H {
                    return None;
                }
            }
        }
    }

    if !closed || junctions.len() < 2 {
        return None;
    }
    Some((junctions, family.expect("closed implies family")))
}

fn is_content_row(text: &str, junctions: &[usize]) -> bool {
    let (Some(&left), Some(&right)) = (junctions.first(), junctions.last()) else {
        return false;
    };
    let mut needed = junctions.iter().peekable();
    let mut last_col = 0usize;
    for (col, c) in grapheme_cols(text) {
        last_col = col;
        if col < left && !is_prefix_char(c) {
            return false;
        }
        if col > right {
            return false;
        }
        if needed.peek() == Some(&&col) {
            if c != BAR {
                return false;
            }
            needed.next();
        }
    }
    needed.peek().is_none() && last_col == right
}

fn classify(text: &str, junctions: &[usize]) -> GridLine {
    if let Some((j, kind)) = parse_border_row(text) {
        if j == junctions {
            return GridLine::Border { kind };
        }
        return GridLine::Other;
    }
    if is_content_row(text, junctions) {
        return GridLine::Content;
    }
    GridLine::Other
}

impl TableGeometry {
    /// 检测包含 `at_line` 的完整框线表格；`text_at` 应返回去除样式与尾部空白的行文本。
    pub fn detect(text_at: impl Fn(usize) -> Option<String>, at_line: usize) -> Option<Self> {
        let anchor_text = text_at(at_line)?;
        let junctions: Vec<usize> = if let Some((j, _)) = parse_border_row(&anchor_text) {
            j
        } else {
            const MAX_JUNCTION_SEARCH: usize = 400;
            let mut found: Option<Vec<usize>> = None;
            let mut line = at_line;
            while line > 0 && at_line - line < MAX_JUNCTION_SEARCH {
                line -= 1;
                let Some(text) = text_at(line) else {
                    break;
                };
                if let Some((j, _)) = parse_border_row(&text) {
                    found = Some(j);
                    break;
                }
                if !text.chars().next().is_some_and(is_prefix_char) {
                    break;
                }
            }
            found?
        };

        let mut top = at_line;
        loop {
            let text = text_at(top)?;
            match classify(&text, &junctions) {
                GridLine::Border {
                    kind: BorderKind::Top,
                } => break,
                GridLine::Border {
                    kind: BorderKind::Bottom,
                } if top < at_line => return None,
                GridLine::Border { .. } | GridLine::Content if top > 0 => top -= 1,
                _ => return None,
            }
        }
        let mut bottom = at_line;
        loop {
            let text = text_at(bottom)?;
            match classify(&text, &junctions) {
                GridLine::Border {
                    kind: BorderKind::Bottom,
                } => break,
                GridLine::Border {
                    kind: BorderKind::Top,
                } if bottom > at_line => return None,
                GridLine::Border { .. } | GridLine::Content => bottom += 1,
                GridLine::Other => return None,
            }
        }

        let mut rows = Vec::new();
        let mut run_start: Option<usize> = None;
        for line in top..=bottom {
            let text = text_at(line)?;
            match classify(&text, &junctions) {
                GridLine::Content => {
                    run_start.get_or_insert(line);
                }
                GridLine::Border { .. } => {
                    if let Some(start) = run_start.take() {
                        rows.push(start..line);
                    }
                }
                GridLine::Other => return None,
            }
        }
        if rows.is_empty() {
            return None;
        }
        Some(Self {
            line_range: top..bottom + 1,
            junction_cols: junctions,
            rows,
        })
    }

    pub fn line_range(&self) -> Range<usize> {
        self.line_range.clone()
    }

    pub fn n_cols(&self) -> usize {
        self.junction_cols.len() - 1
    }

    pub fn n_rows(&self) -> usize {
        self.rows.len()
    }

    pub fn row_of_line(&self, line: usize) -> Option<usize> {
        self.rows.iter().position(|row| row.contains(&line))
    }

    pub fn row_lines(&self, row: usize) -> Range<usize> {
        self.rows.get(row).cloned().unwrap_or(0..0)
    }

    /// 某列单元格内部的显示列区间（不含两侧 `│`，含内边距）。
    pub fn band(&self, col: usize) -> Range<usize> {
        let Some(&left) = self.junction_cols.get(col) else {
            return 0..0;
        };
        let Some(&right) = self.junction_cols.get(col + 1) else {
            return 0..0;
        };
        left.saturating_add(1)..right
    }

    /// `line` 内容行上 `col` 所在的单元格；边框/分隔行或列在网格外时返回 None。
    pub fn cell_at(&self, line: usize, col: usize) -> Option<CellRef> {
        let row = self.row_of_line(line)?;
        let &first = self.junction_cols.first()?;
        let &last = self.junction_cols.last()?;
        if col < first || col > last {
            return None;
        }
        let index = match self.junction_cols.iter().rposition(|&j| j <= col) {
            Some(index) if index == self.junction_cols.len() - 1 => self.n_cols() - 1,
            Some(index) => index,
            None => 0,
        };
        Some(CellRef { row, col: index })
    }

    pub fn cell_text(&self, cell: CellRef, text_at: impl Fn(usize) -> Option<String>) -> String {
        if self.n_cols() == 0 || cell.row >= self.n_rows() || cell.col >= self.n_cols() {
            return String::new();
        }
        let band = self.band(cell.col);
        let mut joiner = WrappedCellJoiner::new(band.end.saturating_sub(band.start));
        for line in self.row_lines(cell.row) {
            let Some(text) = text_at(line) else {
                continue;
            };
            let slice = slice_display_cols(&text, band.start, band.end);
            joiner.push(&slice, slice.trim());
        }
        joiner.into_string()
    }

    /// 矩形单元格范围（顺序无关）的 TSV：单元格以制表符连接，行以换行连接。
    pub fn grid_tsv(
        &self,
        a: CellRef,
        b: CellRef,
        text_at: impl Fn(usize) -> Option<String>,
    ) -> String {
        let (r0, r1) = (a.row.min(b.row), a.row.max(b.row));
        let (c0, c1) = (a.col.min(b.col), a.col.max(b.col));
        let mut out_rows = Vec::new();
        for row in r0..=r1 {
            let cells: Vec<String> = (c0..=c1)
                .map(|col| {
                    self.cell_text(CellRef { row, col }, &text_at)
                        .replace('\t', " ")
                })
                .collect();
            out_rows.push(cells.join("\t"));
        }
        out_rows.join("\n")
    }
}

struct WrappedCellJoiner {
    content_width: usize,
    out: String,
    left_filled: bool,
}

impl WrappedCellJoiner {
    fn new(band_width: usize) -> Self {
        Self {
            content_width: band_width.saturating_sub(2),
            out: String::new(),
            left_filled: false,
        }
    }

    fn push(&mut self, full_band_slice: &str, fragment: &str) {
        if fragment.is_empty() {
            self.left_filled = false;
            return;
        }
        let filled = fragment_fills_content_width(full_band_slice.trim(), self.content_width);
        append_wrapped_cell_fragment(&mut self.out, fragment, self.left_filled);
        self.left_filled = filled;
    }

    fn into_string(self) -> String {
        self.out
    }
}

fn append_wrapped_cell_fragment(out: &mut String, fragment: &str, left_filled: bool) {
    if fragment.is_empty() {
        return;
    }
    if !out.is_empty() && !is_token_continuation(out, fragment, left_filled) {
        out.push(' ');
    }
    out.push_str(fragment);
}

fn fragment_fills_content_width(fragment: &str, content_width: usize) -> bool {
    let width = display_width(fragment);
    if width == content_width {
        return true;
    }
    width + 1 == content_width
        && graphemes(fragment)
            .iter()
            .any(|grapheme| character_width(grapheme) >= 2)
}

fn is_token_continuation(left: &str, right: &str, left_filled: bool) -> bool {
    let (Some(a), Some(b)) = (left.chars().last(), right.chars().next()) else {
        return false;
    };
    const PATH_BREAK: &[char] = &['/', '-', '_', '=', '&', '%', '#', '+', '~', '@', '\\'];
    const AMBIGUOUS: &[char] = &['.', ':', '?'];
    if PATH_BREAK.contains(&a) || PATH_BREAK.contains(&b) || AMBIGUOUS.contains(&b) {
        return true;
    }
    if !left_filled {
        return false;
    }
    if AMBIGUOUS.contains(&a) {
        return true;
    }
    a.is_alphanumeric()
        && b.is_alphanumeric()
        && (looks_like_unbreakable_token(left) || !a.is_ascii() || !b.is_ascii())
}

fn looks_like_unbreakable_token(s: &str) -> bool {
    s.contains("://")
        || s.contains('/')
        || s.contains('@')
        || s.contains('\\')
        || s.contains('-')
        || s.contains('_')
        || (s.len() >= 8 && s.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src<'a>(lines: &'a [&'a str]) -> impl Fn(usize) -> Option<String> + 'a {
        move |i| lines.get(i).map(|s| s.to_string())
    }

    const TABLE: &[&str] = &[
        "Intro prose",
        "┌─────────┬────────┐",
        "│ Name    │ Role   │",
        "├─────────┼────────┤",
        "│ Alice   │ Eng    │",
        "├─────────┼────────┤",
        "│ Bob     │ Design │",
        "└─────────┴────────┘",
        "Outro prose",
    ];

    #[test]
    fn detects_from_content_and_border_lines() {
        for at in 1..=7 {
            let geom = TableGeometry::detect(src(TABLE), at).expect("grid detected");
            assert_eq!(geom.line_range(), 1..8);
            assert_eq!(geom.n_cols(), 2);
            assert_eq!(geom.n_rows(), 3);
            assert_eq!(geom.row_lines(0), 2..3);
            assert_eq!(geom.row_lines(2), 6..7);
        }
        assert_eq!(TableGeometry::detect(src(TABLE), 0), None);
        assert_eq!(TableGeometry::detect(src(TABLE), 8), None);
    }

    #[test]
    fn cell_lookup_bands_and_text() {
        let geom = TableGeometry::detect(src(TABLE), 4).unwrap();
        // "│ Alice   │ Eng    │"：junction 在列 0、10、19
        assert_eq!(geom.band(0), 1..10);
        assert_eq!(geom.band(1), 11..19);
        assert_eq!(geom.cell_at(4, 3), Some(CellRef { row: 1, col: 0 }));
        assert_eq!(geom.cell_at(4, 12), Some(CellRef { row: 1, col: 1 }));
        assert_eq!(geom.cell_at(4, 10), Some(CellRef { row: 1, col: 1 }));
        assert_eq!(geom.cell_at(4, 19), Some(CellRef { row: 1, col: 1 }));
        assert_eq!(geom.cell_at(3, 3), None);
        assert_eq!(geom.cell_at(4, 25), None);
        assert_eq!(
            geom.cell_text(CellRef { row: 1, col: 0 }, src(TABLE)),
            "Alice"
        );
        assert_eq!(
            geom.cell_text(CellRef { row: 2, col: 1 }, src(TABLE)),
            "Design"
        );
    }

    #[test]
    fn grid_tsv_whole_table() {
        let geom = TableGeometry::detect(src(TABLE), 3).unwrap();
        assert_eq!(
            geom.grid_tsv(
                CellRef { row: 0, col: 0 },
                CellRef { row: 2, col: 1 },
                src(TABLE)
            ),
            "Name\tRole\nAlice\tEng\nBob\tDesign"
        );
    }

    #[test]
    fn wrapped_cell_joins_fragments() {
        let lines = [
            "┌────────┬────────┐",
            "│ a/b/c/ │ d.txt  │",
            "│ d.txt  │ x      │",
            "└────────┴────────┘",
        ];
        let geom = TableGeometry::detect(src(&lines), 1).unwrap();
        assert_eq!(geom.row_lines(0), 1..3);
        assert_eq!(
            geom.cell_text(CellRef { row: 0, col: 0 }, src(&lines)),
            "a/b/c/d.txt"
        );
        assert_eq!(
            geom.cell_text(CellRef { row: 0, col: 1 }, src(&lines)),
            "d.txt x"
        );
    }

    #[test]
    fn ignores_prose_that_starts_with_spaces() {
        let lines = ["  plain prose", "  more prose"];
        assert_eq!(TableGeometry::detect(src(&lines), 1), None);
    }
}
