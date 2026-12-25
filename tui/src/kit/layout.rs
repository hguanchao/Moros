//! 两遍布局引擎，逐行对应 `kit/layout.ts`。

use crate::kit::element::{Direction, Intrinsic, Node, Padding, Props, TextAlign};
use crate::kit::input::{input_height, input_lines};
use crate::kit::list::{ListItem, ListView, list_height, list_lines};
use crate::kit::page::{PageProps, page_height, page_lines};
use crate::kit::statusbar::{StatusBarProps, status_bar_line};
use crate::term::text::{display_width, wrap_text};
use crate::term::theme::BORDER;

pub const UNBOUNDED: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: usize,
    pub height: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    Box,
    Text,
    Raw,
    Divider,
    Empty,
    Scroll,
    List,
    Input,
    Page,
    StatusBar,
}

#[derive(Debug, Clone)]
pub struct LayoutNode {
    pub kind: LayoutKind,
    pub rect: Rect,
    pub direction: Direction,
    pub gap: usize,
    pub border: bool,
    pub padding: Padding,
    pub margin: usize,
    pub lines: Vec<String>,
    pub color: Option<String>,
    pub align: TextAlign,
    pub char: String,
    pub scroll_top: usize,
    pub items: Vec<ListItem>,
    pub cursor: usize,
    pub visible: Option<usize>,
    pub empty: Option<String>,
    pub count_label: Option<String>,
    pub value: String,
    pub focused: bool,
    pub command_length: usize,
    pub max_lines: Option<usize>,
    pub page: PageProps,
    pub status: StatusBarProps,
    pub children: Vec<LayoutNode>,
}

impl LayoutNode {
    fn leaf(kind: LayoutKind, rect: Rect) -> Self {
        Self {
            kind,
            rect,
            direction: Direction::Column,
            gap: 0,
            border: false,
            padding: Padding::default(),
            margin: 0,
            lines: Vec::new(),
            color: None,
            align: TextAlign::Left,
            char: "─".to_owned(),
            scroll_top: 0,
            items: Vec::new(),
            cursor: 0,
            visible: None,
            empty: None,
            count_label: None,
            value: String::new(),
            focused: false,
            command_length: 0,
            max_lines: None,
            page: PageProps::default(),
            status: StatusBarProps::default(),
            children: Vec::new(),
        }
    }
}

fn insets(props: &Props) -> (usize, usize, usize) {
    let border = if props.border { 1 } else { 0 };
    let x = props.padding.x + border + props.margin;
    let y = props.padding.y + border + props.margin;
    (x, y, props.margin)
}

pub fn visible_width(line: &str) -> usize {
    display_width(line)
}

pub fn measure(node: &Node, max_width: usize) -> Size {
    let limit = max_width;
    match node.kind {
        Intrinsic::Text => {
            let text = node.text_of();
            let lines = if limit == 0 {
                vec![String::new()]
            } else {
                wrap_text(&text, limit)
            };
            let widest = lines
                .iter()
                .map(|line| display_width(line))
                .max()
                .unwrap_or(0);
            Size {
                width: widest.min(limit),
                height: lines.len(),
            }
        }
        Intrinsic::Raw | Intrinsic::Scroll => {
            let widest = node
                .props
                .lines
                .iter()
                .map(|line| visible_width(line))
                .max()
                .unwrap_or(0);
            Size {
                width: widest.min(limit),
                height: node.props.lines.len(),
            }
        }
        Intrinsic::Divider | Intrinsic::StatusBar => Size {
            width: limit,
            height: 1,
        },
        Intrinsic::Spacer => Size {
            width: 0,
            height: 0,
        },
        Intrinsic::List => Size {
            width: limit,
            height: list_height(
                node.props.items.len(),
                node.props.visible,
                node.props.empty.is_some(),
            ),
        },
        Intrinsic::Input => Size {
            width: limit,
            height: input_height(&node.props.value, limit, node.props.max_lines),
        },
        Intrinsic::Page => Size {
            width: limit,
            height: page_height(&node.props.page, limit),
        },
        Intrinsic::Box => measure_box(node, limit),
    }
}

fn measure_box(node: &Node, max_width: usize) -> Size {
    let (x, y, margin) = insets(&node.props);
    let inner_max = max_width.saturating_sub(2 * x);
    let gap = node.props.gap;
    let children: Vec<Size> = node
        .children
        .iter()
        .map(|child| measure(child, inner_max))
        .collect();
    let direction = node.props.direction;
    let inner_width = match direction {
        Direction::Row => {
            children.iter().map(|s| s.width).sum::<usize>() + gap * children.len().saturating_sub(1)
        }
        Direction::Column => children.iter().map(|s| s.width).max().unwrap_or(0),
    };
    let inner_height = match direction {
        Direction::Row => children.iter().map(|s| s.height).max().unwrap_or(0),
        Direction::Column => {
            children.iter().map(|s| s.height).sum::<usize>()
                + gap * children.len().saturating_sub(1)
        }
    };
    let width = node.props.width.unwrap_or(inner_width + 2 * x);
    let height = node.props.height.unwrap_or(inner_height + 2 * y);
    Size {
        width: max_width.min(width + 2 * margin),
        height: height + 2 * margin,
    }
}

