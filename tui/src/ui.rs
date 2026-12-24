//! 整帧渲染：对话流、任务面板、菜单、审批/提问卡、整屏页与页脚。

use std::path::Path;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthChar;

use crate::app::copy;
use crate::app::markdown::{MdLine, MdStyle, render_markdown};
use crate::app::menus::{Menu, fork_title, is_image_path};
use crate::app::question::render_question_lines;
use crate::app::state::{App, PageState, StatusTone};
use crate::app::style::{self, Role};
use crate::app::transcript::{
    NoteKind, SpecStage, SubagentStatus, TodoStatus, TranscriptLine, TranscriptTodo, TurnOutcome,
};
use crate::term::text::{display_width, truncate_to_width, wrap_text, wrap_words};

#[derive(Debug, Clone)]
struct Span {
    text: String,
    style: Style,
}

impl Span {
    fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

type StyledLine = Vec<Span>;

fn md_style(style: MdStyle) -> Style {
    let mut result = Style::default().fg(style::fg(style.role));
    if style.bold {
        result = result.add_modifier(Modifier::BOLD);
    }
    if style.italic {
        result = result.add_modifier(Modifier::ITALIC);
    }
    if style.dim {
        result = result.add_modifier(Modifier::DIM);
    }
    if style.underline {
        result = result.add_modifier(Modifier::UNDERLINED);
    }
    if style.strike {
        result = result.add_modifier(Modifier::CROSSED_OUT);
    }
    if style.code_bg {
        result = result.bg(style::CODE_BG);
    }
    if let Some(diff) = style.diff {
        result = if diff > 0 {
            result.bg(style::DIFF_INSERT_BG)
        } else {
            result.bg(style::DIFF_DELETE_BG)
        };
    }
    result
}

fn push_wrapped_spans(target: &mut Vec<StyledLine>, spans: &[Span], width: usize) {
    let width = width.max(1);
    let mut current: StyledLine = Vec::new();
    let mut used = 0;
    for span in spans {
        for ch in span.text.chars() {
            if ch == '\n' {
                target.push(std::mem::take(&mut current));
                used = 0;
                continue;
            }
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + ch_width > width && used > 0 {
                target.push(std::mem::take(&mut current));
                used = 0;
            }
            if let Some(last) = current.last_mut() {
                if last.style == span.style {
                    last.text.push(ch);
                } else {
                    current.push(Span::new(ch.to_string(), span.style));
                }
            } else {
                current.push(Span::new(ch.to_string(), span.style));
            }
            used += ch_width;
        }
    }
    target.push(current);
}

struct Canvas<'a> {
    buf: &'a mut Buffer,
    area: Rect,
}

impl<'a> Canvas<'a> {
    fn new(frame: &'a mut Frame, area: Rect) -> Self {
        Self {
            buf: frame.buffer_mut(),
            area,
        }
    }

    fn fill(&mut self, y: u16, style: Style) {
        if y < self.area.y || y >= self.area.y + self.area.height {
            return;
        }
        for x in self.area.x..self.area.x + self.area.width {
            if let Some(cell) = self.buf.cell_mut((x, y)) {
                cell.set_symbol(" ");
                cell.set_style(style);
            }
        }
    }

    fn text(&mut self, x: u16, y: u16, text: &str, style: Style) {
        if y < self.area.y
            || y >= self.area.y + self.area.height
            || x >= self.area.x + self.area.width
        {
            return;
        }
        let right = self.area.x + self.area.width;
        let mut cx = x;
        for ch in text.chars() {
            if ch == '\n' {
                break;
            }
            let width = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
            if width == 0 {
                continue;
            }
            if cx + width > right {
                break;
            }
            if let Some(cell) = self.buf.cell_mut((cx, y)) {
                let mut buffer = [0u8; 4];
                cell.set_symbol(ch.encode_utf8(&mut buffer));
                cell.set_style(style);
            }
            cx += width;
        }
    }

    fn styled(&mut self, x: u16, y: u16, spans: &[Span], max_width: usize) {
        let right = (x as usize + max_width).min((self.area.x + self.area.width) as usize);
        let mut cx = x as usize;
        for span in spans {
            for ch in span.text.chars() {
                if ch == '\n' {
                    return;
                }
                let width = UnicodeWidthChar::width(ch).unwrap_or(0);
                if width == 0 {
                    continue;
                }
                if cx + width > right {
                    return;
                }
                if let Some(cell) = self.buf.cell_mut((cx as u16, y)) {
                    let mut buffer = [0u8; 4];
                    cell.set_symbol(ch.encode_utf8(&mut buffer));
                    cell.set_style(span.style);
                }
                cx += width;
            }
        }
    }

    fn styled_line(&mut self, y: u16, line: &[Span], width: usize) {
        self.fill(y, Style::default());
        self.styled(self.area.x, y, line, width);
    }
}

fn role_style(role: Role) -> Style {
    let mut style = style::style(role);
    if role == Role::Secondary || role == Role::Subtle || role == Role::Disabled {
        style = style.remove_modifier(Modifier::BOLD);
    }
    style
}

fn line_text(spans: &[Span]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

fn truncate_spans(spans: &[Span], width: usize) -> StyledLine {
    let mut output = Vec::new();
    let mut used = 0;
    for span in spans {
        let mut text = String::new();
        for ch in span.text.chars() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + ch_width > width {
                break;
            }
            text.push(ch);
            used += ch_width;
        }
        if !text.is_empty() {
            output.push(Span::new(text, span.style));
        }
        if used >= width {
            break;
        }
    }
    output
}

fn pad_line(mut line: StyledLine, width: usize, background: Option<Color>) -> StyledLine {
    let used: usize = display_width(&line_text(&line));
    if used < width {
        let mut style = Style::default();
        if let Some(bg) = background {
            style = style.bg(bg);
        }
        line.push(Span::new(" ".repeat(width - used), style));
    }
    line
}

// ── 对话流 ────────────────────────────────────────────────────────────────

