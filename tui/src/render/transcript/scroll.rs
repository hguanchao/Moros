//! 对话流滚动、吸顶提示与滚动条。
//!
//! 吸顶几何对齐 Grok Build `scrollback/sticky.rs`：提示块被滚过后整块固定在顶部，
//! 高度取提示块 Truncated 渲染高度——Moros 提示块固定最多 3 行正文加两行留白，
//! Truncated 与完整高度相同，因此 pinned 期间不收缩（与 Grok 常态提示一致）；
//! 吸顶头底部额外保留 1 行 `HEADER_CONTENT_GAP`，下一条提示在 `next_row <=
//! render_height + HEADER_CONTENT_GAP` 时从顶部把旧提示头逐行顶出，下一条提示
//! 保持 inline 直到自身到顶接管吸顶。

use crate::kit::scroll::{
    scroll_top_for_row, scrollbar_column as kit_scrollbar_column, scrollbar_thumb,
};
use crate::render::transcript::types::{PromptRange, TranscriptView};

pub use crate::kit::scroll::{
    scroll_top_for_row as kit_scroll_top_for_row, scrollbar_thumb as kit_scrollbar_thumb,
};

/// 吸顶头与下方正文之间的间隔行；只在存在 pinned 头时占用，顶出阶段不占用。
const HEADER_CONTENT_GAP: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderedPrompt {
    pub prompt_idx: usize,
    pub render_height: usize,
    /// 仅顶出过渡使用：从提示头顶部裁掉的行数。
    pub clip_top: usize,
}

impl RenderedPrompt {
    pub fn visible_height(&self) -> usize {
        self.render_height.saturating_sub(self.clip_top)
    }

