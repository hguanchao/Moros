//! Markdown 排版、diff 色带与语法高亮，逐行对应 `kit/markdown/{markdown,diff,syntax,syntax-style,sanitize}.ts`。
//!
//! 块级/行内结构用 CommonMark+GFM 解析器 `pulldown-cmark` 还原为与 `marked` 对齐的 token 树，
//! 之后的缩进、色带、表格、引用、OSC 8 链接、折行与上色公式全部按原版 TS 逐行实现。
//! 代码高亮用 `syntect`（多行状态机，支持跨行块注释与字符串）映射到原版同一组 `SyntaxToken` 角色与主题色。

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;

use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd,
};
use regex::Regex;
use syntect::parsing::{ParseState, ScopeStack, ScopeStackOp, SyntaxSet};

use crate::kit::band::{BandGeometry, ColoredSegment, HangingOptions, banded_lines, hanging_lines};
use crate::render::describe::sanitize_line;
use crate::term::text::{
    character_width, display_width, fit_to_width, graphemes, sanitize_for_display,
    truncate_to_width, wrap_text,
};
use crate::term::theme::{
    ACCENT, BORDER, CODE_BG, DETAIL_BG, DIFF_DELETE_BG, DIFF_INSERT_BG, ERROR, PATH, RESET,
    SUCCESS, SYNTAX_COMMENT, SYNTAX_FUNCTION, SYNTAX_KEYWORD, SYNTAX_NUMBER, SYNTAX_OPERATOR,
    SYNTAX_STRING, SYNTAX_TYPE, TEXT_DISABLED, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_SUBTLE,
};

mod highlight;
use highlight::*;
pub use highlight::{
    SyntaxLines, SyntaxSegment, SyntaxToken, diff_lines, highlight_code, sanitize_detail,
    sanitize_line_md, syntax_color,
};
mod blocks;
use blocks::*;
pub(crate) use blocks::{blank_markdown_line, markdown_options};

// ---------------------------------------------------------------------------
// markdown.ts 布局
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Span {
    text: String,
    style: String,
    link: Option<String>,
}

#[derive(Clone, Copy)]
struct WrapInfo {
    group: u32,
    join_space: bool,
}