fn render_tool_lines(
    tool: &crate::app::transcript::TranscriptTool,
    width: usize,
) -> Vec<StyledLine> {
    let mut lines = Vec::new();
    let running = tool.is_running();
    let (marker, color) = if tool.is_error {
        ("✗", style::ERROR)
    } else if running {
        ("◐", style::ACCENT)
    } else if tool.result.is_some() {
        ("✓", style::SUCCESS)
    } else {
        ("●", style::ACCENT)
    };
    let expanded = tool.detail_expanded || tool.result_expanded;
    let arrow = if expanded { "▾" } else { "▸" };
    let mut header = vec![
        Span::new(format!("  {arrow} "), Style::default().fg(style::SUBTLE)),
        Span::new(format!("{marker} "), Style::default().fg(color)),
        Span::new(
            tool.name.clone(),
            Style::default()
                .fg(style::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::new(format!(" {}", tool.detail), role_style(Role::Primary)),
    ];
    if let Some(metric) = &tool.metric {
        header.push(Span::new(format!("  {metric}"), role_style(Role::Subtle)));
    } else if running {
        if let Some(elapsed) = tool.elapsed_ms() {
            header.push(Span::new(
                format!("  {}", copy::format_duration(elapsed)),
                role_style(Role::Subtle),
            ));
        }
    } else if let Some(duration) = tool.duration_ms {
        header.push(Span::new(
            format!("  {}", copy::format_duration(duration)),
            role_style(Role::Subtle),
        ));
    }
    if expanded {
        if let Some(full) = &tool.full_detail {
            let mut body = full.lines();
            for _ in 0..40 {
                let Some(raw) = body.next() else { break };
                let content = format!("    {raw}");
                let spans = vec![Span::new(content, role_style(Role::Secondary))];
                push_wrapped_spans(&mut lines, &spans, width);
            }
        }
        if let Some(result) = &tool.result
            && (tool.result_expanded || tool.full_detail.is_none())
        {
            if result.trim().is_empty() {
                push_wrapped_spans(
                    &mut lines,
                    &[Span::new("    (no output)", role_style(Role::Subtle))],
                    width,
                );
            } else {
                for raw in result.lines().take(40) {
                    let spans = vec![Span::new(format!("    {raw}"), role_style(Role::Secondary))];
                    push_wrapped_spans(&mut lines, &spans, width);
                }
            }
        }
    }
    lines.insert(0, header);
    lines
}

fn tool_group_summary(members: &[crate::app::transcript::TranscriptTool]) -> String {
    let (mut read, mut list, mut search, mut command) = (0, 0, 0, 0);
    for member in members {
        match member.group {
            Some(crate::app::transcript::ToolGroupKind::Read) => read += 1,
            Some(crate::app::transcript::ToolGroupKind::List) => list += 1,
            Some(crate::app::transcript::ToolGroupKind::Search) => search += 1,
            Some(crate::app::transcript::ToolGroupKind::Command) => command += 1,
            None => {}
        }
    }
    let mut parts = Vec::new();
    if read > 0 {
        parts.push(format!(
            "Read {read} {}",
            if read == 1 { "file" } else { "files" }
        ));
    }
    if list > 0 {
        parts.push(format!(
            "Listed {list} {}",
            if list == 1 { "folder" } else { "folders" }
        ));
    }
    if search > 0 {
        parts.push(format!(
            "Searched {search} {}",
            if search == 1 { "pattern" } else { "patterns" }
        ));
    }
    if command > 0 {
        parts.push(format!(
            "Ran {command} {}",
            if command == 1 { "command" } else { "commands" }
        ));
    }
    parts.join(", ")
}

fn render_thinking_lines(
    block: &crate::app::transcript::TranscriptThinking,
    width: usize,
    tick: u64,
) -> Vec<StyledLine> {
    let mut lines = Vec::new();
    let arrow = if block.expanded { "▾" } else { "▸" };
    let header = if block.running {
        let spinner = match tick % 4 {
            0 => "◐",
            1 => "◓",
            2 => "◑",
            _ => "◒",
        };
        format!(
            "  {arrow} {spinner} Thought for {}",
            copy::format_duration(
                block
                    .started_at
                    .map(|start| start.elapsed().as_millis() as u64)
                    .unwrap_or(0)
            )
        )
    } else {
        format!("  {arrow} {}", block.header)
    };
    lines.push(vec![Span::new(
        header,
        role_style(Role::Secondary).add_modifier(Modifier::ITALIC),
    )]);
    if block.expanded || block.running {
        let mut body: Vec<String> = block.body.clone();
        if !block.partial.is_empty() {
            body.push(block.partial.clone());
        }
        if !block.expanded && block.running {
            let start = body.len().saturating_sub(5);
            body = body[start..].to_vec();
        }
        for raw in body {
            let spans = vec![Span::new(format!("    {raw}"), role_style(Role::Secondary))];
            push_wrapped_spans(&mut lines, &spans, width);
        }
    }
    lines
}

fn render_todo_card(todo: &TranscriptTodo, width: usize) -> Vec<StyledLine> {
    let done = todo
        .items
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    let arrow = if todo.collapsed { "▸" } else { "▾" };
    let mut lines = vec![vec![
        Span::new(format!("  {arrow} "), role_style(Role::Subtle)),
        Span::new("Tasks", style::bold(Role::Accent)),
        Span::new(
            format!("  {done}/{} done", todo.items.len()),
            role_style(Role::Subtle),
        ),
    ]];
    if todo.collapsed {
        return lines;
    }
    for item in &todo.items {
        let (symbol, style) = match item.status {
            TodoStatus::Completed => ("✓", role_style(Role::Success)),
            TodoStatus::InProgress => ("◐", role_style(Role::Accent)),
            TodoStatus::Pending => ("○", role_style(Role::Subtle)),
        };
        let spans = vec![
            Span::new(format!("    {symbol} "), style),
            Span::new(item.content.clone(), role_style(Role::Primary)),
        ];
        push_wrapped_spans(&mut lines, &spans, width);
    }
    lines
}

fn render_plan_card(text: &str) -> Vec<StyledLine> {
    let lines_count = text.lines().count();
    vec![vec![
        Span::new("  ▸ ", role_style(Role::Subtle)),
        Span::new("Plan", style::bold(Role::Accent)),
        Span::new(
            format!(" · {lines_count} lines · double-click to view"),
            role_style(Role::Subtle),
        ),
    ]]
}

fn render_spec_card(stage: SpecStage, text: &str) -> Vec<StyledLine> {
    vec![vec![
        Span::new("  ▸ ", role_style(Role::Subtle)),
        Span::new(
            format!("Spec · {}", stage.title()),
            style::bold(Role::Accent),
        ),
        Span::new(
            format!(" · {} lines · double-click to view", text.lines().count()),
            role_style(Role::Subtle),
        ),
    ]]
}

fn render_subagent_group(
    group: &crate::app::transcript::TranscriptSubagentGroup,
    width: usize,
    tick: u64,
) -> Vec<StyledLine> {
    let (mut running, mut done, mut failed) = (0, 0, 0);
    for member in &group.members {
        match member.status {
            SubagentStatus::Running => running += 1,
            SubagentStatus::Done => done += 1,
            SubagentStatus::Failed => failed += 1,
        }
    }
    let arrow = if group.expanded { "▾" } else { "▸" };
    let counts = copy::count_segments(running, done, failed, 0);
    let mut lines = vec![vec![
        Span::new(format!("  {arrow} "), role_style(Role::Subtle)),
        Span::new("Subagents", style::bold(Role::Accent)),
        Span::new(format!("  {counts}"), role_style(Role::Subtle)),
        Span::new(
            copy::format_duration(
                group
                    .duration_ms
                    .unwrap_or_else(|| group.started_at.elapsed().as_millis() as u64),
            ),
            role_style(Role::Subtle),
        ),
    ]];
    for member in &group.members {
        let (symbol, color) = match member.status {
            SubagentStatus::Running => (
                match tick % 4 {
                    0 => "◐",
                    1 => "◓",
                    2 => "◑",
                    _ => "◒",
                },
                style::ACCENT,
            ),
            SubagentStatus::Done => ("✓", style::SUCCESS),
            SubagentStatus::Failed => ("✗", style::ERROR),
        };
        let mut spans = vec![
            Span::new("    ", Style::default()),
            Span::new(format!("{symbol} "), Style::default().fg(color)),
            Span::new(
                if member.task.is_empty() {
                    "(no task)".to_owned()
                } else {
                    member.task.clone()
                },
                role_style(Role::Primary),
            ),
            Span::new(
                crate::app::transcript::subagent_metric(member.steps, member.duration_ms),
                role_style(Role::Subtle),
            ),
        ];
        let mut rendered = Vec::new();
        push_wrapped_spans(&mut rendered, &spans, width);
        lines.extend(rendered);
        if member.status == SubagentStatus::Failed
            && member.expanded
            && let Some(failure) = &member.failure
        {
            for raw in failure.lines() {
                let spans = vec![Span::new(format!("      {raw}"), role_style(Role::Error))];
                push_wrapped_spans(&mut lines, &spans, width);
            }
        }
        spans.clear();
    }
    lines
}

fn transcript_lines(app: &App, width: usize, tick: u64) -> Vec<StyledLine> {
    let mut output: Vec<StyledLine> = Vec::new();
    let width = width.max(1);
    for (turn_index, turn) in app.turns.iter().enumerate() {
        if turn_index > 0 {
            output.push(Vec::new());
        }
        if !turn.prompt.is_empty() {
            let prompt_lines = wrap_text(
                &turn.prompt.replace('\t', " "),
                width.saturating_sub(4).max(1),
            );
            for (index, line) in prompt_lines.into_iter().enumerate() {
                let mut spans = if index == 0 {
                    vec![
                        Span::new(" ❯ ", Style::default().fg(style::ACCENT).bg(style::SURFACE)),
                        Span::new(line, Style::default().fg(style::PRIMARY).bg(style::SURFACE)),
                    ]
                } else {
                    vec![
                        Span::new("   ", Style::default().bg(style::SURFACE)),
                        Span::new(line, Style::default().fg(style::PRIMARY).bg(style::SURFACE)),
                    ]
                };
                spans = pad_line(spans, width, Some(style::SURFACE));
                output.push(spans);
            }
            output.push(Vec::new());
        }
        for line in &turn.response {
            match line {
                TranscriptLine::Markdown { text, streaming } => {
                    if *streaming {
                        for raw in wrap_text(text, width.max(1)) {
                            output.push(vec![Span::new(raw, role_style(Role::Primary))]);
                        }
                    } else {
                        for md in render_markdown(text, width.max(1)) {
                            let mut spans: StyledLine = md
                                .spans
                                .into_iter()
                                .map(|span| Span::new(span.text, md_style(span.style)))
                                .collect();
                            if md.indent > 0 {
                                spans.insert(0, Span::new(" ".repeat(md.indent), Style::default()));
                            }
                            output.push(spans);
                        }
                    }
                }
                TranscriptLine::Note { text, kind } => {
                    let (color, prefix) = match kind {
                        NoteKind::Error => (style::ERROR, "Error: "),
                        NoteKind::Warning => (style::WARNING, "Warning: "),
                        NoteKind::Info => (style::SUBTLE, ""),
                    };
                    let display = text.strip_prefix(prefix).unwrap_or(text);
                    for raw in wrap_text(display, width.saturating_sub(2).max(1)) {
                        output.push(vec![
                            Span::new(
                                match kind {
                                    NoteKind::Info => "  ",
                                    _ => "  ! ",
                                },
                                Style::default().fg(color),
                            ),
                            Span::new(raw, Style::default().fg(color)),
                        ]);
                    }
                }
                TranscriptLine::Thinking(block) => {
                    output.extend(render_thinking_lines(block, width, tick));
                }
                TranscriptLine::Tool(tool) => {
                    output.extend(render_tool_lines(tool, width));
                }
                TranscriptLine::ToolGroup { members, expanded } => {
                    let arrow = if *expanded { "▾" } else { "▸" };
                    let summary = tool_group_summary(members);
                    output.push(vec![
                        Span::new(format!("  {arrow} "), role_style(Role::Subtle)),
                        Span::new("▸ ", role_style(Role::Subtle)),
                        Span::new(summary, role_style(Role::Secondary)),
                    ]);
                    if *expanded {
                        for member in members {
                            output.extend(render_tool_lines(member, width));
                        }
                    }
                }
                TranscriptLine::SubagentGroup(group) => {
                    output.extend(render_subagent_group(group, width, tick));
                }
                TranscriptLine::Todo(todo) => {
                    output.extend(render_todo_card(todo, width));
                }
                TranscriptLine::Plan(plan) => {
                    output.extend(render_plan_card(&plan.text));
                }
                TranscriptLine::Spec(spec) => {
                    output.extend(render_spec_card(spec.stage, &spec.text));
                }
            }
        }
        if turn.outcome == TurnOutcome::Error {
            // 错误行已经由事件写入，避免重复。
        }
    }
    if output.is_empty() {
        // 启动画面留空，与原实现一致。
        output.push(Vec::new());
    }
    output
}

// ── 菜单 ──────────────────────────────────────────────────────────────────

fn render_menu_lines(menu: &Menu, width: usize, max_visible: usize) -> Vec<StyledLine> {
    let bg = Style::default().bg(style::SURFACE);
    let mut lines: Vec<StyledLine> = Vec::new();
    lines.push(vec![Span::new("─".repeat(width), bg.fg(style::BORDER))]);
    let bg_style = |_selected: bool| Style::default().bg(style::SURFACE);
    let state = menu.state();
    let selected_index = state.selected;
    let total = menu.len();
    if total == 0 {
        let text = menu.empty_text().unwrap_or("(no content)");
        lines.push(pad_line(
            vec![
                Span::new("   ", bg_style(false)),
                Span::new(text.to_owned(), bg_style(false).fg(style::SUBTLE)),
            ],
            width,
            Some(style::SURFACE),
        ));
    } else {
        let start = if selected_index >= max_visible {
            selected_index + 1 - max_visible
        } else {
            0
        };
        let end = (start + max_visible).min(total);
        for index in start..end {
            let selected = index == selected_index;
            let prefix_style = if selected {
                Style::default()
                    .fg(style::ACCENT)
                    .bg(style::SURFACE)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(style::PRIMARY).bg(style::SURFACE)
            };
            let primary = if selected {
                Style::default()
                    .fg(Color::Rgb(255, 255, 255))
                    .bg(style::SURFACE)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(style::PRIMARY).bg(style::SURFACE)
            };
            let muted = Style::default().fg(style::SECONDARY).bg(style::SURFACE);
            let subtle = Style::default().fg(style::SUBTLE).bg(style::SURFACE);
            let accent = Style::default().fg(style::ACCENT).bg(style::SURFACE);
            let prefix = if selected { " › " } else { "   " };
            let mut spans = vec![Span::new(prefix, prefix_style)];
            match menu {
                Menu::Command { items, .. } => {
                    if let Some(item) = items.get(index) {
                        let name_style = if item.enabled {
                            primary
                        } else {
                            role_style(Role::Disabled).bg(style::SURFACE)
                        };
                        spans.push(Span::new(format!("/{}", item.name), name_style));
                        let pad = 20usize
                            .saturating_sub(display_width(&format!("/{}", item.name)))
                            .max(2);
                        spans.push(Span::new(" ".repeat(pad), muted));
                        spans.push(Span::new(item.description.clone(), muted));
                    }
                }
                Menu::Model { items, .. } => {
                    if let Some(item) = items.get(index) {
                        let key = format!("{}/{}", item.provider, item.model);
                        let col = ((width.saturating_sub(4)) / 3).max(8);
                        spans.push(Span::new(
                            format!("{:<width$}", truncate_to_width(&key, col), width = col),
                            primary,
                        ));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            format!(
                                "{:<width$}",
                                truncate_to_width(item.name.as_deref().unwrap_or("-"), col),
                                width = col
                            ),
                            muted,
                        ));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            format!(
                                "{:<width$}",
                                truncate_to_width(&item.provider, col),
                                width = col
                            ),
                            muted,
                        ));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            if item.current { copy::CURRENT } else { "" }.to_owned(),
                            accent,
                        ));
                    }
                }
                Menu::Effort { items, current, .. } => {
                    if let Some(level) = items.get(index) {
                        let col = ((width.saturating_sub(4)) / 4).max(12);
                        spans.push(Span::new(format!("{level:<width$}", width = col), primary));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            truncate_to_width(
                                copy::effort_description(level),
                                col.saturating_mul(2),
                            ),
                            muted,
                        ));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            if level == current { copy::CURRENT } else { "" }.to_owned(),
                            accent,
                        ));
                    }
                }
                Menu::Session { items, .. } => {
                    if let Some(item) = items.get(index) {
                        let col = ((width.saturating_sub(4)) / 4).clamp(12, 28);
                        spans.push(Span::new(
                            format!("{:<width$}", truncate_to_width(&item.id, col), width = col),
                            primary,
                        ));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            format!(
                                "{:<width$}",
                                truncate_to_width(&fork_title(item), col),
                                width = col
                            ),
                            muted,
                        ));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            format!(
                                "{:<width$}",
                                truncate_to_width(&item.time, col),
                                width = col
                            ),
                            muted,
                        ));
                        spans.push(Span::new("  ", muted));
                        spans.push(Span::new(
                            if item.current { copy::CURRENT } else { "" }.to_owned(),
                            accent,
                        ));
                    }
                }
                Menu::File { items, .. } => {
                    if let Some(path) = items.get(index) {
                        let badge = if is_image_path(path) { "  [image]" } else { "" };
                        let slash = path.rfind('/');
                        let (dir, name) = match slash {
                            Some(pos) => (&path[..=pos], &path[pos + 1..]),
                            None => ("", path.as_str()),
                        };
                        spans.push(Span::new(dir.to_owned(), muted));
                        spans.push(Span::new(name.to_owned(), primary));
                        spans.push(Span::new(badge.to_owned(), subtle));
                    }
                }
                Menu::Skill { items, .. } => {
                    if let Some(skill) = items.get(index) {
                        spans.push(Span::new(
                            format!("{:<28}", truncate_to_width(&skill.name, 28)),
                            primary,
                        ));
                        spans.push(Span::new(format!(" {:<7} ", skill.scope), muted));
                        spans.push(Span::new(skill.description.clone(), subtle));
                    }
                }
            }
            lines.push(pad_line(spans, width, Some(style::SURFACE)));
        }
    }
    lines.push(vec![Span::new("─".repeat(width), bg.fg(style::BORDER))]);
    lines
}

