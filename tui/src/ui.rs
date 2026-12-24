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
use crate::app::state::{App, McpServerRow, McpStatusTone, PageState, StatusTone};
use crate::app::style::{self, Role};
use crate::app::transcript::{
    NoteKind, SpecStage, SubagentStatus, TodoStatus, TranscriptTodo, TurnOutcome,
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
type FooterRender = (
    Vec<StyledLine>,
    bool,
    Option<(usize, usize)>,
    usize,
    Vec<String>,
);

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

fn render_subagent_group_segments(
    group: &crate::app::transcript::TranscriptSubagentGroup,
    width: usize,
    tick: u64,
) -> Vec<(Option<usize>, Vec<StyledLine>)> {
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
    let mut segments = vec![(
        None,
        vec![vec![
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
        ]],
    )];
    if !group.expanded {
        return segments;
    }
    for (member_index, member) in group.members.iter().enumerate() {
        let mut lines = Vec::new();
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
        segments.push((Some(member_index), lines));
    }
    segments
}

fn has_expandable_detail(tool: &crate::app::transcript::TranscriptTool) -> bool {
    tool.full_detail.is_some()
        || tool
            .result
            .as_deref()
            .is_some_and(|result| !result.trim().is_empty())
}

#[derive(Default)]
struct TranscriptRender {
    lines: Vec<StyledLine>,
    hits: Vec<Option<crate::app::transcript::TranscriptHit>>,
}

impl TranscriptRender {
    fn push_line(&mut self, line: StyledLine) {
        self.lines.push(line);
        self.hits.push(None);
    }

    fn push_lines(&mut self, lines: Vec<StyledLine>) {
        for line in lines {
            self.push_line(line);
        }
    }

    fn push_block(
        &mut self,
        lines: Vec<StyledLine>,
        target: Option<crate::app::transcript::TranscriptHitTarget>,
        header_only: bool,
        tool_header: Option<&str>,
    ) {
        for (index, line) in lines.into_iter().enumerate() {
            let hit = target.map(|target| crate::app::transcript::TranscriptHit {
                target,
                tool_header: if index == 0 {
                    tool_header.map(str::to_owned)
                } else {
                    None
                },
            });
            self.lines.push(line);
            self.hits.push(if index == 0 || !header_only {
                hit
            } else {
                None
            });
        }
    }
}

fn notice_lines(text: &str, width: usize) -> Vec<StyledLine> {
    let lines = wrap_text(text, width.saturating_sub(4));
    lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let prefix = if index == 0 { "  ! " } else { "    " };
            vec![
                Span::new(prefix, Style::default().fg(style::WARNING)),
                Span::new(line, Style::default().fg(style::WARNING)),
            ]
        })
        .collect()
}

#[cfg(test)]
fn transcript_view(
    turns: &[crate::app::transcript::TranscriptTurn],
    width: usize,
    tick: u64,
) -> TranscriptRender {
    transcript_view_with_notice(turns, width, tick, None)
}

fn transcript_view_with_notice(
    turns: &[crate::app::transcript::TranscriptTurn],
    width: usize,
    tick: u64,
    notice: Option<&str>,
) -> TranscriptRender {
    use crate::app::transcript::{TranscriptHitTarget, TranscriptLine};
    let mut output = TranscriptRender::default();
    let width = width.max(1);
    if let Some(notice) = notice.filter(|text| !text.is_empty()) {
        for line in notice_lines(notice, width) {
            output.push_line(line);
        }
        if !turns.is_empty() {
            output.push_line(Vec::new());
        }
    }
    for (turn_index, turn) in turns.iter().enumerate() {
        if turn_index > 0 {
            output.push_line(Vec::new());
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
                output.push_line(spans);
            }
            output.push_line(Vec::new());
        }
        for (line_index, line) in turn.response.iter().enumerate() {
            match line {
                TranscriptLine::Plain(text) => {
                    for raw in wrap_text(text, width.saturating_sub(2).max(1)) {
                        output.push_line(vec![
                            Span::new("  ", role_style(Role::Primary)),
                            Span::new(raw, role_style(Role::Primary)),
                        ]);
                    }
                }
                TranscriptLine::Markdown { text, streaming } => {
                    if *streaming {
                        for raw in wrap_text(text, width.max(1)) {
                            output.push_line(vec![Span::new(raw, role_style(Role::Primary))]);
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
                            output.push_line(spans);
                        }
                    }
                }
                TranscriptLine::Note { text, kind } => {
                    let (color, marker) = match kind {
                        NoteKind::Error => (style::ERROR, "  × "),
                        NoteKind::Warning => (style::WARNING, "  ! "),
                        NoteKind::Info => (style::SUBTLE, "  · "),
                    };
                    let display = match kind {
                        NoteKind::Warning if !text.starts_with("Warning: ") => {
                            format!("Warning: {text}")
                        }
                        _ => text.clone(),
                    };
                    for (index, raw) in wrap_text(&display, width.saturating_sub(4))
                        .into_iter()
                        .enumerate()
                    {
                        output.push_line(vec![
                            Span::new(
                                if index == 0 { marker } else { "    " },
                                Style::default().fg(color),
                            ),
                            Span::new(raw, Style::default().fg(color)),
                        ]);
                    }
                }
                TranscriptLine::Thinking(block) => {
                    output.push_block(
                        render_thinking_lines(block, width, tick),
                        Some(TranscriptHitTarget::Thinking {
                            turn: turn_index,
                            line: line_index,
                        }),
                        false,
                        None,
                    );
                }
                TranscriptLine::Tool(tool) => {
                    let expandable = has_expandable_detail(tool);
                    output.push_block(
                        render_tool_lines(tool, width),
                        expandable.then_some(TranscriptHitTarget::Tool {
                            turn: turn_index,
                            line: line_index,
                        }),
                        false,
                        expandable.then_some(tool.call_id.as_str()),
                    );
                }
                TranscriptLine::ToolGroup { members, expanded } => {
                    let arrow = if *expanded { "▾" } else { "▸" };
                    let summary = tool_group_summary(members);
                    output.push_block(
                        vec![vec![
                            Span::new(format!("  {arrow} "), role_style(Role::Subtle)),
                            Span::new("▸ ", role_style(Role::Subtle)),
                            Span::new(summary, role_style(Role::Secondary)),
                        ]],
                        Some(TranscriptHitTarget::ToolGroup {
                            turn: turn_index,
                            line: line_index,
                        }),
                        true,
                        None,
                    );
                    if *expanded {
                        for (member_index, member) in members.iter().enumerate() {
                            let expandable = has_expandable_detail(member);
                            output.push_block(
                                render_tool_lines(member, width),
                                expandable.then_some(TranscriptHitTarget::ToolMember {
                                    turn: turn_index,
                                    line: line_index,
                                    member: member_index,
                                }),
                                false,
                                expandable.then_some(member.call_id.as_str()),
                            );
                        }
                    }
                }
                TranscriptLine::SubagentGroup(group) => {
                    for (member, lines) in render_subagent_group_segments(group, width, tick) {
                        match member {
                            None => output.push_block(
                                lines,
                                Some(TranscriptHitTarget::SubagentGroup {
                                    turn: turn_index,
                                    line: line_index,
                                }),
                                true,
                                None,
                            ),
                            Some(member_index)
                                if group.members.get(member_index).is_some_and(|entry| {
                                    entry.status == crate::app::transcript::SubagentStatus::Failed
                                }) =>
                            {
                                output.push_block(
                                    lines,
                                    Some(TranscriptHitTarget::SubagentMember {
                                        turn: turn_index,
                                        line: line_index,
                                        member: member_index,
                                    }),
                                    false,
                                    None,
                                );
                            }
                            Some(_) => output.push_lines(lines),
                        }
                    }
                }
                TranscriptLine::Todo(todo) => {
                    output.push_block(
                        render_todo_card(todo, width),
                        Some(TranscriptHitTarget::Todo {
                            turn: turn_index,
                            line: line_index,
                        }),
                        true,
                        None,
                    );
                }
                TranscriptLine::Plan(plan) => {
                    output.push_block(
                        render_plan_card(&plan.text),
                        Some(TranscriptHitTarget::Plan {
                            turn: turn_index,
                            line: line_index,
                        }),
                        true,
                        None,
                    );
                }
                TranscriptLine::Spec(spec) => {
                    output.push_block(
                        render_spec_card(spec.stage, &spec.text),
                        Some(TranscriptHitTarget::Spec {
                            turn: turn_index,
                            line: line_index,
                        }),
                        true,
                        None,
                    );
                }
            }
        }
        if turn.outcome == TurnOutcome::Error {
            // 错误行已经由事件写入，避免重复。
        }
    }
    if output.lines.is_empty() {
        // 启动画面留空，与原实现一致。
        output.push_line(Vec::new());
    }
    output
}

