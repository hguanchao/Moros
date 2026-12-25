//! 对话流整屏视图构建、渲染与命中，逐行对应 `app/transcript/view.ts`。

use std::collections::HashSet;

use regex::Regex;
use std::sync::OnceLock;

use crate::kit::sweep::AnimationFrame;
use crate::render::copy::spec_stage_label;
use crate::render::copy::transcript as TRANSCRIPT;
use crate::render::describe::sanitize_line;
use crate::render::detail::{expand_tabs, strip_line_controls};
use crate::render::format::format_duration;
use crate::render::markdown::render_markdown;
use crate::render::markers::highlight_image_markers;
use crate::render::todo::todo_card_lines;
use crate::render::transcript::scroll::{
    line_index_at_row, scroll_state, scrollable_lines, scrollbar_column, visible_indexes,
};
use crate::render::transcript::selection::{
    SelectionRegion, highlight_selection, selection_range, strip_terminal_styles,
    visible_text_width,
};
use crate::render::transcript::style::*;
use crate::render::transcript::subagent::{animated_subagent_line, subagent_group_lines};
use crate::render::transcript::tool::{
    has_expandable_detail, tool_group_lines, tool_lines, tool_result_lines,
};
use crate::render::transcript::types::*;
use crate::term::text::{
    character_width, colored_line, display_width, graphemes, sanitize_for_display,
    truncate_to_width, wrap_text, wrapped_lines,
};
use crate::term::theme::{DETAIL_BG, DIFF_DELETE_BG, DIFF_INSERT_BG, ERROR, IMAGE, WARNING};

