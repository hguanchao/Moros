use super::*;

pub(super) const BOLD: &str = "\x1b[1m";
pub(super) const ITALIC: &str = "\x1b[3m";
pub(super) const STRIKE: &str = "\x1b[9m";
pub(super) const UNDERLINE: &str = "\x1b[4m";

pub(super) const INDENT: usize = 2;
pub(super) const CODE_PADDING: usize = 1;
pub(super) const RIGHT_PADDING: usize = 1;
pub(super) const MIN_COLUMN: usize = 3;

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
pub(super) enum Language {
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

pub(super) fn language_id(l: Language) -> &'static str {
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

pub(super) fn extension_language(ext: &str) -> Option<Language> {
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

pub(super) fn language_for_path(path: &str) -> Option<Language> {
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

pub(super) fn syntax_set() -> &'static SyntaxSet {
    static SS: OnceLock<SyntaxSet> = OnceLock::new();
    SS.get_or_init(|| {
        let mut builder = SyntaxSet::load_defaults_newlines().into_builder();
        for (yaml, name) in [
            (
                include_str!("../../../assets/syntaxes/TypeScript.sublime-syntax"),
                "TypeScript",
            ),
            (
                include_str!("../../../assets/syntaxes/Dockerfile.sublime-syntax"),
                "Dockerfile",
            ),
            (
                include_str!("../../../assets/syntaxes/INI.sublime-syntax"),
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

pub(super) fn syntect_syntax(language: Language) -> &'static syntect::parsing::SyntaxReference {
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

pub(super) fn scope_role(scope: &str) -> Option<SyntaxToken> {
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

pub(super) fn role_for_stack(stack: &ScopeStack) -> Option<SyntaxToken> {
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

pub(super) fn push_segment(line: &mut Vec<SyntaxSegment>, text: &str, token: Option<SyntaxToken>) {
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

pub(super) fn append_colored(
    lines: &mut Vec<Vec<SyntaxSegment>>,
    text: &str,
    token: Option<SyntaxToken>,
) {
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

pub(super) fn highlight_syntax(language: Language, code: &str) -> SyntaxLines {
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

pub(super) const CACHE_LIMIT: usize = 32;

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

pub(super) fn row_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\s*\d+ )([-+] | {2})(.*)$").unwrap())
}

pub(super) fn marked_row_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*\d+ ([-+]) ").unwrap())
}

pub(super) fn row_color(row: &str) -> &'static str {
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
pub(super) enum DiffSide {
    Old,
    New,
}

pub(super) fn diff_syntax(
    rows: &[String],
    file_name: &str,
) -> Option<Vec<Option<Vec<SyntaxSegment>>>> {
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

pub(super) fn diff_row_lines(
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
