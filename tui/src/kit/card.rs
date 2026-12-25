//! 任务卡组件，对应 `kit/card.ts`。

use crate::kit::sweep::{AnimationFrame, swept};
use crate::term::text::{display_width, fit_to_width, sanitize_for_display, truncate_to_width};
use crate::term::theme::{
    ACCENT, ACCENT_DIM, ACCENT_RGB, ERROR, RESET, TEXT_SECONDARY, TEXT_SUBTLE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardItemStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardItem {
    pub label: String,
    pub text: String,
    pub status: CardItemStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardProps {
    pub label: String,
    pub counts: String,
    pub elapsed: Option<String>,
    pub items: Vec<CardItem>,
    pub collapsed: bool,
    pub running: bool,
}

const INDENT: &str = "  ";
const MARKER: &str = "›";
const ITEM_INDENT: &str = "    ";
const BOLD: &str = "\x1b[1m";
const RUNNING_NAME_WIDTH: usize = 30;

pub fn card_finished(items: &[CardItem]) -> bool {
    !items.is_empty()
        && items.iter().all(|item| {
            matches!(
                item.status,
                CardItemStatus::Completed | CardItemStatus::Failed
            )
        })
}

pub fn card_header_line(props: &CardProps, width: usize, frame: Option<&AnimationFrame>) -> String {
    let label = format!("{INDENT}{MARKER} {}", props.label);
    let counts = &props.counts;
    let running_item = props
        .items
        .iter()
        .find(|item| item.status == CardItemStatus::InProgress);
    let is_running = props.running && running_item.is_some();
    let elapsed = if is_running {
        props
            .elapsed
            .as_deref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let base_text = if counts.is_empty() {
        String::new()
    } else {
        format!("  {counts}{elapsed}")
    };
    let available = width.saturating_sub(display_width(&label));
    let base = truncate_to_width(&base_text, available);

    let mut name_part = String::new();
    let mut name_width = 0usize;
    if props.collapsed
        && is_running
        && let (Some(running_item), Some(frame)) = (running_item, frame)
    {
        let spinner_prefix_width = display_width(&format!("  {} ", frame.spinner));
        let budget = available.saturating_sub(display_width(&base) + spinner_prefix_width);
        if budget >= 2 {
            let name = fit_to_width(
                &sanitize_for_display(&running_item.text),
                RUNNING_NAME_WIDTH.min(budget),
            );
            name_width = display_width(&name);
            name_part = format!(
                "  {ACCENT}{BOLD}{} {}",
                frame.spinner,
                swept(&name, frame.sweep_phase, ACCENT_DIM, ACCENT_RGB, 6.0)
            );
        }
    }

    let spinner_w = frame.map(|f| display_width(&f.spinner)).unwrap_or(1);
    let used = display_width(&label)
        + display_width(&base)
        + if name_width == 0 {
            0
        } else {
            2 + spinner_w + 1 + name_width
        };
    let padding = " ".repeat(width.saturating_sub(used));
    format!("{ACCENT}{label}{RESET}{TEXT_SECONDARY}{base}{RESET}{name_part}{padding}")
}

pub fn card_item_line(item: &CardItem, width: usize, frame: Option<&AnimationFrame>) -> String {
    let budget =
        width.saturating_sub(display_width(ITEM_INDENT) + 2 + display_width(&item.label) + 2);
    let summary = truncate_to_width(&sanitize_for_display(&item.text), budget);
    match item.status {
        CardItemStatus::Completed => format!(
            "{ITEM_INDENT}{ACCENT}● {RESET}{ACCENT}{BOLD}{}{RESET}  {TEXT_SECONDARY}{summary}{RESET}",
            item.label
        ),
        CardItemStatus::Failed => format!("{ITEM_INDENT}{ERROR}× {}  {summary}{RESET}", item.label),
        CardItemStatus::Pending => format!(
            "{ITEM_INDENT}{TEXT_SECONDARY}○ {RESET}{ACCENT}{BOLD}{}{RESET}  {TEXT_SECONDARY}{summary}{RESET}",
            item.label
        ),
        CardItemStatus::InProgress => match frame {
            Some(frame) => {
                let visible = format!("{} {}  {summary}", frame.spinner, item.label);
                format!(
                    "{ITEM_INDENT}{ACCENT}{BOLD}{}",
                    swept(&visible, frame.sweep_phase, ACCENT_DIM, ACCENT_RGB, 6.0)
                )
            }
            None => format!(
                "{ITEM_INDENT}{ACCENT}{BOLD}◐ {}  {summary}{RESET}",
                item.label
            ),
        },
    }
}

pub fn card_lines(props: &CardProps, width: usize) -> Vec<String> {
    let head = card_header_line(props, width, None);
    if props.collapsed {
        return vec![head];
    }
    let mut out = vec![head];
    for item in &props.items {
        out.push(card_item_line(item, width, None));
    }
    out
}

pub fn card_panel_lines(
    props: &CardProps,
    width: usize,
    frame: &AnimationFrame,
    max_items: usize,
    more: impl Fn(usize) -> String,
) -> Vec<String> {
    if props.items.is_empty() || card_finished(&props.items) {
        return Vec::new();
    }
    let head = card_header_line(props, width, Some(frame));
    if props.collapsed {
        return vec![head];
    }
    let item_frame = if props.running { Some(frame) } else { None };
    let visible: Vec<&CardItem> = props.items.iter().take(max_items).collect();
    let mut lines = vec![head];
    for item in &visible {
        lines.push(card_item_line(item, width, item_frame));
    }
    let hidden = props.items.len() - visible.len();
    if hidden > 0 {
        lines.push(format!("{ITEM_INDENT}{TEXT_SUBTLE}{}{RESET}", more(hidden)));
    }
    lines
}
