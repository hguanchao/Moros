//! TUI 内置插件命令的纯逻辑：`/new` 与 `/diff`。

pub const DIFF_USAGE: &str = "Usage: /diff <seq> (see file.changed event seq)";
pub const NEW_SESSION_RESULT: &str = "Created and switched to a new session.";
pub const PREVIEW_LIMIT: usize = 120;

pub fn is_plugin_command(name: &str) -> bool {
    matches!(name, "new" | "diff")
}

/// 对应原版 `Number.parseInt(text, 10)` + `Number.isInteger`：接受可选正负号与数字前缀。
pub fn parse_diff_seq(input: &str) -> Option<i64> {
    let trimmed = input.trim();
    let (negative, rest) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let value: i64 = digits.parse().ok()?;
    if negative {
        value.checked_neg()
    } else {
        Some(value)
    }
}

fn snapshot_lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect()
}

/// 对应原版 `unifiedPreview`：整文件内容按行标 `-`/`+`，最多保留 120 行。
pub fn unified_preview(path: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> Vec<String> {
    let mut lines = vec![format!("--- a/{path}"), format!("+++ b/{path}")];
    if let Some(before) = before {
        for line in snapshot_lines(before) {
            if lines.len() >= PREVIEW_LIMIT {
                break;
            }
            lines.push(format!("-{line}"));
        }
    }
    if lines.len() < PREVIEW_LIMIT
        && let Some(after) = after
    {
        for line in snapshot_lines(after) {
            if lines.len() >= PREVIEW_LIMIT {
                break;
            }
            lines.push(format!("+{line}"));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_diff_seq_matches_parse_int_semantics() {
        assert_eq!(parse_diff_seq(" 12 "), Some(12));
        assert_eq!(parse_diff_seq("+7"), Some(7));
        assert_eq!(parse_diff_seq("12abc"), Some(12));
        assert_eq!(parse_diff_seq("-3"), Some(-3));
        assert_eq!(parse_diff_seq("abc"), None);
        assert_eq!(parse_diff_seq(""), None);
        assert_eq!(parse_diff_seq("999999999999999999999999"), None);
    }

    #[test]
    fn unified_preview_handles_optional_sides_crlf_and_limit() {
        assert_eq!(
            unified_preview("src/new.rs", None, Some(b"one\r\ntwo")),
            vec!["--- a/src/new.rs", "+++ b/src/new.rs", "+one", "+two",]
        );
        assert_eq!(
            unified_preview("gone.txt", Some(b"a\nb"), None),
            vec!["--- a/gone.txt", "+++ b/gone.txt", "-a", "-b"]
        );
        assert_eq!(
            unified_preview("empty.txt", None, Some(b"")),
            vec!["--- a/empty.txt", "+++ b/empty.txt", "+"]
        );
        let big = "line\n".repeat(200);
        let preview = unified_preview("big.txt", Some(big.as_bytes()), Some(b"after"));
        assert_eq!(preview.len(), PREVIEW_LIMIT);
        assert!(preview.last().is_some_and(|line| line == "-line"));
    }
}
