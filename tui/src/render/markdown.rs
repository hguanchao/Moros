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

const BOLD: &str = "\x1b[1m";
const ITALIC: &str = "\x1b[3m";
const STRIKE: &str = "\x1b[9m";
const UNDERLINE: &str = "\x1b[4m";

const INDENT: usize = 2;
const CODE_PADDING: usize = 1;
const RIGHT_PADDING: usize = 1;
const MIN_COLUMN: usize = 3;

/// 单行清洗（与 `sanitize.ts` `sanitizeLine` 一致）。
pub fn sanitize_line_md(value: &str) -> String {
    sanitize_line(value)
}

/// 多行清洗（与 `sanitize.ts` `sanitizeDetail` 一致）。
pub fn sanitize_detail(text: &str) -> String {
    text.split('\n')
        .map(sanitize_line)
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// syntax.ts + syntax-style.ts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxToken {
    Keyword,
    String,
    Number,
    Comment,
    Function,
    Type,
    Property,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxSegment {
    pub text: String,
    pub token: Option<SyntaxToken>,
}

pub type SyntaxLines = Vec<Vec<SyntaxSegment>>;

pub fn syntax_color(token: Option<SyntaxToken>) -> &'static str {
    match token {
        Some(SyntaxToken::Keyword) => SYNTAX_KEYWORD,
        Some(SyntaxToken::String) => SYNTAX_STRING,
        Some(SyntaxToken::Number) => SYNTAX_NUMBER,
        Some(SyntaxToken::Comment) => SYNTAX_COMMENT,
        Some(SyntaxToken::Function) => SYNTAX_FUNCTION,
        Some(SyntaxToken::Type) | Some(SyntaxToken::Property) => SYNTAX_TYPE,
        Some(SyntaxToken::Operator) => SYNTAX_OPERATOR,
        None => TEXT_PRIMARY,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Language {
    Bash,
    C,
    Cpp,
    Css,
    Diff,
    Dockerfile,
    Go,
    Ini,
    Java,
    JavaScript,
    Json,
    Makefile,
    Markdown,
    Python,
    Rust,
    Sql,
    TypeScript,
    Xml,
    Yaml,
}

fn language_id(l: Language) -> &'static str {
    match l {
        Language::Bash => "bash",
        Language::C => "c",
        Language::Cpp => "cpp",
        Language::Css => "css",
        Language::Diff => "diff",
        Language::Dockerfile => "dockerfile",
        Language::Go => "go",
        Language::Ini => "ini",
        Language::Java => "java",
        Language::JavaScript => "javascript",
        Language::Json => "json",
        Language::Makefile => "makefile",
        Language::Markdown => "markdown",
        Language::Python => "python",
        Language::Rust => "rust",
        Language::Sql => "sql",
        Language::TypeScript => "typescript",
        Language::Xml => "xml",
        Language::Yaml => "yaml",
    }
}

fn extension_language(ext: &str) -> Option<Language> {
    Some(match ext {
        "bash" | "sh" | "zsh" => Language::Bash,
        "c" | "h" => Language::C,
        "cc" | "cpp" | "cxx" | "hpp" => Language::Cpp,
        "cjs" | "js" | "jsx" | "mjs" => Language::JavaScript,
        "css" => Language::Css,
        "diff" => Language::Diff,
        "dockerfile" => Language::Dockerfile,
        "go" => Language::Go,
        "htm" | "html" | "vue" | "xml" => Language::Xml,
        "ini" | "properties" | "toml" => Language::Ini,
        "java" => Language::Java,
        "json" => Language::Json,
        "makefile" | "mk" => Language::Makefile,
        "markdown" | "md" => Language::Markdown,
        "mts" | "ts" | "tsx" => Language::TypeScript,
        "py" => Language::Python,
        "rs" => Language::Rust,
        "sql" => Language::Sql,
        "yaml" | "yml" => Language::Yaml,
        _ => return None,
    })
}

fn language_for_path(path: &str) -> Option<Language> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    if name.is_empty() {
        return None;
    }
    match name.as_str() {
        "dockerfile" => return Some(Language::Dockerfile),
        "makefile" => return Some(Language::Makefile),
        _ => {}
    }
    let dot = name.rfind('.')?;
    if dot == 0 || dot == name.len() - 1 {
        return None;
    }
    extension_language(&name[dot + 1..])
}