    /// 顶出阶段的淡出透明度，对齐 Grok Build：
    /// `visible_rows / (render_height + 1)`，行数越少越透明。
    pub fn pushed_opacity(&self) -> f32 {
        self.visible_height() as f32 / (self.render_height.saturating_add(1)) as f32
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StickyLayout {
    pub pushed: Option<RenderedPrompt>,
    pub pinned: Option<RenderedPrompt>,
}

impl StickyLayout {
    /// 吸顶区域占用的屏幕行数：pinned 头含底部间隔行，顶出阶段不额外占间隔行。
    pub fn header_rows(&self) -> usize {
        if let Some(pushed) = self.pushed {
            return pushed.visible_height();
        }
        self.pinned
            .map_or(0, |pinned| pinned.visible_height() + HEADER_CONTENT_GAP)
    }
}

/// 计算吸顶布局。`top` 是已按滚动范围 clamp 后的源行顶。
pub fn compute_sticky_layout(
    top: usize,
    viewport_rows: usize,
    prompts: &[PromptRange],
) -> StickyLayout {
    if prompts.is_empty() || top == 0 || viewport_rows == 0 {
        return StickyLayout::default();
    }
    let Some(pinned_idx) = prompts.iter().rposition(|p| p.start < top) else {
        return StickyLayout::default();
    };
    let prompt = &prompts[pinned_idx];
    // Grok 的 pinned 高度取 `full_height - scroll_past` 收敛到 `min_height`
    // （Truncated 渲染高度）。Moros 提示块固定最多 3 行正文 + 上下留白，
    // Truncated 高度等于完整高度，所以滚过后保持整块高度，仅受视口裁剪。
    let render_height = prompt.height.min(viewport_rows);
    if render_height == 0 {
        return StickyLayout::default();
    }

    // 下一条提示逼近时把旧提示头顶出；push 触发点包含 pinned 头的间隔行，
    // 使 pinned -> push 衔接时下一行提示的位置保持连续。下一条提示仍保持
    // inline，直到自己的起点到达视口顶部才接管吸顶。
    if let Some(next) = prompts.get(pinned_idx + 1) {
        let next_row = next.start.saturating_sub(top);
        if next_row <= render_height + HEADER_CONTENT_GAP {
            if next_row == 0 {
                return StickyLayout::default();
            }
            let pushed_visible = next_row - 1;
            if pushed_visible == 0 {
                return StickyLayout::default();
            }
            let pushed_render_height = prompt.height.min(render_height);
            let clip_top = pushed_render_height.saturating_sub(pushed_visible);
            return StickyLayout {
                pushed: Some(RenderedPrompt {
                    prompt_idx: pinned_idx,
                    render_height: pushed_render_height,
                    clip_top,
                }),
                pinned: None,
            };
        }
    }

    StickyLayout {
        pushed: None,
        pinned: Some(RenderedPrompt {
            prompt_idx: pinned_idx,
            render_height,
            clip_top: 0,
        }),
    }
}

/// 视口一行最终展示的内容：正文源行、吸顶/顶出中的提示头展示行，或吸顶头后的间隔行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibleLine {
    Source(usize),
    PromptHeader {
        prompt_idx: usize,
        render_height: usize,
        /// 对应 `render_height` 档位提示块变体的行下标。
        line: usize,
    },
    HeaderGap,
}

impl VisibleLine {
    pub fn source_index(self) -> Option<usize> {
        match self {
            Self::Source(index) => Some(index),
            Self::PromptHeader { .. } | Self::HeaderGap => None,
        }
    }
}

pub fn visible_rows(view: &TranscriptView, rows: usize, top: usize) -> Vec<VisibleLine> {
    if rows == 0 {
        return Vec::new();
    }
    let layout = compute_sticky_layout(top, rows, &view.prompts);
    let mut out: Vec<VisibleLine> = Vec::with_capacity(rows);
    if let Some(pushed) = layout.pushed {
        let visible = pushed.visible_height();
        for offset in 0..visible {
            out.push(VisibleLine::PromptHeader {
                prompt_idx: pushed.prompt_idx,
                render_height: pushed.render_height,
                line: pushed.clip_top + offset,
            });
        }
    } else if let Some(pinned) = layout.pinned {
        let visible = pinned.visible_height();
        for line in 0..visible {
            out.push(VisibleLine::PromptHeader {
                prompt_idx: pinned.prompt_idx,
                render_height: pinned.render_height,
                line,
            });
        }
        out.push(VisibleLine::HeaderGap);
    }
    let header_rows = layout.header_rows().min(rows);
    let content_top = top + header_rows;
    out.extend(
        (0..rows.saturating_sub(header_rows))
            .map(|offset| VisibleLine::Source(content_top + offset)),
    );
    out.truncate(rows);
    out
}

pub fn scrollable_lines(total: usize, last_prompt_start: usize, rows: usize) -> usize {
    total.max(last_prompt_start.saturating_add(rows))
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
    visible_rows(view, rows, top)
        .get(row - 1)
        .and_then(|line| line.source_index())
}

pub fn scroll_state(view: &TranscriptView, rows: usize, requested_top: usize) -> (usize,) {
    let total = view.lines.len();
    let last_prompt_start = view.prompts.last().map(|p| p.start).unwrap_or(0);
    let scroll_lines = scrollable_lines(total, last_prompt_start, rows);
    let max_scroll = scroll_lines.saturating_sub(rows);
    (requested_top.min(max_scroll),)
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
#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::transcript::selection::{SelectionPoint, selection_point};
    use crate::render::transcript::types::{
        EMPTY_LINE_META_STATE, PLAIN_LINE_META, TranscriptView,
    };

    fn prompt(start: usize, height: usize) -> PromptRange {
        PromptRange {
            start,
            height,
            response_start: start + height + 1,
            sticky_variants: Vec::new(),
        }
    }

    fn view_with(total: usize, prompts: Vec<PromptRange>) -> TranscriptView {
        TranscriptView {
            width: 40,
            lines: (0..total).map(|i| format!("line{i}")).collect(),
            line_meta: vec![PLAIN_LINE_META; total],
            line_meta_state: EMPTY_LINE_META_STATE,
            prompts,
            thinking_headers: Vec::new(),
            group_headers: Vec::new(),
            tool_headers: Vec::new(),
            live_lines: std::collections::HashMap::new(),
            todo_headers: Vec::new(),
            plan_headers: Vec::new(),
            spec_headers: Vec::new(),
            subagent_headers: Vec::new(),
            subagent_failure_rows: Vec::new(),
        }
    }

    #[test]
    fn no_prompts_or_top_zero_has_no_header() {
        assert_eq!(compute_sticky_layout(10, 20, &[]), StickyLayout::default());
        let prompts = vec![prompt(0, 5)];
        assert_eq!(
            compute_sticky_layout(0, 20, &prompts),
            StickyLayout::default()
        );
        let tiny = compute_sticky_layout(5, 2, &prompts);
        assert_eq!(
            tiny.pinned,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 2,
                clip_top: 0,
            })
        );
        assert_eq!(tiny.header_rows(), 3);
        assert_eq!(compute_sticky_layout(5, 3, &prompts).header_rows(), 4);
        assert_eq!(compute_sticky_layout(5, 20, &prompts).header_rows(), 6);
    }

    #[test]
    fn sticky_header_keeps_full_height_and_adds_gap() {
        let prompts = vec![prompt(0, 5), prompt(40, 4)];
        for top in 1..=10usize {
            let layout = compute_sticky_layout(top, 20, &prompts);
            assert_eq!(
                layout.pinned,
                Some(RenderedPrompt {
                    prompt_idx: 0,
                    render_height: 5,
                    clip_top: 0,
                }),
                "top={top}"
            );
            assert_eq!(layout.header_rows(), 6, "top={top}");
            assert!(layout.pushed.is_none());
        }
    }

    #[test]
    fn pinned_header_keeps_bottom_line_continuous() {
        let prompts = vec![prompt(0, 5), prompt(40, 4)];
        let view = view_with(80, prompts);
        for top in 1..=10usize {
            let rows = visible_rows(&view, 20, top);
            assert_eq!(rows.len(), 20);
            assert_eq!(
                rows.last().copied(),
                Some(VisibleLine::Source(top + 19)),
                "top={top}"
            );
            for (line, row) in rows[..5].iter().enumerate() {
                assert_eq!(
                    *row,
                    VisibleLine::PromptHeader {
                        prompt_idx: 0,
                        render_height: 5,
                        line,
                    },
                    "top={top}"
                );
            }
            assert_eq!(rows[5], VisibleLine::HeaderGap, "top={top}");
            assert_eq!(rows[6], VisibleLine::Source(top + 6), "top={top}");
        }
    }

    #[test]
    fn small_prompts_stay_full_height_when_pinned() {
        let layout3 = compute_sticky_layout(1, 20, &[prompt(0, 3)]);
        assert_eq!(
            layout3.pinned,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 3,
                clip_top: 0,
            })
        );
        assert_eq!(layout3.header_rows(), 4);
        let layout4 = compute_sticky_layout(1, 20, &[prompt(0, 4)]);
        assert_eq!(
            layout4.pinned,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 4,
                clip_top: 0,
            })
        );
        assert_eq!(layout4.header_rows(), 5);
        let layout4_top2 = compute_sticky_layout(2, 20, &[prompt(0, 4)]);
        assert_eq!(layout4_top2.pinned.map(|p| p.render_height), Some(4));
    }

    #[test]
    fn push_transition_clips_old_header_and_keeps_next_prompt_inline() {
        let prompts = vec![prompt(0, 5), prompt(10, 5)];
        let view = view_with(30, prompts);

        // 间隔行纳入 push 触发点：top=4 时下一条提示在行 6，正好等于 5+gap。
        let layout_gap = compute_sticky_layout(4, 12, &view.prompts);
        assert_eq!(
            layout_gap.pushed,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 5,
                clip_top: 0,
            })
        );
        assert_eq!(layout_gap.header_rows(), 5);
        assert!(layout_gap.pinned.is_none());
        assert_eq!(layout_gap.pushed.unwrap().pushed_opacity(), 5.0 / 6.0);

        let layout = compute_sticky_layout(7, 12, &view.prompts);
        assert_eq!(layout.pinned, None);
        assert_eq!(
            layout.pushed,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 5,
                clip_top: 3,
            })
        );
        assert_eq!(layout.header_rows(), 2);
        let rows = visible_rows(&view, 12, 7);
        assert_eq!(
            &rows[..4],
            &[
                VisibleLine::PromptHeader {
                    prompt_idx: 0,
                    render_height: 5,
                    line: 3,
                },
                VisibleLine::PromptHeader {
                    prompt_idx: 0,
                    render_height: 5,
                    line: 4,
                },
                VisibleLine::Source(9),
                VisibleLine::Source(10),
            ]
        );
        assert_eq!(rows.last().copied(), Some(VisibleLine::Source(18)));
        assert_eq!(line_index_at_row(&view, 12, 7, 1), None);
        assert_eq!(line_index_at_row(&view, 12, 7, 2), None);
        assert_eq!(line_index_at_row(&view, 12, 7, 3), Some(9));
        assert_eq!(line_index_at_row(&view, 12, 7, 4), Some(10));

        let layout_one = compute_sticky_layout(8, 12, &view.prompts);
        assert_eq!(
            layout_one.pushed,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 5,
                clip_top: 4,
            })
        );
        assert_eq!(layout_one.header_rows(), 1);
        assert_eq!(layout_one.pushed.unwrap().pushed_opacity(), 1.0 / 6.0);

        assert_eq!(
            compute_sticky_layout(9, 12, &view.prompts),
            StickyLayout::default()
        );
        assert_eq!(
            compute_sticky_layout(10, 12, &view.prompts),
            StickyLayout::default()
        );
        let next = compute_sticky_layout(11, 12, &view.prompts);
        assert_eq!(
            next.pinned,
            Some(RenderedPrompt {
                prompt_idx: 1,
                render_height: 5,
                clip_top: 0,
            })
        );
    }

    #[test]
    fn small_prompt_push_does_not_inflate_header_height() {
        let prompts = vec![prompt(0, 3), prompt(8, 3)];
        let layout = compute_sticky_layout(5, 12, &prompts);
        assert_eq!(
            layout.pushed,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 3,
                clip_top: 1,
            })
        );
        assert!(layout.header_rows() <= 3);
        // top=4：next_row=4=render_height+gap，进入 push 且整块可见（不额外占间隔行）。
        let boundary = compute_sticky_layout(4, 12, &prompts);
        assert_eq!(
            boundary.pushed,
            Some(RenderedPrompt {
                prompt_idx: 0,
                render_height: 3,
                clip_top: 0,
            })
        );
        assert_eq!(boundary.header_rows(), 3);
    }

    #[test]
    fn header_rows_are_presentation_only_for_hit_and_selection() {
        let prompts = vec![prompt(0, 5), prompt(20, 5)];
        let view = view_with(40, prompts);
        let rows = visible_rows(&view, 10, 2);
        for (line, row) in rows[..5].iter().enumerate() {
            assert_eq!(
                *row,
                VisibleLine::PromptHeader {
                    prompt_idx: 0,
                    render_height: 5,
                    line,
                }
            );
            assert_eq!(row.source_index(), None);
        }
        assert_eq!(rows[5], VisibleLine::HeaderGap);
        assert_eq!(rows[6], VisibleLine::Source(8));
        assert_eq!(line_index_at_row(&view, 10, 2, 1), None);
        assert_eq!(line_index_at_row(&view, 10, 2, 6), None);
        assert_eq!(line_index_at_row(&view, 10, 2, 7), Some(8));
        assert_eq!(line_index_at_row(&view, 10, 2, 10), Some(11));
        assert_eq!(selection_point(&view, 10, 2, 1, 3), None);
        assert_eq!(selection_point(&view, 10, 2, 6, 2), None);
        assert_eq!(
            selection_point(&view, 10, 2, 7, 2),
            Some(SelectionPoint { line: 8, cell: 1 })
        );
    }

    #[test]
    fn short_conversation_still_reserves_page_flip_pad() {
        let prompts = vec![prompt(0, 3), prompt(5, 3)];
        let view = view_with(9, prompts);
        assert_eq!(scrollable_lines(9, 5, 22), 27);
        assert_eq!(scroll_state(&view, 22, usize::MAX), (5,));
        let rows = visible_rows(&view, 22, 5);
        assert_eq!(rows[0], VisibleLine::Source(5));
        assert_eq!(line_index_at_row(&view, 22, usize::MAX, 1), Some(5));
        assert_eq!(
            compute_sticky_layout(5, 22, &view.prompts),
            StickyLayout::default()
        );
        assert_eq!(scrollable_lines(3, 0, 22), 22);
        assert_eq!(scroll_state(&view, 22, 0), (0,));
    }

    #[test]
    fn page_flip_reserve_puts_last_prompt_at_top_without_header() {
        let prompts = vec![prompt(0, 5), prompt(90, 4)];
        assert_eq!(scrollable_lines(100, 90, 20), 110);
        assert_eq!(
            compute_sticky_layout(89, 20, &prompts),
            StickyLayout::default()
        );
        assert_eq!(
            compute_sticky_layout(90, 20, &prompts),
            StickyLayout::default()
        );
        let after = compute_sticky_layout(91, 20, &prompts);
        assert_eq!(
            after.pinned,
            Some(RenderedPrompt {
                prompt_idx: 1,
                render_height: 4,
                clip_top: 0,
            })
        );
        assert_eq!(after.header_rows(), 5);
    }
}
