//! 会话显示标题的派生规则（对应原 `session/session-title.ts`）。
//!
//! 标题不单独落盘，唯一来源是 `stream.jsonl`：`session.created.title` 只是默认值或显式
//! 命名，显示标题按优先级从事件流派生——显式命名 → 首条用户输入首行 → 未命名兜底。

use std::borrow::Cow;

use serde::Deserialize;

/// `SessionManager.create()` 未显式传 title 时写入的历史默认值，等价于「未命名」。
pub const DEFAULT_SESSION_TITLE: &str = "New session";
/// 没有任何可用文本时的兜底；与 TUI 的 `UNTITLED_SESSION` 文案保持一致。
pub const UNTITLED_SESSION_TITLE: &str = "Untitled session";
/// 标题取首行并截到这个码位数，中文与 emoji 不会被从中间劈开。
pub const SESSION_TITLE_LIMIT: usize = 60;

/// 控制字符会弄乱 TUI 面板，统一换成空格并去掉首尾空白。
///
/// 与 TS 的 `String.prototype.trim` 对齐（包含 `U+FEFF`，不包含 `U+0085`）；
/// 干净输入直接借用，避免无谓分配。
pub fn sanitize_session_title(text: &str) -> Cow<'_, str> {
    if text.chars().any(is_control) {
        let replaced: String = text
            .chars()
            .map(|character| {
                if is_control(character) {
                    ' '
                } else {
                    character
                }
            })
            .collect();
        Cow::Owned(replaced.trim_matches(is_js_whitespace).to_owned())
    } else {
        Cow::Borrowed(text.trim_matches(is_js_whitespace))
    }
}

/// 取第一行并截到上限，超出补省略号；按码位而不是 UTF-16 单元计算。
pub fn first_line(text: &str, limit: usize) -> Cow<'_, str> {
    let line = text.split('\n').next().unwrap_or_default();
    match line.char_indices().nth(limit) {
        Some((end, _)) => {
            let mut truncated = String::with_capacity(end + '…'.len_utf8());
            truncated.push_str(&line[..end]);
            truncated.push('…');
            Cow::Owned(truncated)
        }
        None => Cow::Borrowed(line),
    }
}

/// JSONL 头部窗口里只取标题需要的两个字段，其余 payload 由 serde 直接跳过。
#[derive(Deserialize)]
struct TitleRecord {
    #[serde(rename = "type")]
    kind: Option<String>,
    payload: Option<TitlePayload>,
}

#[derive(Deserialize)]
struct TitlePayload {
    text: Option<String>,
}

/// 从若干 JSONL 行里找首条 `user.input` 的文本。
///
/// 列表视图只读头部窗口，这里刻意只解析并挑必要字段，不跑完整 EventSchema
/// 校验——损坏或截断的行跳过即可，不让一条坏行拖垮整个会话列表。
pub fn first_user_text_from_lines<S: AsRef<str>>(lines: &[S]) -> Option<String> {
    for line in lines {
        let line = line.as_ref();
        if line.is_empty() || !line.trim_start().starts_with('{') {
            continue;
        }
        let Ok(record) = serde_json::from_str::<TitleRecord>(line) else {
            continue;
        };
        if record.kind.as_deref() != Some("user.input") {
            continue;
        }
        if let Some(text) = record.payload.and_then(|payload| payload.text) {
            return Some(text);
        }
    }
    None
}

/// 派生显示标题：
///
/// 1. `created_title` 非默认哨兵时视为显式命名（审查会话、fork、未来的 `--name`），优先保留；
/// 2. 否则取首条用户输入的首行（60 码位）；
/// 3. 都没有时回退 `Untitled session`。
pub fn resolve_session_title(created_title: &str, first_user_text: Option<&str>) -> String {
    let explicit = sanitize_session_title(created_title);
    if !explicit.is_empty() && explicit.as_ref() != DEFAULT_SESSION_TITLE {
        return explicit.into_owned();
    }
    if let Some(text) = first_user_text {
        let line = first_line(text, SESSION_TITLE_LIMIT);
        let derived = sanitize_session_title(line.as_ref());
        if !derived.is_empty() {
            return derived.into_owned();
        }
    }
    UNTITLED_SESSION_TITLE.to_owned()
}

/// 判断 created 标题是否只是「未命名」哨兵。
pub fn is_unnamed_session_title(created_title: &str) -> bool {
    let sanitized = sanitize_session_title(created_title);
    sanitized.is_empty() || sanitized.as_ref() == DEFAULT_SESSION_TITLE
}

fn is_control(character: char) -> bool {
    matches!(character, '\u{0000}'..='\u{001f}' | '\u{007f}')
}