fn syntax_set() -> &'static SyntaxSet {
    static SS: OnceLock<SyntaxSet> = OnceLock::new();
    SS.get_or_init(|| {
        let mut builder = SyntaxSet::load_defaults_newlines().into_builder();
        for (yaml, name) in [
            (
                include_str!("../../assets/syntaxes/TypeScript.sublime-syntax"),
                "TypeScript",
            ),
            (
                include_str!("../../assets/syntaxes/Dockerfile.sublime-syntax"),
                "Dockerfile",
            ),
            (
                include_str!("../../assets/syntaxes/INI.sublime-syntax"),
                "INI",
            ),
        ] {
            if let Ok(def) =
                syntect::parsing::SyntaxDefinition::load_from_str(yaml, true, Some(name))
            {
                builder.add(def);
            }
        }
        builder.build()
    })
}

fn syntect_syntax(language: Language) -> &'static syntect::parsing::SyntaxReference {
    let ss = syntax_set();
    let candidates: &[&str] = match language {
        Language::Bash => &["Bourne Again Shell (bash)", "Shell-Unix-Generic"],
        Language::C => &["C"],
        Language::Cpp => &["C++"],
        Language::Css => &["CSS"],
        Language::Diff => &["Diff"],
        Language::Dockerfile => &["Dockerfile"],
        Language::Go => &["Go"],
        Language::Ini => &["INI"],
        Language::Java => &["Java"],
        Language::JavaScript => &["JavaScript (Babel)", "JavaScript"],
        Language::Json => &["JSON"],
        Language::Makefile => &["Makefile"],
        Language::Markdown => &["Markdown"],
        Language::Python => &["Python"],
        Language::Rust => &["Rust"],
        Language::Sql => &["SQL"],
        Language::TypeScript => &["TypeScript"],
        Language::Xml => &["XML"],
        Language::Yaml => &["YAML"],
    };
    for name in candidates {
        if let Some(s) = ss.find_syntax_by_name(name) {
            return s;
        }
    }
    ss.find_syntax_plain_text()
}

