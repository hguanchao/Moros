//! 列表面板，对应 `kit/list.ts`。

use crate::term::text::{display_width, truncate_to_width};
use crate::term::theme::{
    ACCENT, BORDER, HOVER_BG, RESET, SELECTED_TEXT, TEXT_DISABLED, TEXT_PRIMARY, TEXT_SECONDARY,
    TEXT_SUBTLE,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListItem {
    pub name: String,
    pub description: Option<String>,
    pub selected: Option<bool>,
    pub hovered: bool,
    pub disabled: bool,
}

const PREFIX_WIDTH: usize = 3;
const NAME_MAX: usize = 14;
const MIN_DESCRIPTION: usize = 8;
const TAIL_DASHES: usize = 4;

pub fn list_height(item_count: usize, visible: Option<usize>, has_empty: bool) -> usize {
    if item_count == 0 {
        return if has_empty { 3 } else { 2 };
    }
    item_count.min(visible.unwrap_or(item_count).max(1)) + 2
}

pub struct ListView<'a> {
    pub items: &'a [ListItem],
    pub cursor: usize,
    pub scroll_top: Option<usize>,
    pub visible: Option<usize>,
    pub empty: Option<&'a str>,
    pub count_label: Option<&'a str>,
}

pub fn list_lines(node: &ListView<'_>, width: usize) -> Vec<String> {
    let label = node
        .count_label
        .map(str::to_owned)
        .unwrap_or_else(|| count_label_of(node));
    let rule = top_rule(width, &label);
    let bottom = format!("{BORDER}{}{RESET}", "─".repeat(width));

    if node.items.is_empty() {
        return match node.empty {
            Some(text) => vec![rule, empty_line(text, width), bottom],
            None => vec![rule, bottom],
        };
    }

    let visible = node
        .items
        .len()
        .min(node.visible.unwrap_or(node.items.len()).max(1));
    let top = keep_visible(
        node.scroll_top.unwrap_or(0),
        node.cursor,
        node.items.len(),
        visible,
    );
    let mut rows = Vec::new();
    for offset in 0..visible {
        let index = top + offset;
        let Some(item) = node.items.get(index) else {
            break;
        };
        rows.push(row_of(item, index == node.cursor, width));
    }
    let mut out = Vec::with_capacity(rows.len() + 2);
    out.push(rule);
    out.extend(rows);
    out.push(bottom);
    out
}

fn count_label_of(node: &ListView<'_>) -> String {
    let total = node.items.len();
    let visible = node.visible.unwrap_or(total);
    if total == 0 {
        return "0".to_owned();
    }
    if total > visible {
        format!("{}/{}", node.cursor.saturating_add(1).min(total), total)
    } else {
        total.to_string()
    }
}

fn top_rule(width: usize, label: &str) -> String {
    let text = format!(" {label} ");
    let text_width = display_width(&text);
    if width <= text_width + 1 {
        return format!("{BORDER}{}{RESET}", "─".repeat(width));
    }
    let tail = TAIL_DASHES.min(width.saturating_sub(text_width));
    let left = width.saturating_sub(text_width + tail);
    format!(
        "{BORDER}{}{RESET}{TEXT_SUBTLE}{text}{RESET}{BORDER}{}{RESET}",
        "─".repeat(left),
        "─".repeat(tail)
    )
}

fn row_of(item: &ListItem, cursor: bool, width: usize) -> String {
    let selected = item.selected.unwrap_or(cursor);
    let marker_color = if item.disabled {
        TEXT_DISABLED
    } else if selected {
        ACCENT
    } else {
        TEXT_PRIMARY
    };
    let name_color = if item.disabled {
        TEXT_DISABLED
    } else if selected {
        SELECTED_TEXT
    } else {
        TEXT_PRIMARY
    };
    let description_color = if item.disabled {
        TEXT_DISABLED
    } else {
        TEXT_SECONDARY
    };

    let description = item.description.as_deref().unwrap_or("");
    let name_room =
        width.saturating_sub(PREFIX_WIDTH + if !description.is_empty() { 2 } else { 0 });
    let name = truncate_to_width(&item.name, NAME_MAX.min(name_room));
    let room = width.saturating_sub(
        PREFIX_WIDTH + display_width(&name) + if !description.is_empty() { 2 } else { 0 },
    );
    let shown_description = if !description.is_empty() && room >= MIN_DESCRIPTION {
        truncate_to_width(description, room)
    } else {
        String::new()
    };

    let marker = if selected {
        format!(" {marker_color}›{RESET} ")
    } else {
        "   ".to_owned()
    };
    let body = if shown_description.is_empty() {
        format!("{name_color}{name}{RESET}")
    } else {
        format!("{name_color}{name}{RESET}  {description_color}{shown_description}{RESET}")
    };
    let used = PREFIX_WIDTH
        + display_width(&name)
        + if shown_description.is_empty() {
            0
        } else {
            2 + display_width(&shown_description)
        };
    let line = format!("{marker}{body}{}", " ".repeat(width.saturating_sub(used)));
    if item.hovered {
        format!("{HOVER_BG}{line}{RESET}")
    } else {
        line
    }
}

fn empty_line(text: &str, width: usize) -> String {
    let body = truncate_to_width(&format!("  {text}"), width);
    format!(
        "{TEXT_SUBTLE}{body}{RESET}{}",
        " ".repeat(width.saturating_sub(display_width(&body)))
    )
}

fn keep_visible(scroll_top: usize, cursor: usize, item_count: usize, visible: usize) -> usize {
    let shown = item_count.min(visible);
    let max_top = item_count.saturating_sub(shown);
    let top = scroll_top.min(max_top);
    if cursor < top {
        return cursor;
    }
    if cursor >= top + shown && shown > 0 {
        return cursor - shown + 1;
    }
    top
}