#[derive(Clone)]
struct Row {
    spans: Vec<Span>,
    fill: Option<String>,
    wrap: Option<WrapInfo>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkdownLineMeta {
    pub wrap_group: Option<u32>,
    pub join_space_before: bool,
}

enum Atom {
    Span(Span),
    Break,
}

fn spaces(count: usize) -> Vec<Span> {
    vec![Span {
        text: " ".repeat(count),
        style: TEXT_PRIMARY.to_string(),
        link: None,
    }]
}

fn prefix(indent: usize, marker: &str) -> Vec<Span> {
    vec![
        Span {
            text: " ".repeat(indent),
            style: TEXT_PRIMARY.to_string(),
            link: None,
        },
        Span {
            text: marker.to_string(),
            style: TEXT_SUBTLE.to_string(),
            link: None,
        },
    ]
}

fn safe_href(href: &str) -> Option<String> {
    let value = href.trim();
    let lower = value.to_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:"))
    {
        return None;
    }
    if value
        .chars()
        .any(|c| (c as u32) < 0x20 || (c as u32) == 0x7f)
    {
        return None;
    }
    Some(value.to_string())
}

fn inline_html_atoms(text: &str, base: &str) -> Vec<Atom> {
    static BR_RE: OnceLock<Regex> = OnceLock::new();
    let re = BR_RE.get_or_init(|| Regex::new(r"(?i)^<br\s*/?>$").unwrap());
    if re.is_match(text.trim()) {
        return vec![Atom::Break];
    }
    let tag = sanitize_line(text);
    if tag.is_empty() {
        return Vec::new();
    }
    vec![Atom::Span(Span {
        text: tag,
        style: format!("{base}{SYNTAX_TYPE}"),
        link: None,
    })]
}

fn inline_atoms(tokens: &[InlineToken], base: &str) -> Vec<Atom> {
    inline_atoms_inner(tokens, base, false)
}

fn is_url_punct(c: char) -> bool {
    matches!(
        c,
        '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '\'' | '"' | '~' | ')'
    )
}

/// 逐行对齐 marked inline._backpedal: /(?:[^?!.,:;*_'"~()&]+|\([^)]*\)|&(?![a-zA-Z0-9]+;$)|[?!.,:;*_'"~)]+(?!$))+/
fn backpedal_once(input: &str) -> &str {
    let mut pos = 0usize;
    let mut last_good = 0usize;
    let bytes = input.as_bytes();
    while pos < input.len() {
        let ch = input[pos..].chars().next().unwrap();
        if ch == '(' {
            if let Some(rel) = input[pos + 1..].find(')') {
                pos = pos + 1 + rel + 1;
                last_good = pos;
            } else {
                break;
            }
        } else if is_url_punct(ch) {
            let mut end = pos;
            while end < input.len() {
                let c = input[end..].chars().next().unwrap();
                if is_url_punct(c) {
                    end += c.len_utf8();
                } else {
                    break;
                }
            }
            if end >= input.len() {
                break;
            }
            pos = end;
        } else if ch == '&' {
            let rest = &input[pos + 1..];
            let semi = rest.strip_suffix(';');
            let entity_at_end = semi.is_some_and(|body| {
                !body.is_empty() && body.bytes().all(|b| b.is_ascii_alphanumeric())
            });
            if entity_at_end {
                break;
            }
            pos += 1;
            last_good = pos;
        } else {
            while pos < input.len() {
                let c = input[pos..].chars().next().unwrap();
                if c == '(' || c == '&' || is_url_punct(c) {
                    break;
                }
                pos += c.len_utf8();
            }
            let _ = bytes;
            last_good = pos;
        }
    }
    &input[..last_good]
}

fn find_bare_url_start(text: &str) -> Option<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let candidates = ["https://", "http://", "ftp://", "www."];
    let mut best: Option<(usize, usize)> = None;
    for pat in candidates {
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(pat) {
            let idx = from + rel;
            // www. 在 marked 正则里区分大小写
            if pat == "www." && &text[idx..idx + 4] != "www." {
                from = idx + 1;
                continue;
            }
            let after = idx + pat.len();
            // (?:[a-zA-Z0-9\-]+\.?)+ 至少一个字母数字或连字符
            let ok_domain = text
                .as_bytes()
                .get(after)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-');
            if ok_domain {
                let mut end = after;
                for c in text[after..].chars() {
                    if c.is_whitespace() || c == '<' {
                        break;
                    }
                    end += c.len_utf8();
                }
                if best.is_none_or(|(b, _)| idx < b) {
                    best = Some((idx, end));
                }
                break;
            }
            from = idx + 1;
        }
    }
    best
}

fn push_text_with_urls(text: &str, base: &str, in_link: bool, atoms: &mut Vec<Atom>) {
    if in_link {
        let clean = sanitize_line(text);
        if !clean.is_empty() {
            atoms.push(Atom::Span(Span {
                text: clean,
                style: base.to_string(),
                link: None,
            }));
        }
        return;
    }
    let mut rest = text;
    while let Some((start, end)) = find_bare_url_start(rest) {
        if start > 0 {
            let pre = sanitize_line(&rest[..start]);
            if !pre.is_empty() {
                atoms.push(Atom::Span(Span {
                    text: pre,
                    style: base.to_string(),
                    link: None,
                }));
            }
        }
        let raw_url = &rest[start..end];
        let mut cur = raw_url;
        loop {
            let next = backpedal_once(cur);
            if next == cur || next.is_empty() {
                break;
            }
            cur = next;
        }
        if cur.is_empty() {
            let first_len = rest[start..].chars().next().map_or(1, char::len_utf8);
            let pre = sanitize_line(&rest[start..start + first_len]);
            if !pre.is_empty() {
                atoms.push(Atom::Span(Span {
                    text: pre,
                    style: base.to_string(),
                    link: None,
                }));
            }
            rest = &rest[start + first_len..];
            continue;
        }
        let href = if cur.starts_with("www.") {
            format!("http://{cur}")
        } else {
            cur.to_string()
        };
        let link_style = format!("{base}{UNDERLINE}{PATH}");
        let label = sanitize_line(cur);
        if !label.is_empty() {
            atoms.push(Atom::Span(Span {
                text: label,
                style: link_style,
                link: safe_href(&href),
            }));
        }
        rest = &rest[start + cur.len()..];
    }
    let tail = sanitize_line(rest);
    if !tail.is_empty() {
        atoms.push(Atom::Span(Span {
            text: tail,
            style: base.to_string(),
            link: None,
        }));
    }
}