/// 与 ECMAScript `String.prototype.trim` 去除的空白集合一致。
pub(crate) fn is_js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000d}'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_typescript_contract() {
        assert_eq!(DEFAULT_SESSION_TITLE, "New session");
        assert_eq!(UNTITLED_SESSION_TITLE, "Untitled session");
        assert_eq!(SESSION_TITLE_LIMIT, 60);
    }

    #[test]
    fn sanitize_replaces_controls_and_trims_js_whitespace() {
        assert_eq!(
            sanitize_session_title("\u{0000}alpha\u{001f}beta\u{007f}").as_ref(),
            "alpha beta"
        );
        assert_eq!(
            sanitize_session_title("  keep  inner\tspaces  ").as_ref(),
            "keep  inner spaces"
        );
        assert_eq!(
            sanitize_session_title("\u{feff}\u{00a0}Hi\u{3000}").as_ref(),
            "Hi"
        );
        // U+0085 是 Unicode White_Space，但不在 ECMAScript trim 的集合里。
        assert_eq!(
            sanitize_session_title("\u{0085}Hi\u{0085}").as_ref(),
            "\u{0085}Hi\u{0085}"
        );
        assert!(matches!(
            sanitize_session_title("plain text"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(sanitize_session_title("\u{0007}x"), Cow::Owned(_)));
    }

    #[test]
    fn first_line_truncates_by_code_points_and_appends_ellipsis() {
        assert_eq!(first_line("hello\nworld", 60).as_ref(), "hello");
        assert_eq!(first_line("😀😀😀😀\nrest", 3).as_ref(), "😀😀😀…");
        assert_eq!(first_line("你好世界", 2).as_ref(), "你好…");
        assert_eq!(first_line("abcdef", 4).as_ref(), "abcd…");
        assert_eq!(first_line("abcdef", 6).as_ref(), "abcdef");
        assert_eq!(first_line("abc", 0).as_ref(), "…");
        assert_eq!(first_line("", 0).as_ref(), "");
        assert_eq!(first_line("\nnext", 60).as_ref(), "");
        assert_eq!(first_line("hello\r\nworld", 60).as_ref(), "hello\r");
        assert!(matches!(first_line("abc", 3), Cow::Borrowed(_)));
    }

    #[test]
    fn first_user_text_skips_bad_and_unrelated_lines() {
        let lines = [
            "",
            "   ",
            "not json",
            r#"{"type":"session.created","payload":{"title":"t"}}"#,
            r#"["user.input",{"text":"array"}]"#,
            r#"{"type":"user.input","payload":null}"#,
            r#"{"type":"user.input","payload":"text"}"#,
            r#"{"type":"user.input","payload":{"text":123}}"#,
            r#"{"payload":{"text":"no type"}}"#,
            r#"{"type":"other","payload":{"text":"wrong"}}"#,
            r#"{"type":"user.input","payload":{"text":"first"}}"#,
            r#"{"type":"user.input","payload":{"text":"second"}}"#,
        ];
        assert_eq!(
            first_user_text_from_lines(&lines[..]).as_deref(),
            Some("first")
        );
    }

    #[test]
    fn first_user_text_accepts_empty_text_and_decodes_escapes() {
        let empty = [r#"{"type":"user.input","payload":{"text":""}}"#];
        assert_eq!(first_user_text_from_lines(&empty[..]).as_deref(), Some(""));

        let escaped = [
            r#"{"payload":{"meta":{"nested":[1,2,3]},"text":"\u4f60\u597d\nworld"},"type":"user.input","ts":"x"}"#,
        ];
        assert_eq!(
            first_user_text_from_lines(&escaped[..]).as_deref(),
            Some("你好\nworld")
        );
        assert_eq!(first_user_text_from_lines::<&str>(&[]), None);
    }

    #[test]
    fn resolve_prefers_explicit_created_title_without_truncating() {
        assert_eq!(
            resolve_session_title("  Code review\n", Some("审查我的提交")),
            "Code review"
        );
        let long = "x".repeat(80);
        assert_eq!(resolve_session_title(&long, Some("ignored")), long);
    }

    #[test]
    fn resolve_derives_first_line_or_falls_back_to_untitled() {
        assert_eq!(
            resolve_session_title(
                DEFAULT_SESSION_TITLE,
                Some("帮我写一个贪吃蛇游戏\n附带排行榜")
            ),
            "帮我写一个贪吃蛇游戏"
        );
        assert_eq!(
            resolve_session_title("", Some("  \nsecond line")),
            UNTITLED_SESSION_TITLE
        );
        assert_eq!(
            resolve_session_title("  \t\n", None),
            UNTITLED_SESSION_TITLE
        );
        assert_eq!(
            resolve_session_title("new session", Some("kept")),
            "new session"
        );
        assert_eq!(
            resolve_session_title(DEFAULT_SESSION_TITLE, Some("")),
            UNTITLED_SESSION_TITLE
        );
        assert_eq!(
            resolve_session_title("\u{0000}New session\u{007f}", Some("\u{0001}\u{0002}")),
            UNTITLED_SESSION_TITLE
        );
    }

    #[test]
    fn resolve_truncates_derived_title_by_code_points_after_first_line() {
        let sixty_emoji = "😀".repeat(60);
        let oversized = format!("{sixty_emoji}tail\nsecond");
        let mut expected = sixty_emoji.clone();
        expected.push('…');
        assert_eq!(
            resolve_session_title(DEFAULT_SESSION_TITLE, Some(&oversized)),
            expected
        );

        let exact = "a".repeat(60);
        assert_eq!(
            resolve_session_title(DEFAULT_SESSION_TITLE, Some(&format!("{exact}\nmore"))),
            exact
        );

        let sixty_one = "你".repeat(61);
        let mut expected = "你".repeat(60);
        expected.push('…');
        assert_eq!(
            resolve_session_title(DEFAULT_SESSION_TITLE, Some(&sixty_one)),
            expected
        );
    }

    #[test]
    fn unnamed_sentinel_matches_empty_and_default_after_sanitization() {
        assert!(is_unnamed_session_title(""));
        assert!(is_unnamed_session_title("  \n"));
        assert!(is_unnamed_session_title(DEFAULT_SESSION_TITLE));
        assert!(is_unnamed_session_title("\tNew session\u{007f}"));
        assert!(!is_unnamed_session_title("New  session"));
        assert!(!is_unnamed_session_title("new session"));
        assert!(!is_unnamed_session_title("Code review"));
    }
}
