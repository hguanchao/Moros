//! 规格审批页（纯渲染函数）。

use crate::term::text::{display_width, fit_line, wrap_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecStage {
    Requirements,
    Design,
    Tasks,
}

impl SpecStage {
    fn title(self) -> &'static str {
        match self {
            Self::Requirements => "Requirements",
            Self::Design => "Design",
            Self::Tasks => "Tasks",
        }
    }

    fn action_label(self) -> &'static str {
        match self {
            Self::Requirements | Self::Design => "approve & continue",
            Self::Tasks => "approve & implement",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptSpec {
    pub stage: SpecStage,
    pub text: String,
}

/// 规格审批页正文：标题标注当前阶段，正文按 Markdown 去除标记后折行。
pub fn spec_review_lines(spec: &TranscriptSpec, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!("Spec · {}", spec.stage.title()));
    for raw in spec.text.lines() {
        let trimmed = raw.trim();
        let text = trimmed
            .trim_start_matches('#')
            .trim_start_matches(['-', '*', ' '])
            .trim();
        if text.is_empty() {
            lines.push(String::new());
            continue;
        }
        for line in wrap_text(text, width.max(1)) {
            lines.push(line);
        }
    }
    lines
}

/// 规格审批页动作条：宽屏显示完整标签，窄屏退到短标签仍保留四个按键。
pub fn spec_action_lines(width: usize, stage: SpecStage) -> String {
    let full = format!(
        "a {} · r revise · q leave spec · Esc close",
        stage.action_label()
    );
    if display_width(&full) <= width {
        full
    } else {
        fit_line("a approve · r revise · q leave · Esc close", width as isize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_shows_stage_and_markdown_body() {
        let text = spec_review_lines(
            &TranscriptSpec {
                stage: SpecStage::Design,
                text: "# 登录方案\n\n- 使用 JWT".to_owned(),
            },
            80,
        )
        .join("\n");
        assert!(text.contains("Design"));
        assert!(text.contains("登录方案"));
    }

    #[test]
    fn requirements_and_design_action_continue() {
        for stage in [SpecStage::Requirements, SpecStage::Design] {
            let line = spec_action_lines(80, stage);
            assert!(line.contains("approve & continue"));
            assert!(line.contains("leave spec"));
        }
    }

    #[test]
    fn tasks_action_implements() {
        let line = spec_action_lines(80, SpecStage::Tasks);
        assert!(line.contains("approve & implement"));
        assert!(line.contains("leave spec"));
    }

    #[test]
    fn narrow_layout_uses_short_labels() {
        let line = spec_action_lines(45, SpecStage::Design);
        assert!(line.contains("a approve"));
        assert!(line.contains("r revise"));
        assert!(line.contains("q leave"));
        assert!(line.contains("Esc close"));
    }
}
