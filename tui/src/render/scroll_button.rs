//! 对话流底部居中的置底胶囊按钮，对应 `app/widget/scroll-button.ts`。

use crate::kit::button::button_text;
use crate::term::screen::{OverlayPlacement, overlay_hit, place_bottom_center};
use crate::term::text::display_width;

pub const LABEL: &str = "  ▼  ";
pub const HIT_SLOP: usize = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollButtonPlacement {
    pub placement: OverlayPlacement,
    pub text: String,
}

pub fn scroll_button_placement(
    width: usize,
    height: usize,
    highlighted: bool,
) -> Option<ScrollButtonPlacement> {
    let placed = place_bottom_center(width, height, display_width(LABEL), HIT_SLOP)?;
    Some(ScrollButtonPlacement {
        placement: placed,
        text: button_text(LABEL, highlighted, false),
    })
}

pub fn scroll_button_hit(placement: &OverlayPlacement, row: usize, column: usize) -> bool {
    overlay_hit(placement, row, column)
}
