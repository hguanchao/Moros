use super::*;

#[test]
fn test_model_request_is_strictly_validated() {
    assert!(parse_test_model_request(&json!(null)).is_err());
    assert!(
        parse_test_model_request(&json!({
            "api": "chat-completions", "baseUrl": "https://x.test/v1", "modelId": "m", "extra": 1
        }))
        .is_err()
    );
    assert!(parse_test_model_request(&json!({
        "api": "chat-completions", "baseUrl": "https://x.test/v1", "modelId": "m", "timeoutMs": 999
    }))
    .is_err());
    let parsed = parse_test_model_request(&json!({
        "api": "chat-completions", "baseUrl": "https://x.test/v1", "modelId": "m", "timeoutMs": 5000
    }))
    .unwrap();
    assert_eq!(parsed.model_id, "m");
    assert_eq!(parsed.timeout_ms, Some(5000));
    assert!(matches!(parsed.api, ProviderApi::ChatCompletions));
}

#[test]
fn trace_groups_user_input_and_tool_steps() {
    use moros_core::events::{Event, EventRecord, UserInputPayload};
    let make = |seq: u64, event: Event| EventRecord {
        seq,
        ts: "2026-01-01T00:00:00.000Z".to_owned(),
        event,
        corr: None,
    };
    let events = vec![
        make(
            1,
            Event::UserInput {
                payload: UserInputPayload {
                    text: "hello".into(),
                    images: None,
                    replaces_input_seq: None,
                },
            },
        ),
        make(
            2,
            Event::Error {
                payload: moros_core::events::ErrorPayload {
                    kind: "run".into(),
                    message: "boom".into(),
                    recoverable: false,
                    status: None,
                    error_type: None,
                },
            },
        ),
    ];
    let trace = build_trace(&events);
    let turns = trace.as_array().unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["prompt"], "hello");
    assert_eq!(turns[0]["steps"].as_array().unwrap().len(), 1);
    assert_eq!(turns[0]["steps"][0]["kind"], "error");
}