pub fn content_width(terminal_width: usize) -> usize {
    terminal_width.saturating_sub(GUTTER_WIDTH)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponseBlockKind {
    Text,
    Thinking,
    Tools,
    Todo,
    Plan,
    Notice,
}

fn response_block_kind(line: &TranscriptLine) -> ResponseBlockKind {
    match line {
        TranscriptLine::Plain(_) | TranscriptLine::Markdown(_) => ResponseBlockKind::Text,
        TranscriptLine::Tool(t) => {
            if t.is_error {
                ResponseBlockKind::Notice
            } else {
                ResponseBlockKind::Tools
            }
        }
        TranscriptLine::ToolGroup(_) | TranscriptLine::SubagentGroup(_) => ResponseBlockKind::Tools,
        TranscriptLine::Thinking(_) => ResponseBlockKind::Thinking,
        TranscriptLine::Todo(_) => ResponseBlockKind::Todo,
        TranscriptLine::Plan(_) | TranscriptLine::Spec(_) => ResponseBlockKind::Plan,
        TranscriptLine::Note(_) => ResponseBlockKind::Notice,
    }
}

fn needs_block_gap(previous: &TranscriptLine, current: &TranscriptLine) -> bool {
    if is_tool_failure(previous, current) {
        return false;
    }
    if is_expanded_block(previous) {
        return true;
    }
    let prev_kind = response_block_kind(previous);
    let cur_kind = response_block_kind(current);
    if prev_kind != cur_kind {
        return !(prev_kind == ResponseBlockKind::Thinking && cur_kind == ResponseBlockKind::Tools);
    }
    matches!(
        cur_kind,
        ResponseBlockKind::Thinking
            | ResponseBlockKind::Todo
            | ResponseBlockKind::Plan
            | ResponseBlockKind::Notice
    )
}

fn is_expanded_block(line: &TranscriptLine) -> bool {
    match line {
        TranscriptLine::Thinking(b) => b.expanded,
        TranscriptLine::ToolGroup(g) => g.expanded,
        TranscriptLine::SubagentGroup(g) => g.expanded,
        TranscriptLine::Tool(t) => t.detail_expanded || t.result_expanded,
        _ => false,
    }
}

fn is_tool_failure(previous: &TranscriptLine, current: &TranscriptLine) -> bool {
    if !matches!(current, TranscriptLine::Tool(t) if t.is_error) {
        return false;
    }
    matches!(
        previous,
        TranscriptLine::Tool(_) | TranscriptLine::ToolGroup(_)
    )
}

pub fn build_transcript_view(
    terminal_width: usize,
    turns: &[TranscriptTurn],
    notice: Option<&str>,
    now_ms: f64,
) -> TranscriptView {
    let width = content_width(terminal_width);
    let mut lines: Vec<String> = Vec::new();
    let mut prompts: Vec<PromptRange> = Vec::new();
    let mut thinking_headers: Vec<RangeSpan> = Vec::new();
    let mut group_headers: Vec<HeaderSpan> = Vec::new();
    let mut tool_headers: Vec<ToolHeaderSpan> = Vec::new();
    let mut live_lines = std::collections::HashMap::new();
    let mut todo_headers: Vec<HeaderSpan> = Vec::new();
    let mut plan_headers: Vec<HeaderSpan> = Vec::new();
    let mut spec_headers: Vec<HeaderSpan> = Vec::new();
    let mut subagent_headers: Vec<HeaderSpan> = Vec::new();
    let mut subagent_failure_rows: Vec<SubagentFailureSpan> = Vec::new();
    let mut plain_rows: HashSet<usize> = HashSet::new();

    let mut previous_had_response = false;

    if let Some(n) = notice
        && !n.is_empty()
    {
        lines.extend(notice_lines(n, width));
        if !turns.is_empty() {
            lines.push(" ".repeat(width));
        }
    }

    for (ti, turn) in turns.iter().enumerate() {
        if previous_had_response {
            lines.push(" ".repeat(width));
        }

        let prompt_lines = prompt_block(&turn.prompt, width);
        let start = lines.len();
        let plen = prompt_lines.len();
        lines.extend(prompt_lines);
        for offset in 0..plen {
            plain_rows.insert(start + offset);
        }
        if !turn.response.is_empty() {
            lines.push(" ".repeat(width));
        }
        let response_start = lines.len();
        let mut previous_line: Option<&TranscriptLine> = None;

        for (li, line) in turn.response.iter().enumerate() {
            if matches!(line, TranscriptLine::Markdown(md) if md.text.trim().is_empty()) {
                continue;
            }
            if let Some(prev) = previous_line
                && needs_block_gap(prev, line)
            {
                lines.push(" ".repeat(width));
            }
            previous_line = Some(line);
            let loc = LineLoc { turn: ti, line: li };

            match line {
                TranscriptLine::Plain(text) => {
                    lines.extend(wrapped_lines(
                        text,
                        RESPONSE_INDENT,
                        width,
                        MESSAGE_TEXT_COLOR,
                    ));
                }
                TranscriptLine::Markdown(md) => {
                    if md.streaming {
                        lines.extend(streaming_markdown_lines(&md.text, width));
                    } else {
                        lines.extend(render_markdown(&md.text, width));
                    }
                }
                TranscriptLine::Thinking(block) => {
                    let block_start = lines.len();
                    let block_lines = thinking_block_lines(block, width, now_ms);
                    lines.extend(block_lines);
                    for offset in block_start..lines.len() {
                        plain_rows.insert(offset);
                    }
                    thinking_headers.push(RangeSpan {
                        start: block_start,
                        end: lines.len(),
                        loc,
                    });
                }
                TranscriptLine::Tool(tool) => {
                    let tool_start = lines.len();
                    lines.extend(tool_lines(tool, width, now_ms, RESPONSE_INDENT));
                    if tool.result_expanded && tool.result.is_some() {
                        let result_start = lines.len();
                        let result_lines = tool_result_lines(tool, width, RESPONSE_INDENT);
                        lines.extend(result_lines);
                        for offset in result_start..lines.len() {
                            plain_rows.insert(offset);
                        }
                    }
                    if has_expandable_detail(tool) {
                        tool_headers.push(ToolHeaderSpan {
                            start: tool_start,
                            end: lines.len(),
                            loc,
                            member_index: None,
                        });
                    }
                }
                TranscriptLine::ToolGroup(group) => {
                    let group_start = lines.len();
                    let rendered = tool_group_lines(group, width, now_ms);
                    lines.extend(rendered.lines);
                    if group.members.len() >= 2 {
                        group_headers.push(HeaderSpan {
                            start: group_start,
                            loc,
                        });
                    }
                    for (idx, (ms, me)) in rendered.member_spans.iter().enumerate() {
                        let tool = &group.members[rendered.member_indices[idx]];
                        if has_expandable_detail(tool) {
                            tool_headers.push(ToolHeaderSpan {
                                start: group_start + ms,
                                end: group_start + me,
                                loc,
                                member_index: Some(rendered.member_indices[idx]),
                            });
                        }
                    }
                }
                TranscriptLine::Todo(card) => {
                    let card_start = lines.len();
                    todo_headers.push(HeaderSpan {
                        start: card_start,
                        loc,
                    });
                    lines.extend(todo_card_lines(card, width, now_ms));
                }
                TranscriptLine::Plan(plan) => {
                    let card_start = lines.len();
                    plan_headers.push(HeaderSpan {
                        start: card_start,
                        loc,
                    });
                    lines.push(plan_card_line(plan, width));
                }
                TranscriptLine::Spec(spec) => {
                    let card_start = lines.len();
                    spec_headers.push(HeaderSpan {
                        start: card_start,
                        loc,
                    });
                    lines.push(spec_card_line(spec, width));
                }
                TranscriptLine::SubagentGroup(group) => {
                    let group_start = lines.len();
                    subagent_headers.push(HeaderSpan {
                        start: group_start,
                        loc,
                    });
                    let rendered =
                        subagent_group_lines(group, width, &mut live_lines, group_start, now_ms);
                    lines.extend(rendered.lines);
                    for (fs, fe, call_id) in rendered.failure_rows {
                        subagent_failure_rows.push(SubagentFailureSpan {
                            start: fs,
                            end: fe,
                            loc,
                            call_id,
                        });
                    }
                }
                TranscriptLine::Note(note) => {
                    let (marker, color, text) = match note.kind {
                        NoteKind::Warning => (
                            "!",
                            crate::term::theme::WARNING,
                            format!("{}{}", TRANSCRIPT::WARNING_PREFIX, note.text),
                        ),
                        NoteKind::Info => ("·", THINKING_COLOR, note.text.clone()),
                        NoteKind::Error => (ERROR_MARKER, ERROR, note.text.clone()),
                    };
                    lines.extend(wrapped_lines(
                        &text,
                        &format!("{RESPONSE_INDENT}{marker} "),
                        width,
                        color,
                    ));
                }
            }
        }
        prompts.push(PromptRange {
            start,
            height: plen,
            response_start,
        });
        previous_had_response = !turn.response.is_empty();
    }

    let (line_meta, line_meta_state) =
        build_line_meta(&lines, &plain_rows, 0, EMPTY_LINE_META_STATE);
    TranscriptView {
        width,
        lines,
        line_meta,
        line_meta_state,
        prompts,
        thinking_headers,
        group_headers,
        tool_headers,
        live_lines,
        todo_headers,
        plan_headers,
        spec_headers,
        subagent_headers,
        subagent_failure_rows,
    }
}

pub fn measure_transcript_view(view: &TranscriptView, height: usize) -> TranscriptMetrics {
    let last_prompt_start = view.prompts.last().map(|p| p.start).unwrap_or(0);
    TranscriptMetrics {
        total_lines: view.lines.len(),
        scroll_lines: scrollable_lines(view.lines.len(), last_prompt_start, height),
        last_prompt_start,
    }
}

pub fn transcript_metrics(
    terminal_width: usize,
    height: usize,
    turns: &[TranscriptTurn],
    notice: Option<&str>,
    now_ms: f64,
) -> TranscriptMetrics {
    measure_transcript_view(
        &build_transcript_view(terminal_width, turns, notice, now_ms),
        height,
    )
}

pub fn render_transcript_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    frame: Option<&AnimationFrame>,
    selection: Option<&SelectionRegion>,
) -> Vec<String> {
    let rows = height;
    if rows == 0 {
        return Vec::new();
    }
    if view.lines.is_empty() {
        return vec![String::new(); rows];
    }

    let (top,) = scroll_state(view, rows, scroll_top);
    let indexes = visible_indexes(view, rows, top);
    let visible: Vec<String> = indexes
        .iter()
        .map(|&index| {
            let line = if let Some(f) = frame {
                if let Some(live) = view.live_lines.get(&index) {
                    animated_subagent_line(live, f, view.width)
                } else {
                    view.lines
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| " ".repeat(view.width))
                }
            } else {
                view.lines
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| " ".repeat(view.width))
            };
            let Some(sel) = selection else { return line };
            let meta = view
                .line_meta
                .get(index)
                .copied()
                .unwrap_or(PLAIN_LINE_META);
            match selection_range(index, sel, visible_text_width(&line), meta.content_start) {
                Some(range) => highlight_selection(&line, &range),
                None => line,
            }
        })
        .collect();

    let last_prompt_start = view.prompts.last().map(|p| p.start).unwrap_or(0);
    let gutter = scrollbar_column(
        rows,
        scrollable_lines(view.lines.len(), last_prompt_start, rows),
        top,
    );
    visible
        .iter()
        .enumerate()
        .map(|(index, line)| {
            format!(
                "{line} {}",
                gutter.get(index).map(String::as_str).unwrap_or(" ")
            )
        })
        .collect()
}