fn transcript_lines(app: &App, width: usize, tick: u64) -> Vec<StyledLine> {
    transcript_view_with_notice(&app.turns, width, tick, app.notice_text().as_deref()).lines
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

/// 当前展开状态下的详情可视行数；收起或放不下时为 0。
pub(crate) fn approval_detail_capacity(
    prompt: &crate::app::state::ApprovalPrompt,
    width: usize,
    rows: usize,
    expanded: bool,
) -> usize {
    approval_panel_height(prompt, width.max(1), rows.max(1), expanded)
        .saturating_sub(APPROVAL_BASE_HEIGHT)
}

/// 展开详情滚动上限：总预览行数减当前可视行数。
pub(crate) fn approval_preview_scroll_limit(
    prompt: &crate::app::state::ApprovalPrompt,
    width: usize,
    rows: usize,
) -> usize {
    let width = width.max(1);
    let total = approval_preview_lines(prompt, width).len();
    total.saturating_sub(approval_detail_capacity(prompt, width, rows.max(1), true))
}

/// 按可用宽度从「带作用域完整文案」逐级降级；返回值第二项表示是否已退到无选中槽位的 bare 档。
fn approval_action_options(width: usize, scope: Option<&str>) -> (Vec<(usize, String)>, bool) {
    let available = width.saturating_sub(2);
    let marker = "› ";
    let once_full = format!("{marker}[y] {}", copy::APPROVAL_PROCEED);
    let deny_full = format!("{marker}[n] {}", copy::APPROVAL_DENY);
    let row_width = |options: &[String]| -> usize {
        options
            .iter()
            .map(|label| display_width(label))
            .sum::<usize>()
            + 3 * options.len().saturating_sub(1)
    };
    let remember = scope
        .filter(|scope| !scope.is_empty())
        .map(copy::always_allow_scope);
    if let Some(remember) = remember {
        let full = vec![
            once_full.clone(),
            format!("{marker}[a] {remember}"),
            deny_full.clone(),
        ];
        if row_width(&full) <= available {
            return (full.into_iter().enumerate().collect(), false);
        }
        let compact = vec![
            format!("{marker}[y] {}", copy::APPROVAL_PROCEED_SHORT),
            format!("{marker}[a] {}", copy::APPROVAL_ALWAYS_SHORT),
            format!("{marker}[n] {}", copy::APPROVAL_DENY_SHORT),
        ];
        if row_width(&compact) <= available {
            return (compact.into_iter().enumerate().collect(), false);
        }
        return (
            vec![
                (0, "[y]".to_owned()),
                (1, "[a]".to_owned()),
                (2, "[n]".to_owned()),
            ],
            true,
        );
    }
    let full = vec![once_full, deny_full];
    if row_width(&full) <= available {
        return (full.into_iter().enumerate().collect(), false);
    }
    let compact = vec![
        format!("{marker}[y] {}", copy::APPROVAL_PROCEED_SHORT),
        format!("{marker}[n] {}", copy::APPROVAL_DENY_SHORT),
    ];
    (compact.into_iter().enumerate().collect(), false)
}

/// 审批动作行的列命中范围：起列、止列、当前可用动作下标。
pub fn approval_action_ranges(
    width: usize,
    prompt: &crate::app::state::ApprovalPrompt,
) -> Vec<(usize, usize, usize)> {
    let (options, bare) = approval_action_options(width.max(1), prompt.save_short_scope());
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
    let (options, bare) = approval_action_options(columns, prompt.save_short_scope());
    let mut action_spans = Vec::new();
    if !bare {
        action_spans.push(Span::new("  ", surface));
    }
    let selection = prompt
        .selection
        .min(prompt.action_count().saturating_sub(1));
    for (index, (action, label)) in options.iter().enumerate() {
        if index > 0 {
            action_spans.push(Span::new("   ", surface));
        }
        let selected = *action == selection;
        let has_marker = label.starts_with("› ");
        if selected {
            let color = if prompt.decision_for_selection(*action)
                == moros_core::harness::ApprovalDecision::Deny
            {
                style::ERROR
            } else {
                style::ACCENT
            };
            action_spans.push(Span::new(
                label.clone(),
                surface.fg(color).add_modifier(Modifier::BOLD),
            ));
        } else {
            if has_marker {
                action_spans.push(Span::new("  ", surface));
            }
            let text = label.strip_prefix("› ").unwrap_or(label.as_str());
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
        PageState::Mcps { .. } => {
            Some("↑↓ select · r reconnect · h health check · Esc close".to_owned())
        }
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

/// 供输入层计算页面最大滚动量：当前宽度下整屏页正文总行数。
pub fn page_total_lines(app: &App, width: usize) -> usize {
    page_lines(app, width.max(1)).len()
}

/// 当前整屏页中选中项所在正文行（以 `› ` 开头），供 MCP 页做选中项滚动跟随。
pub fn page_selected_line(app: &App, width: usize) -> Option<usize> {
    page_lines(app, width.max(1)).into_iter().position(|line| {
        let text: String = line.iter().map(|span| span.text.as_str()).collect();
        text.starts_with("› ")
    })
}

fn pad_end_width(text: &str, width: usize) -> String {
    let visible = truncate_to_width(text, width);
    let padding = width.saturating_sub(display_width(&visible));
    format!("{visible}{}", " ".repeat(padding))
}

fn mcp_status_style(tone: Option<McpStatusTone>) -> Style {
    let role = match tone {
        None | Some(McpStatusTone::Notice) => Role::Secondary,
        Some(McpStatusTone::Warning) => Role::Warning,
        Some(McpStatusTone::Error) => Role::Error,
    };
    role_style(role)
}

fn mcp_page_lines(
    width: usize,
    servers: &[McpServerRow],
    cursor: usize,
    status: Option<&str>,
    status_tone: Option<McpStatusTone>,
    lines: &mut Vec<StyledLine>,
) {
    let columns = width.max(1);
    if let Some(status) = status.filter(|status| !status.is_empty()) {
        lines.push(vec![Span::new(
            format!(
                "  {}",
                truncate_to_width(status, columns.saturating_sub(2).max(1))
            ),
            mcp_status_style(status_tone),
        )]);
    }
    lines.push(vec![Span::new("Servers", style::bold(Role::Accent))]);
    if servers.is_empty() {
        lines.push(vec![Span::new(
            format!("  {}", copy::NO_MCP_SERVERS),
            role_style(Role::Secondary),
        )]);
    } else {
        let available = columns.saturating_sub(4).max(1);
        let widest = servers
            .iter()
            .map(|server| display_width(&server.name))
            .max()
            .unwrap_or(1)
            .max(1);
        let name_width = widest.min(14).min(available);
        for (index, server) in servers.iter().enumerate() {
            let selected = index == cursor;
            let indent = if selected { "› " } else { "  " };
            let label = if display_width(&server.name) > name_width {
                truncate_to_width(&server.name, available)
            } else {
                pad_end_width(&server.name, name_width)
            };
            let head = format!("{indent}{label}  ");
            let head_width = display_width(&head);
            let head_style = if selected {
                style::bold(Role::Accent)
            } else {
                role_style(Role::Primary)
            };
            let indent_style = Style::default();
            if columns.saturating_sub(head_width) < 8 {
                lines.push(vec![Span::new(head, head_style)]);
                if !server.description.is_empty() {
                    for raw in wrap_words(&server.description, columns.saturating_sub(2).max(1)) {
                        lines.push(vec![
                            Span::new("  ", indent_style),
                            Span::new(raw, role_style(Role::Secondary)),
                        ]);
                    }
                }
            } else {
                let wrapped = if server.description.is_empty() {
                    Vec::new()
                } else {
                    wrap_words(
                        &server.description,
                        columns.saturating_sub(head_width).max(1),
                    )
                };
                if wrapped.is_empty() {
                    lines.push(vec![Span::new(head, head_style)]);
                } else {
                    for (line_index, raw) in wrapped.into_iter().enumerate() {
                        if line_index == 0 {
                            lines.push(vec![
                                Span::new(head.clone(), head_style),
                                Span::new(raw, role_style(Role::Secondary)),
                            ]);
                        } else {
                            lines.push(vec![
                                Span::new(" ".repeat(head_width), indent_style),
                                Span::new(raw, role_style(Role::Secondary)),
                            ]);
                        }
                    }
                }
            }
            if let Some(note) = &server.note {
                for raw in wrap_words(note, columns.saturating_sub(2).max(1)) {
                    lines.push(vec![
                        Span::new("  ", indent_style),
                        Span::new(raw, role_style(Role::Subtle)),
                    ]);
                }
            }
        }
    }
    lines.push(Vec::new());
    for raw in wrap_words(copy::MCP_CONFIG_NOTE, columns.saturating_sub(2).max(1)) {
        lines.push(vec![Span::new(
            format!("  {raw}"),
            role_style(Role::Secondary),
        )]);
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
        PageState::Mcps {
            servers,
            status,
            status_tone,
        } => {
            mcp_page_lines(
                width,
                servers,
                app.mcp_cursor,
                status.as_deref(),
                *status_tone,
                &mut lines,
            );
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
    let has_status = !app.status.text.is_empty();
    let copy_notice = app.status.copy_notice.as_deref();
    if (!has_status && copy_notice.is_none()) || width == 0 {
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
    let symbol = if !has_status {
        ""
    } else if spinning {
        ["◐", "◓", "◑", "◒"][(tick % 4) as usize]
    } else if matches!(tone, Some(StatusTone::Warning | StatusTone::Error)) {
        "!"
    } else {
        "·"
    };
    let activity = format!(" {symbol} {}", app.status.text);
    let running_turn = app
        .turns
        .iter()
        .rev()
        .find(|turn| turn.outcome == TurnOutcome::Running);
    let mut right_parts = Vec::new();
    if let Some(turn) = running_turn {
        let elapsed = turn.started_at.elapsed().as_millis() as u64;
        right_parts.push(copy::format_duration(elapsed));
    }
    if let Some(notice) = copy_notice {
        right_parts.push(notice.to_owned());
    } else if running_turn.is_some() && app.tokens_used > 0 {
        right_parts.push(format!(
            "{} tokens",
            copy::format_compact_tokens(app.tokens_used)
        ));
    }
    let right = right_parts.join("  ");
    let status_width = width.saturating_sub(2);
    let activity_width = display_width(&activity);
    let right_width = display_width(&right);
    let line_plain = if right.is_empty() {
        truncate_to_width(&activity, status_width)
    } else if activity_width + right_width + 2 <= status_width {
        format!(
            "{activity}{}{right}",
            " ".repeat(status_width - activity_width - right_width)
        )
    } else {
        truncate_to_width(&format!("{activity}  {right}"), status_width)
    };
    let head_width = activity_width.min(display_width(&line_plain));
    let head = truncate_to_width(&line_plain, head_width);
    let rest = line_plain.strip_prefix(&head).unwrap_or("");
    let mut spans = vec![Span::new(head, Style::default().fg(color))];
    if !rest.is_empty() {
        spans.push(Span::new(rest.to_owned(), role_style(Role::Subtle)));
    }
    vec![spans]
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

fn input_frame_color(app: &App) -> Color {
    if !app.focused {
        return style::BORDER;
    }
    match app.approval_mode {
        moros_core::harness::ApprovalMode::Auto => style::WARNING,
        moros_core::harness::ApprovalMode::Yolo => style::ERROR,
        moros_core::harness::ApprovalMode::Ask => style::ACCENT,
    }
}

/// 把一行输入正文切成普通正文、图片附件标记（引用蓝）与折叠粘贴标记（强调青）。
fn push_marked_spans(spans: &mut Vec<Span>, text: &str, base: Style) {
    if text.is_empty() {
        return;
    }
    let mut scan = 0;
    let mut plain = 0;
    loop {
        let image = text[scan..].find("[image:").map(|index| scan + index);
        let paste = text[scan..].find("[Pasted #").map(|index| scan + index);
        let next = match (image, paste) {
            (None, None) => break,
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (Some(a), Some(b)) => a.min(b),
        };
        let (start, end, color) = if image == Some(next) {
            match text[next + 7..].find(']') {
                Some(close) => (next, next + 7 + close + 1, style::PATH),
                None => {
                    scan = next + 1;
                    continue;
                }
            }
        } else {
            match crate::app::paste::paste_marker_end(text, next) {
                Some(end) => (next, end, style::ACCENT),
                None => {
                    scan = next + 1;
                    continue;
                }
            }
        };
        if plain < start {
            spans.push(Span::new(&text[plain..start], base));
        }
        spans.push(Span::new(&text[start..end], Style::default().fg(color)));
        plain = end;
        scan = end;
    }
    if plain < text.len() {
        spans.push(Span::new(&text[plain..], base));
    }
}

fn input_rows_and_cursor(
    input: &crate::app::state::InputBuffer,
    width: usize,
    prefix: &str,
    frame_color: Color,
) -> (Vec<StyledLine>, (usize, usize), Vec<String>) {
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
            let mut spans = vec![Span::new(row_prefix, Style::default().fg(frame_color))];
            if input.text.starts_with('/') && line_index == 0 && row_index == 0 {
                if let Some(space) = row.find(' ') {
                    let (command, rest) = row.split_at(space);
                    spans.push(Span::new(
                        command.to_owned(),
                        Style::default().fg(frame_color),
                    ));
                    push_marked_spans(&mut spans, rest, Style::default().fg(style::PRIMARY));
                } else {
                    spans.push(Span::new(row.clone(), Style::default().fg(frame_color)));
                }
            } else {
                push_marked_spans(&mut spans, &row, Style::default().fg(style::PRIMARY));
            }
            rows.push(spans);
        }
        consumed_chars = line_start_char + line.chars().count() + 1;
    }
    if rows.is_empty() {
        rows.push(vec![Span::new(
            prefix.to_owned(),
            Style::default().fg(frame_color),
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
    let texts = rows
        .iter()
        .map(|spans| {
            spans
                .iter()
                .skip(1)
                .map(|span| span.text.as_str())
                .collect::<String>()
        })
        .collect();
    (rows, (cursor_row, cursor_col), texts)
}

const INFO_RIGHT_MARGIN: usize = 2;
const BADGE_GAP: usize = 2;
const BADGE_INNER_GAP: usize = 2;

fn approval_badge(mode: moros_core::harness::ApprovalMode) -> (&'static str, Color) {
    match mode {
        moros_core::harness::ApprovalMode::Ask => ("ASK", style::ACCENT),
        moros_core::harness::ApprovalMode::Auto => ("AUTO", style::WARNING),
        moros_core::harness::ApprovalMode::Yolo => ("YOLO", style::ERROR),
    }
}

fn badges_width(badges: &[(&str, Color)]) -> usize {
    let text: usize = badges.iter().map(|(text, _)| display_width(text)).sum();
    text + badges.len().saturating_sub(1) * BADGE_INNER_GAP
}

fn format_footer_context(used: u64, window: Option<u64>) -> String {
    let current = copy::format_compact_tokens(used);
    match window {
        Some(total) => format!("{current} / {}", copy::format_compact_tokens(total)),
        None => current,
    }
}

fn footer_cache_percent(rate: f64) -> u64 {
    if !rate.is_finite() {
        return 0;
    }
    (rate * 100.0 + 0.5).floor().max(0.0) as u64
}

fn info_line(app: &App, width: usize) -> StyledLine {
    let info = &app.info;
    let mut badges: Vec<(&str, Color)> = Vec::new();
    if info.plan_mode {
        badges.push(("PLAN", style::PATH));
    }
    if info.spec.is_some() {
        badges.push(("SPEC", style::PATH));
    }
    if let Some(approval) = info.approval {
        badges.push(approval_badge(approval));
    }

    let mut shown = badges.clone();
    let mut badge_width = badges_width(&shown);
    if badge_width > 0 && width < INFO_RIGHT_MARGIN + badge_width + 1 && shown.len() > 1 {
        shown.retain(|(text, _)| *text == "PLAN" || *text == "SPEC");
        badge_width = badges_width(&shown);
    }
    let show_badges = !shown.is_empty() && width > INFO_RIGHT_MARGIN + badge_width;
    if !show_badges {
        shown.clear();
        badge_width = 0;
    }
    let badge_column = width.saturating_sub(INFO_RIGHT_MARGIN + badge_width);
    let available = if show_badges {
        width.saturating_sub(INFO_RIGHT_MARGIN + badge_width + BADGE_GAP)
    } else {
        width.saturating_sub(INFO_RIGHT_MARGIN)
    };

    let location = match &info.branch {
        Some(branch) => format!("📁 {} · 🌿 {branch}", info.project),
        None => format!("📁 {}", info.project),
    };
    let model = format!("🤖 {} · 🧠 {}", info.model, info.effort);
    let context = format!(
        "📊 {}",
        format_footer_context(info.context_used, info.context_window)
    );
    let cache = format!("⚡ {}%", footer_cache_percent(info.cache_hit_rate));
    let candidates = [
        format!("{location} | {model} | {context} | {cache}"),
        format!("{model} | {context} | {cache}"),
        format!("{context} | {cache}"),
        context.clone(),
    ];
    let mut text = String::new();
    for candidate in &candidates {
        if display_width(candidate) <= available {
            text = candidate.clone();
            break;
        }
    }
    if text.is_empty() && available > 0 {
        text = truncate_to_width(&context, available).trim_end().to_owned();
    }

    let mut spans = Vec::new();
    if !text.is_empty() {
        spans.push(Span::new(text.clone(), role_style(Role::Secondary)));
    }
    if !show_badges {
        return spans;
    }
    let gap = badge_column.saturating_sub(display_width(&text)).max(1);
    spans.push(Span::new(" ".repeat(gap), Style::default()));
    for (index, (badge, color)) in shown.iter().enumerate() {
        if index > 0 {
            spans.push(Span::new(" ".repeat(BADGE_INNER_GAP), Style::default()));
        }
        spans.push(Span::new(*badge, Style::default().fg(*color)));
    }
    spans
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
        let title = page_title(app);
        canvas.fill(0, Style::default());
        canvas.text(0, 0, &format!("  {title}"), style::bold(Role::Accent));
        let content_top = 1usize;
        let body_rows = body_height.saturating_sub(content_top);
        let scroll = app.page_scroll.min(total.saturating_sub(body_rows));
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
    let (bottom_lines, is_modal, footer_cursor, input_lines, input_row_texts): FooterRender =
        if app.approval.is_some() {
            // 审批卡只是底部面板：对话流、滚动条与置底按钮仍保留；
            // footer_cursor 为 None，所以输入光标仍隐藏。
            (
                approval_lines(app, width, height),
                false,
                None,
                0,
                Vec::new(),
            )
        } else if app.question.is_some() {
            (question_lines(app, width), true, None, 0, Vec::new())
        } else {
            let menu_open = app.menu.is_some();
            let mut footer: Vec<StyledLine> = Vec::new();
            if !menu_open {
                footer.push(Vec::new());
                footer.extend(status_lines(app, width, tick));
                footer.extend(queue_lines(app, width));
            }
            let frame_color = input_frame_color(app);
            let border = Style::default().fg(frame_color);
            footer.push(vec![Span::new("─".repeat(width), border)]);
            let (input_rows, cursor, input_row_texts) =
                input_rows_and_cursor(&app.input, width, app.input_prefix(), frame_color);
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
            (
                lines,
                false,
                Some(cursor_final),
                input_row_count,
                input_row_texts,
            )
        };

    let bottom_height = bottom_lines.len().min(height.saturating_sub(1));
    let main_height = height.saturating_sub(bottom_height);
    let transcript_width = main_height;
    let transcript = if is_modal {
        TranscriptRender::default()
    } else {
        transcript_view_with_notice(
            &app.turns,
            width.saturating_sub(1).max(1),
            tick,
            app.notice_text().as_deref(),
        )
    };
    let total = transcript.lines.len();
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
        if let Some(line) = transcript.lines.get(scroll + row) {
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
    layout.transcript_hits = transcript.hits;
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
    layout.input_top = if is_modal {
        None
    } else {
        footer_cursor.map(|(row, _)| (bottom_start + row).saturating_sub(hidden) as u16)
    };
    layout.input_lines = input_lines;
    layout.input_rows = input_row_texts;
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
        if app.focused && y < height && !is_modal {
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
            layout.approval_actions = approval_action_ranges(width, prompt);
        }
    }
    *app.layout.borrow_mut() = layout;
    let _ = transcript_width;
    let _ = line_text(&[]);
    let _ = truncate_spans(&[], 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::transcript::{
        TranscriptHitTarget, TranscriptLine, TranscriptPlan, TranscriptThinking, TranscriptTool,
        TranscriptTurn,
    };
    use std::time::Instant;

    fn tool(call_id: &str, expanded: bool) -> TranscriptTool {
        TranscriptTool {
            name: "read_file".to_owned(),
            detail: "src/main.rs".to_owned(),
            full_detail: None,
            detail_kind: "path",
            link_target: None,
            detail_expanded: expanded,
            metric: None,
            is_error: false,
            duration_ms: None,
            started_at: None,
            call_id: call_id.to_owned(),
            group: None,
            result: Some("line one\nline two".to_owned()),
            result_expanded: expanded,
        }
    }

    #[test]
    fn input_frame_color_and_layout_track_focus_and_approval_mode() {
        let app_meta = moros_core::session::SessionMeta {
            id: "s".to_owned(),
            title: String::new(),
            project_root: ".".to_owned(),
            workspace_root: None,
            roots: None,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            mode: moros_core::events::Mode::Creator,
            archived: false,
            forked_from: None,
        };
        let mut app = App::new(
            "s".to_owned(),
            std::path::PathBuf::from("."),
            app_meta,
            std::path::PathBuf::from("."),
        );
        assert_eq!(input_frame_color(&app), style::ACCENT);
        app.approval_mode = moros_core::harness::ApprovalMode::Auto;
        assert_eq!(input_frame_color(&app), style::WARNING);
        app.approval_mode = moros_core::harness::ApprovalMode::Yolo;
        assert_eq!(input_frame_color(&app), style::ERROR);
        app.focused = false;
        assert_eq!(input_frame_color(&app), style::BORDER);

        let backend = ratatui::backend::TestBackend::new(40, 10);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal.draw(|frame| render(frame, &app)).expect("draw");
        let layout = app.layout.borrow();
        let top = layout.input_top.expect("input row recorded");
        assert_eq!(layout.input_lines, 1);
        assert_eq!(layout.input_rows, vec![String::new()]);
        assert!(usize::from(top) > 0 && usize::from(top) < 10);
    }

    #[test]
    fn input_rows_color_image_and_paste_markers_without_changing_text() {
        let text = "看 [image: 猫.png] 和 [Pasted #2: 12.5 KB] 完";
        let input = crate::app::state::InputBuffer {
            text: text.to_owned(),
            cursor: text.chars().count(),
            ..Default::default()
        };
        let prefix = " ❯ ";
        let (rows, cursor, texts) = input_rows_and_cursor(&input, 80, prefix, style::ACCENT);
        assert_eq!(texts, vec![text.to_owned()]);
        assert_eq!(cursor, (0, display_width(prefix) + display_width(text)));
        let spans = &rows[0];
        assert_eq!(spans[0].style.fg, Some(style::ACCENT));
        let styled: Vec<(&str, Option<Color>)> = spans
            .iter()
            .map(|span| (span.text.as_str(), span.style.fg))
            .collect();
        assert!(styled.contains(&("[image: 猫.png]", Some(style::PATH))));
        assert!(styled.contains(&("[Pasted #2: 12.5 KB]", Some(style::ACCENT))));
        assert!(styled.contains(&("看 ", Some(style::PRIMARY))));
        assert!(styled.contains(&(" 和 ", Some(style::PRIMARY))));
        assert!(styled.contains(&(" 完", Some(style::PRIMARY))));
        for (row, plain) in rows.iter().zip(&texts) {
            let joined: String = row.iter().skip(1).map(|span| span.text.as_str()).collect();
            assert_eq!(&joined, plain);
        }
    }

    #[test]
    fn input_rows_keep_command_focus_color_and_reject_invalid_paste_marker() {
        let text = "/cmd [image: a.png] [Pasted #x: 2 lines] [Pasted #1: 2 lines]";
        let input = crate::app::state::InputBuffer {
            text: text.to_owned(),
            cursor: text.chars().count(),
            ..Default::default()
        };
        let frame = style::WARNING;
        let (rows, _, texts) = input_rows_and_cursor(&input, 100, "› ", frame);
        assert_eq!(texts, vec![text.to_owned()]);
        let spans = &rows[0];
        let styled: Vec<(&str, Option<Color>)> = spans
            .iter()
            .map(|span| (span.text.as_str(), span.style.fg))
            .collect();
        assert!(styled.contains(&("/cmd", Some(frame))));
        assert!(styled.contains(&("[image: a.png]", Some(style::PATH))));
        assert!(styled.contains(&("[Pasted #1: 2 lines]", Some(style::ACCENT))));
        assert!(
            !styled
                .iter()
                .any(|(text, color)| text.contains("[Pasted #x:") && *color == Some(style::ACCENT))
        );

        let command_only = crate::app::state::InputBuffer {
            text: "/help".to_owned(),
            cursor: 5,
            ..Default::default()
        };
        let (rows, _, _) = input_rows_and_cursor(&command_only, 40, "› ", frame);
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[0][1].text, "/help");
        assert_eq!(rows[0][1].style.fg, Some(frame));

        // 窄屏软换行后，标记所在的任意一行仍保持颜色，文本快照与各 Span 拼接一致。
        let wrapped = crate::app::state::InputBuffer {
            text: "前文 [image: a.png] 后文很长".to_owned(),
            cursor: 0,
            ..Default::default()
        };
        let (rows, _, texts) = input_rows_and_cursor(&wrapped, 22, "› ", frame);
        assert!(rows.len() > 1);
        assert!(
            rows.iter().flatten().any(|span| {
                span.text == "[image: a.png]" && span.style.fg == Some(style::PATH)
            })
        );
        for (row, plain) in rows.iter().zip(&texts) {
            let joined: String = row.iter().skip(1).map(|span| span.text.as_str()).collect();
            assert_eq!(&joined, plain);
        }
    }

    #[test]
    fn transcript_hits_align_with_rendered_lines() {
        let turn = TranscriptTurn {
            prompt: "hello".to_owned(),
            response: vec![
                TranscriptLine::Thinking(TranscriptThinking {
                    header: "Thought for 1s".to_owned(),
                    started_at: None,
                    body: Vec::new(),
                    partial: String::new(),
                    running: false,
                    expanded: false,
                }),
                TranscriptLine::Tool(tool("call-1", true)),
                TranscriptLine::Plan(TranscriptPlan {
                    text: "line one\nline two".to_owned(),
                }),
            ],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: TurnOutcome::Done,
        };
        let view = transcript_view(&[turn], 80, 0);
        assert_eq!(view.lines.len(), view.hits.len());
        // 0 提示、1 空行、2 推理头、3 工具头、4-5 工具结果、6 计划卡
        assert_eq!(view.hits[0], None);
        assert_eq!(view.hits[1], None);
        assert_eq!(
            view.hits[2].as_ref().map(|hit| hit.target),
            Some(TranscriptHitTarget::Thinking { turn: 0, line: 0 })
        );
        let header = view.hits[3].as_ref().expect("tool header hit");
        assert_eq!(
            header.target,
            TranscriptHitTarget::Tool { turn: 0, line: 1 }
        );
        assert_eq!(header.tool_header.as_deref(), Some("call-1"));
        for body in &view.hits[4..6] {
            let hit = body.as_ref().expect("tool body hit");
            assert_eq!(hit.target, TranscriptHitTarget::Tool { turn: 0, line: 1 });
            assert_eq!(hit.tool_header, None);
        }
        assert_eq!(
            view.hits[6].as_ref().map(|hit| hit.target),
            Some(TranscriptHitTarget::Plan { turn: 0, line: 2 })
        );
    }

    #[test]
    fn tool_hits_require_expandable_detail_for_viewer_and_toggle() {
        let mut pending = tool("call-pending", false);
        pending.result = None;
        let mut whitespace = tool("call-whitespace", false);
        whitespace.result = Some("  \n\t ".to_owned());
        let mut full_only = tool("call-full-only", false);
        full_only.result = None;
        full_only.full_detail = Some(String::new());
        let mut group_empty = tool("call-group-empty", true);
        group_empty.result = None;

        let turn = TranscriptTurn {
            prompt: "hello".to_owned(),
            response: vec![
                TranscriptLine::Tool(pending),
                TranscriptLine::Tool(whitespace),
                TranscriptLine::Tool(full_only),
                TranscriptLine::ToolGroup {
                    members: vec![group_empty, tool("call-group-ready", true)],
                    expanded: true,
                },
            ],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: TurnOutcome::Done,
        };
        let view = transcript_view(&[turn], 80, 0);

        let tool_hits: Vec<(usize, Option<String>)> = view
            .hits
            .iter()
            .flatten()
            .filter_map(|hit| match &hit.target {
                TranscriptHitTarget::Tool { line, .. } => Some((*line, hit.tool_header.clone())),
                _ => None,
            })
            .collect();
        assert!(!tool_hits.is_empty());
        assert!(
            tool_hits.iter().all(|(line, _)| *line == 2),
            "only full_detail tool registers a hit: {tool_hits:?}"
        );
        assert!(
            tool_hits
                .iter()
                .any(|(_, header)| header.as_deref() == Some("call-full-only"))
        );

        let member_hits: Vec<(usize, Option<String>)> = view
            .hits
            .iter()
            .flatten()
            .filter_map(|hit| match &hit.target {
                TranscriptHitTarget::ToolMember { member, .. } => {
                    Some((*member, hit.tool_header.clone()))
                }
                _ => None,
            })
            .collect();
        assert!(
            member_hits.iter().all(|(member, _)| *member == 1),
            "empty group member must not register hits: {member_hits:?}"
        );
        assert!(member_hits.iter().any(|(_, header)| header.is_none()));
        assert!(
            member_hits
                .iter()
                .any(|(_, header)| header.as_deref() == Some("call-group-ready"))
        );
    }

    fn approval_prompt(tool: &str, args: serde_json::Value) -> crate::app::state::ApprovalPrompt {
        crate::app::state::ApprovalPrompt::new(moros_core::harness::ApprovalRequest {
            id: "req".to_owned(),
            tool: tool.to_owned(),
            args,
            reason: String::new(),
            risk: moros_core::events::Risk::Medium,
        })
    }

    #[test]
    fn approval_actions_degrade_with_scope_and_two_action_mode() {
        let prompt = approval_prompt("bash", serde_json::json!({"command": "git status"}));
        assert_eq!(prompt.save_short_scope(), Some("git status"));
        let scope = prompt.save_short_scope();
        let (full, bare) = approval_action_options(120, scope);
        assert!(!bare);
        assert_eq!(full.len(), 3);
        assert_eq!(full[0].0, 0);
        assert_eq!(full[1].0, 1);
        assert_eq!(full[2].0, 2);
        assert_eq!(
            full[1].1,
            "› [a] Yes, always allow \"git status\" for this session"
        );
        let (compact, bare) = approval_action_options(50, scope);
        assert!(!bare);
        assert_eq!(compact[1].1, "› [a] Always");
        let (shortest, bare) = approval_action_options(20, scope);
        assert!(bare);
        assert_eq!(
            shortest
                .iter()
                .map(|(_, text)| text.as_str())
                .collect::<Vec<_>>(),
            vec!["[y]", "[a]", "[n]"]
        );

        let mut two = approval_prompt("bash", serde_json::json!({"command": "git status"}));
        two.save_short = None;
        assert!(!two.can_always());
        assert_eq!(
            two.decision_for_selection(0),
            moros_core::harness::ApprovalDecision::Allow
        );
        assert_eq!(
            two.decision_for_selection(1),
            moros_core::harness::ApprovalDecision::Deny
        );
        let ranges = approval_action_ranges(100, &two);
        assert_eq!(
            ranges
                .iter()
                .map(|(_, _, action)| *action)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        let lines = approval_lines_for_test(&two, 100, 24);
        assert!(lines_text(&lines).contains("[y] Yes, proceed"));
        assert!(lines_text(&lines).contains("[n] No, deny"));
        assert!(!lines_text(&lines).contains("[a]"));

        two.selection = 1;
        let lines = approval_lines_for_test(&two, 100, 24);
        let action_line = &lines[lines.len() - 2];
        assert!(
            action_line.iter().any(|span| {
                span.text.contains("[n] No, deny") && span.style.fg == Some(style::ERROR)
            }),
            "selected deny action should use error color: {action_line:?}"
        );
    }

    fn approval_lines_for_test(
        prompt: &crate::app::state::ApprovalPrompt,
        width: usize,
        height: usize,
    ) -> Vec<StyledLine> {
        let mut app = App::new(
            "s".to_owned(),
            std::path::PathBuf::from("."),
            moros_core::session::SessionMeta {
                id: "s".to_owned(),
                title: String::new(),
                project_root: ".".to_owned(),
                workspace_root: None,
                roots: None,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
                mode: moros_core::events::Mode::Creator,
                archived: false,
                forked_from: None,
            },
            std::path::PathBuf::from("."),
        );
        app.approval = Some(prompt.clone());
        approval_lines(&app, width, height)
    }

    fn lines_text(lines: &[StyledLine]) -> String {
        lines
            .iter()
            .flat_map(|line| line.iter().map(|span| span.text.as_str()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn approval_detail_capacity_and_scroll_limit_follow_expanded_geometry() {
        let prompt = approval_prompt("bash", serde_json::Value::String("line\n".repeat(20)));
        assert_eq!(approval_detail_capacity(&prompt, 80, 24, false), 0);
        assert_eq!(approval_detail_capacity(&prompt, 80, 24, true), 15);
        assert_eq!(approval_preview_scroll_limit(&prompt, 80, 24), 6);
        // 终端高度不足 9 行时撑不开详情（max(6, rows-3) - 6 == 0）。
        assert_eq!(approval_detail_capacity(&prompt, 80, 8, true), 0);
        assert_eq!(approval_preview_scroll_limit(&prompt, 80, 8), 21);
    }

    #[test]
    fn approval_render_keeps_transcript_scrollbar_and_hits_visible() {
        let mut app = App::new(
            "s".to_owned(),
            std::path::PathBuf::from("."),
            moros_core::session::SessionMeta {
                id: "s".to_owned(),
                title: String::new(),
                project_root: ".".to_owned(),
                workspace_root: None,
                roots: None,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
                mode: moros_core::events::Mode::Creator,
                archived: false,
                forked_from: None,
            },
            std::path::PathBuf::from("."),
        );
        app.turns.push(TranscriptTurn {
            prompt: "hello".to_owned(),
            response: (0..30)
                .map(|index| TranscriptLine::Note {
                    text: format!("line {index}"),
                    kind: crate::app::transcript::NoteKind::Info,
                })
                .collect(),
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: TurnOutcome::Done,
        });
        app.approval = Some(approval_prompt(
            "bash",
            serde_json::json!({"command": "ls"}),
        ));
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal.draw(|frame| render(frame, &app)).expect("draw");
        let layout = app.layout.borrow().clone();
        assert_eq!(layout.main_height, 18);
        assert!(!layout.transcript_hits.is_empty());
        assert!(
            layout.scrollbar.is_some(),
            "total={} main={} hits={}",
            layout.transcript_total,
            layout.main_height,
            layout.transcript_hits.len()
        );
        assert!(layout.input_top.is_none());
        assert_eq!(layout.approval_actions.len(), 3);
    }

    #[test]
    fn plugin_plain_lines_render_indented_without_markdown() {
        let turn = TranscriptTurn {
            prompt: "/diff".to_owned(),
            response: vec![
                crate::app::transcript::TranscriptLine::Plain("--- a/x".to_owned()),
                crate::app::transcript::TranscriptLine::Plain("# keep literal".to_owned()),
            ],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: TurnOutcome::Done,
        };
        let view = transcript_view(&[turn], 80, 0);
        let rendered: Vec<String> = view.lines.iter().map(|line| line_text(line)).collect();
        assert!(rendered.iter().any(|line| line == "  --- a/x"));
        assert!(rendered.iter().any(|line| line == "  # keep literal"));
    }

    #[test]
    fn top_notice_lines_render_before_turns_with_continuation_indent() {
        let turn = crate::app::transcript::TranscriptTurn {
            prompt: "hi".to_owned(),
            response: Vec::new(),
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: TurnOutcome::Done,
        };
        let view = transcript_view_with_notice(&[turn], 80, 0, Some("Warning: one\nWarning: two"));
        let rendered: Vec<String> = view.lines.iter().map(|line| line_text(line)).collect();
        assert_eq!(rendered[0], "  ! Warning: one");
        assert_eq!(rendered[1], "    Warning: two");
        assert_eq!(rendered[2], "");
        assert!(rendered[3].contains("hi"));

        let empty = transcript_view_with_notice(&[], 80, 0, Some("Warning: one"));
        assert_eq!(empty.lines.len(), 1);
        assert_eq!(line_text(&empty.lines[0]), "  ! Warning: one");
    }

    fn footer_app() -> App {
        App::new(
            "s".to_owned(),
            std::path::PathBuf::from("Moros"),
            moros_core::session::SessionMeta {
                id: "s".to_owned(),
                title: String::new(),
                project_root: "Moros".to_owned(),
                workspace_root: None,
                roots: None,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
                mode: moros_core::events::Mode::Creator,
                archived: false,
                forked_from: None,
            },
            std::path::PathBuf::from("."),
        )
    }

    #[test]
    fn footer_info_line_groups_fields_and_aligns_badges() {
        let mut app = footer_app();
        app.info.project = "Moros".to_owned();
        app.info.branch = Some("main".to_owned());
        app.info.model = "Qwen2.5".to_owned();
        app.info.effort = "high".to_owned();
        app.info.context_used = 1500;
        app.info.context_window = Some(128_000);
        app.info.cache_hit_rate = 0.125;
        app.info.plan_mode = true;
        app.info.spec = Some(crate::app::state::SpecActive {
            slug: "x".to_owned(),
            stage: SpecStage::Design,
        });
        app.info.approval = Some(moros_core::harness::ApprovalMode::Auto);

        let line = info_line(&app, 120);
        let plain = line_text(&line);
        let body = "📁 Moros · 🌿 main | 🤖 Qwen2.5 · 🧠 high | 📊 1.5K / 128K | ⚡ 13%";
        assert!(plain.starts_with(body), "plain={plain}");
        assert!(plain.ends_with("PLAN  SPEC  AUTO"), "plain={plain}");
        assert_eq!(display_width(&plain), 118);
        assert_eq!(line[0].style.fg, Some(style::SECONDARY));
        let badge_span = |text: &str| line.iter().find(|span| span.text == text).unwrap();
        assert_eq!(badge_span("PLAN").style.fg, Some(style::PATH));
        assert_eq!(badge_span("SPEC").style.fg, Some(style::PATH));
        assert_eq!(badge_span("AUTO").style.fg, Some(style::WARNING));

        app.info.branch = None;
        app.info.context_window = None;
        app.info.cache_hit_rate = 0.0;
        app.info.plan_mode = false;
        app.info.spec = None;
        app.info.approval = None;
        let plain = line_text(&info_line(&app, 120));
        assert_eq!(plain, "📁 Moros | 🤖 Qwen2.5 · 🧠 high | 📊 1.5K | ⚡ 0%");
    }

    #[test]
    fn footer_info_line_drops_groups_in_priority_order_then_truncates_context() {
        let mut app = footer_app();
        app.info.project = "P".to_owned();
        app.info.model = "M".to_owned();
        app.info.effort = "off".to_owned();
        app.info.context_used = 100;
        app.info.context_window = Some(1000);
        app.info.cache_hit_rate = 0.5;
        let location = "📁 P";
        let model = "🤖 M · 🧠 off";
        let context = "📊 0.1K / 1K";
        let cache = "⚡ 50%";
        let full = format!("{location} | {model} | {context} | {cache}");
        let without_location = format!("{model} | {context} | {cache}");
        let context_cache = format!("{context} | {cache}");

        let width = display_width(&full) + 2;
        assert_eq!(line_text(&info_line(&app, width)), full);
        assert_eq!(line_text(&info_line(&app, width - 1)), without_location);
        let width = display_width(&without_location) + 1;
        assert_eq!(line_text(&info_line(&app, width)), context_cache);
        let width = display_width(&context_cache) + 1;
        assert_eq!(line_text(&info_line(&app, width)), context);
        let truncated = line_text(&info_line(&app, 6));
        assert!(display_width(&truncated) <= 4);
        assert!(truncated.starts_with("📊"));
        assert!(truncated.len() < context.len());
        assert!(line_text(&info_line(&app, 0)).is_empty());
    }

    #[test]
    fn footer_info_line_drops_approval_badge_before_plan_and_spec_on_narrow_width() {
        let mut app = footer_app();
        app.info.project = "P".to_owned();
        app.info.model = "M".to_owned();
        app.info.effort = "off".to_owned();
        app.info.plan_mode = true;
        app.info.spec = Some(crate::app::state::SpecActive {
            slug: "x".to_owned(),
            stage: SpecStage::Design,
        });
        app.info.approval = Some(moros_core::harness::ApprovalMode::Ask);

        let narrow = line_text(&info_line(&app, 17));
        assert!(narrow.ends_with("PLAN  SPEC"), "narrow={narrow}");
        assert!(!narrow.contains("ASK"));
        assert!(narrow.starts_with("📊"));

        let too_narrow = line_text(&info_line(&app, 10));
        assert_eq!(too_narrow, "📊 0");
        assert!(!too_narrow.contains("PLAN"));
        assert!(!too_narrow.contains("ASK"));
    }

    #[test]
    fn footer_info_line_colors_approval_badges_by_mode() {
        let mut app = footer_app();
        app.info.project = "P".to_owned();
        app.info.model = "M".to_owned();
        app.info.effort = "off".to_owned();
        for (mode, text, color) in [
            (moros_core::harness::ApprovalMode::Ask, "ASK", style::ACCENT),
            (
                moros_core::harness::ApprovalMode::Auto,
                "AUTO",
                style::WARNING,
            ),
            (
                moros_core::harness::ApprovalMode::Yolo,
                "YOLO",
                style::ERROR,
            ),
        ] {
            app.info.approval = Some(mode);
            let line = info_line(&app, 80);
            let badge = line.iter().find(|span| span.text == text).unwrap();
            assert_eq!(badge.style.fg, Some(color), "mode={mode:?}");
            let plain: String = line.iter().map(|span| span.text.as_str()).collect();
            assert!(
                plain.starts_with("📁 P | 🤖 M · 🧠 off | 📊 0 | ⚡ 0%"),
                "plain={plain}"
            );
            assert!(plain.ends_with(text), "plain={plain}");
            assert_eq!(display_width(&plain), 78);
        }
    }

    #[test]
    fn mcps_page_renders_status_rows_notes_and_selected_marker() {
        let mut app = footer_app();
        app.mcp_cursor = 1;
        app.page = Some(PageState::Mcps {
            servers: vec![
                McpServerRow {
                    name: "git".to_owned(),
                    description: "3 tool(s)".to_owned(),
                    note: None,
                },
                McpServerRow {
                    name: "docs".to_owned(),
                    description: "unreachable".to_owned(),
                    note: Some("spawn failed stderr tail".to_owned()),
                },
            ],
            status: Some("Reconnecting docs…".to_owned()),
            status_tone: Some(McpStatusTone::Warning),
        });
        let lines = page_lines(&app, 60);
        let texts: Vec<String> = lines.iter().map(|line| line_text(line)).collect();
        assert_eq!(texts[0], "  Reconnecting docs…");
        assert_eq!(lines[0][0].style.fg, Some(style::WARNING));
        assert_eq!(texts[1], "Servers");
        assert!(texts[2].starts_with("  git"), "git={:?}", texts[2]);
        assert!(
            texts[2].contains("3 tool(s)"),
            "git description={:?}",
            texts[2]
        );
        assert!(texts[3].starts_with("› docs"), "docs={:?}", texts[3]);
        assert_eq!(lines[3][0].style.fg, Some(style::ACCENT));
        assert!(
            texts
                .iter()
                .any(|line| line == "  spawn failed stderr tail")
        );
        assert!(
            texts
                .iter()
                .any(|line| line.contains("Configure [mcp_servers"))
        );
        assert_eq!(page_selected_line(&app, 60), Some(3));
        assert!(page_total_lines(&app, 60) > 4);
    }

    #[test]
    fn mcps_page_empty_state_and_action_bar_match_contract() {
        let mut app = footer_app();
        app.page = Some(PageState::Mcps {
            servers: Vec::new(),
            status: None,
            status_tone: None,
        });
        let lines = page_lines(&app, 50);
        let texts: Vec<String> = lines.iter().map(|line| line_text(line)).collect();
        assert_eq!(texts[0], "Servers");
        assert_eq!(texts[1], "  No MCP servers configured.");
        assert!(
            texts
                .iter()
                .any(|line| line.contains("Configure [mcp_servers"))
        );
        assert_eq!(page_selected_line(&app, 50), None);
        let bar = page_action_bar(&app, 50).expect("mcp action bar");
        assert_eq!(bar, "↑↓ select · r reconnect · h health check · Esc close");
    }

    #[test]
    fn mcps_page_narrow_width_falls_back_to_stacked_entries() {
        let mut app = footer_app();
        app.page = Some(PageState::Mcps {
            servers: vec![McpServerRow {
                name: "very-long-server-name".to_owned(),
                description: "unreachable with a longer explanation".to_owned(),
                note: Some("stderr details that wrap too".to_owned()),
            }],
            status: Some("MCP health check complete".to_owned()),
            status_tone: Some(McpStatusTone::Notice),
        });
        let lines = page_lines(&app, 20);
        let texts: Vec<String> = lines.iter().map(|line| line_text(line)).collect();
        assert!(
            texts.iter().all(|line| display_width(line) <= 20),
            "{texts:?}"
        );
        assert_eq!(lines[0][0].style.fg, Some(style::SECONDARY));
        let selected = page_selected_line(&app, 20).expect("selected");
        assert!(texts[selected].starts_with("› "));
        assert!(texts[selected + 1].starts_with("  "));
        assert!(texts[selected + 1].contains("unreachable"));
    }

    #[test]
    fn status_line_shows_right_aligned_copy_notice_and_overrides_tokens() {
        let mut app = footer_app();
        assert!(status_lines(&app, 40, 0)[0].is_empty());

        app.status.show_copy_notice(copy::COPIED);
        let line = status_lines(&app, 40, 0);
        let plain = line_text(&line[0]);
        assert!(plain.starts_with("  "), "plain={plain:?}");
        assert!(plain.ends_with("Copied!"), "plain={plain:?}");
        assert_eq!(display_width(&plain), 38);
        let notice_span = line[0]
            .iter()
            .find(|span| span.text.contains("Copied!"))
            .expect("notice span");
        assert_eq!(notice_span.style.fg, Some(style::SUBTLE));

        app.status.set("Thinking…", None);
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: "hi".to_owned(),
            response: Vec::new(),
            started_at: Instant::now(),
            tokens_used: 1234,
            outcome: TurnOutcome::Running,
        });
        app.tokens_used = 1234;
        app.status.show_copy_notice(copy::COPYING);
        let line = status_lines(&app, 40, 0);
        let plain = line_text(&line[0]);
        assert!(plain.starts_with(" ◐ Thinking…"), "plain={plain:?}");
        assert!(plain.ends_with("Copying…"), "plain={plain:?}");
        assert!(!plain.contains("tokens"), "plain={plain:?}");
        assert_eq!(display_width(&plain), 38);

        app.status.clear_copy_notice();
        let plain = line_text(&status_lines(&app, 40, 0)[0]);
        assert!(plain.contains("tokens"), "plain={plain:?}");
        assert_eq!(display_width(&plain), 38);
    }
}
