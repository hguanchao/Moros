use super::*;

#[derive(Debug, Clone)]
pub(super) enum InlineToken {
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
pub(super) enum CellAlign {
    Left,
    Right,
    Center,
}

#[derive(Debug, Clone)]
pub(super) struct TableCell {
    pub(super) tokens: Vec<InlineToken>,
}

#[derive(Debug, Clone)]
pub(super) struct ListItem {
    pub(super) task: bool,
    pub(super) checked: bool,
    pub(super) tokens: Vec<Block>,
}

#[derive(Debug, Clone)]
pub(super) enum Block {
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

pub(super) fn heading_usize(h: HeadingLevel) -> usize {
    match h {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

pub(super) fn cell_align(a: Alignment) -> Option<CellAlign> {
    match a {
        Alignment::None => None,
        Alignment::Left => Some(CellAlign::Left),
        Alignment::Center => Some(CellAlign::Center),
        Alignment::Right => Some(CellAlign::Right),
    }
}

pub(super) fn plain_text_of(tokens: &[InlineToken]) -> String {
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

pub(super) struct MarkdownBuilder<'a, 'b> {
    pub(super) parser: std::iter::Peekable<pulldown_cmark::OffsetIter<'a>>,
    pub(super) source: &'a str,
    pub(super) _marker: std::marker::PhantomData<&'b ()>,
}

impl<'a> MarkdownBuilder<'a, '_> {
    pub(super) fn new(text: &'a str) -> Self {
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

    pub(super) fn parse_blocks(&mut self) -> Vec<Block> {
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

pub(super) fn inline_html_token(text: &str) -> InlineToken {
    InlineToken::Html(text.to_string())
}