// ---------------- 命中查询（返回 turn/response 定位符，调用方直接改原数据） ----------------

pub fn thinking_header_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<LineLoc> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.thinking_headers
        .iter()
        .find(|h| h.start == index)
        .map(|h| h.loc)
}

pub fn thinking_block_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<LineLoc> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.thinking_headers
        .iter()
        .find(|h| index >= h.start && index < h.end)
        .map(|h| h.loc)
}

pub fn tool_group_header_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<LineLoc> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.group_headers
        .iter()
        .find(|h| h.start == index)
        .map(|h| h.loc)
}

pub fn tool_header_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<(LineLoc, Option<usize>)> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.tool_headers
        .iter()
        .find(|h| h.start == index)
        .map(|h| (h.loc, h.member_index))
}

pub fn tool_block_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<(LineLoc, Option<usize>)> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.tool_headers
        .iter()
        .find(|h| index >= h.start && index < h.end)
        .map(|h| (h.loc, h.member_index))
}

pub fn todo_header_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<LineLoc> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.todo_headers
        .iter()
        .find(|h| h.start == index)
        .map(|h| h.loc)
}

pub fn plan_header_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<LineLoc> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.plan_headers
        .iter()
        .find(|h| h.start == index)
        .map(|h| h.loc)
}

pub fn spec_header_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<LineLoc> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.spec_headers
        .iter()
        .find(|h| h.start == index)
        .map(|h| h.loc)
}

