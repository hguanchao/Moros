use std::borrow::Cow;

use moros_core::session::{
    DEFAULT_SESSION_TITLE, SESSION_TITLE_LIMIT, UNTITLED_SESSION_TITLE, first_line,
    first_user_text_from_lines, is_unnamed_session_title, resolve_session_title,
    sanitize_session_title,
};

#[test]
fn public_title_helpers_match_typescript_examples() {
    assert_eq!(DEFAULT_SESSION_TITLE, "New session");
    assert_eq!(UNTITLED_SESSION_TITLE, "Untitled session");
    assert_eq!(SESSION_TITLE_LIMIT, 60);

    assert_eq!(
        resolve_session_title(
            DEFAULT_SESSION_TITLE,
            Some("帮我写一个贪吃蛇游戏\n附带排行榜")
        ),
        "帮我写一个贪吃蛇游戏"
    );
    assert_eq!(
        resolve_session_title("Code review", Some("审查我的提交")),
        "Code review"
    );
    assert_eq!(
        resolve_session_title(DEFAULT_SESSION_TITLE, None),
        UNTITLED_SESSION_TITLE
    );
    assert_eq!(
        sanitize_session_title("\u{0000}Hello\u{001f}World\u{007f}").as_ref(),
        "Hello World"
    );
    assert!(is_unnamed_session_title("\tNew session\n"));
    assert!(!is_unnamed_session_title("Code review"));
}

#[test]
fn extracts_first_user_text_from_head_window_jsonl() {
    let lines = vec![
        r#"{"seq":1,"type":"session.created","payload":{"projectRoot":"E:/p","title":"New session"}}"#
            .to_string(),
        r#"{"seq":2,"type":"user.input","payload":{"text":"truncated"#.to_string(),
        r#"{"seq":3,"type":"user.input","payload":{"text":"帮我写\n第二行","attachments":[]}}"#
            .to_string(),
        r#"{"seq":4,"type":"user.input","payload":{"text":"later"}}"#.to_string(),
    ];

    let extracted = first_user_text_from_lines(&lines);
    assert_eq!(extracted.as_deref(), Some("帮我写\n第二行"));
    assert_eq!(
        resolve_session_title(DEFAULT_SESSION_TITLE, extracted.as_deref()),
        "帮我写"
    );
}

#[test]
fn empty_user_text_is_found_but_resolves_to_untitled() {
    let lines = [
        r#"{"type":"session.created","payload":{"title":"New session"}}"#,
        r#"{"type":"user.input","payload":{"text":""}}"#,
        r#"{"type":"user.input","payload":{"text":"later"}}"#,
    ];

    let extracted = first_user_text_from_lines(&lines[..]);
    assert_eq!(extracted.as_deref(), Some(""));
    assert_eq!(
        resolve_session_title(DEFAULT_SESSION_TITLE, extracted.as_deref()),
        UNTITLED_SESSION_TITLE
    );
    assert_eq!(
        resolve_session_title(DEFAULT_SESSION_TITLE, Some("  \nsecond line")),
        UNTITLED_SESSION_TITLE
    );
}

#[test]
fn unicode_truncation_counts_code_points_not_utf16_units() {
    assert_eq!(first_line("😀😀😀😀", 3).as_ref(), "😀😀😀…");

    let input = "你".repeat(61);
    let title = resolve_session_title(DEFAULT_SESSION_TITLE, Some(&input));
    let mut expected = "你".repeat(60);
    expected.push('…');
    assert_eq!(title, expected);
    assert_eq!(title.chars().count(), 61);

    let explicit = "x".repeat(80);
    assert_eq!(
        resolve_session_title(&explicit, Some(&input)),
        explicit,
        "显式 created title 不经过 60 码位截断"
    );
}

#[test]
fn clean_values_borrow_without_allocating() {
    assert!(matches!(
        sanitize_session_title("plain session title"),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        first_line("plain title\nmore", 60),
        Cow::Borrowed(_)
    ));
    let long = "a".repeat(61);
    assert!(matches!(first_line(&long, 60), Cow::Owned(_)));
}