// ── 审批与提问 ────────────────────────────────────────────────────────────

const APPROVAL_BASE_HEIGHT: usize = 6;

fn risk_badge(risk: &moros_core::harness::RiskLevel) -> Option<(&'static str, Color)> {
    let key = serde_json::to_value(risk)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    match key.as_str() {
        "high" => Some(("HIGH RISK", style::ERROR)),
        "medium" => Some(("MEDIUM RISK", style::WARNING)),
        _ => None,
    }
}

fn compact_detail(text: &str) -> String {
    let one_line = crate::app::transcript::sanitize_detail(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if one_line.is_empty() {
        copy::NO_ARGUMENTS.to_owned()
    } else {
        one_line
    }
}

fn approval_argument(prompt: &crate::app::state::ApprovalPrompt) -> (Option<String>, String) {
    match &prompt.request.args {
        serde_json::Value::Null => (None, copy::NO_ARGUMENTS.to_owned()),
        serde_json::Value::String(text) => (None, compact_detail(text)),
        serde_json::Value::Object(map) => match map.iter().next() {
            Some((key, value)) => {
                let text = match value {
                    serde_json::Value::String(text) => compact_detail(text),
                    other => compact_detail(&serde_json::to_string(other).unwrap_or_default()),
                };
                (Some(key.clone()), text)
            }
            None => (None, copy::NO_ARGUMENTS.to_owned()),
        },
        other => (
            None,
            compact_detail(&serde_json::to_string(other).unwrap_or_default()),
        ),
    }
}

fn wrap_by_width(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + char_width > width && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(ch);
        used += char_width;
    }
    lines.push(current);
    lines
}