fn scope_role(scope: &str) -> Option<SyntaxToken> {
    let s = scope.split('.').next().unwrap_or(scope);
    if scope.starts_with("entity.name.tag")
        || scope.starts_with("punctuation")
        || scope.starts_with("meta.bracket")
    {
        return None;
    }
    match s {
        "comment" => return Some(SyntaxToken::Comment),
        "string" => {
            if scope.contains(".regexp") || scope.starts_with("string.regexp") {
                return Some(SyntaxToken::String);
            }
            if scope.starts_with("string.quoted")
                || scope.starts_with("string.interpol")
                || scope.starts_with("string.template")
            {
                return Some(SyntaxToken::String);
            }
            return Some(SyntaxToken::String);
        }
        "constant" => {
            if scope.starts_with("constant.numeric") {
                return Some(SyntaxToken::Number);
            }
            if scope.starts_with("constant.character") {
                return Some(SyntaxToken::String);
            }
            if scope.starts_with("constant.language") || scope.starts_with("constant.other.symbol")
            {
                return Some(SyntaxToken::Keyword);
            }
            return None;
        }
        "keyword" => {
            if scope.starts_with("keyword.operator") {
                return None;
            }
            return Some(SyntaxToken::Keyword);
        }
        "storage" => return Some(SyntaxToken::Keyword),
        "support" => {
            if scope.starts_with("support.function") {
                return Some(SyntaxToken::Function);
            }
            if scope.starts_with("support.type") || scope.starts_with("support.class") {
                if scope.starts_with("support.type.property-name") {
                    return Some(SyntaxToken::Property);
                }
                return Some(SyntaxToken::Type);
            }
            if scope.starts_with("support.constant") {
                return Some(SyntaxToken::Keyword);
            }
            return None;
        }
        "entity" => {
            if scope.starts_with("entity.name.function") || scope.starts_with("entity.name.macro") {
                return Some(SyntaxToken::Function);
            }
            if scope.starts_with("entity.name.type")
                || scope.starts_with("entity.name.class")
                || scope.starts_with("entity.name.struct")
                || scope.starts_with("entity.name.enum")
                || scope.starts_with("entity.name.trait")
                || scope.starts_with("entity.name.interface")
                || scope.starts_with("entity.name.module")
            {
                return Some(SyntaxToken::Type);
            }
            if scope.starts_with("entity.other.attribute-name")
                || scope.starts_with("entity.other.inherited-class")
            {
                if scope.starts_with("entity.other.attribute-name") {
                    return Some(SyntaxToken::Property);
                }
                return Some(SyntaxToken::Type);
            }
            return None;
        }
        "variable" => {
            if scope.starts_with("variable.other.member")
                || scope.starts_with("variable.other.property")
            {
                return Some(SyntaxToken::Property);
            }
            if scope.starts_with("variable.function") {
                return Some(SyntaxToken::Function);
            }
            return Some(SyntaxToken::Operator);
        }
        "meta" => {
            if scope.starts_with("meta.object-literal.key")
                || scope.starts_with("meta.mapping.key")
                || scope.starts_with("meta.record.key")
            {
                return Some(SyntaxToken::Property);
            }
            return None;
        }
        "markup" => {
            if scope.starts_with("markup.quote") {
                return Some(SyntaxToken::Comment);
            }
            if scope.starts_with("markup.bold") {
                return None;
            }
            if scope.starts_with("markup.inserted") {
                return Some(SyntaxToken::String);
            }
            if scope.starts_with("markup.deleted") {
                return Some(SyntaxToken::Keyword);
            }
            if scope.starts_with("markup.heading") {
                return Some(SyntaxToken::Keyword);
            }
            if scope.starts_with("markup.list") {
                return Some(SyntaxToken::Keyword);
            }
            if scope.starts_with("markup.raw") || scope.starts_with("markup.inline.raw") {
                return Some(SyntaxToken::Type);
            }
            return None;
        }
        _ => {}
    }
    None
}

fn role_for_stack(stack: &ScopeStack) -> Option<SyntaxToken> {
    let built = stack.to_string();
    // 从最内层 scope 向外找第一个能映射到角色的 scope；但内外层基本角色不可被中间 punctuation 覆盖。
    let mut result: Option<SyntaxToken> = None;
    for token in built.split_whitespace() {
        if let Some(r) = scope_role(token) {
            result = Some(r);
        }
    }
    result
}

fn push_segment(line: &mut Vec<SyntaxSegment>, text: &str, token: Option<SyntaxToken>) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = line.last_mut()
        && last.token == token
    {
        last.text.push_str(text);
        return;
    }
    line.push(SyntaxSegment {
        text: text.to_string(),
        token,
    });
}

fn append_colored(lines: &mut Vec<Vec<SyntaxSegment>>, text: &str, token: Option<SyntaxToken>) {
    for (index, part) in text.split('\n').enumerate() {
        if index > 0 {
            lines.push(Vec::new());
        }
        if !part.is_empty()
            && let Some(last) = lines.last_mut()
        {
            push_segment(last, part, token);
        }
    }
}

fn highlight_syntax(language: Language, code: &str) -> SyntaxLines {
    let ss = syntax_set();
    let syntax = syntect_syntax(language);
    let mut parser = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut lines: Vec<Vec<SyntaxSegment>> = vec![Vec::new()];

    for line in syntect::util::LinesWithEndings::from(code) {
        let ops: Vec<(usize, ScopeStackOp)> = parser.parse_line(line, ss).unwrap_or_default();
        let mut last_idx = 0usize;
        let mut pending_role: Option<Option<SyntaxToken>> = None;
        for (idx, op) in ops {
            if idx > line.len() {
                continue;
            }
            if idx > last_idx && line.is_char_boundary(last_idx) && line.is_char_boundary(idx) {
                let role = pending_role
                    .take()
                    .unwrap_or_else(|| role_for_stack(&stack));
                append_colored(&mut lines, &line[last_idx..idx], role);
                last_idx = idx;
            }
            let _ = stack.apply(&op);
            pending_role = Some(role_for_stack(&stack));
        }
        if last_idx < line.len() && line.is_char_boundary(last_idx) {
            let role = pending_role.unwrap_or_else(|| role_for_stack(&stack));
            append_colored(&mut lines, &line[last_idx..], role);
        }
    }
    lines
}

