//! 滚动条几何与那一列的绘制，对应 `kit/scroll.ts`。

use crate::term::theme::{RESET, SCROLLBAR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarThumb {
    pub height: usize,
    pub max_top: usize,
}

pub fn scrollbar_thumb(height: usize, total: usize) -> ScrollbarThumb {
    if total <= height {
        return ScrollbarThumb { height, max_top: 0 };
    }
    let size = height
        .min(height.saturating_mul(height) / total.max(1).max(1))
        .max(1);
    ScrollbarThumb {
        height: size,
        max_top: height.saturating_sub(size),
    }
}

pub fn scrollbar_column(height: usize, total: usize, top: usize) -> Vec<String> {
    if total <= height {
        return vec![" ".to_owned(); height];
    }
    let thumb = scrollbar_thumb(height, total);
    let max_scroll = (total - height).max(1);
    let ratio = top.min(max_scroll) as f64 / max_scroll as f64;
    let thumb_top = (ratio * thumb.max_top as f64).round() as usize;
    (0..height)
        .map(|row| {
            if row >= thumb_top && row < thumb_top + thumb.height {
                format!("{SCROLLBAR}█{RESET}")
            } else {
                format!("{SCROLLBAR} {RESET}")
            }
        })
        .collect()
}

pub fn scroll_top_for_row(row: usize, height: usize, max_scroll: usize) -> usize {
    if max_scroll == 0 || height <= 1 {
        return 0;
    }
    let thumb = scrollbar_thumb(height, max_scroll + height);
    if thumb.max_top == 0 {
        return 0;
    }
    let top = row.saturating_sub(1 + thumb.height / 2).min(thumb.max_top);
    ((top as f64 / thumb.max_top as f64) * max_scroll as f64).round() as usize
}