pub fn subagent_group_header_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<LineLoc> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.subagent_headers
        .iter()
        .find(|h| h.start == index)
        .map(|h| h.loc)
}

pub fn subagent_failure_row_in_view(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<(LineLoc, String)> {
    let index = line_index_at_row(view, height, scroll_top, row)?;
    view.subagent_failure_rows
        .iter()
        .find(|entry| index >= entry.start && index < entry.end)
        .map(|entry| (entry.loc, entry.call_id.clone()))
}

// ---------------- 内部排版 ----------------

fn streaming_markdown_lines(text: &str, width: usize) -> Vec<String> {
    let prefix_width = display_width(RESPONSE_INDENT);
    let content_width = width.saturating_sub(prefix_width);

    let raw = text;
    let mut safe_length = complete_control_prefix_length(raw);
    if safe_length > 0 && raw.as_bytes()[safe_length - 1] == b'\r' {
        safe_length -= 1;
    }
    let cleaned = sanitize_for_display(&raw[..safe_length]);
    let chars = graphemes(&cleaned);
    let ends_with_newline = chars.last().copied() == Some("\n");
    let process_count = if ends_with_newline {
        chars.len()
    } else {
        chars.len().saturating_sub(1)
    };

    let mut rows: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut used = 0usize;
    for ch in &chars[..process_count] {
        append_streaming_character(&mut rows, &mut line, &mut used, ch, width);
    }

    let mut visible_rows = rows;
    let mut tail_line = line;
    let mut tail_used = used;
    for ch in &chars[process_count..] {
        let char_width = character_width(ch);
        if content_width > 0 && tail_used + char_width > content_width && !tail_line.is_empty() {
            visible_rows.push(streaming_row(&tail_line, width));
            tail_line.clear();
            tail_used = 0;
        }
        if content_width > 0 {
            tail_line.push_str(ch);
            tail_used += char_width;
        }
    }
    visible_rows.push(streaming_row(&tail_line, width));
    visible_rows
}

fn append_streaming_character(
    rows: &mut Vec<String>,
    line: &mut String,
    used: &mut usize,
    ch: &str,
    width: usize,
) {
    let content_width = width.saturating_sub(display_width(RESPONSE_INDENT));
    if ch == "\n" {
        rows.push(streaming_row(line, width));
        line.clear();
        *used = 0;
        return;
    }
    if content_width == 0 {
        return;
    }
    let char_width = character_width(ch);
    if *used + char_width > content_width && !line.is_empty() {
        rows.push(streaming_row(line, width));
        line.clear();
        *used = 0;
    }
    line.push_str(ch);
    *used += char_width;
}

fn streaming_row(line: &str, width: usize) -> String {
    colored_line(
        &format!("{RESPONSE_INDENT}{line}"),
        width,
        MESSAGE_TEXT_COLOR,
    )
}

fn complete_control_prefix_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != 0x1b {
            index += 1;
            continue;
        }
        let Some(&introducer) = bytes.get(index + 1) else {
            return index;
        };
        if introducer == b'[' {
            let mut end = index + 2;
            while end < bytes.len() && !(0x40..=0x7e).contains(&bytes[end]) {
                end += 1;
            }
            if end == bytes.len() {
                return index;
            }
            index = end + 1;
            continue;
        }
        if introducer == b']' {
            let mut end = index + 2;
            while end < bytes.len() {
                if bytes[end] == 0x07 {
                    break;
                }
                if bytes[end] == 0x1b && bytes.get(end + 1) == Some(&b'\\') {
                    break;
                }
                end += 1;
            }
            if end == bytes.len() {
                return index;
            }
            index = if bytes[end] == 0x1b { end + 2 } else { end + 1 };
            continue;
        }
        if matches!(introducer, b'P' | b'_' | b'^' | b'X') {
            let mut end = index + 2;
            while end + 1 < bytes.len() && !(bytes[end] == 0x1b && bytes[end + 1] == b'\\') {
                end += 1;
            }
            if end + 1 >= bytes.len() {
                return index;
            }
            index = end + 2;
            continue;
        }
        let mut end = index + 1;
        while end < bytes.len() && (0x20..=0x2f).contains(&bytes[end]) {
            end += 1;
        }
        if end == bytes.len() {
            return index;
        }
        let final_byte = bytes[end];
        if (0x30..=0x7e).contains(&final_byte) {
            index = end + 1;
        } else {
            index += 2;
        }
    }
    text.len()
}

