//! 流式 Markdown 增量渲染：对齐 Grok Build / Codex 的稳定前缀冻结。
//!
//! 流式期间直接按 Markdown 排版显示；已完成的前序顶层块只渲染一次并冻结，
//! 每个 chunk 仅重解析、重渲染最后一个顶层块。引用式链接定义具有全文档影响，
//! 出现时回退整段全量渲染；文本定稿后由 `render_markdown_with_meta` 全量渲染兜底。

use pulldown_cmark::{Event, Parser};

use crate::render::markdown::{
    MarkdownLineMeta, blank_markdown_line, markdown_options, render_markdown_with_meta,
};

#[derive(Debug, Default)]
pub struct StreamingMarkdownRenderer {
    width: usize,
    source: String,
    frozen_source_end: usize,
    frozen_lines: Vec<String>,
    frozen_meta: Vec<MarkdownLineMeta>,
    full_fallback: bool,
}

impl StreamingMarkdownRenderer {
    pub fn render(&mut self, text: &str, width: usize) -> (Vec<String>, Vec<MarkdownLineMeta>) {
        if width == 0 || text.is_empty() {
            self.reset(width);
            return (Vec::new(), Vec::new());
        }
        if width != self.width || !text.starts_with(&self.source) {
            self.reset(width);
        }
        let previous_len = self.source.len();
        self.source.push_str(&text[previous_len..]);

        if has_reference_link_definition(text) {
            self.full_fallback = true;
            self.frozen_source_end = 0;
            self.frozen_lines.clear();
            self.frozen_meta.clear();
        }
        if self.full_fallback {
            return render_markdown_with_meta(text, width);
        }

        // 保留最后两个顶层块可变（安全裕量，覆盖表格行、setext、列表紧密度等
        // 需要后续行才能定型的结构）；更早的完整顶层块一次性排版并冻结。
        let tail_start = self.frozen_source_end;
        if let Some(boundary) = stable_freeze_boundary(&self.source[tail_start..])
            && boundary > 0
        {
            let segment_end = tail_start + boundary;
            let (lines, meta) =
                render_markdown_with_meta(&self.source[tail_start..segment_end], width);
            self.append_frozen(lines, meta);
            self.frozen_source_end = segment_end;
        }

        let tail = &self.source[self.frozen_source_end..];
        let (mut tail_lines, mut tail_meta) = render_markdown_with_meta(tail, width);
        if self.frozen_lines.is_empty() {
            return (tail_lines, tail_meta);
        }
        if tail_lines.is_empty() {
            return (self.frozen_lines.clone(), self.frozen_meta.clone());
        }

        let base = self.frozen_lines.len() as u32 + 1;
        for meta in &mut tail_meta {
            if let Some(group) = meta.wrap_group {
                meta.wrap_group = Some(base + group);
            }
        }
        let mut lines = Vec::with_capacity(self.frozen_lines.len() + 1 + tail_lines.len());
        lines.extend(self.frozen_lines.iter().cloned());
        lines.push(blank_markdown_line(width));
        lines.append(&mut tail_lines);

        let mut meta = Vec::with_capacity(self.frozen_meta.len() + 1 + tail_meta.len());
        meta.extend(self.frozen_meta.iter().copied());
        meta.push(MarkdownLineMeta::default());
        meta.extend(tail_meta);
        (lines, meta)
    }

    fn reset(&mut self, width: usize) {
        self.width = width;
        self.source.clear();
        self.frozen_source_end = 0;
        self.frozen_lines.clear();
        self.frozen_meta.clear();
        self.full_fallback = false;
    }

    fn append_frozen(&mut self, lines: Vec<String>, mut meta: Vec<MarkdownLineMeta>) {
        if lines.is_empty() {
            return;
        }
        let gap = usize::from(!self.frozen_lines.is_empty());
        let base = self.frozen_lines.len() as u32 + gap as u32;
        for meta in &mut meta {
            if let Some(group) = meta.wrap_group {
                meta.wrap_group = Some(base + group);
            }
        }
        if gap == 1 {
            self.frozen_lines.push(blank_markdown_line(self.width));
            self.frozen_meta.push(MarkdownLineMeta::default());
        }
        self.frozen_lines.extend(lines);
        self.frozen_meta.extend(meta);
    }
}

/// 引用式链接定义形如 `[label]: url`，定义在文档任意位置都会影响已有块。
fn has_reference_link_definition(text: &str) -> bool {
    text.contains("]:")
}