pub fn layout(node: &Node, rect: Rect) -> LayoutNode {
    match node.kind {
        Intrinsic::Text => {
            let width = rect.width;
            let text = node.text_of();
            let lines = if width == 0 {
                vec![String::new()]
            } else {
                wrap_text(&text, width)
            };
            let mut out = LayoutNode::leaf(LayoutKind::Text, rect);
            out.lines = lines;
            out.color = node.props.color.clone();
            out.align = node.props.align;
            out
        }
        Intrinsic::Raw => {
            let mut out = LayoutNode::leaf(LayoutKind::Raw, rect);
            out.lines = node.props.lines.clone();
            out
        }
        Intrinsic::Divider => {
            let mut out = LayoutNode::leaf(LayoutKind::Divider, rect);
            out.char = node.props.char.clone().unwrap_or_else(|| "─".to_owned());
            out.color = node.props.color.clone();
            out
        }
        Intrinsic::Spacer => LayoutNode::leaf(LayoutKind::Empty, rect),
        Intrinsic::Scroll => {
            let mut out = LayoutNode::leaf(LayoutKind::Scroll, rect);
            out.lines = node.props.lines.clone();
            out.scroll_top = node.props.scroll_top.unwrap_or(0);
            out
        }
        Intrinsic::List => {
            let mut out = LayoutNode::leaf(LayoutKind::List, rect);
            out.items = node.props.items.clone();
            out.cursor = node.props.cursor;
            out.scroll_top = node.props.scroll_top.unwrap_or(0);
            out.visible = node.props.visible;
            out.empty = node.props.empty.clone();
            out.count_label = node.props.count_label.clone();
            out
        }
        Intrinsic::Input => {
            let mut out = LayoutNode::leaf(LayoutKind::Input, rect);
            out.value = node.props.value.clone();
            out.cursor = node.props.cursor;
            out.focused = node.props.focused;
            out.command_length = node.props.command_length;
            out.max_lines = node.props.max_lines;
            out
        }
        Intrinsic::Page => {
            let mut out = LayoutNode::leaf(LayoutKind::Page, rect);
            out.page = node.props.page.clone();
            out
        }
        Intrinsic::StatusBar => {
            let mut out = LayoutNode::leaf(LayoutKind::StatusBar, rect);
            out.status = node.props.status.clone();
            out
        }
        Intrinsic::Box => box_at(node, rect),
    }
}

fn box_at(node: &Node, rect: Rect) -> LayoutNode {
    let (inset_x, inset_y, margin) = insets(&node.props);
    let border = node.props.border;
    let padding = node.props.padding;
    let direction = node.props.direction;
    let gap = node.props.gap;
    let content = Rect {
        x: rect.x + inset_x,
        y: rect.y + inset_y,
        width: rect.width.saturating_sub(2 * inset_x),
        height: rect.height.saturating_sub(2 * inset_y),
    };
    let children = &node.children;
    let natural: Vec<Size> = children
        .iter()
        .map(|child| measure(child, content.width))
        .collect();
    let available = match direction {
        Direction::Row => content.width,
        Direction::Column => content.height,
    };
    let gaps = gap * children.len().saturating_sub(1);
    let used: usize = natural
        .iter()
        .map(|size| match direction {
            Direction::Row => size.width,
            Direction::Column => size.height,
        })
        .sum::<usize>()
        + gaps;
    let free = available.saturating_sub(used);
    let flex_of = |index: usize| -> usize {
        let child = &children[index];
        child
            .props
            .flex_grow
            .unwrap_or(if child.kind == Intrinsic::Spacer {
                1
            } else {
                0
            })
    };
    let flex_total: usize = (0..children.len()).map(flex_of).sum();
    let mut sizes: Vec<usize> = natural
        .iter()
        .map(|size| match direction {
            Direction::Row => size.width,
            Direction::Column => size.height,
        })
        .collect();

    if free > 0 && flex_total > 0 {
        let mut assigned = 0usize;
        for (index, size) in sizes.iter_mut().enumerate() {
            let flex = flex_of(index);
            if flex == 0 {
                continue;
            }
            let extra = (free * flex) / flex_total;
            *size += extra;
            assigned += extra;
        }
        let remainder = free.saturating_sub(assigned);
        if remainder > 0 {
            for index in (0..children.len()).rev() {
                if flex_of(index) > 0 {
                    sizes[index] += remainder;
                    break;
                }
            }
        }
    }

    let mut placed = Vec::with_capacity(children.len());
    let mut cursor = if direction == Direction::Row {
        content.x
    } else {
        content.y
    };
    for (index, child) in children.iter().enumerate() {
        let size = sizes[index];
        let child_rect = match direction {
            Direction::Row => Rect {
                x: cursor,
                y: content.y,
                width: size,
                height: content.height,
            },
            Direction::Column => Rect {
                x: content.x,
                y: cursor,
                width: content.width,
                height: size,
            },
        };
        placed.push(layout(child, child_rect));
        cursor += size + gap;
    }

    LayoutNode {
        kind: LayoutKind::Box,
        rect,
        direction,
        gap,
        border,
        padding,
        margin,
        children: placed,
        ..LayoutNode::leaf(LayoutKind::Box, rect)
    }
}

// 供 paint 模块复用，避免重复 import
pub(crate) fn render_leaf_lines(node: &LayoutNode) -> Vec<String> {
    match node.kind {
        LayoutKind::List => {
            let view = ListView {
                items: &node.items,
                cursor: node.cursor,
                scroll_top: Some(node.scroll_top),
                visible: node.visible,
                empty: node.empty.as_deref(),
                count_label: node.count_label.as_deref(),
            };
            list_lines(&view, node.rect.width)
        }
        LayoutKind::Input => input_lines(
            &node.value,
            node.cursor,
            node.focused,
            node.command_length,
            node.max_lines,
            node.rect.width,
            None,
        ),
        LayoutKind::Page => page_lines(&node.page, node.rect.width, node.rect.height),
        LayoutKind::StatusBar => vec![status_bar_line(&node.status, node.rect.width)],
        _ => Vec::new(),
    }
}

pub(crate) fn _border_color_ref() -> &'static str {
    BORDER
}