fn plain_row_content_start(line: &str) -> usize {
    if line.starts_with(PROMPT_BG) {
        return display_width(PROMPT_PREFIX);
    }
    match band_start_column(line) {
        Some(band) => band + 1,
        None => body_content_start(line),
    }
}

fn body_content_start(line: &str) -> usize {
    let plain = strip_terminal_styles(line);
    let lead = plain.len() - plain.trim_start().len();
    lead.min(display_width(RESPONSE_INDENT))
}

fn band_start_column(line: &str) -> Option<usize> {
    let at = line.find(DETAIL_BG)?;
    if at == 0 {
        return None;
    }
    let lead = strip_terminal_styles(&line[..at]);
    if !lead.trim().is_empty() {
        return None;
    }
    Some(display_width(&lead))
}

fn diff_row_meta_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\s*\d+ )([-+] | {2})").unwrap())
}

fn file_row_meta_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\s*\d+ {2})").unwrap())
}

fn build_line_meta(
    lines: &[String],
    plain_rows: &HashSet<usize>,
    offset: usize,
    initial: LineMetaState,
) -> (Vec<LineMeta>, LineMetaState) {
    let mut meta = Vec::with_capacity(lines.len());
    let mut content_start = initial.content_start;
    let mut in_detail = initial.in_detail;
    let mut diff_band = initial.diff_band;

    for (index, line) in lines.iter().enumerate() {
        if plain_rows.contains(&(index + offset)) {
            meta.push(LineMeta {
                content_start: plain_row_content_start(line),
                soft_wrap: false,
            });
            in_detail = false;
            content_start = 0;
            diff_band = false;
            continue;
        }
        let detail = line.contains(DETAIL_BG)
            || line.contains(DIFF_INSERT_BG)
            || line.contains(DIFF_DELETE_BG);
        if !detail {
            meta.push(LineMeta {
                content_start: body_content_start(line),
                soft_wrap: false,
            });
            in_detail = false;
            content_start = 0;
            diff_band = false;
            continue;
        }
        let plain = strip_terminal_styles(line);
        if plain.trim().is_empty() {
            meta.push(PLAIN_LINE_META);
            in_detail = false;
            content_start = 0;
            diff_band = false;
            continue;
        }
        let trimmed = plain.trim_start();
        if trimmed.starts_with("@@") || trimmed.starts_with("… (") {
            content_start = plain.len() - trimmed.len();
            meta.push(LineMeta {
                content_start,
                soft_wrap: false,
            });
            in_detail = false;
            diff_band = trimmed.starts_with("@@");
            continue;
        }
        if let Some(m) = diff_row_meta_re().captures(&plain)
            && (diff_band || line.contains(DIFF_INSERT_BG) || line.contains(DIFF_DELETE_BG))
        {
            content_start = m.get(1).map(|x| x.as_str().len()).unwrap_or(0) + 2;
            meta.push(LineMeta {
                content_start,
                soft_wrap: false,
            });
            in_detail = true;
            diff_band = true;
            continue;
        }
        if let Some(m) = file_row_meta_re().captures(&plain) {
            content_start = m.get(1).map(|x| x.as_str().len()).unwrap_or(0);
            meta.push(LineMeta {
                content_start,
                soft_wrap: false,
            });
            in_detail = true;
            diff_band = false;
            continue;
        }
        if in_detail {
            meta.push(LineMeta {
                content_start,
                soft_wrap: true,
            });
            continue;
        }
        meta.push(PLAIN_LINE_META);
    }
    (
        meta,
        LineMetaState {
            content_start,
            in_detail,
            diff_band,
        },
    )
}