const CACHE_LIMIT: usize = 32;

thread_local! {
    static SYNTAX_CACHE: RefCell<HashMap<String, SyntaxLines>> = RefCell::new(HashMap::new());
    static SYNTAX_ORDER: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
}

/// 按文件路径高亮整段代码并按行返回；语言无法识别时返回 `None`（对应 `highlightCode`）。
pub fn highlight_code(code: &str, path: &str) -> Option<SyntaxLines> {
    let language = language_for_path(path)?;
    let key = format!("{}\u{0}{}", language_id(language), code);
    if let Some(cached) = SYNTAX_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Some(cached);
    }
    let lines = highlight_syntax(language, code);
    SYNTAX_ORDER.with(|o| {
        let mut order = o.borrow_mut();
        if order.len() >= CACHE_LIMIT
            && let Some(oldest) = order.pop_front()
        {
            SYNTAX_CACHE.with(|c| {
                c.borrow_mut().remove(&oldest);
            });
        }
        order.push_back(key.clone());
    });
    SYNTAX_CACHE.with(|c| {
        c.borrow_mut().insert(key, lines.clone());
    });
    Some(lines)
}

// ---------------------------------------------------------------------------
// diff.ts
// ---------------------------------------------------------------------------

fn row_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\s*\d+ )([-+] | {2})(.*)$").unwrap())
}

fn marked_row_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*\d+ ([-+]) ").unwrap())
}

fn row_color(row: &str) -> &'static str {
    if let Some(c) = marked_row_regex().captures(row) {
        return if &c[1] == "+" { SUCCESS } else { ERROR };
    }
    if row.trim_start().starts_with('…') {
        return TEXT_SUBTLE;
    }
    if row.starts_with('+') {
        return SUCCESS;
    }
    if row.starts_with('-') {
        return ERROR;
    }
    TEXT_SECONDARY
}

#[derive(Clone, Copy)]
enum DiffSide {
    Old,
    New,
}

fn diff_syntax(rows: &[String], file_name: &str) -> Option<Vec<Option<Vec<SyntaxSegment>>>> {
    let mut old_lines: Vec<String> = Vec::new();
    let mut new_lines: Vec<String> = Vec::new();
    let mut slots: Vec<Option<(DiffSide, usize)>> = Vec::new();

    for row in rows {
        let Some(m) = row_regex().captures(row) else {
            slots.push(None);
            continue;
        };
        let marker = m.get(2).map(|x| x.as_str()).unwrap_or("  ");
        let text = m.get(3).map(|x| x.as_str()).unwrap_or("");
        if marker == "- " {
            slots.push(Some((DiffSide::Old, old_lines.len())));
            old_lines.push(text.to_string());
            continue;
        }
        slots.push(Some((DiffSide::New, new_lines.len())));
        new_lines.push(text.to_string());
        if marker == "  " {
            old_lines.push(text.to_string());
        }
    }

    let old_parsed = if old_lines.is_empty() {
        None
    } else {
        highlight_code(&old_lines.join("\n"), file_name)
    };
    let new_parsed = if new_lines.is_empty() {
        None
    } else {
        highlight_code(&new_lines.join("\n"), file_name)
    };
    if old_parsed.is_none() && new_parsed.is_none() {
        return None;
    }

    Some(
        slots
            .into_iter()
            .map(|slot| {
                let (side, index) = slot?;
                let parsed = match side {
                    DiffSide::Old => &old_parsed,
                    DiffSide::New => &new_parsed,
                };
                parsed.as_ref()?.get(index).cloned()
            })
            .collect(),
    )
}

