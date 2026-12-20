//! 审批作用域：从工具名与参数算出「本会话放行」记住什么（原 `packages/core/src/harness/approval-scope.ts`）。
//!
//! 管线用 `key` 查/写会话级放行集合，审批卡用 `label` 作为“本会话放行”的展示短词——两处必须一致，
//! 所以放在同一函数里产出。非 shell 工具按工具名放行，后台任务工具按任务与输入精确放行；
//! shell 工具只在单段简单命令上取「可执行文件 + 首个参数 + 后续 flag」前缀，复合命令、
//! 执行载体/危险动词与无法可靠解析的语法都退化为整条命令，避免宽前缀静默覆盖危险命令。

use serde_json::Value;

use super::command_text::{split_command_segments, tokenize_command_segment};
use super::risk::command_name;
use crate::tools::tool_utils::is_js_whitespace;

/// 展示短词的最大 Unicode 标量数（对齐原 TS `truncate(prefix, 48)`）。
const LABEL_LIMIT: usize = 48;

/// 直接执行传入代码/参数的程序头（归一化 basename，小写去脚本后缀）。
///
/// 参考 Grok Build `EXEC_VEHICLE_HEADS`，补充 Windows 壳/脚本宿主与 shell 内建包装器；
/// 误判只会让作用域退化为整条命令，不会放宽权限。
const EXEC_VEHICLE_HEADS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "powershell",
    "pwsh",
    "cmd",
    "cscript",
    "wscript",
    "mshta",
    "iex",
    "invoke-expression",
    "osascript",
    "deno",
    "bun",
    "julia",
    "rscript",
    "awk",
    "gawk",
    "mawk",
    "nawk",
    "nodejs",
    "luajit",
    "phpdbg",
    "php-cgi",
    "pythonw",
    "py",
    "pypy",
    "pypy3",
    "pyw",
    "npx",
    "bunx",
    "pipx",
    "uvx",
    "uv",
    "xargs",
    "find",
    "sudo",
    "doas",
    "su",
    "ssh",
    "watch",
    "setsid",
    "flock",
    "chroot",
    "nsenter",
    "docker",
    "podman",
    "eval",
    "exec",
    "command",
    "env",
];

/// 带版本后缀的解释器族（`python3.12`、`node20`、`lua5.4t` 等）。
const EXEC_VEHICLE_FAMILIES: &[&str] = &["python", "node", "ruby", "perl", "php", "lua"];

/// 危险动词：固定整条命令，避免 `rm -rf`、`chmod 777` 这类前缀放行任意目标/模式。
const DANGEROUS_HEADS: &[&str] = &[
    "rm", "chmod", "chown", "chgrp", "chattr", "pkill", "kill", "killall", "sed",
];

/// shell 类工具名；它们的参数里有可比较的命令文本。
pub fn is_shell_tool(tool: &str) -> bool {
    matches!(tool, "bash" | "powershell" | "background_start")
}

/// 一次调用的会话级放行作用域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalScope {
    /// 缓存键：shell 工具带小写命令作用域，其余等于工具名或后台任务 JSON。
    pub key: String,
    /// 审批卡展示用短词：保留原始大小写，超长按 Unicode 标量截断。
    pub label: String,
}

/// 计算一次调用的会话级放行作用域。
///
/// `args` 不是对象（含 `null`）时按空对象处理；`taskId`/`command` 不是字符串时按缺失处理。
/// shell 命令缺失、非字符串或仅空白时退化为工具名作用域。
pub fn approval_scope(tool: &str, args: &Value) -> ApprovalScope {
    let record = args.as_object();
    if matches!(tool, "background_send" | "background_stop")
        && let Some(task_id) = record
            .and_then(|record| record.get("taskId"))
            .and_then(Value::as_str)
    {
        let input = record
            .and_then(|record| record.get("input"))
            .cloned()
            .unwrap_or(Value::Null);
        let payload = Value::Array(vec![
            Value::String(tool.to_owned()),
            Value::String(task_id.to_owned()),
            input,
        ]);
        if let Ok(key) = serde_json::to_string(&payload) {
            return ApprovalScope {
                key,
                label: format!("{tool} · {task_id}"),
            };
        }
        return tool_scope(tool);
    }
    if !is_shell_tool(tool) {
        return tool_scope(tool);
    }
    let Some(command) = record
        .and_then(|record| record.get("command"))
        .and_then(Value::as_str)
    else {
        return tool_scope(tool);
    };
    let Some(scope_text) = command_scope(command) else {
        return tool_scope(tool);
    };
    let label = truncate(&scope_text, LABEL_LIMIT);
    if label.is_empty() {
        return tool_scope(tool);
    }
    ApprovalScope {
        key: format!("{tool}:{}", scope_text.to_lowercase()),
        label,
    }
}

fn tool_scope(tool: &str) -> ApprovalScope {
    ApprovalScope {
        key: tool.to_owned(),
        label: tool.to_owned(),
    }
}

/// 命令缺失、非字符串或仅空白时返回 `None`（退化为工具名作用域）。
fn command_scope(command: &str) -> Option<String> {
    let trimmed = trim_command(command);
    if trimmed.is_empty() {
        return None;
    }
    let actions = actionable_segments(command);
    if actions.len() == 1
        && !has_unparsed_shell_construct(command)
        && !is_pinned_command(&actions[0])
        && let Some(scope) = prefix_scope(&actions[0])
    {
        return Some(scope);
    }
    Some(trimmed.to_owned())
}

