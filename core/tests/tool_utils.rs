use moros_core::tools::{
    TruncatedText, as_tool_arguments, truncate_utf8, utf8_boundary_end, utf8_boundary_start,
};
use serde_json::{Value, json};

#[test]
fn as_tool_arguments_returns_object_or_empty_map() {
    let object = json!({"path": "a.ts", "count": 3, "nested": {"ok": true}});
    let args = as_tool_arguments(&object);
    assert_eq!(args.len(), 3);
    assert_eq!(args.get("path").and_then(Value::as_str), Some("a.ts"));
    assert_eq!(args.get("count").and_then(Value::as_u64), Some(3));
    assert_eq!(
        args.get("nested")
            .and_then(Value::as_object)
            .map(|m| m.len()),
        Some(1)
    );
    assert!(std::ptr::eq(args, object.as_object().unwrap()));

    let empty_object = json!({});
    assert!(as_tool_arguments(&empty_object).is_empty());

    for value in [
        Value::Null,
        Value::Bool(true),
        json!(42),
        json!(1.5),
        json!("text"),
        json!([]),
        json!([{"path": "x"}]),
    ] {
        assert!(
            as_tool_arguments(&value).is_empty(),
            "non-object should narrow to empty map: {value:?}"
        );
    }
}

#[test]
fn utf8_boundary_end_handles_ascii_and_multibyte() {
    let ascii = b"hello";
    assert_eq!(utf8_boundary_end(ascii, 0), 0);
    assert_eq!(utf8_boundary_end(ascii, 3), 3);
    assert_eq!(utf8_boundary_end(ascii, 5), 5);
    assert_eq!(utf8_boundary_end(ascii, 99), 5);
    assert_eq!(utf8_boundary_end(b"", 7), 0);

    let hanzi = "汉字".as_bytes();
    assert_eq!(utf8_boundary_end(hanzi, 0), 0);
    assert_eq!(utf8_boundary_end(hanzi, 1), 0);
    assert_eq!(utf8_boundary_end(hanzi, 2), 0);
    assert_eq!(utf8_boundary_end(hanzi, 3), 3);
    assert_eq!(utf8_boundary_end(hanzi, 4), 3);
    assert_eq!(utf8_boundary_end(hanzi, 5), 3);
    assert_eq!(utf8_boundary_end(hanzi, 6), 6);
    assert_eq!(utf8_boundary_end(hanzi, 99), 6);

    let emoji = "😀".as_bytes();
    for end in 1..=3 {
        assert_eq!(utf8_boundary_end(emoji, end), 0, "end={end}");
    }
    assert_eq!(utf8_boundary_end(emoji, 4), 4);

    let mixed = "a汉b".as_bytes();
    assert_eq!(utf8_boundary_end(mixed, 1), 1);
    assert_eq!(utf8_boundary_end(mixed, 2), 1);
    assert_eq!(utf8_boundary_end(mixed, 3), 1);
    assert_eq!(utf8_boundary_end(mixed, 4), 4);
    assert_eq!(utf8_boundary_end(mixed, 5), 5);
}

#[test]
fn utf8_boundary_start_handles_ascii_and_multibyte() {
    let ascii = b"hello";
    assert_eq!(utf8_boundary_start(ascii, 0), 0);
    assert_eq!(utf8_boundary_start(ascii, 3), 3);
    assert_eq!(utf8_boundary_start(ascii, 5), 5);
    assert_eq!(utf8_boundary_start(ascii, 99), 5);
    assert_eq!(utf8_boundary_start(b"", 3), 0);

    let hanzi = "汉字".as_bytes();
    assert_eq!(utf8_boundary_start(hanzi, 0), 0);
    assert_eq!(utf8_boundary_start(hanzi, 1), 3);
    assert_eq!(utf8_boundary_start(hanzi, 2), 3);
    assert_eq!(utf8_boundary_start(hanzi, 3), 3);
    assert_eq!(utf8_boundary_start(hanzi, 4), 6);
    assert_eq!(utf8_boundary_start(hanzi, 5), 6);
    assert_eq!(utf8_boundary_start(hanzi, 6), 6);
    assert_eq!(utf8_boundary_start(hanzi, 99), 6);

    let emoji = "😀".as_bytes();
    assert_eq!(utf8_boundary_start(emoji, 0), 0);
    for start in 1..=4 {
        assert_eq!(utf8_boundary_start(emoji, start), 4, "start={start}");
    }
    assert_eq!(utf8_boundary_start(emoji, 99), 4);

    let mixed = "a汉b".as_bytes();
    assert_eq!(utf8_boundary_start(mixed, 0), 0);
    assert_eq!(utf8_boundary_start(mixed, 1), 1);
    assert_eq!(utf8_boundary_start(mixed, 2), 4);
    assert_eq!(utf8_boundary_start(mixed, 3), 4);
    assert_eq!(utf8_boundary_start(mixed, 4), 4);
    assert_eq!(utf8_boundary_start(mixed, 5), 5);
}

#[test]
fn truncate_utf8_returns_original_when_within_budget() {
    let cases = [
        ("", 0usize),
        ("hello", 5),
        ("hello", 10),
        ("汉字😀", 10),
        ("a汉b", 5),
    ];
    for (text, max_bytes) in cases {
        assert_eq!(
            truncate_utf8(text, max_bytes),
            TruncatedText {
                text: text.to_owned(),
                truncated: false,
            },
            "text={text:?}, max_bytes={max_bytes}"
        );
    }
    assert_eq!(
        truncate_utf8("", 5),
        TruncatedText {
            text: String::new(),
            truncated: false,
        }
    );
    assert_eq!(
        truncate_utf8("a", 100),
        TruncatedText {
            text: "a".to_owned(),
            truncated: false,
        }
    );
}

#[test]
fn truncate_utf8_cuts_on_char_boundaries() {
    let cases = [
        ("hello world", 5usize, "hello"),
        ("汉字😀", 0, ""),
        ("汉字😀", 1, ""),
        ("汉字😀", 2, ""),
        ("汉字😀", 3, "汉"),
        ("汉字😀", 4, "汉"),
        ("汉字😀", 5, "汉"),
        ("汉字😀", 6, "汉字"),
        ("汉字😀", 7, "汉字"),
        ("汉字😀", 8, "汉字"),
        ("汉字😀", 9, "汉字"),
        ("a汉b", 1, "a"),
        ("a汉b", 2, "a"),
        ("a汉b", 3, "a"),
        ("a汉b", 4, "a汉"),
        ("😀😀", 4, "😀"),
        ("😀😀", 5, "😀"),
        ("😀😀", 7, "😀"),
    ];
    for (text, max_bytes, expected) in cases {
        let result = truncate_utf8(text, max_bytes);
        assert_eq!(
            result,
            TruncatedText {
                text: expected.to_owned(),
                truncated: true,
            },
            "text={text:?}, max_bytes={max_bytes}"
        );
        assert!(!result.text.contains('\u{FFFD}'));
        assert!(result.text.len() <= max_bytes);
    }
}