fn plan_card_line(plan: &crate::render::transcript::types::TranscriptPlan, width: usize) -> String {
    let prefix = truncate_to_width(&format!("{RESPONSE_INDENT}◇ Plan"), width);
    let title = plan_title(&plan.text);
    let available = width.saturating_sub(display_width(&prefix) + 2);
    let shown_title = truncate_to_width(&title, available);
    let hint_fits =
        display_width(&prefix) + 2 + display_width(&shown_title) + display_width(PLAN_CARD_HINT)
            <= width;

    let mut used = display_width(&prefix);
    let mut line = format!("{PLAN_MARKER_COLOR}{prefix}{RESET}");
    if !shown_title.is_empty() {
        line.push_str(&format!("{PLAN_TITLE_COLOR}  {shown_title}{RESET}"));
        used += 2 + display_width(&shown_title);
    }
    if hint_fits {
        line.push_str(&format!("{PLAN_HINT_COLOR}{PLAN_CARD_HINT}{RESET}"));
        used += display_width(PLAN_CARD_HINT);
    }
    format!("{line}{}", " ".repeat(width.saturating_sub(used)))
}

fn spec_card_line(spec: &crate::render::transcript::types::TranscriptSpec, width: usize) -> String {
    let prefix = truncate_to_width(
        &format!(
            "{RESPONSE_INDENT}◇ Spec · {}",
            spec_stage_label(&spec.stage)
        ),
        width,
    );
    let title = plan_title(&spec.text);
    let available = width.saturating_sub(display_width(&prefix) + 2);
    let shown_title = truncate_to_width(&title, available);
    let hint_fits =
        display_width(&prefix) + 2 + display_width(&shown_title) + display_width(PLAN_CARD_HINT)
            <= width;

    let mut used = display_width(&prefix);
    let mut line = format!("{PLAN_MARKER_COLOR}{prefix}{RESET}");
    if !shown_title.is_empty() {
        line.push_str(&format!("{PLAN_TITLE_COLOR}  {shown_title}{RESET}"));
        used += 2 + display_width(&shown_title);
    }
    if hint_fits {
        line.push_str(&format!("{PLAN_HINT_COLOR}{PLAN_CARD_HINT}{RESET}"));
        used += display_width(PLAN_CARD_HINT);
    }
    format!("{line}{}", " ".repeat(width.saturating_sub(used)))
}

fn heading_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^#{1,6}\s+").unwrap())
}

fn heading_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+#+$").unwrap())
}