fn approval_preview_lines(prompt: &crate::app::state::ApprovalPrompt, width: usize) -> Vec<String> {
    let body_width = width.saturating_sub(4).max(1);
    let raw = match &prompt.request.args {
        serde_json::Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    let sanitized = crate::app::transcript::sanitize_detail(&raw).replace('\t', "    ");
    if sanitized.trim().is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["    Arguments".to_owned()];
    for raw_line in sanitized.split('\n') {
        if raw_line.is_empty() {
            lines.push(String::new());
        } else if display_width(raw_line) <= body_width {
            lines.push(format!("    {raw_line}"));
        } else {
            for chunk in wrap_by_width(raw_line, body_width) {
                lines.push(format!("    {chunk}"));
            }
        }
    }
    lines
}

fn approval_panel_height(
    prompt: &crate::app::state::ApprovalPrompt,
    width: usize,
    rows: usize,
    expanded: bool,
) -> usize {
    if !expanded {
        return APPROVAL_BASE_HEIGHT;
    }
    let preview = approval_preview_lines(prompt, width);
    if preview.is_empty() {
        return APPROVAL_BASE_HEIGHT;
    }
    let max_height = rows.max(1).saturating_sub(3).max(APPROVAL_BASE_HEIGHT);
    let capacity = max_height.saturating_sub(APPROVAL_BASE_HEIGHT);
    APPROVAL_BASE_HEIGHT + preview.len().min(capacity)
}

fn approval_action_options(width: usize, tool: &str) -> (Vec<(usize, String)>, bool) {
    let available = width.saturating_sub(2);
    let once_full = "[y] Yes, proceed";
    let deny_full = "[n] No, deny";
    let always_full = format!("Yes, always allow \"{tool}\" for this session");
    let row_width = |options: &[String]| -> usize {
        options
            .iter()
            .map(|label| display_width(label) + 2)
            .sum::<usize>()
            + 3 * options.len().saturating_sub(1)
    };
    let full = vec![
        format!("› {once_full}"),
        format!("› [a] {always_full}"),
        format!("› {deny_full}"),
    ];
    if row_width(&full) <= available {
        return (full.into_iter().enumerate().collect(), false);
    }
    let compact = vec![
        "› [y] Yes".to_owned(),
        "› [a] Always".to_owned(),
        "› [n] No".to_owned(),
    ];
    if row_width(&compact) <= available {
        return (compact.into_iter().enumerate().collect(), false);
    }
    (
        vec![
            (0, "[y]".to_owned()),
            (1, "[a]".to_owned()),
            (2, "[n]".to_owned()),
        ],
        true,
    )
}

/// 审批动作行的列命中范围：起列、止列、动作下标。
pub fn approval_action_ranges(width: usize, tool: &str) -> Vec<(usize, usize, usize)> {
    let (options, bare) = approval_action_options(width.max(1), tool);
    let mut start = if bare { 0 } else { 2 };
    let mut ranges = Vec::new();
    for (action, label) in options {
        let end = start + display_width(&label);
        ranges.push((start, end, action));
        start = end + 3;
    }
    ranges
}

fn approval_lines(app: &App, width: usize, rows: usize) -> Vec<StyledLine> {
    let Some(prompt) = app.approval.as_ref() else {
        return Vec::new();
    };
    let columns = width.max(1);
    let height = approval_panel_height(prompt, columns, rows, prompt.expanded);
    let surface = Style::default().bg(style::SURFACE);
    let border_style = surface.fg(style::BORDER);
    let mut lines: Vec<StyledLine> = Vec::new();

    // 标题嵌在横线里。
    let label = format!(" {} ", copy::PERMISSION_REQUIRED);
    let label_width = display_width(&label);
    if label_width >= columns {
        lines.push(vec![Span::new("─".repeat(columns), border_style)]);
    } else {
        let left = (columns - label_width) / 2;
        let right = columns - label_width - left;
        lines.push(vec![
            Span::new("─".repeat(left), border_style),
            Span::new(label, style::bold(Role::Warning).bg(style::SURFACE)),
            Span::new("─".repeat(right), border_style),
        ]);
    }

    // 工具名与右对齐的风险徽标。
    let max_tool = (columns / 3).max(1);
    let tool = crate::app::transcript::sanitize_line(&prompt.request.tool);
    let tool = truncate_to_width(&tool, max_tool);
    let plain_tool = 4 + display_width(&tool);
    let badge = risk_badge(&prompt.request.risk);
    let mut tool_spans = vec![
        Span::new("    ", surface),
        Span::new(tool.clone(), surface.fg(style::ACCENT)),
    ];
    if let Some((badge_text, badge_color)) = badge {
        let gap = columns as isize - plain_tool as isize - display_width(badge_text) as isize - 4;
        if gap >= 2 {
            tool_spans.push(Span::new(" ".repeat(gap as usize), surface));
            tool_spans.push(Span::new(
                badge_text.to_owned(),
                surface.fg(badge_color).add_modifier(Modifier::BOLD),
            ));
        }
    }
    lines.push(pad_line(tool_spans, columns, Some(style::SURFACE)));

    // 参数行：字段名弱化、值正文色。
    let (key, value) = approval_argument(prompt);
    let prefix = match &key {
        Some(key) => format!("    {key}  "),
        None => "    ".to_owned(),
    };
    let limit = columns.saturating_sub(display_width(&prefix)).max(1);
    let shown = truncate_to_width(&value, limit);
    let value_role = if matches!(prompt.request.tool.as_str(), "edit" | "write") {
        Role::Path
    } else {
        Role::Primary
    };
    lines.push(pad_line(
        vec![
            Span::new(prefix, surface.fg(style::SUBTLE)),
            Span::new(shown, surface.fg(style::fg(value_role))),
        ],
        columns,
        Some(style::SURFACE),
    ));

    // 展开的详情预览。
    let capacity = height.saturating_sub(APPROVAL_BASE_HEIGHT);
    if capacity > 0 {
        let preview = approval_preview_lines(prompt, columns);
        let max_scroll = preview.len().saturating_sub(capacity);
        let top = prompt.scroll.min(max_scroll);
        for index in 0..capacity {
            let line = preview.get(top + index).cloned().unwrap_or_default();
            let head = line.trim_start();
            let color = if head.starts_with("+ ") {
                style::SUCCESS
            } else if head.starts_with("- ") {
                style::ERROR
            } else if head.starts_with("@@") {
                style::SUBTLE
            } else {
                style::SECONDARY
            };
            lines.push(pad_line(
                vec![Span::new(line, surface.fg(color))],
                columns,
                Some(style::SURFACE),
            ));
        }
    }

    // 空行、动作行、下边框：动作行固定倒数第二行。
    lines.push(pad_line(
        vec![Span::new(" ".repeat(columns), surface)],
        columns,
        Some(style::SURFACE),
    ));
    let (options, bare) = approval_action_options(columns, &prompt.request.tool);
    let mut action_spans = Vec::new();
    if !bare {
        action_spans.push(Span::new("  ", surface));
    }
    for (index, (action, label)) in options.iter().enumerate() {
        if index > 0 {
            action_spans.push(Span::new("   ", surface));
        }
        let selected = *action == prompt.selection.min(2);
        let has_marker = label.starts_with("› ");
        if selected {
            let color = if *action == 2 {
                style::ERROR
            } else {
                style::ACCENT
            };
            action_spans.push(Span::new(
                label.clone(),
                surface.fg(color).add_modifier(Modifier::BOLD),
            ));
        } else {
            let text = if has_marker {
                &label[3..]
            } else {
                label.as_str()
            };
            if has_marker {
                action_spans.push(Span::new("  ", surface));
            }
            action_spans.push(Span::new(text.to_owned(), surface.fg(style::PRIMARY)));
        }
    }
    lines.push(pad_line(action_spans, columns, Some(style::SURFACE)));
    lines.push(vec![Span::new("─".repeat(columns), border_style)]);
    lines
}
fn question_lines(app: &App, width: usize) -> Vec<StyledLine> {
    let Some(state) = app.question.as_ref() else {
        return Vec::new();
    };
    let plain = render_question_lines(width, state);
    plain
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let trimmed = line.trim_end().to_owned();
            let style = if index == 0 {
                style::bold(Role::Accent)
            } else if trimmed.contains("[x]") || trimmed.contains("▏") {
                Style::default().fg(style::PRIMARY)
            } else if trimmed.starts_with("Select")
                || trimmed.contains("Enter done")
                || trimmed.contains("Tab submit")
            {
                role_style(Role::Subtle)
            } else {
                role_style(Role::Primary)
            };
            vec![Span::new(trimmed, style)]
        })
        .collect()
}

