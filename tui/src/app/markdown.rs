//! Markdown 排版：标题、列表、引用、代码块、行内强调与基础语法着色。

use unicode_width::UnicodeWidthChar;

use crate::app::style::Role;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MdStyle {
    pub role: Role,
    pub bold: bool,
    pub italic: bool,
    pub dim: bool,
    pub underline: bool,
    pub strike: bool,
    pub code_bg: bool,
    pub diff: Option<i8>,
}

impl MdStyle {
    pub fn new(role: Role) -> Self {
        Self {
            role,
            ..Default::default()
        }
    }

    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    pub fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    pub fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    pub fn strike(mut self) -> Self {
        self.strike = true;
        self
    }

    pub fn code(mut self) -> Self {
        self.code_bg = true;
        self.role = Role::Primary;
        self
    }
}

#[derive(Debug, Clone)]
pub struct MdSpan {
    pub text: String,
    pub style: MdStyle,
}

#[derive(Debug, Clone, Default)]
pub struct MdLine {
    pub spans: Vec<MdSpan>,
    pub indent: usize,
}

impl MdLine {
    pub fn plain(&self) -> String {
        let mut output = " ".repeat(self.indent);
        for span in &self.spans {
            output.push_str(&span.text);
        }
        output
    }

    fn new(indent: usize) -> Self {
        Self {
            spans: Vec::new(),
            indent,
        }
    }

    fn push(&mut self, text: impl Into<String>, style: MdStyle) {
        let text: String = text.into();
        if text.is_empty() {
            return;
        }
        if let Some(last) = self.spans.last_mut()
            && last.style == style
        {
            last.text.push_str(&text);
            return;
        }
        self.spans.push(MdSpan { text, style });
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn parse_inline(text: &str, base: MdStyle) -> Vec<MdSpan> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut buffer = String::new();
    let flush = |buffer: &mut String, spans: &mut Vec<MdSpan>| {
        if !buffer.is_empty() {
            spans.push(MdSpan {
                text: std::mem::take(buffer),
                style: base,
            });
        }
    };
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '`' {
            flush(&mut buffer, &mut spans);
            let mut end = index + 1;
            while end < chars.len() && chars[end] != '`' {
                end += 1;
            }
            if end < chars.len() && end > index + 1 {
                let content: String = chars[index + 1..end].iter().collect();
                spans.push(MdSpan {
                    text: content,
                    style: base.code(),
                });
                index = end + 1;
                continue;
            }
        }
        if ch == '*' || ch == '_' || ch == '~' {
            let doubled = index + 1 < chars.len() && chars[index + 1] == ch;
            let marker_len = if doubled { 2 } else { 1 };
            let boundary_ok = if ch == '_' && !doubled {
                index == 0 || !is_word_char(chars[index - 1])
            } else {
                true
            };
            if boundary_ok {
                let mut end = index + marker_len;
                let mut found = None;
                while end + marker_len <= chars.len() {
                    if chars[end] == ch {
                        if doubled {
                            if end + 1 < chars.len() && chars[end + 1] == ch {
                                found = Some(end);
                                break;
                            }
                            end += 1;
                            continue;
                        }
                        if (end == 0 || chars[end - 1] != ch)
                            && (end + 1 >= chars.len() || chars[end + 1] != ch)
                            && (ch != '_'
                                || end + 1 >= chars.len()
                                || !is_word_char(chars[end + 1]))
                        {
                            found = Some(end);
                            break;
                        }
                    }
                    end += 1;
                }
                if let Some(end) = found
                    && end > index + marker_len
                {
                    flush(&mut buffer, &mut spans);
                    let content: String = chars[index + marker_len..end].iter().collect();
                    let mut style = base;
                    match (ch, doubled) {
                        ('*', true) | ('_', true) => style = style.bold(),
                        ('~', true) => style = style.strike(),
                        _ => style = style.italic(),
                    }
                    spans.extend(parse_inline(&content, style));
                    index = end + marker_len;
                    continue;
                }
            }
        }
        if ch == '[' {
            let mut close = index + 1;
            while close < chars.len() && chars[close] != ']' && chars[close] != '\n' {
                close += 1;
            }
            if close + 1 < chars.len() && chars[close] == ']' && chars[close + 1] == '(' {
                let mut paren = close + 2;
                while paren < chars.len() && chars[paren] != ')' && chars[paren] != '\n' {
                    paren += 1;
                }
                if paren < chars.len() && chars[paren] == ')' {
                    flush(&mut buffer, &mut spans);
                    let label: String = chars[index + 1..close].iter().collect();
                    let style = base.underline();
                    spans.extend(parse_inline(&label, style));
                    index = paren + 1;
                    continue;
                }
            }
        }
        buffer.push(ch);
        index += 1;
    }
    flush(&mut buffer, &mut spans);
    spans
}