fn inline_atoms_inner(tokens: &[InlineToken], base: &str, in_link: bool) -> Vec<Atom> {
    let mut atoms = Vec::new();
    for token in tokens {
        match token {
            InlineToken::Strong(inner) => {
                atoms.extend(inline_atoms_inner(inner, &format!("{base}{BOLD}"), in_link))
            }
            InlineToken::Em(inner) => atoms.extend(inline_atoms_inner(
                inner,
                &format!("{base}{ITALIC}"),
                in_link,
            )),
            InlineToken::Del(inner) => atoms.extend(inline_atoms_inner(
                inner,
                &format!("{base}{STRIKE}"),
                in_link,
            )),
            InlineToken::CodeSpan(text) => atoms.push(Atom::Span(Span {
                text: sanitize_line(text),
                style: format!("{base}{BOLD}{PATH}"),
                link: None,
            })),
            InlineToken::Link {
                href,
                tokens,
                bracket_raw,
            } => {
                let link = safe_href(href);
                let base_style = format!("{base}{UNDERLINE}{PATH}");
                for atom in inline_atoms_inner(tokens, &base_style, true) {
                    match atom {
                        Atom::Break => atoms.push(Atom::Break),
                        Atom::Span(mut s) => {
                            s.link = link.clone();
                            atoms.push(Atom::Span(s));
                        }
                    }
                }
                let url = sanitize_line(href);
                if !url.is_empty() && *bracket_raw {
                    atoms.push(Atom::Span(Span {
                        text: format!(" ({url})"),
                        style: format!("{base}{TEXT_SUBTLE}"),
                        link: None,
                    }));
                }
            }
            InlineToken::Image { href, text } => {
                let alt = sanitize_line(text);
                let url = sanitize_line(href);
                let label = if !alt.is_empty() {
                    format!("[image: {alt}]")
                } else {
                    "[image]".to_string()
                };
                atoms.push(Atom::Span(Span {
                    text: label,
                    style: format!("{base}{PATH}"),
                    link: None,
                }));
                atoms.push(Atom::Span(Span {
                    text: format!("({url})"),
                    style: format!("{base}{TEXT_SUBTLE}"),
                    link: None,
                }));
            }
            InlineToken::Br => atoms.push(Atom::Break),
            InlineToken::Checkbox(checked) => atoms.push(Atom::Span(Span {
                text: if *checked { "[x] " } else { "[ ] " }.to_string(),
                style: base.to_string(),
                link: None,
            })),
            InlineToken::Html(text) => atoms.extend(inline_html_atoms(text, base)),
            InlineToken::Text(text) => push_text_with_urls(text, base, in_link, &mut atoms),
        }
    }
    atoms
}

fn plain_inline(tokens: &[InlineToken]) -> String {
    let parts: Vec<String> = inline_atoms(tokens, "")
        .into_iter()
        .map(|atom| match atom {
            Atom::Break => " ".to_string(),
            Atom::Span(s) => s.text,
        })
        .collect();
    parts.join("").trim().to_string()
}

struct WrappedRows {
    rows: Vec<Vec<Span>>,
    space_before: Vec<bool>,
}