fn trim_command(command: &str) -> &str {
    command.trim_matches(is_js_whitespace)
}

/// 收集真正的动作段：跳过前导 `&`/`.`、shell 环境变量赋值与 `cd`/`pushd` 跳目录段。
fn actionable_segments(command: &str) -> Vec<Vec<String>> {
    let mut actions = Vec::new();
    for segment in split_command_segments(command) {
        let mut tokens = tokenize_command_segment(&segment);
        let mut start = 0;
        while let Some(token) = tokens.get(start) {
            if token == "&" || token == "." || is_env_assignment(token) {
                start += 1;
            } else {
                break;
            }
        }
        let Some(head) = tokens.get(start) else {
            continue;
        };
        if head == "cd" || head == "pushd" {
            continue;
        }
        actions.push(tokens.split_off(start));
    }
    actions
}

/// `NAME=value` 形式的前导环境变量赋值（POSIX/大多数 shell 语法）。
fn is_env_assignment(token: &str) -> bool {
    let Some((name, _value)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

/// 现有轻量切段/分词器不解析的命令替换/进程替换语法。
fn has_unparsed_shell_construct(command: &str) -> bool {
    command.contains("$(")
        || command.contains('`')
        || command.contains("<(")
        || command.contains(">(")
}

/// 执行载体、危险动词、`git push` 与包脚本执行固定为整条命令。
fn is_pinned_command(tokens: &[String]) -> bool {
    let Some(first) = tokens.first() else {
        return false;
    };
    let head = command_name(first);
    if DANGEROUS_HEADS.contains(&head.as_str()) || is_exec_vehicle(&head) {
        return true;
    }
    let second = tokens.get(1).map(String::as_str);
    if head == "git" && second == Some("push") {
        return true;
    }
    matches!(head.as_str(), "npm" | "pnpm" | "yarn" | "bun")
        && matches!(second, Some("run" | "exec" | "dlx"))
}

fn is_exec_vehicle(head: &str) -> bool {
    EXEC_VEHICLE_HEADS.contains(&head)
        || EXEC_VEHICLE_FAMILIES.iter().any(|family| {
            head.strip_prefix(family).is_some_and(|rest| {
                rest.strip_suffix('t')
                    .unwrap_or(rest)
                    .chars()
                    .all(|character| character.is_ascii_digit() || character == '.')
            })
        })
}

/// 简单单动作命令的前缀：前两个 token，加上其后所有以 `-` 开头的 flag（对齐 Grok `base_scope`）。
///
/// 只有真正进入前缀的 token 都“无空白、无分隔符、无未解析替换语法”时才返回 `Some`：
/// 否则 join 后的前缀可能与整条命令的原文相同（如 `echo 'a && b'` 与 `echo a && b` 共享 key），
/// 调用方会退化为整条命令兜底。
fn prefix_scope(tokens: &[String]) -> Option<String> {
    let base_len = tokens.len().min(2);
    let mut included: Vec<&str> = tokens[..base_len].iter().map(String::as_str).collect();
    for token in &tokens[base_len..] {
        if token.starts_with('-') {
            included.push(token.as_str());
        }
    }
    if included.iter().any(|token| !is_safe_scope_token(token)) {
        return None;
    }
    Some(included.join(" "))
}

fn is_safe_scope_token(token: &str) -> bool {
    !token.chars().any(is_js_whitespace)
        && !token
            .chars()
            .any(|character| matches!(character, ';' | '&' | '|'))
        && !has_unparsed_shell_construct(token)
}

/// 按 Unicode 标量计数截断，超长时保留前 `limit - 1` 个标量并追加 `…`。
fn truncate(value: &str, limit: usize) -> String {
    if limit == 0 {
        return String::new();
    }
    if value.chars().count() <= limit {
        return value.to_owned();
    }
    let mut truncated: String = value.chars().take(limit - 1).collect();
    truncated.push('…');
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_assignment_detection_matches_shell_names() {
        assert!(is_env_assignment("FOO=bar"));
        assert!(is_env_assignment("_A1="));
        assert!(is_env_assignment("a=b=c"));
        assert!(!is_env_assignment("=value"));
        assert!(!is_env_assignment("1A=value"));
        assert!(!is_env_assignment("FOO-BAR=value"));
        assert!(!is_env_assignment("--flag=value"));
    }

    #[test]
    fn exec_vehicle_families_require_version_suffix() {
        assert!(is_exec_vehicle("python"));
        assert!(is_exec_vehicle("python3"));
        assert!(is_exec_vehicle("python3.13t"));
        assert!(is_exec_vehicle("node20"));
        assert!(is_exec_vehicle("lua5.4"));
        assert!(!is_exec_vehicle("pythonista"));
        assert!(!is_exec_vehicle("node_modules"));
        assert!(!is_exec_vehicle("ls"));
    }

    #[test]
    fn truncate_counts_unicode_scalars_without_allocating_char_vec() {
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("abcd", 3), "ab…");
        assert_eq!(truncate("😀😀😀", 2), "😀…");
        assert_eq!(truncate("abc", 0), "");
    }
}