/// 返回倒数第二个顶层块在源码中的起始字节；其前的块已经不可能被后续追加改变。
/// 末尾始终保留两个顶层块参与重渲染，作为表格行/段落临时态切换的安全裕量。
fn stable_freeze_boundary(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut last_start = None;
    let mut second_last_start = None;
    let mut record = |start: usize| {
        second_last_start = last_start;
        last_start = Some(start);
    };
    for (event, range) in Parser::new_ext(text, markdown_options()).into_offset_iter() {
        match event {
            Event::Start(_) => {
                if depth == 0 {
                    record(range.start);
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Rule | Event::Html(_) | Event::InlineHtml(_) | Event::Text(_) if depth == 0 => {
                record(range.start);
            }
            _ => {}
        }
    }
    second_last_start
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::text::strip_ansi;

    /// `wrap_group` 只需在相邻续行之间保持同一编号；块引用内部从 0 重新计数，
    /// 因此按连续段归一化后比较流式与全量元数据。
    fn canonical_meta(meta: &[MarkdownLineMeta]) -> Vec<(Option<u32>, bool)> {
        let mut out = Vec::with_capacity(meta.len());
        let mut next = 0u32;
        let mut previous: Option<(u32, u32)> = None;
        for item in meta {
            let assigned = item.wrap_group.map(|raw| match previous {
                Some((prev_raw, assigned)) if prev_raw == raw => assigned,
                _ => {
                    let assigned = next;
                    next += 1;
                    previous = Some((raw, assigned));
                    assigned
                }
            });
            if item.wrap_group.is_none() {
                previous = None;
            }
            out.push((assigned, item.join_space_before));
        }
        out
    }

    fn assert_streaming_matches_full(doc: &str, width: usize) {
        let mut renderer = StreamingMarkdownRenderer::default();
        let mut acc = String::new();
        for ch in doc.chars() {
            acc.push(ch);
            let (lines, meta) = renderer.render(&acc, width);
            let (want_lines, want_meta) = render_markdown_with_meta(&acc, width);
            assert_eq!(lines, want_lines, "lines diverged at prefix: {acc:?}");
            assert_eq!(
                canonical_meta(&meta),
                canonical_meta(&want_meta),
                "meta diverged at prefix: {acc:?}"
            );
        }
    }

    #[test]
    fn streaming_matches_full_render_for_mixed_markdown() {
        let doc = "# Title\n\nIntro with **bold**, *italic*, `code`, and [link](https://example.com).\n\n- first\n- second\n  - nested\n\n> quoted **text**\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\nTail paragraph.\n";
        assert_streaming_matches_full(doc, 48);
    }

    #[test]
    fn streaming_freezes_completed_top_level_blocks() {
        let mut renderer = StreamingMarkdownRenderer::default();
        let first = "# H\n\npara\n\nnext";
        renderer.render(first, 40);
        // 三个顶层块时只冻结第一个块，后两个块保留为可变尾部。
        let boundary = first.find("para").unwrap();
        assert_eq!(renderer.frozen_source_end, boundary);
        assert!(!renderer.frozen_lines.is_empty());
        assert_eq!(
            renderer.frozen_lines.len()
                + 1
                + render_markdown_with_meta(&first[boundary..], 40).0.len(),
            render_markdown_with_meta(first, 40).0.len()
        );

        let second = format!("{first} more");
        let (lines, meta) = renderer.render(&second, 40);
        assert_eq!(renderer.frozen_source_end, boundary);
        let (want_lines, want_meta) = render_markdown_with_meta(&second, 40);
        assert_eq!(lines, want_lines);
        assert_eq!(meta, want_meta);

        let third = format!("{second}\n\nlater");
        let (lines, meta) = renderer.render(&third, 40);
        assert_eq!(renderer.frozen_source_end, third.find("next").unwrap());
        let (want_lines, want_meta) = render_markdown_with_meta(&third, 40);
        assert_eq!(lines, want_lines);
        assert_eq!(meta, want_meta);
    }

    #[test]
    fn streaming_open_code_fence_renders_live() {
        let partial = "```rust\nfn main() {";
        let mut renderer = StreamingMarkdownRenderer::default();
        let (lines, meta) = renderer.render(partial, 40);
        let (want_lines, want_meta) = render_markdown_with_meta(partial, 40);
        assert_eq!(lines, want_lines);
        assert_eq!(meta, want_meta);
        assert!(
            strip_ansi(&lines.concat()).contains("fn main() {"),
            "incomplete fenced code should render live: {lines:?}"
        );
    }

    #[test]
    fn streaming_reference_definition_falls_back_to_full_render() {
        let mut renderer = StreamingMarkdownRenderer::default();
        let first = "[docs]\n\nfirst\n\nsecond";
        renderer.render(first, 60);
        assert!(renderer.frozen_source_end > 0);

        let with_definition = "[docs]\n\nfirst\n\nsecond\n\n[docs]: https://example.com/x\n";
        let (lines, meta) = renderer.render(with_definition, 60);
        let (want_lines, want_meta) = render_markdown_with_meta(with_definition, 60);
        assert_eq!(lines, want_lines);
        assert_eq!(meta, want_meta);
        assert!(renderer.full_fallback);
        assert_eq!(renderer.frozen_source_end, 0);
    }

    #[test]
    fn streaming_resets_on_width_change_and_non_prefix_source() {
        let mut renderer = StreamingMarkdownRenderer::default();
        renderer.render("# A\n\nbody text here", 30);

        let (lines, meta) = renderer.render("# A\n\nbody text here", 16);
        let (want_lines, want_meta) = render_markdown_with_meta("# A\n\nbody text here", 16);
        assert_eq!(lines, want_lines);
        assert_eq!(meta, want_meta);

        let replaced = "# B\n\nbody text here";
        let (lines, meta) = renderer.render(replaced, 16);
        let (want_lines, want_meta) = render_markdown_with_meta(replaced, 16);
        assert_eq!(lines, want_lines);
        assert_eq!(meta, want_meta);

        let shrunk = "# B\n\nbody";
        let (lines, meta) = renderer.render(shrunk, 16);
        let (want_lines, want_meta) = render_markdown_with_meta(shrunk, 16);
        assert_eq!(lines, want_lines);
        assert_eq!(meta, want_meta);
    }
}
