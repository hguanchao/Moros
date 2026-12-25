//! 布局树绘制，逐行对应 `kit/paint.ts`。

use crate::kit::fit::{clip, fit, fit_line};
use crate::kit::layout::{LayoutKind, LayoutNode, Rect, render_leaf_lines};
use crate::term::text::display_width;
use crate::term::theme::{BORDER, RESET};

pub fn paint(node: &LayoutNode) -> Vec<String> {
    match node.kind {
        LayoutKind::Empty => blanks(node.rect.height, node.rect.width),
        LayoutKind::Text => paint_text(node),
        LayoutKind::Raw => paint_raw(node),
        LayoutKind::Divider => paint_divider(node),
        LayoutKind::Scroll => paint_scroll(node),
        LayoutKind::List | LayoutKind::Input | LayoutKind::Page | LayoutKind::StatusBar => {
            fit(&render_leaf_lines(node), node.rect.width, node.rect.height)
        }
        LayoutKind::Box => paint_box(node),
    }
}

fn paint_text(node: &LayoutNode) -> Vec<String> {
    let width = node.rect.width;
    let mut rows = Vec::with_capacity(node.rect.height);
    for row in 0..node.rect.height {
        let line = node.lines.get(row).cloned().unwrap_or_default();
        let visible = width.min(display_width(&line));
        let left = match node.align {
            crate::kit::element::TextAlign::Right => width.saturating_sub(visible),
            crate::kit::element::TextAlign::Center => width.saturating_sub(visible) / 2,
            crate::kit::element::TextAlign::Left => 0,
        };
        let right = width.saturating_sub(visible + left);
        let body = match &node.color {
            Some(color) => format!("{color}{line}{RESET}"),
            None => line,
        };
        rows.push(format!("{}{body}{}", " ".repeat(left), " ".repeat(right)));
    }
    rows
}

fn paint_raw(node: &LayoutNode) -> Vec<String> {
    let width = node.rect.width;
    let mut rows: Vec<String> = node.lines.iter().map(|line| clip(line, width)).collect();
    let blank = " ".repeat(width);
    while rows.len() < node.rect.height {
        rows.push(blank.clone());
    }
    rows.truncate(node.rect.height);
    rows
}

fn paint_scroll(node: &LayoutNode) -> Vec<String> {
    let width = node.rect.width;
    let start = node.scroll_top.min(node.lines.len());
    let end = (start + node.rect.height).min(node.lines.len());
    let mut rows: Vec<String> = node.lines[start..end]
        .iter()
        .map(|line| clip(line, width))
        .collect();
    let blank = " ".repeat(width);
    while rows.len() < node.rect.height {
        rows.push(blank.clone());
    }
    rows
}

fn paint_divider(node: &LayoutNode) -> Vec<String> {
    let width = node.rect.width;
    let ch = if node.char.is_empty() {
        "─"
    } else {
        &node.char
    };
    let line = ch.repeat(width);
    let body = match &node.color {
        Some(color) => format!("{color}{line}{RESET}"),
        None => line,
    };
    let mut rows = vec![body];
    let blank = " ".repeat(width);
    while rows.len() < node.rect.height {
        rows.push(blank.clone());
    }
    rows.truncate(node.rect.height);
    rows
}

fn paint_box(node: &LayoutNode) -> Vec<String> {
    let padding = node.padding;
    let border = node.border;
    let margin = node.margin;
    let edge = margin + usize::from(border);
    let content_width = node.rect.width.saturating_sub(2 * edge + 2 * padding.x);
    let content_height = node.rect.height.saturating_sub(2 * edge + 2 * padding.y);
    let content = Rect {
        x: node.rect.x + edge + padding.x,
        y: node.rect.y + edge + padding.y,
        width: content_width,
        height: content_height,
    };

    let mut lines = compose_children(node, content);
    lines = lines
        .into_iter()
        .map(|line| format!("{}{line}{}", " ".repeat(padding.x), " ".repeat(padding.x)))
        .collect();
    let mut width = content_width + 2 * padding.x;
    let mut combined = blanks(padding.y, width);
    combined.extend(lines);
    combined.extend(blanks(padding.y, width));
    lines = combined;

    if border {
        let mut framed = Vec::with_capacity(lines.len() + 2);
        framed.push(format!("{BORDER}┌{}┐{RESET}", "─".repeat(width)));
        for line in lines {
            framed.push(format!("{BORDER}│{RESET}{line}{BORDER}│{RESET}"));
        }
        framed.push(format!("{BORDER}└{}┘{RESET}", "─".repeat(width)));
        lines = framed;
        width += 2;
    }

    if margin > 0 {
        lines = lines
            .into_iter()
            .map(|line| format!("{}{line}{}", " ".repeat(margin), " ".repeat(margin)))
            .collect();
        width += 2 * margin;
        let mut combined = blanks(margin, width);
        combined.extend(lines);
        combined.extend(blanks(margin, width));
        lines = combined;
    }

    fit(&lines, node.rect.width, node.rect.height)
}

fn compose_children(node: &LayoutNode, content: Rect) -> Vec<String> {
    let mut painted: Vec<(Rect, Vec<String>)> = node
        .children
        .iter()
        .map(|child| (child.rect, paint(child)))
        .collect();
    painted.sort_by_key(|(rect, _)| (rect.x, rect.y));
    let mut rows = Vec::with_capacity(content.height);

    for row in 0..content.height {
        let absolute_y = content.y + row;
        let mut line = String::new();
        let mut cursor = content.x;
        for (rect, lines) in &painted {
            if absolute_y < rect.y {
                continue;
            }
            let local = absolute_y - rect.y;
            if local >= rect.height {
                continue;
            }
            if rect.x > cursor {
                line.push_str(&" ".repeat(rect.x - cursor));
            }
            match lines.get(local) {
                Some(text) => line.push_str(text),
                None => line.push_str(&" ".repeat(rect.width)),
            }
            cursor = cursor.max(rect.x + rect.width);
        }
        rows.push(fit_line(&line, content.width));
    }
    rows
}

fn blanks(count: usize, width: usize) -> Vec<String> {
    vec![" ".repeat(width); count]
}