fn diff_row_lines(
    row: &str,
    syntax: Option<&Vec<SyntaxSegment>>,
    geometry: BandGeometry,
) -> Vec<String> {
    let color = row_color(row);
    let Some(m) = row_regex().captures(row) else {
        return banded_lines(row, geometry, color, DETAIL_BG);
    };
    let gutter = m.get(1).map(|x| x.as_str()).unwrap_or("");
    let marker = m.get(2).map(|x| x.as_str()).unwrap_or("  ");
    let background = if marker == "+ " {
        DIFF_INSERT_BG
    } else if marker == "- " {
        DIFF_DELETE_BG
    } else {
        DETAIL_BG
    };
    let marker_color = if marker == "+ " {
        SUCCESS
    } else if marker == "- " {
        ERROR
    } else {
        color
    };
    let segments: Vec<ColoredSegment> = match syntax {
        None => vec![ColoredSegment {
            text: m.get(3).map(|x| x.as_str()).unwrap_or("").to_string(),
            color: color.to_string(),
        }],
        Some(segs) => segs
            .iter()
            .map(|s| ColoredSegment {
                text: s.text.clone(),
                color: syntax_color(s.token).to_string(),
            })
            .collect(),
    };
    hanging_lines(
        gutter,
        marker,
        &segments,
        geometry,
        HangingOptions {
            background,
            gutter_color: marker_color,
            marker_color,
        },
    )
}

