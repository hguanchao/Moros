//! 菜单面板骨架，对应 `kit/menu.ts`。

use crate::kit::virtual_list::virtual_window;
use crate::term::text::{display_width, fit_to_width};
use crate::term::theme::{BORDER, RESET, SURFACE, TEXT_SUBTLE};

pub const MENU_MAX_VISIBLE: usize = 8;
pub const PREFIX_WIDTH: usize = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MenuListState {
    pub cursor: usize,
    pub scroll_top: usize,
    pub hover: Option<usize>,
    pub pressed: Option<usize>,
}

pub fn menu_list_height(item_count: usize, has_empty: bool, max_visible: usize) -> usize {
    let visible = item_count.min(max_visible);
    let empty = usize::from(item_count == 0 && has_empty);
    visible + empty + 2
}

pub fn move_menu_selection(
    menu: &mut MenuListState,
    delta: isize,
    count: usize,
    wrap: bool,
    max_visible: usize,
) {
    if count == 0 {
        menu.cursor = 0;
        menu.scroll_top = 0;
        return;
    }
    let next = menu.cursor as isize + delta;
    menu.cursor = if wrap {
        next.rem_euclid(count as isize) as usize
    } else {
        next.clamp(0, count as isize - 1) as usize
    };
    menu.scroll_top = keep_visible(menu.scroll_top, menu.cursor, count, max_visible);
}

pub fn keep_visible(
    scroll_top: usize,
    cursor: usize,
    item_count: usize,
    max_visible: usize,
) -> usize {
    let visible = item_count.min(max_visible);
    let max_top = item_count.saturating_sub(visible);
    let mut top = scroll_top.min(max_top);
    if cursor < top {
        top = cursor;
    }
    if visible > 0 && cursor >= top + visible {
        top = cursor - visible + 1;
    }
    top
}

pub fn menu_list_lines<T, L>(
    width: usize,
    items: &[T],
    state: &MenuListState,
    layout: impl Fn(usize, &[T]) -> L,
    row: impl Fn(usize, &T, bool, bool, &L) -> String,
    empty: Option<&str>,
    max_visible: usize,
) -> Vec<String> {
    let window = virtual_window(
        items.len(),
        max_visible,
        keep_visible(state.scroll_top, state.cursor, items.len(), max_visible),
        None,
        0,
    );
    let columns = layout(width, items);
    let mut lines = vec![top_border(
        width,
        (state.cursor + 1).min(items.len()),
        items.len(),
        max_visible,
    )];
    if window.height == 0 {
        if let Some(text) = empty {
            lines.push(empty_line(width, text));
        }
    } else {
        for index in window.start..window.end {
            if let Some(item) = items.get(index) {
                lines.push(row(
                    width,
                    item,
                    index == state.cursor,
                    state.hover == Some(index) && index != state.cursor,
                    &columns,
                ));
            }
        }
    }
    lines.push(format!("{BORDER}{}{RESET}", "─".repeat(width)));
    lines
}

fn top_border(width: usize, position: usize, count: usize, max_visible: usize) -> String {
    let label = if count > max_visible {
        format!(" {position}/{count} ")
    } else {
        format!(" {count} ")
    };
    let label_width = display_width(&label);
    let tail = 4.min(width.saturating_sub(label_width));
    let left = width.saturating_sub(label_width + tail);
    format!(
        "{BORDER}{}{TEXT_SUBTLE}{label}{BORDER}{}{RESET}",
        "─".repeat(left),
        "─".repeat(tail)
    )
}

fn empty_line(width: usize, text: &str) -> String {
    let visible = fit_to_width(&format!("  {text}"), width);
    let padding = " ".repeat(width.saturating_sub(display_width(&visible)));
    format!("{SURFACE}{TEXT_SUBTLE}{visible}{padding}{RESET}")
}

pub fn pad_end(text: &str, width: usize) -> String {
    let visible = fit_to_width(text, width);
    format!(
        "{visible}{}",
        " ".repeat(width.saturating_sub(display_width(&visible)))
    )
}

pub fn pad_start(text: &str, width: usize) -> String {
    let visible = fit_to_width(text, width);
    format!(
        "{}{visible}",
        " ".repeat(width.saturating_sub(display_width(&visible)))
    )
}
