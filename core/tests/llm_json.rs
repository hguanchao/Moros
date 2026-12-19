use moros_core::llm::{as_object, is_retryable, object_at, parse_json_object, string_at};
use serde_json::{Value, json};

fn assert_non_retryable_error(error: &moros_core::llm::ProviderError, message: &str) {
    assert_eq!(error.message, message);
    assert_eq!(error.to_string(), message);
    assert_eq!(error.status, None);
    assert_eq!(error.retryable, Some(false));
    assert_eq!(error.error_type, None);
    assert!(error.headers.is_none());
    assert!(!is_retryable(error));
}

#[test]
fn parse_json_object_returns_object_and_reads_fields() {
    let object = parse_json_object(
        r#"{"b": 1, "a": "text", "empty": "", "nested": {"flag": true}, "list": [1, 2], "nullable": null}"#,
        "invalid json",
    )
    .unwrap();

    assert_eq!(object.get("b").and_then(Value::as_i64), Some(1));
    assert_eq!(string_at(&object, "a"), Some("text"));
    assert_eq!(string_at(&object, "empty"), Some(""));
    assert_eq!(
        object_at(&object, "nested")
            .and_then(|nested| nested.get("flag"))
            .and_then(Value::as_bool),
        Some(true)
    );
    assert!(object_at(&object, "list").is_none());
    assert!(object_at(&object, "nullable").is_none());
    assert!(object_at(&object, "missing").is_none());
    assert!(string_at(&object, "b").is_none());
    assert!(string_at(&object, "list").is_none());
    assert!(string_at(&object, "missing").is_none());
}

#[test]
fn object_accessors_accept_nested_objects_and_reject_non_objects() {
    let object = parse_json_object(
        r#"{"message": {"usage": {"input_tokens": 3}}, "arr": [], "str": "x", "num": 1, "bool": true}"#,
        "invalid json",
    )
    .unwrap();

    let usage = object_at(&object, "message").and_then(|message| object_at(message, "usage"));
    assert_eq!(
        usage
            .and_then(|usage| usage.get("input_tokens"))
            .and_then(Value::as_i64),
        Some(3)
    );
    assert!(object_at(&object, "arr").is_none());
    assert!(object_at(&object, "str").is_none());
    assert!(object_at(&object, "num").is_none());
    assert!(object_at(&object, "bool").is_none());
    assert_eq!(string_at(&object, "str"), Some("x"));
    assert!(string_at(&object, "arr").is_none());
    assert!(string_at(&object, "num").is_none());
    assert!(string_at(&object, "bool").is_none());
    assert!(string_at(&object, "message").is_none());
}

#[test]
fn invalid_json_returns_non_retryable_provider_error_with_given_message() {
    for raw in [
        "",
        "{",
        "not json",
        r#"{"a":}"#,
        "{'a': 1}",
        "[1,]",
        r#"{"a": NaN}"#,
    ] {
        let error =
            parse_json_object(raw, "Chat Completions stream contained invalid JSON").unwrap_err();
        assert_non_retryable_error(&error, "Chat Completions stream contained invalid JSON");
    }
}

#[test]
fn valid_non_object_json_returns_same_provider_error() {
    for raw in ["[]", "[1,2]", "null", "true", "false", "0", r#""text""#] {
        let error = parse_json_object(raw, "Malformed arguments for tool read").unwrap_err();
        assert_non_retryable_error(&error, "Malformed arguments for tool read");
    }
}

#[test]
fn as_object_validates_and_borrows_object() {
    let object_value: Value = serde_json::from_str(r#"{"a": 1}"#).unwrap();
    let object = as_object(&object_value, "Expected object").unwrap();
    assert_eq!(object.get("a").and_then(Value::as_i64), Some(1));

    for value in [
        json!([]),
        json!([1]),
        json!(null),
        json!("x"),
        json!(1),
        json!(true),
    ] {
        let error = as_object(&value, "Expected object").unwrap_err();
        assert_non_retryable_error(&error, "Expected object");
    }
}

#[test]
fn duplicate_keys_use_last_value_and_unicode_is_preserved() {
    let object = parse_json_object(
        r#"{"path": "E:\\Projects\\Moros", "label": "中文", "a": 1, "a": 2}"#,
        "invalid json",
    )
    .unwrap();

    assert_eq!(string_at(&object, "path"), Some(r"E:\Projects\Moros"));
    assert_eq!(string_at(&object, "label"), Some("中文"));
    assert_eq!(object.get("a").and_then(Value::as_i64), Some(2));
}