// ── 整屏页 ────────────────────────────────────────────────────────────────

fn page_title(app: &App) -> String {
    match app.page.as_ref() {
        Some(PageState::Help) => "Moros Harness · help".to_owned(),
        Some(PageState::Skills { .. }) => "Moros Harness · skills".to_owned(),
        Some(PageState::Mcps { .. }) => "Moros Harness · MCP servers".to_owned(),
        Some(PageState::Trust(_)) => "Moros Harness · workspace trust".to_owned(),
        Some(PageState::Plan(_)) => "Moros Harness · plan".to_owned(),
        Some(PageState::Spec(_)) => "Moros Harness · spec".to_owned(),
        Some(PageState::Viewer(viewer)) => format!("Moros Harness · {}", viewer.title),
        Some(PageState::Sessions) => "Moros Harness · sessions".to_owned(),
        None => String::new(),
    }
}

fn page_action_bar(app: &App, width: usize) -> Option<String> {
    match app.page.as_ref()? {
        PageState::Help | PageState::Viewer(_) | PageState::Sessions => {
            Some("↑↓ / PgUp PgDn scroll · Esc close".to_owned())
        }
        PageState::Skills { .. } => Some("↑↓ / PgUp PgDn scroll · Esc close".to_owned()),
        PageState::Mcps { .. } => Some("↑↓ select · r health check · Esc close".to_owned()),
        PageState::Trust(_) => {
            let full = "[y] Trust this workspace · [s] Trust for this session · [n] Do not trust";
            if display_width(full) <= width {
                Some(full.to_owned())
            } else {
                Some("[y] Trust · [s] Session · [n] Skip".to_owned())
            }
        }
        PageState::Plan(_) => {
            let full = "a approve & implement · r request changes · q leave plan · Esc close";
            if display_width(full) <= width {
                Some(full.to_owned())
            } else {
                Some("a approve · r revise · q leave · Esc close".to_owned())
            }
        }
        PageState::Spec(review) => {
            let stage = match review.spec.stage {
                SpecStage::Requirements => crate::app::spec::SpecStage::Requirements,
                SpecStage::Design => crate::app::spec::SpecStage::Design,
                SpecStage::Tasks => crate::app::spec::SpecStage::Tasks,
            };
            Some(crate::app::spec::spec_action_lines(width, stage))
        }
    }
}

fn page_lines(app: &App, width: usize) -> Vec<StyledLine> {
    let Some(page) = app.page.as_ref() else {
        return Vec::new();
    };
    let mut lines: Vec<StyledLine> = Vec::new();
    match page {
        PageState::Help => {
            lines.push(vec![Span::new("Commands", style::bold(Role::Accent))]);
            for (name, description) in copy::COMMAND_COPY {
                lines.push(vec![
                    Span::new(format!("  /{:<10}", name), style::bold(Role::Primary)),
                    Span::new((*description).to_owned(), role_style(Role::Secondary)),
                ]);
            }
            lines.push(Vec::new());
            lines.push(vec![Span::new("Keys", style::bold(Role::Accent))]);
            for (keys, description) in copy::KEY_HINTS {
                lines.push(vec![
                    Span::new(format!("  {:<18}", keys), style::bold(Role::Primary)),
                    Span::new((*description).to_owned(), role_style(Role::Secondary)),
                ]);
            }
            lines.push(Vec::new());
            lines.push(vec![Span::new(
                "  Run moros --help outside the interface for command-line options.",
                role_style(Role::Subtle),
            )]);
        }
        PageState::Skills { user, project } => {
            if user.is_empty() && project.is_empty() {
                lines.push(vec![Span::new(
                    "  No skills yet.",
                    role_style(Role::Secondary),
                )]);
            }
            if !user.is_empty() {
                lines.push(vec![Span::new("User skills", style::bold(Role::Accent))]);
                for skill in user {
                    lines.push(vec![Span::new(
                        format!("  {skill}"),
                        role_style(Role::Primary),
                    )]);
                }
                lines.push(Vec::new());
            }
            if !project.is_empty() {
                lines.push(vec![Span::new("Project skills", style::bold(Role::Accent))]);
                for skill in project {
                    lines.push(vec![Span::new(
                        format!("  {skill}"),
                        role_style(Role::Primary),
                    )]);
                }
            }
            lines.push(Vec::new());
            lines.push(vec![Span::new(
                "  Changes take effect on the next turn.",
                role_style(Role::Subtle),
            )]);
        }
        PageState::Mcps { entries, cursor } => {
            if entries.is_empty() {
                lines.push(vec![Span::new(
                    "  No MCP servers configured.",
                    role_style(Role::Secondary),
                )]);
                lines.push(Vec::new());
                lines.push(vec![Span::new(
                    "  Configure [mcp_servers.<name>] in ~/.moros/config.toml. MCP tools require approval and are not restricted to the workspace.",
                    role_style(Role::Subtle),
                )]);
            } else {
                lines.push(vec![Span::new("Servers", style::bold(Role::Accent))]);
                for (index, entry) in entries.iter().enumerate() {
                    let selected = index == *cursor;
                    lines.push(vec![
                        Span::new(
                            if selected { " › " } else { "   " },
                            Style::default().fg(style::ACCENT),
                        ),
                        Span::new(
                            entry.clone(),
                            if selected {
                                style::bold(Role::Primary)
                            } else {
                                role_style(Role::Primary)
                            },
                        ),
                    ]);
                }
            }
        }
        PageState::Trust(trust) => {
            let section = |title: &str, items: &[String], lines: &mut Vec<StyledLine>| {
                if items.is_empty() {
                    return;
                }
                lines.push(vec![Span::new(title.to_owned(), style::bold(Role::Accent))]);
                for item in items {
                    lines.push(vec![Span::new(
                        format!("  {item}"),
                        role_style(Role::Primary),
                    )]);
                }
                lines.push(Vec::new());
            };
            section("Files Moros Harness may read", &trust.files, &mut lines);
            section(
                "Skill folders Moros Harness may load",
                &trust.skills,
                &mut lines,
            );
        }
        PageState::Plan(review) => {
            lines.extend(md_to_ui(render_markdown(&review.plan.text, width)));
        }
        PageState::Spec(review) => {
            lines.push(vec![Span::new(
                format!("Spec · {}", review.spec.stage.title()),
                style::bold(Role::Accent),
            )]);
            lines.push(Vec::new());
            lines.extend(md_to_ui(render_markdown(&review.spec.text, width)));
        }
        PageState::Viewer(viewer) => {
            for raw in viewer.text.lines() {
                for wrapped in wrap_text(raw, width.max(1)) {
                    lines.push(vec![Span::new(wrapped, role_style(Role::Primary))]);
                }
            }
        }
        PageState::Sessions => {
            lines.push(vec![Span::new(
                "  Use /session or Ctrl+L to switch sessions.",
                role_style(Role::Secondary),
            )]);
        }
    }
    lines
}

fn md_to_ui(lines: Vec<MdLine>) -> Vec<StyledLine> {
    lines
        .into_iter()
        .map(|line| {
            let mut spans: StyledLine = line
                .spans
                .into_iter()
                .map(|span| Span::new(span.text, md_style(span.style)))
                .collect();
            if line.indent > 0 {
                spans.insert(0, Span::new(" ".repeat(line.indent), Style::default()));
            }
            spans
        })
        .collect()
}

// ── 页脚与主渲染 ──────────────────────────────────────────────────────────