fn wrap_atoms(atoms: &[Atom], limit: usize) -> WrappedRows {
    let mut rows: Vec<Vec<Span>> = vec![Vec::new()];
    let mut space_before: Vec<bool> = vec![false];
    let mut used = 0usize;

    for atom in atoms {
        let Atom::Span(span) = atom else {
            rows.push(Vec::new());
            space_before.push(false);
            used = 0;
            continue;
        };
        for ch in graphemes(&span.text) {
            let width = character_width(ch);
            if used + width > limit && used > 0 {
                let space = rows
                    .last()
                    .and_then(|cur| cur.iter().rposition(|item| item.text == " "));
                match space {
                    Some(sp) if sp > 0 => {
                        let carry: Vec<Span> = rows
                            .last()
                            .map(|cur| cur[sp + 1..].to_vec())
                            .unwrap_or_default();
                        let carry_width: usize =
                            carry.iter().map(|item| display_width(&item.text)).sum();
                        if carry_width + width <= limit {
                            if let Some(cur) = rows.last_mut() {
                                cur.truncate(sp);
                            }
                            rows.push(carry);
                            space_before.push(true);
                            used = carry_width;
                        } else {
                            rows.push(Vec::new());
                            space_before.push(true);
                            used = 0;
                        }
                    }
                    _ => {
                        rows.push(Vec::new());
                        space_before.push(false);
                        used = 0;
                    }
                }
            }
            if let Some(cur) = rows.last_mut() {
                cur.push(Span {
                    text: ch.to_string(),
                    style: span.style.clone(),
                    link: span.link.clone(),
                });
            }
            used += width;
        }
    }
    WrappedRows { rows, space_before }
}

fn push_wrapped(
    rows: &mut Vec<Row>,
    atoms: Vec<Atom>,
    width: usize,
    first_prefix: Vec<Span>,
    rest_prefix: Option<Vec<Span>>,
) {
    let rest_prefix = rest_prefix.unwrap_or_else(|| first_prefix.clone());
    let limit = width.saturating_sub(display_width(&spans_text(&first_prefix)));
    let mut segments: Vec<Vec<Atom>> = vec![Vec::new()];
    for atom in atoms {
        match atom {
            Atom::Break => segments.push(Vec::new()),
            other => {
                if let Some(last) = segments.last_mut() {
                    last.push(other);
                }
            }
        }
    }

    for segment in &segments {
        let WrappedRows {
            rows: wrapped_rows,
            space_before,
        } = wrap_atoms(segment, limit);
        let group = rows.len() as u32;
        for (index, line) in wrapped_rows.into_iter().enumerate() {
            let mut spans = if index == 0 {
                first_prefix.clone()
            } else {
                rest_prefix.clone()
            };
            spans.extend(line);
            rows.push(Row {
                spans,
                fill: None,
                wrap: Some(WrapInfo {
                    group,
                    join_space: index > 0 && space_before.get(index).copied().unwrap_or(false),
                }),
            });
        }
    }
}