fn syntax_spans(line: &str, language: &str) -> Vec<MdSpan> {
    let base = MdStyle::new(Role::Primary);
    let trimmed = line.trim_start();
    if trimmed.starts_with("//")
        || trimmed.starts_with('#')
            && !language.starts_with("c")
            && language != "css"
            && language != "py"
            && language != "python"
    {
        return vec![MdSpan {
            text: line.to_owned(),
            style: MdStyle::new(Role::Comment),
        }];
    }
    if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("--") {
        return vec![MdSpan {
            text: line.to_owned(),
            style: MdStyle::new(Role::Comment),
        }];
    }
    let mut output = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '"' || ch == '\'' || ch == '`' {
            let quote = ch;
            let start = index;
            index += 1;
            while index < chars.len() {
                if chars[index] == '\\' {
                    index += 2;
                    continue;
                }
                if chars[index] == quote {
                    index += 1;
                    break;
                }
                index += 1;
            }
            let text: String = chars[start..index.min(chars.len())].iter().collect();
            output.push(MdSpan {
                text,
                style: MdStyle::new(Role::String),
            });
            continue;
        }
        if ch.is_ascii_digit() && (index == 0 || !is_word_char(chars[index - 1])) {
            let start = index;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric()
                    || chars[index] == '.'
                    || chars[index] == '_')
            {
                index += 1;
            }
            output.push(MdSpan {
                text: chars[start..index].iter().collect(),
                style: MdStyle::new(Role::Number),
            });
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let start = index;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            let word: String = chars[start..index].iter().collect();
            let role = if matches!(
                word.as_str(),
                "fn" | "let"
                    | "const"
                    | "struct"
                    | "enum"
                    | "impl"
                    | "pub"
                    | "use"
                    | "mod"
                    | "if"
                    | "else"
                    | "match"
                    | "for"
                    | "while"
                    | "loop"
                    | "return"
                    | "async"
                    | "await"
                    | "move"
                    | "class"
                    | "def"
                    | "import"
                    | "from"
                    | "function"
                    | "new"
                    | "interface"
                    | "type"
                    | "true"
                    | "false"
                    | "None"
                    | "undefined"
                    | "null"
            ) {
                Role::Keyword
            } else if index < chars.len() && chars[index] == '(' {
                Role::Function
            } else if word.chars().next().is_some_and(char::is_uppercase) {
                Role::Type
            } else {
                Role::Primary
            };
            output.push(MdSpan {
                text: word,
                style: MdStyle::new(role),
            });
            continue;
        }
        let mut buffer = String::new();
        while index < chars.len() {
            let current = chars[index];
            if current == '"'
                || current == '\''
                || current == '`'
                || current.is_alphabetic()
                || current == '_'
            {
                break;
            }
            if current.is_ascii_digit() && (index == 0 || !is_word_char(chars[index - 1])) {
                break;
            }
            buffer.push(current);
            index += 1;
        }
        if buffer.is_empty() {
            buffer.push(chars[index]);
            index += 1;
        }
        output.push(MdSpan {
            text: buffer,
            style: base,
        });
    }
    output
}

fn char_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

fn wrap_spans(line: &MdLine, width: usize) -> Vec<MdLine> {
    if width == 0 {
        return vec![MdLine::default()];
    }
    let mut output = Vec::new();
    let mut current = MdLine::new(line.indent);
    let mut used = line.indent;
    let mut pending_space: Option<MdSpan> = None;
    for span in &line.spans {
        for ch in span.text.chars() {
            if ch == '\n' {
                output.push(std::mem::take(&mut current));
                current = MdLine::new(line.indent);
                used = line.indent;
                continue;
            }
            if ch == ' ' && pending_space.is_none() {
                pending_space = Some(MdSpan {
                    text: " ".to_owned(),
                    style: span.style,
                });
                continue;
            }
            let ch_width = char_width(ch);
            if used + ch_width > width && used > line.indent {
                output.push(std::mem::take(&mut current));
                current = MdLine::new(line.indent);
                used = line.indent;
                pending_space = None;
            }
            if let Some(space) = pending_space.take()
                && used < width
            {
                current.push(space.text, space.style);
                used += 1;
            }
            if used + ch_width > width && used > line.indent {
                output.push(std::mem::take(&mut current));
                current = MdLine::new(line.indent);
                used = line.indent;
            }
            current.push(ch.to_string(), span.style);
            used += ch_width;
        }
    }
    if !current.spans.is_empty() || output.is_empty() {
        output.push(current);
    }
    output
}

