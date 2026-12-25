//! 虚拟列表可见窗口，对应 `kit/virtual.ts`。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualWindow {
    pub start: usize,
    pub end: usize,
    pub height: usize,
    pub before: usize,
    pub after: usize,
}

pub fn virtual_window(
    total: usize,
    height: usize,
    scroll_top: usize,
    cursor: Option<usize>,
    overscan: usize,
) -> VirtualWindow {
    let height = total.min(height);
    let max_top = total.saturating_sub(height);
    let mut top = scroll_top.min(max_top);
    if let Some(cursor) = cursor {
        let at = if total == 0 { 0 } else { cursor.min(total - 1) };
        if at < top {
            top = at;
        }
        if at >= top + height && height > 0 {
            top = at - height + 1;
        }
        top = top.min(max_top);
    }
    let start = top.saturating_sub(overscan);
    let end = (top + height + overscan).min(total);
    VirtualWindow {
        start,
        end,
        height: end.saturating_sub(start),
        before: start,
        after: total.saturating_sub(end),
    }
}