fn plan_title(text: &str) -> String {
    for row in text.split('\n') {
        let clean = sanitize_line(row);
        let line = clean.trim();
        if line.is_empty() || line.starts_with("```") {
            continue;
        }
        let no_prefix = heading_prefix_re().replace(line, "");
        let heading = heading_suffix_re().replace(&no_prefix, "").to_string();
        let chars = graphemes(&heading);
        return if chars.len() > 72 {
            format!("{}…", chars[..71].join(""))
        } else {
            heading
        };
    }
    String::new()
}

fn thinking_block_lines(
    block: &crate::render::transcript::types::TranscriptThinking,
    width: usize,
    now_ms: f64,
) -> Vec<String> {
    let visible: Vec<String> = if block.expanded {
        let mut all = block.body.clone();
        if !block.partial.is_empty() {
            all.push(block.partial.clone());
        }
        all.into_iter()
            .flat_map(|t| thinking_body_lines(&t, width))
            .collect()
    } else if block.running {
        thinking_tail_lines(block, width)
    } else {
        Vec::new()
    };
    let header = thinking_header_lines(block, width, now_ms);
    if visible.is_empty() {
        return header;
    }
    let mut out = header;
    out.push(thinking_blank_line(width));
    out.extend(visible);
    out.push(thinking_blank_line(width));
    out
}

fn thinking_tail_lines(
    block: &crate::render::transcript::types::TranscriptThinking,
    width: usize,
) -> Vec<String> {
    let remaining_text = 64usize.max(width * (THINKING_TAIL_LINES + 2) * 4);
    let mut budget = remaining_text;
    let mut remaining_lines = THINKING_TAIL_LINES + 2;
    let mut tail: Vec<String> = Vec::new();

    let take_tail =
        |text: &str, tail: &mut Vec<String>, budget: &mut usize, remaining_lines: &mut usize| {
            if *budget == 0 || *remaining_lines == 0 {
                return;
            }
            *remaining_lines -= 1;
            let mut start = text.len().saturating_sub(*budget);
            while start < text.len() && !text.is_char_boundary(start) {
                start += 1;
            }
            tail.insert(0, text[start..].to_string());
            *budget = budget.saturating_sub(text.len() - start);
        };

    if !block.partial.is_empty() {
        take_tail(&block.partial, &mut tail, &mut budget, &mut remaining_lines);
    }
    for item in block.body.iter().rev() {
        if budget == 0 || remaining_lines == 0 {
            break;
        }
        take_tail(item, &mut tail, &mut budget, &mut remaining_lines);
    }
    let all: Vec<String> = tail
        .into_iter()
        .flat_map(|t| thinking_body_lines(&t, width))
        .collect();
    all[all.len().saturating_sub(THINKING_TAIL_LINES)..].to_vec()
}

fn utf16_prefix_slice(s: &str, units: usize) -> (&str, &str) {
    let mut count = 0usize;
    for (idx, ch) in s.char_indices() {
        if count >= units {
            return (&s[..idx], &s[idx..]);
        }
        count += ch.len_utf16();
        if count >= units {
            let end = idx + ch.len_utf8();
            return (&s[..end], &s[end..]);
        }
    }
    (s, "")
}

fn thinking_header_lines(
    block: &crate::render::transcript::types::TranscriptThinking,
    width: usize,
    now_ms: f64,
) -> Vec<String> {
    let header = thinking_header_text(block, now_ms);
    if !block.expanded {
        return wrapped_lines(&header, THINKING_PREFIX, width, THINKING_COLOR);
    }

    let prefix = THINKING_EXPANDED_PREFIX;
    let label = if header.starts_with("Thought for ") {
        "Thought for "
    } else {
        header.as_str()
    };
    let prefix_width = display_width(prefix);
    let lines = wrap_text(&header, width.saturating_sub(prefix_width));
    let label_units = label.encode_utf16().count();
    let mut offset = 0usize;

    lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let lead = if index == 0 {
                prefix.to_string()
            } else {
                " ".repeat(prefix_width)
            };
            let line_units = line.encode_utf16().count();
            let active_width = label_units.saturating_sub(offset).min(line_units);
            let (active, rest) = utf16_prefix_slice(&line, active_width);
            offset += line_units;
            let visible = format!("{lead}{active}{rest}");
            let padding = " ".repeat(width.saturating_sub(display_width(&visible)));
            format!("{THINKING_ACTIVE_COLOR}{lead}{active}{THINKING_COLOR}{rest}{RESET}{padding}")
        })
        .collect()
}

