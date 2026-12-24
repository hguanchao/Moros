//! 审批面板渲染（纯函数，便于无终端测试）。

use crate::term::text::{fit_line, wrap_text};

fn risk_badge(risk: &str) -> Option<&'static str> {
    match risk.to_ascii_lowercase().as_str() {
        "high" => Some("HIGH RISK"),
        "medium" => Some("MEDIUM RISK"),
        _ => None,
    }
}

/// 渲染审批面板：工具名与风险徽标同行；窄终端放不下时让位给工具名而不是截断工具名。
pub fn render_approval_lines(
    width: usize,
    height: usize,
    tool: &str,
    risk: &str,
    detail: &str,
) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let badge = risk_badge(risk);
    let header = if let Some(badge) = badge {
        let candidate = format!("{tool}  {badge}");
        if crate::term::text::display_width(&candidate) + 4 <= width {
            candidate
        } else {
            crate::term::text::truncate_to_width(tool, width)
        }
    } else {
        crate::term::text::truncate_to_width(tool, width)
    };
    lines.push(fit_line(&header, width as isize));
    lines.extend(
        wrap_text(detail, width.max(1))
            .into_iter()
            .map(|line| fit_line(&line, width as isize)),
    );
    lines.push(fit_line(
        "y allow once · s allow session · n deny",
        width as isize,
    ));
    let rows = height.max(1);
    lines.resize(rows, " ".repeat(width));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(_risk: &str) -> (&'static str, String) {
        (
            "bash",
            "bash · { \"command\": \"curl https://example.com\" }".to_owned(),
        )
    }

    #[test]
    fn high_risk_badge_on_tool_line() {
        let (tool, detail) = prompt("high");
        let lines = render_approval_lines(80, 24, tool, "high", &detail);
        assert!(lines.iter().any(|line| line.contains("HIGH RISK")));
    }

    #[test]
    fn medium_badge_and_low_has_none() {
        let (tool, detail) = prompt("medium");
        assert!(
            render_approval_lines(80, 24, tool, "medium", &detail)
                .iter()
                .any(|line| line.contains("MEDIUM RISK"))
        );
        assert!(
            !render_approval_lines(80, 24, tool, "low", &detail)
                .iter()
                .any(|line| line.contains("RISK"))
        );
    }

    #[test]
    fn narrow_terminal_drops_badge_instead_of_tool_name() {
        let (tool, detail) = prompt("high");
        let lines = render_approval_lines(18, 24, tool, "high", &detail);
        assert!(!lines.iter().any(|line| line.contains("HIGH RISK")));
        assert!(
            lines
                .iter()
                .any(|line| line.to_lowercase().contains("bash"))
        );
    }
}
