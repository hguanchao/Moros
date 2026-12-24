//! 终端排版基础：显示宽度、按列截断、折行与补齐。
//!
//! 一行显示宽度必须等于其占用的终端列数，否则按坐标拼接时会错位。宽度按字素簇计算，
//! 覆盖宽字符、组合字符、变体选择符、emoji 与 ZWJ 序列；所有 ANSI 转义序列不占列。

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

/// 去掉 CSI/OSC 等 ANSI 控制序列，保留可见文本。
pub fn strip_ansi(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            output.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\u{7}' {
                        break;
                    }
                    if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    output
}

fn grapheme_width(grapheme: &str) -> usize {
    if grapheme.contains('\u{200d}') {
        return 2;
    }
    if grapheme.contains('\u{fe0f}') {
        return 2;
    }
    let mut regional = 0usize;
    for ch in grapheme.chars() {
        if ('\u{1f1e6}'..='\u{1f1ff}').contains(&ch) {
            regional += 1;
        }
    }
    if regional >= 2 {
        return 2;
    }
    grapheme
        .chars()
        .filter(|ch| !is_zero_width(*ch))
        .map(|ch| UnicodeWidthChar::width(ch).unwrap_or(0))
        .sum()
}

fn is_zero_width(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036f
            | 0x1ab0..=0x1aff
            | 0x1dc0..=0x1dff
            | 0x20d0..=0x20ff
            | 0xfe00..=0xfe0f
            | 0xfe20..=0xfe2f
            | 0x200b..=0x200f
            | 0x2060
    )
}

/// 文本在终端中占用的列数（ANSI 序列不计）。
pub fn display_width(text: &str) -> usize {
    strip_ansi(text).graphemes(true).map(grapheme_width).sum()
}

/// 截断到最多 `width` 列；不切断宽字符/组合序列，结果可能略窄于上限。
pub fn truncate_to_width(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut output = String::new();
    let mut used = 0usize;
    for grapheme in strip_ansi(text).graphemes(true) {
        let cell = grapheme_width(grapheme);
        if used + cell > width {
            break;
        }
        output.push_str(grapheme);
        used += cell;
    }
    output
}

/// 按列折行：`\n` 是硬断行，超宽行按字素边界切分。
pub fn wrap_text(text: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for segment in strip_ansi(text).split('\n') {
        let mut current = String::new();
        let mut used = 0usize;
        for grapheme in segment.graphemes(true) {
            let cell = grapheme_width(grapheme);
            if used + cell > limit && !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                used = 0;
            }
            current.push_str(grapheme);
            used += cell;
        }
        lines.push(current);
    }
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