fn thinking_header_text(
    block: &crate::render::transcript::types::TranscriptThinking,
    now_ms: f64,
) -> String {
    if !block.running || block.started_at.is_none() {
        return block.header.clone();
    }
    format!(
        "Thinking… {}",
        format_duration((now_ms - block.started_at.unwrap_or(now_ms)).max(0.0))
    )
}

fn thinking_body_lines(text: &str, width: usize) -> Vec<String> {
    let start = display_width(RESPONSE_INDENT) + DETAIL_BAND_LEFT;
    let lead = " ".repeat(start);
    let inner_width = width.saturating_sub(start);
    let inside_width = if inner_width > MIN_DETAIL_CONTENT {
        THINKING_PADDING
    } else {
        0
    };
    let inside = " ".repeat(inside_width);
    let content_width = (inner_width.saturating_sub(inside_width + DETAIL_RIGHT_PADDING)).max(1);

    let cleaned = text
        .split('\n')
        .map(|line| strip_line_controls(&expand_tabs(&crate::term::text::strip_ansi(line))))
        .collect::<Vec<_>>()
        .join("\n");
    wrap_text(&cleaned, content_width)
        .into_iter()
        .map(|line| {
            let content = format!("{inside}{}", truncate_to_width(&line, content_width));
            let visible = truncate_to_width(&content, inner_width);
            let padding = " ".repeat(inner_width.saturating_sub(display_width(&visible)));
            format!("{lead}{THINKING_BG}{THINKING_COLOR}{visible}{padding}{RESET}")
        })
        .collect()
}

fn thinking_blank_line(width: usize) -> String {
    let start = display_width(RESPONSE_INDENT) + DETAIL_BAND_LEFT;
    format!(
        "{}{THINKING_BG}{}{RESET}",
        " ".repeat(start),
        " ".repeat(width.saturating_sub(start))
    )
}

fn prompt_block(prompt: &str, width: usize) -> Vec<String> {
    let prefix_width = display_width(PROMPT_PREFIX).min(width);
    let lines = wrap_prompt(prompt, width.saturating_sub(prefix_width), PROMPT_MAX_LINES);
    let content: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let full_prefix = if index == 0 {
                PROMPT_PREFIX
            } else {
                PROMPT_INDENT
            };
            let prefix: String = full_prefix.chars().take(width).collect();
            let used_prefix_width = display_width(&prefix);
            let text = truncate_to_width(line, width.saturating_sub(used_prefix_width));
            let padding =
                " ".repeat(width.saturating_sub(used_prefix_width + display_width(&text)));
            let styled = highlight_image_markers(&text, IMAGE, MESSAGE_TEXT_COLOR);
            format!("{PROMPT_BG}{MESSAGE_TEXT_COLOR}{prefix}{styled}{padding}{RESET}")
        })
        .collect();
    let empty = format!("{PROMPT_BG}{}{RESET}", " ".repeat(width));
    let mut out = vec![empty.clone()];
    out.extend(content);
    out.push(empty);
    out
}

fn notice_lines(text: &str, width: usize) -> Vec<String> {
    wrapped_lines(text, &format!("{RESPONSE_INDENT}! "), width, WARNING)
}

fn wrap_prompt(text: &str, limit: usize, max_lines: usize) -> Vec<String> {
    let lines = wrap_text(text, limit);
    if lines.len() <= max_lines {
        return lines;
    }
    let mut visible: Vec<String> = lines.into_iter().take(max_lines).collect();
    let last_text = visible.get(max_lines - 1).cloned().unwrap_or_default();
    let mut last: Vec<&str> = graphemes(&last_text);
    let mut used = display_width(&last.join(""));
    while !last.is_empty() && used + 1 > limit {
        if let Some(removed) = last.pop() {
            used = used.saturating_sub(character_width(removed));
        }
    }
    if let Some(slot) = visible.get_mut(max_lines - 1) {
        *slot = format!("{}…", last.join(""));
    }
    visible
}