fn spans_text(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

fn is_blank_row(row: &Row) -> bool {
    if row.fill.is_some() {
        return false;
    }
    row.spans.iter().all(|span| span.text.trim().is_empty())
}

fn push_gap(rows: &mut Vec<Row>, spaced: bool) {
    if !spaced || rows.is_empty() {
        return;
    }
    if let Some(last) = rows.last()
        && is_blank_row(last)
    {
        return;
    }
    rows.push(Row {
        spans: Vec::new(),
        fill: None,
        wrap: None,
    });
}

fn trim_blank_edges(rows: &mut Vec<Row>) {
    while let Some(first) = rows.first() {
        if is_blank_row(first) {
            rows.remove(0);
        } else {
            break;
        }
    }
    while let Some(last) = rows.last() {
        if is_blank_row(last) {
            rows.pop();
        } else {
            break;
        }
    }
}

fn paint_row(row: &Row, width: usize) -> String {
    let mut output = String::new();
    let mut used = 0usize;
    for span in &row.spans {
        let text = truncate_to_width(&span.text, width.saturating_sub(used));
        if text.is_empty() {
            continue;
        }
        output.push_str(RESET);
        output.push_str(&span.style);
        if let Some(link) = &span.link {
            output.push_str(&format!("\x1b]8;;{link}\x1b\\"));
        }
        output.push_str(&text);
        if span.link.is_some() {
            output.push_str("\x1b]8;;\x1b\\");
        }
        used += display_width(&text);
    }
    let padding = width.saturating_sub(used);
    match &row.fill {
        None => format!("{output}{RESET}{}", " ".repeat(padding)),
        Some(fill) => format!("{output}{RESET}{fill}{}{RESET}", " ".repeat(padding)),
    }
}

fn heading_style(depth: usize) -> String {
    let styles = [
        format!("{BOLD}{ACCENT}"),
        format!("{BOLD}{PATH}"),
        format!("{BOLD}{SYNTAX_KEYWORD}"),
        format!("{BOLD}{TEXT_SECONDARY}"),
        format!("{BOLD}{TEXT_SUBTLE}"),
        TEXT_DISABLED.to_string(),
    ];
    let index = depth.clamp(1, styles.len()) - 1;
    styles[index].clone()
}

fn highlight_fence(source: &str, lang: Option<&str>) -> Option<SyntaxLines> {
    let lang = lang?;
    let id = lang.split_whitespace().next().unwrap_or("").to_lowercase();
    let extension = match id.as_str() {
        "shell" | "console" => "bash".to_string(),
        "typescript" => "ts".to_string(),
        "javascript" => "js".to_string(),
        "python" => "py".to_string(),
        "ruby" => "rb".to_string(),
        "rust" => "rs".to_string(),
        "golang" => "go".to_string(),
        "csharp" | "c#" => "cs".to_string(),
        "c++" => "cpp".to_string(),
        "jsonc" => "json".to_string(),
        "patch" => "diff".to_string(),
        _ => id,
    };
    if extension.is_empty() {
        return None;
    }
    highlight_code(source, &format!("snippet.{extension}"))
}

fn append_block(token: &Block, width: usize, indent: usize, rows: &mut Vec<Row>, spaced: bool) {
    match token {
        Block::Space => {}
        Block::Heading { depth, tokens } => {
            push_gap(rows, spaced);
            push_wrapped(
                rows,
                inline_atoms(tokens, &heading_style(*depth)),
                width,
                spaces(indent),
                None,
            );
        }
        Block::Paragraph(tokens) | Block::Text(tokens) => {
            push_gap(rows, spaced);
            push_wrapped(
                rows,
                inline_atoms(tokens, TEXT_PRIMARY),
                width,
                spaces(indent),
                None,
            );
        }
        Block::List {
            start,
            ordered,
            loose,
            items,
        } => {
            push_gap(rows, spaced);
            let start_num = start.unwrap_or(1);
            for (index, item) in items.iter().enumerate() {
                if *loose && index > 0 {
                    push_gap(rows, true);
                }
                let number = if *ordered {
                    Some(start_num + index as u64)
                } else {
                    None
                };
                append_list_item(item, number, width, indent, rows, *loose);
            }
        }
        Block::Blockquote(tokens) => {
            push_gap(rows, spaced);
            let mut inner: Vec<Row> = Vec::new();
            for child in tokens {
                append_block(child, width, indent + 2, &mut inner, true);
            }
            for row in inner {
                rows.push(with_bar(row, indent));
            }
        }
        Block::Code { text, lang } => {
            push_gap(rows, spaced);
            append_code(text, lang.as_deref(), width, indent, rows);
        }
        Block::Hr => {
            push_gap(rows, spaced);
            let mut spans = spaces(indent);
            spans.push(Span {
                text: "─".repeat(width.saturating_sub(indent)),
                style: BORDER.to_string(),
                link: None,
            });
            rows.push(Row {
                spans,
                fill: None,
                wrap: None,
            });
        }
        Block::Table {
            header,
            rows: body,
            align,
        } => {
            if header.is_empty() {
                return;
            }
            push_gap(rows, spaced);
            append_table(header, body, align, width, indent, rows);
        }
        Block::Html(text) => {
            push_gap(rows, spaced);
            append_html(text, width, indent, rows);
        }
    }
}

fn append_list_item(
    item: &ListItem,
    number: Option<u64>,
    width: usize,
    indent: usize,
    rows: &mut Vec<Row>,
    loose: bool,
) {
    let marker = if item.task {
        format!("{} ", if item.checked { "[x]" } else { "[ ]" })
    } else {
        match number {
            None => "• ".to_string(),
            Some(n) => format!("{n}. "),
        }
    };
    let content_indent = indent + display_width(&marker);
    let blocks: Vec<&Block> = item.tokens.iter().collect();
    let mut first = true;

    for token in blocks {
        if first && matches!(token, Block::Paragraph(_) | Block::Text(_)) {
            if let Block::Paragraph(tokens) | Block::Text(tokens) = token {
                push_wrapped(
                    rows,
                    inline_atoms(tokens, TEXT_PRIMARY),
                    width,
                    prefix(indent, &marker),
                    Some(spaces(content_indent)),
                );
            }
            first = false;
            continue;
        }
        if first {
            rows.push(Row {
                spans: prefix(indent, &marker),
                fill: None,
                wrap: None,
            });
            first = false;
        }
        if loose {
            push_gap(rows, true);
        }
        append_block(token, width, content_indent, rows, false);
    }
    if first {
        rows.push(Row {
            spans: prefix(indent, &marker),
            fill: None,
            wrap: None,
        });
    }
}

fn with_bar(row: Row, indent: usize) -> Row {
    let mut spans = row.spans;
    let remove = indent + 2;
    if let Some(first) = spans.first_mut()
        && first.text.len() >= remove
        && first.text[..remove].trim().is_empty()
    {
        first.text = first.text[remove..].to_string();
    }
    let mut out = vec![
        Span {
            text: " ".repeat(indent),
            style: TEXT_PRIMARY.to_string(),
            link: None,
        },
        Span {
            text: "│ ".to_string(),
            style: BORDER.to_string(),
            link: None,
        },
    ];
    out.extend(spans);
    Row {
        spans: out,
        fill: row.fill,
        wrap: row.wrap,
    }
}

fn append_code(text: &str, lang: Option<&str>, width: usize, indent: usize, rows: &mut Vec<Row>) {
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    let source = sanitize_for_display(trimmed);
    let code_lines: Vec<&str> = source.split('\n').collect();
    let highlighted = highlight_fence(&source, lang);
    let band_start = indent.min(width);
    let inner_width = width
        .saturating_sub(band_start + CODE_PADDING + RIGHT_PADDING)
        .max(1);

    rows.push(Row {
        spans: spaces(band_start),
        fill: Some(CODE_BG.to_string()),
        wrap: None,
    });
    for (index, line) in code_lines.iter().enumerate() {
        let mut spans = spaces(band_start);
        spans.push(Span {
            text: " ".repeat(CODE_PADDING),
            style: CODE_BG.to_string(),
            link: None,
        });
        match highlighted.as_ref().and_then(|h| h.get(index)) {
            None => spans.push(Span {
                text: truncate_to_width(line, inner_width),
                style: format!("{CODE_BG}{TEXT_PRIMARY}"),
                link: None,
            }),
            Some(segments) => {
                for segment in segments {
                    spans.push(Span {
                        text: truncate_to_width(&segment.text, inner_width),
                        style: format!("{CODE_BG}{}", syntax_color(segment.token)),
                        link: None,
                    });
                }
            }
        }
        rows.push(Row {
            spans,
            fill: Some(CODE_BG.to_string()),
            wrap: None,
        });
    }
    rows.push(Row {
        spans: spaces(band_start),
        fill: Some(CODE_BG.to_string()),
        wrap: None,
    });
}

fn wrap_plain_words(text: &str, limit: usize) -> Vec<String> {
    let width = limit.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0usize;

    for ch in graphemes(text) {
        let char_width = character_width(ch);
        if used + char_width > width && used > 0 {
            if let Some(space) = line.rfind(' ')
                && space > 0
            {
                let carry = line[space + 1..].to_string();
                lines.push(line[..space].to_string());
                line = carry;
                used = display_width(&line);
                line.push_str(ch);
                used += char_width;
                continue;
            }
            lines.push(line);
            line = String::new();
            used = 0;
        }
        line.push_str(ch);
        used += char_width;
    }
    lines.push(line);
    lines
}

fn pad_cell(text: &str, width: usize, align: Option<CellAlign>) -> String {
    let visible = fit_to_width(text, width);
    let padding = width.saturating_sub(display_width(&visible));
    match align {
        Some(CellAlign::Right) => format!("{}{visible}", " ".repeat(padding)),
        Some(CellAlign::Center) => {
            let left = padding / 2;
            format!(
                "{}{visible}{}",
                " ".repeat(left),
                " ".repeat(padding - left)
            )
        }
        _ => format!("{visible}{}", " ".repeat(padding)),
    }
}

fn column_widths(rows: &[Vec<String>], columns: usize, available: isize) -> Vec<usize> {
    let mut widths: Vec<usize> = (0..columns)
        .map(|index| {
            let mut m = MIN_COLUMN;
            for row in rows {
                if let Some(cell) = row.get(index) {
                    m = m.max(display_width(cell));
                }
            }
            m
        })
        .collect();
    let overhead = (columns * 3 + 1) as isize;
    let budget = (available - overhead).max(columns as isize) as usize;
    let total = |w: &[usize]| -> usize { w.iter().sum() };
    while total(&widths) > budget {
        let mut widest = 0usize;
        for index in 1..widths.len() {
            if widths[index] > widths[widest] {
                widest = index;
            }
        }
        if widths[widest] <= MIN_COLUMN {
            break;
        }
        widths[widest] -= 1;
    }
    widths
}

fn table_border(left: &str, middle: &str, right: &str, widths: &[usize], indent: usize) -> Row {
    let middle_parts: Vec<String> = widths.iter().map(|w| "─".repeat(*w + 2)).collect();
    let mut spans = spaces(indent);
    spans.push(Span {
        text: format!("{left}{}{right}", middle_parts.join(middle)),
        style: BORDER.to_string(),
        link: None,
    });
    Row {
        spans,
        fill: None,
        wrap: None,
    }
}

fn push_table_rows(
    rows: &mut Vec<Row>,
    cells: &[String],
    widths: &[usize],
    align: &[Option<CellAlign>],
    style: &str,
    indent: usize,
) {
    let wrapped: Vec<Vec<String>> = cells
        .iter()
        .enumerate()
        .map(|(index, cell)| wrap_plain_words(cell, widths.get(index).copied().unwrap_or(1)))
        .collect();
    let height = wrapped
        .iter()
        .map(|lines| lines.len())
        .max()
        .unwrap_or(0)
        .max(1);

    for line in 0..height {
        let mut spans = spaces(indent);
        for (column, width) in widths.iter().enumerate() {
            spans.push(Span {
                text: "│ ".to_string(),
                style: BORDER.to_string(),
                link: None,
            });
            let cell_line = wrapped
                .get(column)
                .and_then(|w| w.get(line))
                .map(String::as_str)
                .unwrap_or("");
            spans.push(Span {
                text: pad_cell(cell_line, *width, align.get(column).copied().flatten()),
                style: style.to_string(),
                link: None,
            });
            spans.push(Span {
                text: " ".to_string(),
                style: BORDER.to_string(),
                link: None,
            });
        }
        spans.push(Span {
            text: "│".to_string(),
            style: BORDER.to_string(),
            link: None,
        });
        rows.push(Row {
            spans,
            fill: None,
            wrap: None,
        });
    }
}

fn append_table(
    header: &[TableCell],
    body: &[Vec<TableCell>],
    align: &[Option<CellAlign>],
    width: usize,
    indent: usize,
    rows: &mut Vec<Row>,
) {
    let columns = header.len();
    let header_text: Vec<String> = header.iter().map(|c| plain_inline(&c.tokens)).collect();
    let body_text: Vec<Vec<String>> = body
        .iter()
        .map(|r| r.iter().map(|c| plain_inline(&c.tokens)).collect())
        .collect();
    let mut all_rows = vec![header_text.clone()];
    all_rows.extend(body_text.iter().cloned());
    let widths = column_widths(&all_rows, columns, (width as isize) - (indent as isize));

    rows.push(table_border("┌", "┬", "┐", &widths, indent));
    push_table_rows(
        rows,
        &header_text,
        &widths,
        align,
        &format!("{BOLD}{TEXT_PRIMARY}"),
        indent,
    );
    rows.push(table_border("├", "┼", "┤", &widths, indent));
    for (index, row) in body_text.iter().enumerate() {
        if index > 0 {
            rows.push(table_border("├", "┼", "┤", &widths, indent));
        }
        push_table_rows(rows, row, &widths, align, TEXT_PRIMARY, indent);
    }
    rows.push(table_border("└", "┴", "┘", &widths, indent));
}

fn html_atoms(line: &str, base: &str) -> Vec<Atom> {
    let mut atoms: Vec<Atom> = Vec::new();
    let mut buffer = String::new();
    let mut in_tag = false;
    let flush = |atoms: &mut Vec<Atom>, buffer: &mut String, style: &str| {
        for ch in graphemes(buffer) {
            atoms.push(Atom::Span(Span {
                text: ch.to_string(),
                style: style.to_string(),
                link: None,
            }));
        }
        buffer.clear();
    };

    for ch in graphemes(line) {
        if in_tag {
            buffer.push_str(ch);
            if ch == ">" {
                flush(&mut atoms, &mut buffer, &html_tag_style_full(base));
                in_tag = false;
            }
            continue;
        }
        if ch == "<" {
            flush(&mut atoms, &mut buffer, base);
            in_tag = true;
            buffer.push('<');
            continue;
        }
        buffer.push_str(ch);
    }
    let tail_style = if in_tag {
        html_tag_style_full(base)
    } else {
        base.to_string()
    };
    flush(&mut atoms, &mut buffer, &tail_style);
    atoms
}

fn html_tag_style_full(base: &str) -> String {
    format!("{base}{SYNTAX_TYPE}")
}

fn append_html(text: &str, width: usize, indent: usize, rows: &mut Vec<Row>) {
    let clean = sanitize_detail(text);
    for line in clean.split('\n') {
        if line.trim().is_empty() {
            continue;
        }
        push_wrapped(
            rows,
            html_atoms(line, TEXT_PRIMARY),
            width,
            spaces(indent),
            None,
        );
    }
}

/// Markdown 助手回复排版（对应 `createMarkdownRenderer(theme)(text, width)`）。
pub fn render_markdown(text: &str, width: usize) -> Vec<String> {
    render_markdown_with_meta(text, width).0
}

/// 与 `render_markdown` 相同，同时返回每行逻辑折行分组与换行 joiner 元数据。
pub fn render_markdown_with_meta(text: &str, width: usize) -> (Vec<String>, Vec<MarkdownLineMeta>) {
    if width == 0 || text.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut builder = MarkdownBuilder::new(text);
    let tokens = builder.parse_blocks();
    let mut rows: Vec<Row> = Vec::new();
    for token in &tokens {
        append_block(token, width, INDENT, &mut rows, true);
    }
    trim_blank_edges(&mut rows);
    let lines = rows.iter().map(|row| paint_row(row, width)).collect();
    let meta = rows
        .iter()
        .map(|row| MarkdownLineMeta {
            wrap_group: row.wrap.map(|wrap| wrap.group),
            join_space_before: row.wrap.is_some_and(|wrap| wrap.join_space),
        })
        .collect();
    (lines, meta)
}

#[allow(dead_code)]
fn wrap_text_fallback(text: &str, width: usize) -> Vec<String> {
    text.split('\n')
        .flat_map(|line| wrap_text(line, width.saturating_sub(INDENT).max(1)))
        .map(|line| {
            let visible = truncate_to_width(&format!("{}{}", " ".repeat(INDENT), line), width);
            let pad = width.saturating_sub(display_width(&visible));
            format!("{visible}{}", " ".repeat(pad))
        })
        .collect()
}
