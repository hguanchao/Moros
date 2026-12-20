//! 计划文档底层辅助：文件名派生、落盘、事件流提交检索与实现提示词。
//!
//! 对应原 `packages/core/src/plans.ts`。批准时把最后一次 `plan` 工具提交写成
//! `<projectRoot>/.moros/plans/<stem>.md`；磁盘文件即“已批准计划”的事实源。

use std::path::{Path, PathBuf};

use crate::events::{Event, EventRecord};
use crate::session::project_dir::resolve_project_path;
use crate::support::atomic_file::atomic_write_file;

/// plans 根目录的项目相对路径（正斜杠），用于提示词与展示。
pub const PLANS_RELATIVE_DIRECTORY: &str = ".moros/plans";

/// plans 根目录的绝对路径（`<projectRoot>/.moros/plans`）。
pub fn plans_root(project_root: &Path) -> PathBuf {
    resolve_project_path(project_root)
        .join(".moros")
        .join("plans")
}

/// 计划文件名（不含扩展名）：从 Markdown 的一级标题派生 ASCII slug，再拼上事件 seq 保证唯一。
///
/// 中文标题派生不出 ASCII 时退回 `plan-<seq>`。
pub fn plan_file_stem(text: &str, seq: u64) -> String {
    let first_line = text
        .split('\n')
        .find(|line| !trim_js(line).is_empty())
        .unwrap_or("");
    let title = heading_title(trim_js(first_line)).unwrap_or("");
    let mut slug = String::new();
    let mut pending_separator = false;
    for character in title.to_lowercase().chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            if pending_separator && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(character);
            pending_separator = false;
        } else {
            pending_separator = true;
        }
    }
    let truncated: String = slug.chars().take(48).collect();
    let trimmed = truncated.trim_end_matches('-');
    if trimmed.is_empty() {
        format!("plan-{seq}")
    } else {
        format!("{trimmed}-{seq}")
    }
}

/// 计划文档的项目相对路径（正斜杠），用于事件、记录卡与提示词。
pub fn plan_relative_path(stem: &str) -> String {
    format!("{PLANS_RELATIVE_DIRECTORY}/{stem}.md")
}

/// 写入一份已批准的计划文档（原子替换，允许修订后再次批准覆盖同 seq 的文件）。
///
/// 内容不以 `\n` 结尾时补一个换行；返回写入的文件绝对路径。
pub async fn write_plan_document(
    project_root: &Path,
    stem: &str,
    content: &str,
) -> Result<PathBuf, String> {
    let directory = plans_root(project_root);
    let path = directory.join(format!("{stem}.md"));
    let content = if content.ends_with('\n') {
        content.to_owned()
    } else {
        format!("{content}\n")
    };
    atomic_write_file(&path, content)
        .await
        .map_err(|error| error.to_string())?;
    Ok(path)
}

/// 最近一次 `plan` 工具提交的正文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSubmission {
    pub text: String,
    pub tool_call_id: String,
    pub seq: u64,
}

/// 取 `since_seq` 之后最后一次 `plan` 工具提交的正文。
///
/// `since_seq` 是进入计划模式时的事件序号：更早的历史计划不算当前待批准计划，
/// 避免重新进入计划模式时把旧计划当成新的待批准项。
pub fn latest_plan_submission(events: &[EventRecord], since_seq: u64) -> Option<PlanSubmission> {
    for event in events.iter().rev() {
        if event.seq <= since_seq {
            continue;
        }
        let Event::ToolCall { payload } = &event.event else {
            continue;
        };
        if payload.tool != "plan" {
            continue;
        }
        let Some(arguments) = payload.args.as_object() else {
            continue;
        };
        let Some(text) = arguments.get("plan").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        return Some(PlanSubmission {
            text: text.to_owned(),
            tool_call_id: payload.tool_call_id.clone(),
            seq: event.seq,
        });
    }
    None
}

/// 批准计划后交给模型的实现指令；文档已落盘，指令引用其相对路径。
pub fn plan_implementation_prompt(path: &str, text: &str) -> String {
    format!(
        "Implement this plan (saved to {path}):\n\n{text}\n\nRe-read the files you need before changing them."
    )
}

/// 从首行提取一级标题：`^#\s+(.+)$`（JS `\s` 与 `.` 语义）。
fn heading_title(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('#')?;
    let after_whitespace = rest.trim_start_matches(is_js_whitespace);
    if after_whitespace.len() == rest.len() || after_whitespace.is_empty() {
        return None;
    }
    // JS 正则的 `.` 不匹配行终止符。
    if after_whitespace
        .chars()
        .any(|character| matches!(character, '\r' | '\u{2028}' | '\u{2029}'))
    {
        return None;
    }
    Some(after_whitespace)
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

fn is_js_whitespace(character: char) -> bool {
    character.is_whitespace() || character == '\u{feff}'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_file_stem_matches_original_cases_and_heading_rules() {
        assert_eq!(plan_file_stem("# 统一三卡样式\n\n步骤", 7), "plan-7");
        assert_eq!(plan_file_stem("# Unify Cards\n\n步骤", 7), "unify-cards-7");
        assert_eq!(
            plan_file_stem("\n \n  # Hello, World!! v2  \nbody", 8),
            "hello-world-v2-8"
        );
        assert_eq!(plan_file_stem("intro\n# Later", 9), "plan-9");
        assert_eq!(plan_file_stem("## Not H1", 10), "plan-10");
        assert_eq!(plan_file_stem("#NoSpace", 11), "plan-11");
        assert_eq!(plan_file_stem("# CRLF Title\r\nbody", 12), "crlf-title-12");
        assert_eq!(plan_file_stem("#   Spaced   ", 13), "spaced-13");
        assert_eq!(plan_file_stem("#\u{feff}\u{feff}Title", 14), "title-14");
        assert_eq!(plan_file_stem("# Title\rstill", 15), "plan-15");
        assert_eq!(plan_file_stem("\u{feff}\n# After BOM", 16), "after-bom-16");
        assert_eq!(plan_file_stem("", 17), "plan-17");
    }

    #[test]
    fn plan_file_stem_truncates_slug_and_trims_trailing_hyphen() {
        let almost_full = format!("# {}-b", "a".repeat(47));
        assert_eq!(
            plan_file_stem(&almost_full, 2),
            format!("{}-2", "a".repeat(47))
        );

        let long = format!("# {}", "A".repeat(60));
        assert_eq!(plan_file_stem(&long, 3), format!("{}-3", "a".repeat(48)));
    }
}
