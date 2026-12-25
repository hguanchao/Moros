//! 强类型元素树与属性，对应 `kit/element.ts`、`kit/components.ts` 与 `normalize.ts`。

use crate::kit::input::DEFAULT_MAX_LINES;
use crate::kit::list::ListItem;
use crate::kit::page::PageProps;
use crate::kit::statusbar::StatusBarProps;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intrinsic {
    Box,
    Text,
    Divider,
    Raw,
    Spacer,
    Scroll,
    List,
    Input,
    Page,
    StatusBar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Row,
    Column,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Padding {
    pub x: usize,
    pub y: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Props {
    pub direction: Direction,
    pub width: Option<usize>,
    pub height: Option<usize>,
    pub padding: Padding,
    pub margin: usize,
    pub gap: usize,
    pub border: bool,
    pub flex_grow: Option<usize>,
    pub text: Option<String>,
    pub color: Option<String>,
    pub align: TextAlign,
    pub char: Option<String>,
    pub lines: Vec<String>,
    pub scroll_top: Option<usize>,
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
}

impl Default for Props {
    fn default() -> Self {
        Self {
            direction: Direction::Column,
            width: None,
            height: None,
            padding: Padding::default(),
            margin: 0,
            gap: 0,
            border: false,
            flex_grow: None,
            text: None,
            color: None,
            align: TextAlign::Left,
            char: None,
            lines: Vec::new(),
            scroll_top: None,
            items: Vec::new(),
            cursor: 0,
            visible: None,
            empty: None,
            count_label: None,
            value: String::new(),
            focused: false,
            command_length: 0,
            max_lines: Some(DEFAULT_MAX_LINES),
            page: PageProps::default(),
            status: StatusBarProps::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: Intrinsic,
    pub props: Props,
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(kind: Intrinsic, props: Props, children: Vec<Node>) -> Self {
        Self {
            kind,
            props,
            children,
        }
    }

    pub fn box_(props: Props, children: Vec<Node>) -> Self {
        Self::new(Intrinsic::Box, props, children)
    }

    pub fn text(text: impl Into<String>, color: Option<&str>) -> Self {
        let props = Props {
            text: Some(text.into()),
            color: color.map(str::to_owned),
            ..Props::default()
        };
        Self::new(Intrinsic::Text, props, Vec::new())
    }

    pub fn text_align(text: impl Into<String>, color: Option<&str>, align: TextAlign) -> Self {
        let mut node = Self::text(text, color);
        node.props.align = align;
        node
    }

    pub fn raw(lines: Vec<String>) -> Self {
        let props = Props {
            lines,
            ..Props::default()
        };
        Self::new(Intrinsic::Raw, props, Vec::new())
    }

    pub fn spacer(flex_grow: usize) -> Self {
        let props = Props {
            flex_grow: Some(flex_grow),
            ..Props::default()
        };
        Self::new(Intrinsic::Spacer, props, Vec::new())
    }

    pub fn divider(color: Option<&str>) -> Self {
        let props = Props {
            color: color.map(str::to_owned),
            ..Props::default()
        };
        Self::new(Intrinsic::Divider, props, Vec::new())
    }

    pub fn input(
        value: impl Into<String>,
        cursor: usize,
        focused: bool,
        command_length: usize,
    ) -> Self {
        let props = Props {
            value: value.into(),
            cursor,
            focused,
            command_length,
            ..Props::default()
        };
        Self::new(Intrinsic::Input, props, Vec::new())
    }

    pub fn statusbar(props: StatusBarProps) -> Self {
        let p = Props {
            status: props,
            ..Props::default()
        };
        Self::new(Intrinsic::StatusBar, p, Vec::new())
    }

    pub fn page(props: PageProps) -> Self {
        let p = Props {
            page: props,
            ..Props::default()
        };
        Self::new(Intrinsic::Page, p, Vec::new())
    }

    pub fn scroll(lines: Vec<String>, scroll_top: usize, flex_grow: Option<usize>) -> Self {
        let p = Props {
            lines,
            scroll_top: Some(scroll_top),
            flex_grow,
            ..Props::default()
        };
        Self::new(Intrinsic::Scroll, p, Vec::new())
    }

    pub fn text_of(&self) -> String {
        if let Some(text) = &self.props.text {
            return text.clone();
        }
        self.children
            .iter()
            .map(|child| child.props.text.clone().unwrap_or_default())
            .collect::<Vec<_>>()
            .concat()
    }
}

pub fn render_to_lines(root: &Node, width: usize, height: usize) -> Vec<String> {
    let tree = crate::kit::layout::layout(
        root,
        crate::kit::layout::Rect {
            x: 0,
            y: 0,
            width,
            height,
        },
    );
    crate::kit::paint::paint(&tree)
}