/// 将 Markdown 文本排版为带样式的行，每行（含缩进）不超过 `width`。
pub fn render_markdown(text: &str, width: usize) -> Vec<MdLine> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut in_code = false;
    let mut language = String::new();
    let mut paragraph = String::new();

    let flush_paragraph = |paragraph: &mut String, lines: &mut Vec<MdLine>| {
        if paragraph.trim().is_empty() {
            paragraph.clear();
            return;
        }
        let base = MdStyle::new(Role::Primary);
        let raw = MdLine {
            spans: parse_inline(paragraph.trim(), base),
            indent: 0,
        };
        lines.extend(wrap_spans(&raw, width));
        paragraph.clear();
    };

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim_start().starts_with("```") {
            flush_paragraph(&mut paragraph, &mut lines);
            if in_code {
                in_code = false;
                language.clear();
            } else {
                in_code = true;
                language = line
                    .trim_start()
                    .trim_start_matches("```")
                    .trim()
                    .to_ascii_lowercase();
            }
            continue;
        }
        if in_code {
            let mut spans = syntax_spans(line, &language);
            if spans.is_empty() {
                spans.push(MdSpan {
                    text: " ".to_owned(),
                    style: MdStyle::new(Role::Primary),
                });
            }
            let mut code_line = MdLine::new(2);
            for span in &mut spans {
                span.style.code_bg = true;
            }
            code_line.spans = spans;
            lines.extend(wrap_spans(&code_line, width));
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph, &mut lines);
            if !lines.is_empty()
                && lines
                    .last()
                    .is_some_and(|last: &MdLine| !last.spans.is_empty())
            {
                lines.push(MdLine::default());
            }
            continue;
        }
        if trimmed.starts_with('#') {
            flush_paragraph(&mut paragraph, &mut lines);
            let level = trimmed.chars().take_while(|ch| *ch == '#').count();
            let heading = trimmed.trim_start_matches('#').trim();
            let style = if level <= 1 {
                MdStyle::new(Role::Accent).bold()
            } else {
                MdStyle::new(Role::Primary).bold()
            };
            let raw_line = MdLine {
                spans: parse_inline(heading, style),
                indent: 0,
            };
            lines.extend(wrap_spans(&raw_line, width));
            continue;
        }
        if matches!(trimmed, "---" | "***" | "___") {
            flush_paragraph(&mut paragraph, &mut lines);
            let count = width.min(40);
            lines.push(MdLine {
                spans: vec![MdSpan {
                    text: "─".repeat(count),
                    style: MdStyle::new(Role::Border),
                }],
                indent: 0,
            });
            continue;
        }
        if let Some(quoted) = trimmed.strip_prefix('>') {
            flush_paragraph(&mut paragraph, &mut lines);
            let raw_line = MdLine {
                spans: parse_inline(quoted.trim(), MdStyle::new(Role::Secondary).italic()),
                indent: 2,
            };
            let mut wrapped = wrap_spans(&raw_line, width);
            for line in &mut wrapped {
                line.spans.insert(
                    0,
                    MdSpan {
                        text: "▎ ".to_owned(),
                        style: MdStyle::new(Role::Border),
                    },
                );
            }
            lines.extend(wrapped);
            continue;
        }
        let leading_spaces = line.len() - line.trim_start().len();
        let indent = (leading_spaces / 2).min(8);
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            flush_paragraph(&mut paragraph, &mut lines);
            let mut bullet = MdLine::new(indent);
            bullet.push("• ", MdStyle::new(Role::Secondary));
            let mut content = parse_inline(rest, MdStyle::new(Role::Primary));
            bullet.spans.append(&mut content);
            lines.extend(wrap_spans(&bullet, width));
            continue;
        }
        if let Some((prefix, rest)) = split_ordered(trimmed) {
            flush_paragraph(&mut paragraph, &mut lines);
            let mut item = MdLine::new(indent);
            item.push(format!("{prefix} "), MdStyle::new(Role::Secondary));
            item.spans
                .extend(parse_inline(&rest, MdStyle::new(Role::Primary)));
            lines.extend(wrap_spans(&item, width));
            continue;
        }
        if !paragraph.is_empty() {
            paragraph.push(' ');
        }
        paragraph.push_str(trimmed);
    }
    flush_paragraph(&mut paragraph, &mut lines);
    while lines.last().is_some_and(|line| line.spans.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        lines.push(MdLine::default());
    }
    lines
}

fn split_ordered(line: &str) -> Option<(String, String)> {
    let digits: String = line.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = line[digits.len()..].strip_prefix(". ")?;
    Some((format!("{digits}."), rest.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_headings_lists_and_code() {
        let lines = render_markdown("# Title\n\n- one\n- two\n\n```rust\nlet x = 1;\n```", 40);
        let plain: Vec<String> = lines.iter().map(MdLine::plain).collect();
        assert!(plain.iter().any(|line| line.contains("Title")));
        assert!(plain.iter().any(|line| line.contains("• one")));
        assert!(plain.iter().any(|line| line.contains("let x = 1;")));
    }

    #[test]
    fn inline_styles_never_exceed_width() {
        let lines = render_markdown(
            "This is **bold** and `code` and a [link](https://example.com).",
            18,
        );
        for line in &lines {
            let width: usize = line.plain().chars().map(char_width).sum();
            assert!(width <= 18, "{}", line.plain());
        }
    }
}
