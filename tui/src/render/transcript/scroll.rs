//! 对话流滚动、吸顶提示与滚动条，逐行对应 `app/transcript/scroll.ts`。

use crate::kit::scroll::{
    scroll_top_for_row, scrollbar_column as kit_scrollbar_column, scrollbar_thumb,
};
use crate::render::transcript::types::{PromptRange, TranscriptView};

pub use crate::kit::scroll::{
    scroll_top_for_row as kit_scroll_top_for_row, scrollbar_thumb as kit_scrollbar_thumb,
};

pub fn scrollable_lines(total: usize, last_prompt_start: usize, rows: usize) -> usize {
    if total <= rows {
        return total;
    }
    total.max(last_prompt_start + rows)
}

pub fn line_index_at_row(
    view: &TranscriptView,
    height: usize,
    scroll_top: usize,
    row: usize,
) -> Option<usize> {
    let rows = height;
    if rows == 0 || row < 1 || row > rows {
        return None;
    }
    let top = scroll_state(view, rows, scroll_top).0;
    let indexes = visible_indexes(view, rows, top);
    indexes.get(row - 1).copied()
}

pub fn scroll_state(view: &TranscriptView, rows: usize, requested_top: usize) -> (usize,) {
    let total = view.lines.len();
    let last_prompt_start = view.prompts.last().map(|p| p.start).unwrap_or(0);
    let scroll_lines = scrollable_lines(total, last_prompt_start, rows);
    let max_scroll = scroll_lines.saturating_sub(rows);
    (requested_top.min(max_scroll),)
}

pub fn visible_indexes(view: &TranscriptView, rows: usize, top: usize) -> Vec<usize> {
    if let Some(prompt) = pinned_prompt(&view.prompts, top)
        && top > prompt.start
    {
        let full = prompt.height;
        let next = view.prompts.iter().find(|item| item.start > prompt.start);
        let budget = next
            .map(|n| (n.start as isize) - (top as isize) - 1)
            .unwrap_or(full as isize);
        let header_count = rows.min(full).min(budget.max(0) as usize);
        if header_count > 0 {
            let header = header_indexes(prompt, header_count);
            let content_top = top + header_count;
            let content_height = rows.saturating_sub(header_count);
            let mut out = header;
            out.extend((0..content_height).map(|index| content_top + index));
            return out;
        }
    }
    (0..rows).map(|index| top + index).collect()
}

fn header_indexes(prompt: &PromptRange, count: usize) -> Vec<usize> {
    let start = if count == prompt.height {
        prompt.start
    } else {
        prompt.start + prompt.height - count
    };
    (0..count).map(|index| start + index).collect()
}

fn pinned_prompt(prompts: &[PromptRange], top: usize) -> Option<&PromptRange> {
    let mut found: Option<&PromptRange> = None;
    for prompt in prompts {
        if prompt.start <= top {
            found = Some(prompt);
        } else {
            break;
        }
    }
    found
}

pub fn scrollbar_column(height: usize, scroll_lines: usize, top: usize) -> Vec<String> {
    kit_scrollbar_column(height, scroll_lines, top)
}

pub fn thumb(height: usize, total: usize) -> crate::kit::scroll::ScrollbarThumb {
    scrollbar_thumb(height, total)
}

pub fn scroll_top_for(row: usize, height: usize, max_scroll: usize) -> usize {
    scroll_top_for_row(row, height, max_scroll)
}
