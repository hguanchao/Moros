use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use super::*;
use crate::events::{
    ApprovalRequestedPayload, ApprovalReviewedPayload, LlmResponsePayload, ReviewDecision, Risk,
    ToolCallPayload, ToolResultPayload, Usage, UserInputPayload,
};

fn user_input(text: &str) -> Event {
    Event::UserInput {
        payload: UserInputPayload {
            text: text.to_owned(),
            images: None,
            replaces_input_seq: None,
        },
    }
}

#[test]
fn options_constants_and_errors_match_contract() {
    assert_eq!(DURABLE_FLUSH_MS, 250);
    assert_eq!(HANDLE_IDLE_MS, 5_000);
    assert_eq!(EventStoreOptions::default().handle_idle_ms, 5_000);
    let options = EventStoreOptions::new()
        .with_handle_idle_ms(20)
        .with_now(|| "2026-12-20T00:00:00.000Z".to_owned());
    assert_eq!(options.handle_idle_ms, 20);
    assert_eq!((options.now.unwrap())(), "2026-12-20T00:00:00.000Z");

    assert_eq!(
        EventStoreError::InvalidJson { line: 2 }.to_string(),
        "Invalid event JSON at line 2"
    );
    assert_eq!(
        EventStoreError::InvalidSequence {
            line: 2,
            expected: 2,
            received: 3,
        }
        .to_string(),
        "Invalid event sequence at line 2: expected 2, received 3"
    );
    assert_eq!(
        EventStoreError::InvalidEvent {
            line: 1,
            message: "bad".into(),
        }
        .to_string(),
        "Invalid event at line 1: bad"
    );
}

#[test]
fn omit_background_content_masks_sensitive_payloads() {
    let mut response = Event::LlmResponse {
        payload: LlmResponsePayload {
            text: String::new(),
            reasoning: None,
            tool_calls: vec![
                serde_json::json!({
                    "id": "c1",
                    "name": "background_start",
                    "arguments": {"command": "secret", "cwd": "/x"},
                }),
                serde_json::json!({
                    "id": "c2",
                    "name": "background_send",
                    "arguments": {"taskId": "task-1", "input": "private-input"},
                }),
                serde_json::json!({
                    "id": "c3",
                    "name": "background_send",
                    "arguments": {"input": "no-task"},
                }),
                serde_json::json!({
                    "id": "c4",
                    "name": "read",
                    "arguments": {"path": "README.md"},
                }),
                serde_json::json!({"id": "c5", "name": 7, "arguments": {"x": 1}}),
                serde_json::json!("not-an-object"),
            ],
            consumed_task_ids: None,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                cache_read_tokens: None,
                cache_write_tokens: None,
            },
            stop_reason: "tool_use".into(),
        },
    };
    omit_background_content(&mut response);
    let Event::LlmResponse { payload } = response else {
        unreachable!();
    };
    assert_eq!(payload.tool_calls[0]["arguments"], serde_json::json!({}));
    assert_eq!(
        payload.tool_calls[1]["arguments"],
        serde_json::json!({"taskId": "task-1"})
    );
    assert_eq!(payload.tool_calls[2]["arguments"], serde_json::json!({}));
    assert_eq!(
        payload.tool_calls[3]["arguments"],
        serde_json::json!({"path": "README.md"})
    );
    assert_eq!(
        payload.tool_calls[4]["arguments"],
        serde_json::json!({"x": 1})
    );
    assert_eq!(payload.tool_calls[5], serde_json::json!("not-an-object"));
    assert!(
        !serde_json::to_string(&payload.tool_calls)
            .unwrap()
            .contains("secret")
    );

    let mut tool_call = Event::ToolCall {
        payload: ToolCallPayload {
            tool: "background_start".into(),
            args: serde_json::json!({"command": "private-command"}),
            tool_call_id: "call-1".into(),
        },
    };
    omit_background_content(&mut tool_call);
    let Event::ToolCall { payload } = tool_call else {
        unreachable!();
    };
    assert_eq!(payload.args, serde_json::json!({}));

    let mut approval = Event::ApprovalRequested {
        payload: ApprovalRequestedPayload {
            id: "a-1".into(),
            tool: "background_send".into(),
            args: serde_json::json!({"taskId": "task-1", "input": "private-input"}),
            reason: "private-input".into(),
            risk: None,
        },
    };
    omit_background_content(&mut approval);
    let Event::ApprovalRequested { payload } = approval else {
        unreachable!();
    };
    assert_eq!(payload.args, serde_json::json!({"taskId": "task-1"}));
    assert_eq!(payload.reason, "Tool requires approval: background_send");

    let mut normal_approval = Event::ApprovalRequested {
        payload: ApprovalRequestedPayload {
            id: "a-2".into(),
            tool: "bash".into(),
            args: serde_json::json!({"command": "rm -rf build"}),
            reason: "needs approval".into(),
            risk: None,
        },
    };
    omit_background_content(&mut normal_approval);
    let Event::ApprovalRequested { payload } = normal_approval else {
        unreachable!();
    };
    assert_eq!(payload.args, serde_json::json!({"command": "rm -rf build"}));
    assert_eq!(payload.reason, "needs approval");

    let mut reviewed = Event::ApprovalReviewed {
        payload: ApprovalReviewedPayload {
            tool: "background_start".into(),
            risk: Risk::High,
            decision: ReviewDecision::Allow,
            reason: "secret command".into(),
            model: None,
            latency_ms: None,
        },
    };
    omit_background_content(&mut reviewed);
    let Event::ApprovalReviewed { payload } = reviewed else {
        unreachable!();
    };
    assert_eq!(payload.reason, "Background command review");

    let mut normal_reviewed = Event::ApprovalReviewed {
        payload: ApprovalReviewedPayload {
            tool: "bash".into(),
            risk: Risk::High,
            decision: ReviewDecision::Deny,
            reason: "dangerous".into(),
            model: None,
            latency_ms: None,
        },
    };
    omit_background_content(&mut normal_reviewed);
    let Event::ApprovalReviewed { payload } = normal_reviewed else {
        unreachable!();
    };
    assert_eq!(payload.reason, "dangerous");

    for (tool, is_error, expected) in [
        ("background_logs", false, BACKGROUND_OUTPUT_OMITTED),
        ("background_logs", true, "error output"),
        ("bash", false, "regular output"),
    ] {
        let mut result = Event::ToolResult {
            payload: ToolResultPayload {
                tool: tool.into(),
                result: if tool == "background_logs" && is_error {
                    "error output".into()
                } else if tool == "bash" {
                    "regular output".into()
                } else {
                    "private-output".into()
                },
                is_error,
                tool_call_id: "call-1".into(),
                elapsed_ms: None,
                spill_path: None,
                truncated: None,
                images: None,
            },
        };
        omit_background_content(&mut result);
        let Event::ToolResult { payload } = result else {
            unreachable!();
        };
        assert_eq!(payload.result, expected);
    }
}