/// 已切好行号文本的 diff 渲染（对应 `diffLines`）。
pub fn diff_lines(rows: &[String], file_name: &str, geometry: BandGeometry) -> Vec<String> {
    let syntax = diff_syntax(rows, file_name);
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        out.extend(diff_row_lines(
            row,
            syntax
                .as_ref()
                .and_then(|s| s.get(index))
                .and_then(|x| x.as_ref()),
            geometry,
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// markdown.ts token 结构
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum InlineToken {
    Strong(Vec<InlineToken>),
    Em(Vec<InlineToken>),
    Del(Vec<InlineToken>),
    CodeSpan(String),
    Link {
        href: String,
        tokens: Vec<InlineToken>,
        bracket_raw: bool,
    },
    Image {
        href: String,
        text: String,
    },
    Br,
    Checkbox(bool),
    Html(String),
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellAlign {
    Left,
    Right,
    Center,
}

#[derive(Debug, Clone)]
struct TableCell {
    tokens: Vec<InlineToken>,
}

#[derive(Debug, Clone)]
struct ListItem {
    task: bool,
    checked: bool,
    tokens: Vec<Block>,
}

#[derive(Debug, Clone)]
enum Block {
    Space,
    Heading {
        depth: usize,
        tokens: Vec<InlineToken>,
    },
    Paragraph(Vec<InlineToken>),
    Text(Vec<InlineToken>),
    List {
        start: Option<u64>,
        ordered: bool,
        loose: bool,
        items: Vec<ListItem>,
    },
    Blockquote(Vec<Block>),
    Code {
        text: String,
        lang: Option<String>,
    },
    Hr,
    Table {
        header: Vec<TableCell>,
        rows: Vec<Vec<TableCell>>,
        align: Vec<Option<CellAlign>>,
    },
    Html(String),
}

fn heading_usize(h: HeadingLevel) -> usize {
    match h {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn cell_align(a: Alignment) -> Option<CellAlign> {
    match a {
        Alignment::None => None,
        Alignment::Left => Some(CellAlign::Left),
        Alignment::Center => Some(CellAlign::Center),
        Alignment::Right => Some(CellAlign::Right),
    }
}

fn plain_text_of(tokens: &[InlineToken]) -> String {
    let mut out = String::new();
    for t in tokens {
        match t {
            InlineToken::Strong(c) | InlineToken::Em(c) | InlineToken::Del(c) => {
                out.push_str(&plain_text_of(c))
            }
            InlineToken::CodeSpan(s) | InlineToken::Text(s) | InlineToken::Html(s) => {
                out.push_str(s)
            }
            InlineToken::Link { tokens, .. } => out.push_str(&plain_text_of(tokens)),
            InlineToken::Image { text, .. } => out.push_str(text),
            InlineToken::Br => out.push(' '),
            InlineToken::Checkbox(c) => out.push_str(if *c { "[x] " } else { "[ ] " }),
        }
    }
    out
}

pub(crate) fn markdown_options() -> Options {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    opts
}

pub(crate) fn blank_markdown_line(width: usize) -> String {
    paint_row(
        &Row {
            spans: Vec::new(),
            fill: None,
            wrap: None,
        },
        width,
    )
}

struct MarkdownBuilder<'a, 'b> {
    parser: std::iter::Peekable<pulldown_cmark::OffsetIter<'a>>,
    source: &'a str,
    _marker: std::marker::PhantomData<&'b ()>,
}

impl<'a> MarkdownBuilder<'a, '_> {
    fn new(text: &'a str) -> Self {
        Self {
            parser: Parser::new_ext(text, markdown_options())
                .into_offset_iter()
                .peekable(),
            source: text,
            _marker: std::marker::PhantomData,
        }
    }

    fn peek(&mut self) -> Option<&Event<'a>> {
        self.parser.peek().map(|(e, _)| e)
    }

    fn next(&mut self) -> Option<Event<'a>> {
        self.parser.next().map(|(e, _)| e)
    }

    fn leading_para_spaces(&self, start: usize) -> usize {
        let line_start = self.source[..start].rfind('\n').map_or(0, |i| i + 1);
        let prefix = &self.source[line_start..start];
        if prefix.bytes().all(|b| b == b' ') {
            prefix.len().min(3)
        } else {
            0
        }
    }

    fn is_end(e: &Event<'_>, tag: &TagEnd) -> bool {
        match (e, tag) {
            (Event::End(a), b) => std::mem::discriminant(a) == std::mem::discriminant(b),
            _ => false,
        }
    }

    fn parse_blocks(&mut self) -> Vec<Block> {
        let mut out = Vec::new();
        while let Some(ev) = self.peek() {
            if matches!(
                ev,
                Event::End(TagEnd::List(_))
                    | Event::End(TagEnd::Item)
                    | Event::End(TagEnd::BlockQuote(_))
            ) {
                break;
            }
            let ev = self.next().unwrap();
            let start_pos = self.parser.peek().map(|(_, r)| r.start).unwrap_or(0);
            match ev {
                Event::Start(Tag::Paragraph) => {
                    let lead = self.leading_para_spaces(start_pos);
                    let mut tokens = self.parse_inlines(TagEnd::Paragraph);
                    if lead > 0 {
                        tokens.insert(0, InlineToken::Text(" ".repeat(lead)));
                    }
                    out.push(Block::Paragraph(tokens));
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    let tokens = self.parse_inlines(TagEnd::Heading(level));
                    out.push(Block::Heading {
                        depth: heading_usize(level),
                        tokens,
                    });
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    let tokens = self.parse_blocks();
                    self.consume_end(&TagEnd::BlockQuote(None));
                    out.push(Block::Blockquote(tokens));
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            let s = info.trim();
                            // marked 的 lang 保留围栏首词之后的完整 info 供 split(/\s+/) 取首词
                            Some(s.to_string())
                        }
                        CodeBlockKind::Indented => None,
                    };
                    let mut text = String::new();
                    while let Some(e) = self.next() {
                        match e {
                            Event::End(TagEnd::CodeBlock) => break,
                            Event::Text(t) => text.push_str(&t),
                            _ => {}
                        }
                    }
                    out.push(Block::Code { text, lang });
                }
                Event::Rule => out.push(Block::Hr),
                Event::Start(Tag::HtmlBlock) => {
                    let mut text = String::new();
                    while let Some(e) = self.next() {
                        match e {
                            Event::End(TagEnd::HtmlBlock) => break,
                            Event::Html(t) | Event::InlineHtml(t) => text.push_str(&t),
                            _ => {}
                        }
                    }
                    out.push(Block::Html(text));
                }
                Event::Html(t) | Event::InlineHtml(t) => {
                    out.push(Block::Html(t.to_string()));
                }
                Event::Start(Tag::List(start)) => {
                    out.push(self.parse_list(start));
                }
                Event::Start(Tag::Table(align)) => {
                    out.push(self.parse_table(align.into_iter().map(cell_align).collect()));
                }
                Event::Start(Tag::Item) => {
                    self.consume_end(&TagEnd::Item);
                }
                Event::Text(t) => {
                    out.push(Block::Text(vec![InlineToken::Text(t.to_string())]));
                }
                Event::SoftBreak => {
                    out.push(Block::Space);
                }
                _ => {}
            }
        }
        out
    }

    fn consume_end(&mut self, tag: &TagEnd) {
        if let Some(ev) = self.peek()
            && Self::is_end(ev, tag)
        {
            self.next();
        }
    }

    fn parse_list(&mut self, start: Option<u64>) -> Block {
        let ordered = start.is_some();
        let mut items: Vec<ListItem> = Vec::new();
        let mut has_loose_para = false;
        while let Some(ev) = self.peek() {
            if matches!(ev, Event::End(TagEnd::List(_))) {
                self.next();
                break;
            }
            match ev {
                Event::Start(Tag::Item) => {
                    self.next();
                    let (item, para_in_item) = self.parse_item();
                    if para_in_item {
                        has_loose_para = true;
                    }
                    items.push(item);
                }
                Event::End(TagEnd::Item) => {
                    self.next();
                }
                _ => {
                    self.next();
                }
            }
        }
        let loose = has_loose_para;
        Block::List {
            start,
            ordered,
            loose,
            items,
        }
    }

    fn parse_item(&mut self) -> (ListItem, bool) {
        let mut task = false;
        let mut checked = false;
        let mut blocks: Vec<Block> = Vec::new();
        let mut run: Vec<InlineToken> = Vec::new();
        let mut has_para = false;

        while let Some(ev) = self.peek() {
            if matches!(ev, Event::End(TagEnd::Item)) {
                self.next();
                break;
            }
            let ev = self.next().unwrap();
            match ev {
                Event::TaskListMarker(c) => {
                    if task {
                        // 非首个 checkbox 走行内
                        run.push(InlineToken::Checkbox(c));
                    } else {
                        task = true;
                        checked = c;
                    }
                }
                Event::Start(Tag::Paragraph) => {
                    has_para = true;
                    if !run.is_empty() {
                        blocks.push(Block::Text(std::mem::take(&mut run)));
                    }
                    blocks.push(Block::Paragraph(self.parse_inlines(TagEnd::Paragraph)));
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    if !run.is_empty() {
                        blocks.push(Block::Text(std::mem::take(&mut run)));
                    }
                    blocks.push(Block::Heading {
                        depth: heading_usize(level),
                        tokens: self.parse_inlines(TagEnd::Heading(level)),
                    });
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    if !run.is_empty() {
                        blocks.push(Block::Text(std::mem::take(&mut run)));
                    }
                    let inner = self.parse_blocks();
                    self.consume_end(&TagEnd::BlockQuote(None));
                    blocks.push(Block::Blockquote(inner));
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    if !run.is_empty() {
                        blocks.push(Block::Text(std::mem::take(&mut run)));
                    }
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => Some(info.trim().to_string()),
                        CodeBlockKind::Indented => None,
                    };
                    let mut text = String::new();
                    while let Some(e) = self.next() {
                        match e {
                            Event::End(TagEnd::CodeBlock) => break,
                            Event::Text(t) => text.push_str(&t),
                            _ => {}
                        }
                    }
                    blocks.push(Block::Code { text, lang });
                }
                Event::Start(Tag::List(start)) => {
                    if !run.is_empty() {
                        blocks.push(Block::Text(std::mem::take(&mut run)));
                    }
                    blocks.push(self.parse_list(start));
                }
                Event::Start(Tag::HtmlBlock) => {
                    if !run.is_empty() {
                        blocks.push(Block::Text(std::mem::take(&mut run)));
                    }
                    let mut text = String::new();
                    while let Some(e) = self.next() {
                        match e {
                            Event::End(TagEnd::HtmlBlock) => break,
                            Event::Html(t) | Event::InlineHtml(t) => text.push_str(&t),
                            _ => {}
                        }
                    }
                    blocks.push(Block::Html(text));
                }
                Event::Html(t) | Event::InlineHtml(t) => {
                    run.push(inline_html_token(&t));
                }
                Event::Rule => {
                    if !run.is_empty() {
                        blocks.push(Block::Text(std::mem::take(&mut run)));
                    }
                    blocks.push(Block::Hr);
                }
                _ => {
                    self.push_inline_event(ev, &mut run);
                }
            }
        }
        if !run.is_empty() {
            blocks.push(Block::Text(run));
        }
        (
            ListItem {
                task,
                checked,
                tokens: blocks,
            },
            has_para,
        )
    }

    fn parse_inlines(&mut self, end_tag: TagEnd) -> Vec<InlineToken> {
        let mut out = Vec::new();
        while let Some(ev) = self.peek() {
            if Self::is_end(ev, &end_tag)
                || matches!(
                    ev,
                    Event::End(TagEnd::TableCell)
                        | Event::End(TagEnd::TableHead)
                        | Event::End(TagEnd::Item)
                )
            {
                self.next();
                break;
            }
            let ev = self.next().unwrap();
            self.push_inline_event(ev, &mut out);
        }
        out
    }

    fn push_inline_event(&mut self, ev: Event<'a>, out: &mut Vec<InlineToken>) {
        match ev {
            Event::Start(Tag::Strong) => {
                out.push(InlineToken::Strong(self.parse_inlines(TagEnd::Strong)));
            }
            Event::Start(Tag::Emphasis) => {
                out.push(InlineToken::Em(self.parse_inlines(TagEnd::Emphasis)));
            }
            Event::Start(Tag::Strikethrough) => {
                out.push(InlineToken::Del(self.parse_inlines(TagEnd::Strikethrough)));
            }
            Event::Start(Tag::Link {
                dest_url,
                link_type,
                ..
            }) => {
                let bracket_raw = matches!(
                    link_type,
                    LinkType::Inline
                        | LinkType::Reference
                        | LinkType::Collapsed
                        | LinkType::Shortcut
                );
                let inner = self.parse_inlines(TagEnd::Link);
                out.push(InlineToken::Link {
                    href: dest_url.to_string(),
                    tokens: inner,
                    bracket_raw,
                });
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let inner = self.parse_inlines(TagEnd::Image);
                out.push(InlineToken::Image {
                    href: dest_url.to_string(),
                    text: plain_text_of(&inner),
                });
            }
            Event::Code(s) => out.push(InlineToken::CodeSpan(s.to_string())),
            Event::Text(t) => out.push(InlineToken::Text(t.to_string())),
            Event::SoftBreak => out.push(InlineToken::Text("\n".to_string())),
            Event::HardBreak => out.push(InlineToken::Br),
            Event::TaskListMarker(c) => out.push(InlineToken::Checkbox(c)),
            Event::Html(t) | Event::InlineHtml(t) => out.push(inline_html_token(&t)),
            Event::FootnoteReference(name) => out.push(InlineToken::Text(format!("[{name}]"))),
            _ => {}
        }
    }

    fn parse_table(&mut self, align: Vec<Option<CellAlign>>) -> Block {
        let mut header: Vec<TableCell> = Vec::new();
        let mut rows: Vec<Vec<TableCell>> = Vec::new();
        let mut in_head = false;
        let mut current_row: Vec<TableCell> = Vec::new();
        let mut current_cell: Vec<InlineToken> = Vec::new();
        let mut cell_open = false;

        while let Some(ev) = self.next() {
            match ev {
                Event::End(TagEnd::Table) => break,
                Event::Start(Tag::TableHead) => in_head = true,
                Event::End(TagEnd::TableHead) => {
                    in_head = false;
                }
                Event::Start(Tag::TableRow) => current_row = Vec::new(),
                Event::End(TagEnd::TableRow) => {
                    rows.push(std::mem::take(&mut current_row));
                }
                Event::Start(Tag::TableCell) => {
                    current_cell = Vec::new();
                    cell_open = true;
                }
                Event::End(TagEnd::TableCell) => {
                    if cell_open {
                        let cell = TableCell {
                            tokens: std::mem::take(&mut current_cell),
                        };
                        if in_head {
                            header.push(cell);
                        } else {
                            current_row.push(cell);
                        }
                        cell_open = false;
                    }
                }
                other => {
                    if cell_open {
                        self.push_inline_event(other, &mut current_cell);
                    }
                }
            }
        }

        // 若对齐数组比列短则补齐；pulldown-cmark 保证一致
        Block::Table {
            header,
            rows,
            align,
        }
    }
}

fn inline_html_token(text: &str) -> InlineToken {
    InlineToken::Html(text.to_string())
}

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