fn status_lines(app: &App, width: usize, tick: u64) -> Vec<StyledLine> {
    if app.status.text.is_empty() {
        return vec![Vec::new()];
    }
    let tone = app.status.tone;
    let color = match tone {
        Some(StatusTone::Warning) => style::WARNING,
        Some(StatusTone::Error) => style::ERROR,
        Some(StatusTone::Notice) => style::SUBTLE,
        _ => style::ACCENT,
    };
    let spinning = matches!(tone, None | Some(StatusTone::Accent))
        || (tone == Some(StatusTone::Warning) && app.running);
    let symbol = if spinning {
        ["◐", "◓", "◑", "◒"][(tick % 4) as usize]
    } else if matches!(tone, Some(StatusTone::Warning | StatusTone::Error)) {
        "!"
    } else {
        "·"
    };
    let mut spans = vec![
        Span::new(
            format!(" {symbol} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::new(app.status.text.clone(), Style::default().fg(color)),
    ];
    if let Some(turn) = app
        .turns
        .iter()
        .rev()
        .find(|turn| turn.outcome == TurnOutcome::Running)
    {
        let elapsed = turn.started_at.elapsed().as_millis() as u64;
        spans.push(Span::new(
            format!("  {}", copy::format_duration(elapsed)),
            role_style(Role::Subtle),
        ));
        if app.tokens_used > 0 {
            spans.push(Span::new(
                format!("  {} tokens", copy::format_compact_tokens(app.tokens_used)),
                role_style(Role::Subtle),
            ));
        }
    }
    vec![truncate_spans(&spans, width)]
}

fn queue_lines(app: &App, width: usize) -> Vec<StyledLine> {
    if app.queued.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for queued in app.queued.iter().take(3) {
        let one_line = queued.text.replace('\n', " ");
        lines.push(vec![Span::new(
            format!(
                " ↳ {}",
                truncate_to_width(&one_line, width.saturating_sub(4).max(1))
            ),
            role_style(Role::Subtle),
        )]);
    }
    if app.queued.len() > 3 {
        lines.push(vec![Span::new(
            format!("   +{} more", app.queued.len() - 3),
            role_style(Role::Subtle),
        )]);
    }
    lines
}

fn input_rows_and_cursor(
    input: &crate::app::state::InputBuffer,
    width: usize,
    prefix: &str,
) -> (Vec<StyledLine>, (usize, usize)) {
    let width = width.max(1);
    let prefix_width = display_width(prefix);
    let budget = width.saturating_sub(prefix_width).max(1);
    let text = &input.text;
    let cursor_byte = input.byte_index();
    let before_cursor = &text[..cursor_byte];
    let mut rows: Vec<StyledLine> = Vec::new();
    let mut cursor_row = 0;
    let mut cursor_col = prefix_width;
    let mut consumed_chars = 0;
    for (line_index, line) in text.split('\n').enumerate() {
        let wrapped = wrap_words(line, budget);
        let line_start_char = consumed_chars;
        for (row_index, row) in wrapped.into_iter().enumerate() {
            let row_prefix = if line_index == 0 && row_index == 0 {
                prefix.to_owned()
            } else {
                " ".repeat(prefix_width)
            };
            let row_start_char = line_start_char + row_index * budget;
            let row_end_char = row_start_char + row.chars().count();
            let cursor_chars = before_cursor.chars().count();
            if cursor_chars >= row_start_char && cursor_chars <= row_end_char {
                cursor_row = rows.len();
                let offset = cursor_chars - row_start_char;
                let col = row
                    .chars()
                    .take(offset.min(row.chars().count()))
                    .collect::<String>();
                cursor_col = prefix_width + display_width(&col);
            }
            let mut spans = vec![Span::new(row_prefix, Style::default().fg(style::ACCENT))];
            if input.text.starts_with('/') && line_index == 0 && row_index == 0 {
                if let Some((command, rest)) = row.split_once(' ') {
                    spans.push(Span::new(
                        command.to_owned(),
                        Style::default().fg(style::ACCENT),
                    ));
                    spans.push(Span::new(
                        format!(" {rest}"),
                        Style::default().fg(style::PRIMARY),
                    ));
                } else {
                    spans.push(Span::new(row.clone(), Style::default().fg(style::ACCENT)));
                }
            } else {
                spans.push(Span::new(row.clone(), Style::default().fg(style::PRIMARY)));
            }
            rows.push(spans);
        }
        consumed_chars = line_start_char + line.chars().count() + 1;
    }
    if rows.is_empty() {
        rows.push(vec![Span::new(
            prefix.to_owned(),
            Style::default().fg(style::ACCENT),
        )]);
        cursor_row = 0;
        cursor_col = prefix_width;
    }
    // 最多显示 8 行输入，围绕光标滚动。
    const MAX_VISIBLE: usize = 8;
    if rows.len() > MAX_VISIBLE {
        let start = cursor_row.saturating_sub(MAX_VISIBLE - 1);
        let start = start.min(rows.len() - MAX_VISIBLE);
        rows = rows.into_iter().skip(start).take(MAX_VISIBLE).collect();
        cursor_row = cursor_row.saturating_sub(start);
    }
    (rows, (cursor_row, cursor_col))
}

fn info_line(app: &App, width: usize) -> StyledLine {
    let info = &app.info;
    let mut left: Vec<Span> = Vec::new();
    left.push(Span::new(
        format!(" 📁 {} ", info.project),
        role_style(Role::Secondary),
    ));
    if let Some(branch) = &info.branch
        && !branch.is_empty()
    {
        left.push(Span::new(
            format!(" 🌿 {branch} "),
            role_style(Role::Secondary),
        ));
    }
    if !info.model.is_empty() {
        left.push(Span::new(
            format!(" 🤖 {} ", info.model),
            role_style(Role::Secondary),
        ));
    }
    left.push(Span::new(
        format!(" 🧠 {} ", info.effort),
        role_style(Role::Secondary),
    ));
    if info.context_used > 0 || info.context_window.is_some() {
        let used = copy::format_compact_tokens(info.context_used);
        let text = match info.context_window {
            Some(window) => format!(" 📊 {used}/{window} "),
            None => format!(" 📊 {used} "),
        };
        left.push(Span::new(text, role_style(Role::Secondary)));
    }
    if info.cache_hit_rate > 0.0 {
        left.push(Span::new(
            format!(" ⚡ {:.0}% ", info.cache_hit_rate * 100.0),
            role_style(Role::Secondary),
        ));
    }
    let mut right: Vec<Span> = Vec::new();
    if info.plan_mode {
        right.push(Span::new(
            " PLAN ",
            Style::default()
                .fg(style::WARNING)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(spec) = &info.spec {
        right.push(Span::new(
            " SPEC ",
            Style::default()
                .fg(style::ACCENT)
                .add_modifier(Modifier::BOLD),
        ));
        let _ = spec;
    }
    right.push(Span::new(
        format!(" {} ", app.approval_badge()),
        Style::default()
            .fg(style::ACCENT)
            .add_modifier(Modifier::BOLD),
    ));
    let left_width: usize = left.iter().map(|span| display_width(&span.text)).sum();
    let right_width: usize = right.iter().map(|span| display_width(&span.text)).sum();
    if left_width + right_width > width {
        left = truncate_spans(&left, width);
        return left;
    }
    let gap = width - left_width - right_width;
    left.push(Span::new(" ".repeat(gap), Style::default()));
    left.extend(right);
    left
}

fn todo_panel_lines(
    todo: &TranscriptTodo,
    width: usize,
    app_running: bool,
    tick: u64,
) -> Vec<StyledLine> {
    let done = todo
        .items
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    let total = todo.items.len();
    let mut header = vec![
        Span::new("  Tasks ", style::bold(Role::Accent)),
        Span::new(format!("{done}/{total} done"), role_style(Role::Subtle)),
    ];
    if app_running {
        let spinner = ["◐", "◓", "◑", "◒"][(tick % 4) as usize];
        header.push(Span::new(
            format!("  {spinner}"),
            Style::default().fg(style::ACCENT),
        ));
    }
    let mut lines = vec![truncate_spans(&header, width)];
    for item in &todo.items {
        let (symbol, style) = match item.status {
            TodoStatus::Completed => ("✓", role_style(Role::Success)),
            TodoStatus::InProgress => ("◐", role_style(Role::Accent)),
            TodoStatus::Pending => ("○", role_style(Role::Subtle)),
        };
        lines.push(vec![
            Span::new(format!("    {symbol} "), style),
            Span::new(
                truncate_to_width(&item.content, width.saturating_sub(8).max(1)),
                role_style(Role::Primary),
            ),
        ]);
    }
    lines
}

fn scrollbar(buf: &mut Buffer, area: Rect, total: usize, scroll: usize, viewport: usize) {
    if total <= viewport || area.height < 2 || area.width == 0 {
        return;
    }
    let x = area.x + area.width - 1;
    let height = area.height as usize;
    let thumb = (viewport * height)
        .checked_div(total)
        .unwrap_or(1)
        .clamp(1, height);
    let max_scroll = total.saturating_sub(viewport);
    let pos = (scroll.min(max_scroll) * (height - thumb))
        .checked_div(max_scroll)
        .unwrap_or(0);
    for row in 0..height {
        if let Some(cell) = buf.cell_mut((x, area.y + row as u16)) {
            let inside = row >= pos && row < pos + thumb;
            cell.set_symbol(if inside { "█" } else { "│" });
            cell.set_style(Style::default().fg(if inside {
                style::SCROLLBAR
            } else {
                style::BORDER
            }));
        }
    }
}

fn paint_selection(
    buf: &mut Buffer,
    x0: u16,
    y0: u16,
    width: usize,
    line_index: usize,
    line: &StyledLine,
    selection: &crate::app::state::Selection,
) {
    let (start, end) = if (selection.anchor.line, selection.anchor.col)
        <= (selection.focus.line, selection.focus.col)
    {
        (selection.anchor, selection.focus)
    } else {
        (selection.focus, selection.anchor)
    };
    if line_index < start.line || line_index > end.line {
        return;
    }
    let text: String = line.iter().map(|span| span.text.as_str()).collect();
    let line_width = display_width(&text).min(width);
    let start_col = if line_index == start.line {
        start.col
    } else {
        0
    };
    let end_col = if line_index == end.line {
        end.col.min(line_width)
    } else {
        line_width
    };
    if start_col >= end_col {
        return;
    }
    for col in start_col..end_col.min(line_width) {
        if let Some(cell) = buf.cell_mut((x0 + col as u16, y0)) {
            let mut cell_style = cell.style();
            cell_style.bg = Some(style::SELECTION_BG);
            cell_style.fg = Some(Color::Rgb(17, 20, 24));
            cell.set_style(cell_style);
        }
    }
}

/// 当前宽度下对话流最终渲染的纯文本行，供鼠标选区取文使用。
pub fn transcript_plain_lines(app: &App, width: usize) -> Vec<String> {
    transcript_lines(app, width.max(1), 0)
        .into_iter()
        .map(|line| {
            line.iter()
                .map(|span| span.text.as_str())
                .collect::<String>()
        })
        .collect()
}

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let width = area.width as usize;
    let height = area.height as usize;
    if width == 0 || height == 0 {
        return;
    }
    let tick = (app.last_frame_tick.elapsed().as_millis() / 100) as u64;
    let mut canvas = Canvas::new(frame, area);
    let mut layout = crate::app::state::RenderLayout {
        width,
        height,
        ..Default::default()
    };

    // 整屏页：占满全屏（除底部动作条），无页脚。
    if app.page.is_some() && app.trust.is_none() {
        let action_bar = page_action_bar(app, width);
        let action_height = usize::from(action_bar.is_some());
        let body_height = height.saturating_sub(action_height);
        let content = page_lines(app, width.saturating_sub(1).max(1));
        let total = content.len();
        let scroll = app
            .page
            .as_ref()
            .and_then(|page| match page {
                PageState::Plan(review) => Some(review.scroll),
                PageState::Spec(review) => Some(review.scroll),
                PageState::Viewer(viewer) => Some(viewer.scroll),
                _ => None,
            })
            .unwrap_or(0);
        let scroll = scroll.min(total.saturating_sub(body_height));
        let title = page_title(app);
        canvas.fill(0, Style::default());
        canvas.text(0, 0, &format!("  {title}"), style::bold(Role::Accent));
        let content_top = 1usize;
        let body_rows = body_height.saturating_sub(content_top);
        for row in 0..body_rows {
            let y = (content_top + row) as u16;
            if let Some(line) = content.get(scroll + row) {
                canvas.styled_line(y, line, width.saturating_sub(2).max(1));
            }
        }
        if let Some(bar) = action_bar {
            let y = (height - 1) as u16;
            let style = if matches!(app.page, Some(PageState::Trust(_))) {
                Style::default()
                    .fg(style::WARNING)
                    .add_modifier(Modifier::BOLD)
            } else {
                role_style(Role::Subtle)
            };
            canvas.fill(y, Style::default().bg(style::SURFACE));
            canvas.text(0, y, &format!(" {bar}"), style);
        }
        scrollbar(
            canvas.buf,
            Rect::new(area.x, area.y + 1, area.width, body_rows as u16),
            total,
            scroll,
            body_rows,
        );
        *app.layout.borrow_mut() = layout;
        return;
    }

    // 信任页：独占全屏，标题钉在左上，正文居中，底部固定四行动作区。
    if let Some(trust) = app.trust.as_ref() {
        use crate::app::state::TrustAnswer;
        canvas.fill(0, Style::default());
        let text_width = width.clamp(1, 72);
        let center_line = |text: &str, style: Style| -> StyledLine {
            let visible = truncate_to_width(text, width);
            let pad = width.saturating_sub(display_width(&visible)) / 2;
            let mut spans = Vec::new();
            if pad > 0 {
                spans.push(Span::new(" ".repeat(pad), Style::default()));
            }
            spans.push(Span::new(visible, style));
            spans
        };
        let centered_text = |text: &str, role: Role, out: &mut Vec<StyledLine>| {
            for line in wrap_words(text, text_width) {
                out.push(center_line(&line, style::style(role)));
            }
        };
        let display_path = |path: &str| -> String {
            Path::new(path)
                .strip_prefix(&app.project_root)
                .map(|relative| relative.display().to_string())
                .unwrap_or_else(|_| path.to_owned())
        };
        let title = "Moros Harness · workspace trust";
        let mut rest: Vec<StyledLine> = vec![Vec::new()];
        centered_text(
            "This workspace ships files that change how Moros Harness behaves.",
            Role::Secondary,
            &mut rest,
        );
        rest.push(Vec::new());
        if !trust.files.is_empty() {
            rest.push(center_line(
                "Files Moros Harness may read",
                style::style(Role::Subtle),
            ));
            for file in &trust.files {
                for line in wrap_words(&display_path(file), text_width) {
                    rest.push(center_line(&line, style::style(Role::Path)));
                }
            }
            rest.push(Vec::new());
        }
        if !trust.skills.is_empty() {
            rest.push(center_line(
                "Skill folders Moros Harness may load",
                style::style(Role::Subtle),
            ));
            for directory in &trust.skills {
                for line in wrap_words(&display_path(directory), text_width) {
                    rest.push(center_line(&line, style::style(Role::Path)));
                }
            }
            rest.push(Vec::new());
        }
        centered_text(
            "Trusting applies these files to the prompt; commands still require approval.",
            Role::Secondary,
            &mut rest,
        );
        rest.push(Vec::new());
        centered_text(
            "Not trusting keeps the default: nothing from this workspace is loaded.",
            Role::Secondary,
            &mut rest,
        );

        let rows = height;
        let content_height = rows.saturating_sub(4);
        canvas.text(0, 0, &format!("  {title}"), style::bold(Role::Accent));
        let available = content_height.saturating_sub(1);
        let fits = rest.len() <= available;
        let margin = if fits {
            (available - rest.len()) / 2
        } else {
            0
        };
        let max_scroll = rest.len().saturating_sub(available);
        let start = if fits {
            0
        } else {
            trust.scroll.min(max_scroll)
        };
        for (index, line) in rest.iter().skip(start).take(available).enumerate() {
            canvas.styled_line((1 + margin + index) as u16, line, width);
        }

        let rule_row = content_height;
        canvas.text(
            rule_row as u16,
            0,
            &"─".repeat(width),
            role_style(Role::Border),
        );
        if trust.pending {
            let line = center_line("Recording the decision…", style::style(Role::Secondary));
            canvas.styled_line((rule_row + 2) as u16, &line, width);
        } else {
            let full_labels = [
                (TrustAnswer::Trust, "[y] Trust this workspace"),
                (TrustAnswer::Session, "[s] Trust for this session"),
                (TrustAnswer::Skip, "[n] Do not trust"),
            ];
            let short_labels = [
                (TrustAnswer::Trust, "[y] Trust"),
                (TrustAnswer::Session, "[s] Session"),
                (TrustAnswer::Skip, "[n] Skip"),
            ];
            let minimal_labels = [
                (TrustAnswer::Trust, "[y]"),
                (TrustAnswer::Session, "[s]"),
                (TrustAnswer::Skip, "[n]"),
            ];
            let plain = |labels: &[(TrustAnswer, &str)]| -> usize {
                labels
                    .iter()
                    .map(|(answer, label)| {
                        let head = if *answer == trust.selection {
                            "› "
                        } else {
                            "  "
                        };
                        display_width(head) + display_width(label)
                    })
                    .sum::<usize>()
                    + 3 * (labels.len().saturating_sub(1))
            };
            let labels: &[(TrustAnswer, &str)] = if plain(&full_labels) <= width {
                &full_labels
            } else if plain(&short_labels) <= width {
                &short_labels
            } else {
                &minimal_labels
            };
            let total = plain(labels);
            let pad = width.saturating_sub(total) / 2;
            let mut spans = Vec::new();
            if pad > 0 {
                spans.push(Span::new(" ".repeat(pad), Style::default()));
            }
            for (index, (answer, label)) in labels.iter().enumerate() {
                if index > 0 {
                    spans.push(Span::new("   ", Style::default()));
                }
                let head = if *answer == trust.selection {
                    "› "
                } else {
                    "  "
                };
                let style = if *answer == trust.selection {
                    let color = if *answer == TrustAnswer::Skip {
                        Role::Error
                    } else {
                        Role::Accent
                    };
                    style::bold(color)
                } else {
                    style::style(Role::Subtle)
                };
                spans.push(Span::new(format!("{head}{label}"), style));
            }
            canvas.styled_line((rule_row + 2) as u16, &spans, width);
        }
        *app.layout.borrow_mut() = layout;
        return;
    }

    // 计算底部占用高度：审批/提问面板独占底部；普通模式是页脚 + 菜单 + 任务面板。
    let mut menu_line_items: Vec<(usize, usize)> = Vec::new();
    let (bottom_lines, is_modal, footer_cursor): (Vec<StyledLine>, bool, Option<(usize, usize)>) =
        if app.approval.is_some() {
            (approval_lines(app, width, height), true, None)
        } else if app.question.is_some() {
            (question_lines(app, width), true, None)
        } else {
            let menu_open = app.menu.is_some();
            let mut footer: Vec<StyledLine> = Vec::new();
            if !menu_open {
                footer.push(Vec::new());
                footer.extend(status_lines(app, width, tick));
                footer.extend(queue_lines(app, width));
            }
            let border = role_style(Role::Accent);
            footer.push(vec![Span::new("─".repeat(width), border)]);
            let (input_rows, cursor) = input_rows_and_cursor(&app.input, width, app.input_prefix());
            let input_row_count = input_rows.len();
            footer.extend(input_rows);
            footer.push(vec![Span::new("─".repeat(width), border)]);
            footer.push(info_line(app, width));
            let mut cursor = cursor;
            if menu_open {
                cursor.0 += footer.len().saturating_sub(input_row_count + 2);
            }
            let mut lines = footer;
            let mut cursor_final = cursor;
            if let Some(menu) = app.menu.as_ref() {
                let max_visible = height.saturating_sub(lines.len() + 3).clamp(1, 8);
                let menu_lines = render_menu_lines(menu, width, max_visible);
                let menu_height = menu_lines.len();
                let state = menu.state();
                let total = menu.len();
                let selected_index = state.selected;
                let start = if selected_index >= max_visible {
                    selected_index + 1 - max_visible
                } else {
                    0
                };
                let end = (start + max_visible).min(total);
                for index in start..end {
                    menu_line_items.push((1 + index - start, index));
                }
                lines.splice(0..0, menu_lines);
                cursor_final.0 += menu_height;
            }
            if let Some(todo) = app.current_todo.as_ref()
                && !app.plan_mode
                && app.spec_active.is_none()
                && app.approval.is_none()
                && app.question.is_none()
                && app.menu.is_none()
            {
                let todo_lines = todo_panel_lines(todo, width, app.running, tick);
                let todo_height = todo_lines.len() + 1;
                if lines.len() + todo_height <= height.saturating_sub(4) {
                    let mut merged = vec![Vec::new()];
                    merged.extend(todo_lines);
                    merged.extend(lines);
                    lines = merged;
                    cursor_final.0 += todo_height;
                }
            }
            (lines, false, Some(cursor_final))
        };

    let bottom_height = bottom_lines.len().min(height.saturating_sub(1));
    let main_height = height.saturating_sub(bottom_height);
    let transcript_width = main_height;
    let transcript = if is_modal {
        Vec::new()
    } else {
        transcript_lines(app, width.saturating_sub(1).max(1), tick)
    };
    let total = transcript.len();
    let max_scroll = total.saturating_sub(main_height);
    let scroll = if is_modal {
        0
    } else if app.follow {
        max_scroll
    } else {
        app.scroll_top.min(max_scroll)
    };
    let selection = app.selection.as_ref();
    for row in 0..main_height {
        let y = row as u16;
        if let Some(line) = transcript.get(scroll + row) {
            canvas.styled_line(y, line, width.saturating_sub(1).max(1));
            if let Some(selection) = selection {
                paint_selection(
                    canvas.buf,
                    area.x,
                    area.y + y,
                    width.saturating_sub(1),
                    scroll + row,
                    line,
                    selection,
                );
            }
        } else {
            canvas.fill(y, Style::default());
        }
    }
    if !is_modal && total > main_height && main_height > 0 {
        scrollbar(
            canvas.buf,
            Rect::new(area.x, area.y, area.width, main_height as u16),
            total,
            scroll,
            main_height,
        );
        let thumb = (main_height * main_height)
            .checked_div(total)
            .unwrap_or(1)
            .clamp(1, main_height);
        let max_scroll = total.saturating_sub(main_height);
        let thumb_pos = (scroll.min(max_scroll) * (main_height - thumb))
            .checked_div(max_scroll)
            .unwrap_or(0);
        layout.scrollbar = Some((
            area.x + area.width - 1,
            (area.y as usize + thumb_pos) as u16,
            thumb as u16,
        ));
    }
    layout.main_height = main_height;
    layout.main_width = width.saturating_sub(1).max(1);
    layout.scroll = scroll;
    layout.transcript_total = total;
    if !is_modal && max_scroll.saturating_sub(scroll) >= 8 && main_height > 0 {
        // 置底按钮：离开底部较远时覆盖在对话流右下角。
        let label = " ↓ Latest ";
        let button_width = display_width(label);
        if width > button_width {
            let y = (main_height - 1) as u16;
            let x = (width - button_width - 1) as u16;
            canvas.fill(y, Style::default().bg(style::SURFACE));
            canvas.text(
                x,
                y,
                label,
                Style::default().fg(style::ACCENT).bg(style::SURFACE),
            );
            layout.scroll_button = Some((area.x + x, area.y + y, button_width as u16));
        }
    }

    let target_height = bottom_height;
    let bottom_start = height.saturating_sub(target_height);
    // 底部区域可能比可见高度多：从顶部截断，优先保留输入行与状态。
    let hidden = bottom_lines.len().saturating_sub(target_height);
    for (row, line) in bottom_lines
        .iter()
        .skip(hidden)
        .take(target_height)
        .enumerate()
    {
        let y = (bottom_start + row) as u16;
        canvas.fill(y, Style::default());
        canvas.styled(area.x, y, line, width);
    }

    if let Some((cursor_row, cursor_col)) = footer_cursor {
        let row_in_footer = cursor_row.saturating_sub(hidden);
        let y = bottom_start + row_in_footer;
        if y < height && !is_modal {
            let x = cursor_col.min(width.saturating_sub(1));
            frame.set_cursor_position((area.x + x as u16, area.y + y as u16));
        }
    }
    layout.menu_rows = menu_line_items
        .into_iter()
        .filter_map(|(line_index, item_index)| {
            if line_index < hidden {
                None
            } else {
                Some(((bottom_start + line_index - hidden) as u16, item_index))
            }
        })
        .collect();
    if let Some(prompt) = app.approval.as_ref() {
        let action_line = bottom_lines.len().saturating_sub(2);
        if action_line >= hidden {
            layout.approval_action_row = Some((bottom_start + action_line - hidden) as u16);
            layout.approval_actions = approval_action_ranges(width, &prompt.request.tool);
        }
    }
    *app.layout.borrow_mut() = layout;
    let _ = transcript_width;
    let _ = line_text(&[]);
    let _ = truncate_spans(&[], 0);
}