#[tokio::test]
async fn flush_timer_syncs_dirty_state_without_closing_handle() {
    let directory = tempfile::tempdir().unwrap();
    let store = EventStore::new(directory.path().join("stream.jsonl"));
    store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();
    {
        let state = store.inner.state.lock().await;
        assert!(state.dirty);
        assert!(state.handle.is_some());
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        {
            let state = store.inner.state.lock().await;
            if !state.dirty {
                assert!(state.handle.is_some());
                break;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "flush timer did not clear dirty state"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    store.close().await;
    let state = store.inner.state.lock().await;
    assert!(state.handle.is_none());
}

#[tokio::test]
async fn idle_timer_flushes_and_closes_handle_then_reopens_on_append() {
    let directory = tempfile::tempdir().unwrap();
    let store = EventStore::with_options(
        directory.path().join("stream.jsonl"),
        EventStoreOptions::new().with_handle_idle_ms(20),
    );
    store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        {
            let state = store.inner.state.lock().await;
            if state.handle.is_none() && !state.dirty {
                break;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "idle timer did not close the handle and flush"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let second = store
        .append(NewEvent::new(user_input("two")))
        .await
        .unwrap();
    assert_eq!(second.seq, 2);
    store.close().await;
    let lines = std::fs::read_to_string(directory.path().join("stream.jsonl")).unwrap();
    assert_eq!(lines.lines().count(), 2);
}

#[tokio::test]
async fn listener_panic_warns_without_failing_append_or_blocking_other_listeners() {
    let directory = tempfile::tempdir().unwrap();
    let warnings = Arc::new(StdMutex::new(Vec::<String>::new()));
    let collected = Arc::clone(&warnings);
    let store = EventStore::with_options(
        directory.path().join("stream.jsonl"),
        EventStoreOptions::new().with_recovery_warning(move |message| {
            collected.lock().unwrap().push(message.to_owned());
        }),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let second_calls = Arc::clone(&calls);
    let _first = store.subscribe(|_| panic!("listener boom"));
    let _second = store.subscribe(move |_| {
        second_calls.fetch_add(1, AtomicOrdering::SeqCst);
    });

    let record = store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();
    assert_eq!(record.seq, 1);
    assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            warnings[0],
            "Event listener failed after appending seq 1: listener boom"
        );
    }
    store.close().await;
}

#[test]
fn utc_timestamp_formats_epoch_and_known_date() {
    assert_eq!(format_iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    assert_eq!(
        format_iso8601(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
        "2023-11-14T22:13:20.123Z"
    );
}
