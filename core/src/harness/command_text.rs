//! 命令文本的轻量切段与分词（原 `packages/core/src/harness/command-text.ts`）。
//!
//! 只做引号感知的切段与分词：识别单/双引号，引号内不切分、不按空白拆词，
//! 不解析转义、反引号或命令替换。无法识别的命令由风险规则保守归为 high。

use crate::tools::tool_utils::is_js_whitespace;

/// 按 `;`、`&`、`|`、换行切分命令，引号内的分隔符原样保留。
///
/// 空段保留（例如 `a;;b` 产生 `["a", "", "b"]`），空命令返回 `[""]`。
pub fn split_command_segments(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for character in command.chars() {
        if let Some(active) = quote {
            current.push(character);
            if character == active {
                quote = None;
            }
            continue;
        }
        if character == '"' || character == '\'' {
            quote = Some(character);
            current.push(character);
            continue;
        }
        if matches!(character, ';' | '&' | '|' | '\n' | '\r') {
            segments.push(std::mem::take(&mut current));
            continue;
        }
        current.push(character);
    }
    segments.push(current);
    segments
}

/// 拆分单段命令为参数词：去掉引号本身，引号内空白不拆词，忽略空词。
pub fn tokenize_command_segment(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for character in segment.chars() {
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }
        if character == '"' || character == '\'' {
            quote = Some(character);
            continue;
        }
        if is_js_whitespace(character) {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(character);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_quotes_and_quoted_separators() {
        assert_eq!(split_command_segments(""), vec![""]);
        assert_eq!(split_command_segments("echo 'a;b'"), vec!["echo 'a;b'"]);
        assert_eq!(
            split_command_segments("cd src && npm test && rm -rf dist"),
            vec!["cd src ", "", " npm test ", "", " rm -rf dist"]
        );
        assert_eq!(
            split_command_segments("a;b|c&d\ne\rf"),
            vec!["a", "b", "c", "d", "e", "f"]
        );
        assert_eq!(
            split_command_segments("echo \"a;b\" 'c&d'"),
            vec!["echo \"a;b\" 'c&d'"]
        );
    }

    #[test]
    fn split_preserves_unmatched_quote_until_end() {
        assert_eq!(
            split_command_segments("echo 'a;b && c"),
            vec!["echo 'a;b && c"]
        );
    }

    #[test]
    fn tokenize_strips_quotes_and_ignores_empty_tokens() {
        assert_eq!(
            tokenize_command_segment("echo 'a;b' \"c d\""),
            vec!["echo", "a;b", "c d"]
        );
        assert_eq!(tokenize_command_segment("  \t "), Vec::<String>::new());
        assert_eq!(tokenize_command_segment("echo '' \"\""), vec!["echo"]);
        assert_eq!(
            tokenize_command_segment("a\"b c\"d 'e'\"f\""),
            vec!["ab cd", "ef"]
        );
    }

    #[test]
    fn tokenize_treats_js_whitespace_and_bom_as_separators() {
        assert_eq!(
            tokenize_command_segment("a\u{feff}b\u{00a0}c"),
            vec!["a", "b", "c"]
        );
    }
}