/// 按词折行：优先在空格处断开，超长单词退回逐字折行；重新用空格拼接保持原文词边界。
pub fn wrap_words(text: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let words: Vec<&str> = paragraph
            .split(' ')
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut used = 0usize;
        for word in words {
            let word_width = display_width(word);
            let separator = usize::from(!current.is_empty());
            if used + separator + word_width <= limit {
                if separator == 1 {
                    current.push(' ');
                    used += 1;
                }
                current.push_str(word);
                used += word_width;
                continue;
            }
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                used = 0;
            }
            if word_width <= limit {
                current.push_str(word);
                used = word_width;
            } else {
                let mut chunks = wrap_text(word, limit);
                while chunks.len() > 1 {
                    if let Some(chunk) = chunks.first() {
                        lines.push(chunk.clone());
                    }
                    chunks.remove(0);
                }
                if let Some(last) = chunks.pop() {
                    used = display_width(&last);
                    current = last;
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

/// 裁掉超出宽度的内容：溢出时丢弃 ANSI 颜色，未溢出时原样保留。
pub fn clip(text: &str, width: isize) -> String {
    let limit = width.max(0) as usize;
    if display_width(text) <= limit {
        return text.to_owned();
    }
    truncate_to_width(text, limit)
}

/// 截断并右侧补空格到指定列宽。
pub fn fit_line(text: &str, width: isize) -> String {
    let target = width.max(0) as usize;
    let clipped = clip(text, width);
    let mut line = clipped.clone();
    let padding = target.saturating_sub(display_width(&clipped));
    line.push_str(&" ".repeat(padding));
    line
}

/// 整块补齐/裁剪到 `width × height`。
pub fn fit(lines: &[String], width: isize, height: isize) -> Vec<String> {
    let rows = height.max(0) as usize;
    (0..rows)
        .map(|row| fit_line(lines.get(row).map(String::as_str).unwrap_or(""), width))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_width_ascii_wide_and_empty() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("中文"), 4);
        assert_eq!(display_width("ａｂ"), 4);
        assert_eq!(display_width(""), 0);
    }

    #[test]
    fn combining_and_variation_selectors() {
        assert_eq!(display_width("e\u{0301}"), 1);
        assert_eq!(display_width("\u{2764}\u{fe0f}"), 2);
    }

    #[test]
    fn emoji_and_zwj_sequences_are_two_columns() {
        assert_eq!(display_width("😀"), 2);
        assert_eq!(display_width("🇨🇳"), 2);
        assert_eq!(display_width("👨‍👩‍👧"), 2);
    }

    #[test]
    fn truncation_never_splits_wide_or_combined_graphemes() {
        assert_eq!(truncate_to_width("abcdef", 3), "abc");
        assert_eq!(truncate_to_width("中文", 3), "中");
        assert_eq!(truncate_to_width("中文", 4), "中文");
        assert_eq!(truncate_to_width("😀😀", 3), "😀");
        assert_eq!(truncate_to_width("abc", 0), "");
        assert_eq!(truncate_to_width("e\u{0301}e\u{0301}", 1), "e\u{0301}");
    }

    #[test]
    fn wrap_text_respects_newlines_and_columns() {
        assert_eq!(wrap_text("abcdefg", 5), vec!["abcde", "fg"]);
        assert_eq!(wrap_text("a\nb", 5), vec!["a", "b"]);
        assert_eq!(wrap_text("", 5), vec![""]);
        assert_eq!(wrap_text("abc", 0), vec![""]);
        assert_eq!(wrap_text("中文中文", 4), vec!["中文", "中文"]);
        assert_eq!(wrap_text("中文", 3), vec!["中", "文"]);
        for limit in [4, 7, 10] {
            for line in wrap_text("中文 mixed 内容 with spaces 😀 emoji", limit) {
                assert!(display_width(&line) <= limit);
            }
        }
    }

    #[test]
    fn wrap_words_prefers_spaces_and_splits_long_words() {
        assert_eq!(wrap_words("hello world", 8), vec!["hello", "world"]);
        assert_eq!(wrap_words("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap_words("a b c d", 3).join(" "), "a b c d");
    }

    #[test]
    fn fit_line_and_clip_behave() {
        assert_eq!(fit_line("ab", 4), "ab  ");
        assert_eq!(fit_line("中文", 4), "中文");
        assert_eq!(fit_line("", 3), "   ");
        let colored = "\u{1b}[31mabcdef\u{1b}[0m";
        let clipped = clip(colored, 3);
        assert_eq!(clipped, "abc");
        assert!(!clipped.contains('\u{1b}'));
        let short = "\u{1b}[31mab\u{1b}[0m";
        assert_eq!(clip(short, 5), short);
    }

    #[test]
    fn fit_block_pads_and_clips() {
        let lines = vec!["a".to_owned(), "bb".to_owned()];
        assert_eq!(fit(&lines, 3, 3), vec!["a  ", "bb ", "   "]);
        let lines = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(fit(&lines, 2, 2), vec!["a ", "b "]);
        assert_eq!(fit(&["a".to_owned()], 2, 0), Vec::<String>::new());
        assert_eq!(fit(&["abc".to_owned()], -1, 1), vec![""]);
        assert_eq!(fit(&[], 2, -1), Vec::<String>::new());
        assert_eq!(fit_line("abc", -1), "");
    }
}
