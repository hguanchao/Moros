//! 终端文本宽度与折行，逐行对齐原版 `term/text.ts`。
//!
//! 宽度规则按 Unicode 窄模式计算 East Asian Ambiguous 字符（与旧 TS `get-east-asian-width`
//! 默认规则一致）。Windows Terminal 实测 `·`、`↑↓` 等均按 1 列绘制，按 2 列计宽会让带底色
//! 的行（菜单、卡片）右端少填格子、露出终端默认底色。差分测试可通过
//! `set_ambiguous_wide_override(Some(false))` 显式固定窄模式。

use std::cell::Cell;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

thread_local! {
    static AMBIGUOUS_OVERRIDE: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn set_ambiguous_wide_override(value: Option<bool>) {
    AMBIGUOUS_OVERRIDE.with(|cell| cell.set(value));
}

pub fn char_width(ch: char) -> usize {
    let width = UnicodeWidthChar::width(ch).unwrap_or(0);
    if width == 1 && ambiguous_wide_enabled() && widens_ambiguous(ch) {
        2
    } else {
        width
    }
}

fn char_width_non_ambiguous(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

fn widens_ambiguous(ch: char) -> bool {
    !ch.is_ascii()
        && !matches!(ch, '\u{2500}'..='\u{259f}' | '\u{2022}')
        && UnicodeWidthChar::width_cjk(ch) == Some(2)
}

pub fn ambiguous_wide_enabled() -> bool {
    AMBIGUOUS_OVERRIDE.with(Cell::get).unwrap_or(false)
}

/// 剥掉 VT/ANSI 控制序列（CSI、OSC、DCS/SOS/PM/APC、字符集选择与两字节 ESC 序列、C1 CSI）。
pub fn strip_ansi(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\u{9b}' {
            i += 1;
            while i < chars.len() && ('\u{30}'..='\u{3f}').contains(&chars[i]) {
                i += 1;
            }
            while i < chars.len() && ('\u{20}'..='\u{2f}').contains(&chars[i]) {
                i += 1;
            }
            if i < chars.len() && ('\u{40}'..='\u{7e}').contains(&chars[i]) {
                i += 1;
            }
            continue;
        }
        if ch != '\u{1b}' {
            out.push(ch);
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        match next {
            Some('[') => {
                i += 2;
                while i < chars.len() && ('\u{30}'..='\u{3f}').contains(&chars[i]) {
                    i += 1;
                }
                while i < chars.len() && ('\u{20}'..='\u{2f}').contains(&chars[i]) {
                    i += 1;
                }
                if i < chars.len() && ('\u{40}'..='\u{7e}').contains(&chars[i]) {
                    i += 1;
                }
            }
            Some(']') => {
                // OSC：以 BEL 或 ST（ESC \ 或 U+009C）终止；未终止则只跳过前缀
                let mut j = i + 2;
                let mut end = None;
                while j < chars.len() {
                    if chars[j] == '\u{7}' || chars[j] == '\u{9c}' {
                        end = Some(j + 1);
                        break;
                    }
                    if chars[j] == '\u{1b}' && chars.get(j + 1) == Some(&'\\') {
                        end = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                i = end.unwrap_or(i + 2);
            }
            Some('P' | 'X' | '^' | '_') => {
                let mut j = i + 2;
                let mut end = None;
                while j < chars.len() {
                    if chars[j] == '\u{9c}' {
                        end = Some(j + 1);
                        break;
                    }
                    if chars[j] == '\u{1b}' && chars.get(j + 1) == Some(&'\\') {
                        end = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                i = end.unwrap_or(i + 2);
            }
            Some(c) if ('\u{20}'..='\u{2f}').contains(&c) => {
                let mut j = i + 1;
                while j < chars.len() && ('\u{20}'..='\u{2f}').contains(&chars[j]) {
                    j += 1;
                }
                if j < chars.len() && ('\u{30}'..='\u{7e}').contains(&chars[j]) {
                    j += 1;
                }
                i = j;
            }
            Some(c) if ('\u{30}'..='\u{7e}').contains(&c) => {
                i += 2;
            }
            _ => {
                // 落单的 ESC 本身剥掉
                i += 1;
            }
        }
    }
    out
}

pub fn graphemes(text: &str) -> Vec<&str> {
    text.graphemes(true).collect()
}

fn is_zero_width(ch: char) -> bool {
    ch == '\u{fe0e}'
        || ch == '\u{fe0f}'
        || ('\u{1f3fb}'..='\u{1f3ff}').contains(&ch)
        || UnicodeWidthChar::width(ch) == Some(0)
}

/// 单个字素簇的显示列数，对应原版 `characterWidth`。
pub fn character_width(grapheme: &str) -> usize {
    if grapheme.is_empty() {
        return 0;
    }
    let mut iter = grapheme.chars();
    let first = iter.next().unwrap_or('\0');
    if iter.next().is_none() {
        if is_zero_width(first) {
            return 0;
        }
        return char_width(first);
    }
    if grapheme.contains('\u{fe0f}')
        || grapheme.contains('\u{200d}')
        || grapheme
            .chars()
            .any(|ch| ('\u{1f1e6}'..='\u{1f1ff}').contains(&ch))
    {
        return 2;
    }
    grapheme
        .chars()
        .find(|ch| !is_zero_width(*ch))
        .map(char_width)
        .unwrap_or(0)
}

fn character_width_plain(grapheme: &str, ambiguous_wide: bool) -> usize {
    if grapheme.is_empty() {
        return 0;
    }
    let mut iter = grapheme.chars();
    let first = iter.next().unwrap_or('\0');
    if iter.next().is_none() {
        if is_zero_width(first) {
            return 0;
        }
        return if !ambiguous_wide && widens_ambiguous(first) {
            char_width_non_ambiguous(first)
        } else {
            char_width(first)
        };
    }
    if grapheme.contains('\u{fe0f}')
        || grapheme.contains('\u{200d}')
        || grapheme
            .chars()
            .any(|ch| ('\u{1f1e6}'..='\u{1f1ff}').contains(&ch))
    {
        return 2;
    }
    grapheme
        .chars()
        .find(|ch| !is_zero_width(*ch))
        .map(|ch| {
            if !ambiguous_wide && widens_ambiguous(ch) {
                char_width_non_ambiguous(ch)
            } else {
                char_width(ch)
            }
        })
        .unwrap_or(0)
}

pub fn display_width(text: &str) -> usize {
    if !text.contains('\u{1b}') && !text.contains('\u{9b}') {
        if text.is_ascii() {
            return text.len();
        }
        let wide = ambiguous_wide_enabled();
        return graphemes(text)
            .into_iter()
            .map(|g| character_width_plain(g, wide))
            .sum();
    }
    display_width_raw(&strip_ansi(text))
}

/// 不剥 ANSI 的显示宽度（原版 `displayWidth` 语义，供 `raw` 可见宽计算复用）。
pub fn display_width_raw(text: &str) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    let wide = ambiguous_wide_enabled();
    graphemes(text)
        .into_iter()
        .map(|g| character_width_plain(g, wide))
        .sum()
}

pub fn visible_width(line: &str) -> usize {
    display_width(line)
}

pub fn truncate_to_width(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let plain = strip_ansi(text);
    let wide = ambiguous_wide_enabled();
    let mut out = String::with_capacity(plain.len().min(width * 4));
    let mut used = 0usize;
    for g in plain.graphemes(true) {
        let w = character_width_plain(g, wide);
        if used + w > width {
            break;
        }
        out.push_str(g);
        used += w;
    }
    out
}

/// 按显示宽度逐字素折行：`\n` 硬断行，折行边界处的空格保留在原逻辑内由换行自然吞掉。
pub fn wrap_text(text: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return vec![String::new()];
    }
    let sanitized = sanitize_for_display(text);
    let wide = ambiguous_wide_enabled();
    let mut lines = Vec::new();
    for paragraph in sanitized.split('\n') {
        let mut line = String::new();
        let mut used = 0usize;
        for g in paragraph.graphemes(true) {
            let w = character_width_plain(g, wide);
            if used + w > limit && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push_str(g);
            used += w;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

/// 按词折行（保留 `split(' ')` 产生的空段行为，与原版 `wrapWords` 完全一致）。
pub fn wrap_words(text: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return vec![String::new()];
    }
    let sanitized = sanitize_for_display(text);
    let mut lines = Vec::new();
    for paragraph in sanitized.split('\n') {
        wrap_paragraph(paragraph, limit, &mut lines);
    }
    lines
}

fn wrap_paragraph(text: &str, limit: usize, lines: &mut Vec<String>) {
    let mut line = String::new();
    let mut used = 0usize;
    for word in text.split(' ') {
        let word_width = display_width(word);
        let gap = if line.is_empty() { 0 } else { 1 };
        if used + gap + word_width <= limit {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            used += gap + word_width;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        if word_width <= limit {
            line.push_str(word);
            used = word_width;
            continue;
        }
        for g in word.graphemes(true) {
            let w = character_width(g);
            if used + w > limit && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push_str(g);
            used += w;
        }
    }
    lines.push(line);
}

pub fn fit_to_width(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if display_width(text) <= width {
        return text.to_owned();
    }
    let mut out = truncate_to_width(text, width.saturating_sub(1));
    out.push('…');
    out
}

pub fn colored_line(text: &str, width: usize, color: &str) -> String {
    let visible = truncate_to_width(text, width);
    let padding = " ".repeat(width.saturating_sub(display_width(&visible)));
    format!("{color}{visible}\x1b[0m{padding}")
}

pub fn wrapped_lines(text: &str, prefix: &str, width: usize, color: &str) -> Vec<String> {
    let prefix_width = display_width(prefix);
    let inner = wrap_text(
        &sanitize_for_display(text),
        width.saturating_sub(prefix_width),
    );
    let continuation = " ".repeat(prefix_width);
    inner
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let head = if index == 0 { prefix } else { &continuation };
            colored_line(&format!("{head}{line}"), width, color)
        })
        .collect()
}

pub fn sanitize_for_display(text: &str) -> String {
    let plain = strip_ansi(text)
        .replace("\r\n", "\n")
        .replace('\r', " ")
        .replace('\t', "    ");
    plain
        .chars()
        .filter(|ch| !matches!(*ch as u32, 0x0..=0x8 | 0xb | 0xc | 0xe..=0x1f | 0x7f))
        .collect()
}

// ── 兼容现有输入/选择代码的接口（isize 参数） ─────────────────────────────

pub fn clip(text: &str, width: isize) -> String {
    let limit = width.max(0) as usize;
    if display_width(text) <= limit {
        return text.to_owned();
    }
    truncate_to_width(text, limit)
}

pub fn fit_line(text: &str, width: isize) -> String {
    let target = width.max(0) as usize;
    if display_width(text) > target {
        return truncate_to_width(&strip_ansi(text), target);
    }
    let mut line = text.to_owned();
    line.push_str(&" ".repeat(target - display_width(text)));
    line
}

pub fn fit(lines: &[String], width: isize, height: isize) -> Vec<String> {
    let target_w = width.max(0) as usize;
    let target_h = height.max(0) as usize;
    (0..target_h)
        .map(|row| {
            let line = lines.get(row).map(String::as_str).unwrap_or("");
            if display_width(line) > target_w {
                truncate_to_width(&strip_ansi(line), target_w)
            } else {
                let mut s = line.to_owned();
                s.push_str(&" ".repeat(target_w - display_width(line)));
                s
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_override_is_thread_local() {
        set_ambiguous_wide_override(Some(false));
        assert_eq!(display_width("a→b…"), 4);
        set_ambiguous_wide_override(None);
        if ambiguous_wide_enabled() {
            assert_eq!(char_width('→'), 2);
        }
    }

    #[test]
    fn ambiguous_symbols_use_narrow_width_by_default() {
        set_ambiguous_wide_override(None);
        assert_eq!(display_width("↑↓·…→"), 5);
        assert_eq!(display_width("Author a spec · next"), 20);
    }

    #[test]
    fn sanitize_handles_crlf_tabs_and_csi() {
        assert_eq!(
            sanitize_for_display("a\r\nb\rc\td\x1b[31mE"),
            "a\nb c    dE"
        );
    }

    #[test]
    fn strip_ansi_matches_node_samples() {
        assert_eq!(strip_ansi("a\x1b(Bb"), "ab");
        assert_eq!(strip_ansi("a\x1b[31mb\x1b[0m"), "ab");
        assert_eq!(strip_ansi("a\x1b]8;;http://x\x1b\\b\x1b]8;;\x1b\\c"), "abc");
        assert_eq!(strip_ansi("a\x1b7b\x1bc"), "ab");
    }
}
