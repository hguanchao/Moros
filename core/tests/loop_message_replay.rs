//! `message_replay` 行为：移植 TS `message-replay.test.ts` 并补充工具配对、失败计数与解析用例。

use std::sync::{Arc, Mutex};

use moros_core::agent_loop::{
    LoadImageFn, create_user_message, parse_tool_calls, replay_messages, replay_messages_with_limit,
};
use moros_core::events::{
    BreakpointPausedPayload, BreakpointReason, CompactionDonePayload, Event, EventRecord,
    ImageMediaType, LlmResponsePayload, ToolResultPayload, Usage, UserInputImage, UserInputPayload,
};
use moros_core::llm::{CanonicalMessage, CanonicalPart, UserContent};
use serde_json::{Value as JsonValue, json};

const MB: u32 = 1024 * 1024;
const TS: &str = "2026-01-01T00:00:00.000Z";

fn record(seq: u64, event: Event) -> EventRecord {
    EventRecord {
        seq,
        ts: TS.to_owned(),
        corr: None,
        event,
    }
}

fn input_image(attachment_id: &str, bytes: u32) -> UserInputImage {
    UserInputImage {
        attachment_id: attachment_id.to_owned(),
        media_type: ImageMediaType::Png,
        width: 100,
        height: 100,
        bytes,
        source_url: None,
    }
}

fn input_event(seq: u64, text: &str, images: Vec<UserInputImage>) -> EventRecord {
    record(
        seq,
        Event::UserInput {
            payload: UserInputPayload {
                text: text.to_owned(),
                images: (!images.is_empty()).then_some(images),
                replaces_input_seq: None,
            },
        },
    )
}

fn response_event(seq: u64, text: &str, tool_calls: Vec<JsonValue>) -> EventRecord {
    record(
        seq,
        Event::LlmResponse {
            payload: LlmResponsePayload {
                text: text.to_owned(),
                reasoning: None,
                tool_calls,
                consumed_task_ids: None,
                usage: Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                    ..Usage::default()
                },
                stop_reason: "stop".to_owned(),
            },
        },
    )
}

fn tool_result_event(
    seq: u64,
    tool_call_id: &str,
    tool: &str,
    result: &str,
    is_error: bool,
    images: Option<Vec<UserInputImage>>,
) -> EventRecord {
    record(
        seq,
        Event::ToolResult {
            payload: ToolResultPayload {
                tool: tool.to_owned(),
                result: result.to_owned(),
                is_error,
                tool_call_id: tool_call_id.to_owned(),
                elapsed_ms: None,
                spill_path: None,
                truncated: None,
                images,
            },
        },
    )
}

fn compaction_event(seq: u64, from_seq: u64, to_seq: u64, summary: &str) -> EventRecord {
    record(
        seq,
        Event::CompactionDone {
            payload: CompactionDonePayload {
                from_seq,
                to_seq,
                summary_chars: summary.chars().count() as u64,
                compacted_tokens: None,
                summary: summary.to_owned(),
            },
        },
    )
}

fn parts_of(message: &CanonicalMessage) -> &[CanonicalPart] {
    let CanonicalMessage::User {
        content: UserContent::Parts(parts),
    } = message
    else {
        return &[];
    };
    parts
}

fn recording_loader() -> (LoadImageFn, Arc<Mutex<Vec<String>>>) {
    let loaded = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&loaded);
    let loader: LoadImageFn = Arc::new(move |image| {
        let attachment_id = image.attachment_id.clone();
        let sink = Arc::clone(&sink);
        Box::pin(async move {
            sink.lock().unwrap().push(attachment_id);
            Ok("AAAA".to_owned())
        })
    });
    (loader, loaded)
}

#[tokio::test]
async fn compaction_folds_messages_and_maps_summary_seq_to_range_end() {
    let records = vec![
        input_event(1, "first", vec![]),
        response_event(2, "first answer", vec![]),
        input_event(3, "second", vec![]),
        response_event(4, "second answer", vec![]),
        compaction_event(5, 1, 2, "summary of first turn"),
    ];
    let replayed = replay_messages(&records, None).await.unwrap();
    assert_eq!(replayed.messages.len(), 3);
    assert_eq!(replayed.seqs.len(), 3);
    assert_eq!(
        replayed.messages[0],
        CanonicalMessage::System {
            content: "Earlier conversation summary:\nsummary of first turn".to_owned()
        }
    );
    assert_eq!(replayed.seqs, vec![2, 3, 4]);
    assert_eq!(replayed.turns, 2);
    assert_eq!(replayed.last_seq, 5);
}

#[tokio::test]
async fn second_compaction_uses_folded_seqs_for_range() {
    let records = vec![
        input_event(1, "first", vec![]),
        response_event(2, "first answer", vec![]),
        input_event(3, "second", vec![]),
        response_event(4, "second answer", vec![]),
        compaction_event(5, 1, 2, "first summary"),
        compaction_event(6, 1, 4, "second summary"),
    ];
    let replayed = replay_messages(&records, None).await.unwrap();
    assert_eq!(
        replayed.messages,
        vec![CanonicalMessage::System {
            content: "Earlier conversation summary:\nsecond summary".to_owned()
        }]
    );
    assert_eq!(replayed.seqs, vec![4]);
}

#[tokio::test]
async fn compaction_trims_summary_and_skips_unmatched_range() {
    let records = vec![
        input_event(1, "hello", vec![]),
        compaction_event(2, 10, 20, "ignored"),
        compaction_event(3, 1, 1, "  first summary \n"),
    ];
    let replayed = replay_messages(&records, None).await.unwrap();
    assert_eq!(
        replayed.messages,
        vec![CanonicalMessage::System {
            content: "Earlier conversation summary:\nfirst summary".to_owned()
        }]
    );
    assert_eq!(replayed.seqs, vec![1]);
    assert_eq!(replayed.last_seq, 3);
}

#[tokio::test]
async fn restores_responses_item_id_for_later_requests() {
    let events = vec![
        response_event(
            1,
            "",
            vec![json!({
                "id": "call_abc",
                "name": "bash",
                "arguments": { "command": "ls" },
                "itemId": "fc_123"
            })],
        ),
        tool_result_event(2, "call_abc", "bash", "ok", false, None),
    ];
    let replayed = replay_messages(&events, None).await.unwrap();
    let CanonicalMessage::Assistant {
        tool_calls: Some(calls),
        ..
    } = &replayed.messages[0]
    else {
        panic!("expected assistant tool calls");
    };
    assert_eq!(calls[0].id, "call_abc");
    assert_eq!(calls[0].item_id.as_deref(), Some("fc_123"));
    assert_eq!(replayed.pending_calls.len(), 0);
}

#[tokio::test]
async fn only_images_within_budget_are_loaded_and_older_images_become_placeholders() {
    let records = vec![
        input_event(1, "", vec![input_image("a", 12 * MB)]),
        input_event(2, "", vec![input_image("b", 12 * MB)]),
        input_event(3, "", vec![input_image("c", 12 * MB)]),
    ];
    let (loader, loaded) = recording_loader();
    let replayed = replay_messages(&records, Some(&loader)).await.unwrap();
    assert_eq!(*loaded.lock().unwrap(), vec!["c".to_owned()]);
    assert_eq!(replayed.messages.len(), 3);
    let first = parts_of(&replayed.messages[0]);
    assert_eq!(first.len(), 1);
    assert!(matches!(
        &first[0],
        CanonicalPart::Text { text } if text.contains("image omitted")
    ));
}

#[tokio::test]
async fn retained_images_keep_original_order_and_omitted_ones_stay_text() {
    let records = vec![
        input_event(1, "看这张", vec![input_image("a", 20 * MB)]),
        input_event(
            2,
            "再看这两张",
            vec![input_image("b", 8 * MB), input_image("c", 8 * MB)],
        ),
    ];
    let (loader, loaded) = recording_loader();
    let replayed = replay_messages(&records, Some(&loader)).await.unwrap();
    assert_eq!(
        *loaded.lock().unwrap(),
        vec!["b".to_owned(), "c".to_owned()]
    );

    let second = parts_of(&replayed.messages[1]);
    assert_eq!(second.len(), 3);
    assert!(matches!(&second[0], CanonicalPart::Text { .. }));
    assert!(matches!(&second[1], CanonicalPart::Image { .. }));
    assert!(matches!(&second[2], CanonicalPart::Image { .. }));

    let first = parts_of(&replayed.messages[0]);
    assert_eq!(first.len(), 2);
    assert!(matches!(&first[0], CanonicalPart::Text { .. }));
    assert!(matches!(&first[1], CanonicalPart::Text { .. }));
}

#[tokio::test]
async fn text_only_conversation_never_calls_image_loader() {
    let loader: LoadImageFn = Arc::new(|_| Box::pin(async { Err("should not load".to_owned()) }));
    let replayed = replay_messages(&[input_event(1, "hello", vec![])], Some(&loader))
        .await
        .unwrap();
    assert_eq!(
        replayed.messages[0],
        CanonicalMessage::User {
            content: UserContent::Text("hello".to_owned())
        }
    );
}

#[tokio::test]
async fn tool_results_follow_model_call_order_not_completion_order() {
    let events = vec![
        response_event(
            1,
            "",
            vec![
                json!({ "id": "call_1", "name": "first", "arguments": {} }),
                json!({ "id": "call_2", "name": "second", "arguments": {} }),
            ],
        ),
        tool_result_event(2, "call_2", "second", "second result", false, None),
        tool_result_event(3, "call_1", "first", "first result", false, None),
        response_event(4, "done", vec![]),
    ];
    let replayed = replay_messages(&events, None).await.unwrap();
    assert_eq!(replayed.messages.len(), 4);
    assert_eq!(
        replayed.messages[1],
        CanonicalMessage::Tool {
            tool_call_id: "call_1".to_owned(),
            content: "first result".to_owned(),
            is_error: None,
        }
    );
    assert_eq!(
        replayed.messages[2],
        CanonicalMessage::Tool {
            tool_call_id: "call_2".to_owned(),
            content: "second result".to_owned(),
            is_error: None,
        }
    );
    assert_eq!(
        replayed.messages[3],
        CanonicalMessage::Assistant {
            content: "done".to_owned(),
            tool_calls: None,
        }
    );
    assert_eq!(replayed.seqs, vec![1, 3, 2, 4]);
    assert_eq!(replayed.turns, 2);
    assert_eq!(replayed.consecutive_failures, 0);
}

#[tokio::test]
async fn tool_result_images_replay_as_trailing_user_message_with_same_seq() {
    let events = vec![
        response_event(
            1,
            "",
            vec![json!({ "id": "call_1", "name": "bash", "arguments": {} })],
        ),
        tool_result_event(
            2,
            "call_1",
            "bash",
            "ok",
            false,
            Some(vec![input_image("shot", 4)]),
        ),
    ];
    let (loader, loaded) = recording_loader();
    let replayed = replay_messages(&events, Some(&loader)).await.unwrap();
    assert_eq!(*loaded.lock().unwrap(), vec!["shot".to_owned()]);
    assert_eq!(replayed.messages.len(), 3);
    assert_eq!(
        replayed.messages[1],
        CanonicalMessage::Tool {
            tool_call_id: "call_1".to_owned(),
            content: "ok".to_owned(),
            is_error: None,
        }
    );
    let parts = parts_of(&replayed.messages[2]);
    assert_eq!(parts.len(), 2);
    assert_eq!(
        parts[0],
        CanonicalPart::Text {
            text: "Tool bash returned 1 image(s).".to_owned()
        }
    );
    assert!(matches!(&parts[1], CanonicalPart::Image { .. }));
    assert_eq!(replayed.seqs, vec![1, 2, 2]);
}

#[tokio::test]
async fn missing_image_loader_reports_exact_error() {
    let events = vec![input_event(1, "look", vec![input_image("a", 4)])];
    let error = replay_messages(&events, None).await.unwrap_err();
    assert_eq!(error, "Image attachment loader is not configured");
}

#[tokio::test]
async fn circuit_break_flushes_error_results_and_sets_failure_limit() {
    let events = vec![
        response_event(
            1,
            "",
            vec![json!({ "id": "call_1", "name": "bash", "arguments": {} })],
        ),
        tool_result_event(2, "call_1", "bash", "boom", true, None),
        record(
            3,
            Event::BreakpointPaused {
                payload: BreakpointPausedPayload {
                    reason: BreakpointReason::CircuitBreak,
                },
            },
        ),
    ];
    let replayed = replay_messages_with_limit(&events, None, 2).await.unwrap();
    assert_eq!(
        replayed.messages[1],
        CanonicalMessage::Tool {
            tool_call_id: "call_1".to_owned(),
            content: "boom".to_owned(),
            is_error: Some(true),
        }
    );
    assert_eq!(replayed.consecutive_failures, 2);
    assert!(replayed.pending_calls.is_empty());
}

#[tokio::test]
async fn orphan_tool_results_update_consecutive_failures_immediately() {
    let events = vec![
        input_event(1, "hello", vec![]),
        tool_result_event(2, "missing_1", "bash", "boom", true, None),
        tool_result_event(3, "missing_2", "bash", "boom again", true, None),
        tool_result_event(4, "missing_3", "bash", "ok", false, None),
    ];
    let replayed = replay_messages(&events, None).await.unwrap();
    assert_eq!(replayed.consecutive_failures, 0);
    assert_eq!(replayed.messages.len(), 1);
}

#[test]
fn parse_tool_calls_skips_malformed_entries_and_empty_item_id() {
    let calls = parse_tool_calls(&[
        json!({
            "id": "a",
            "name": "bash",
            "arguments": { "command": "ls" },
            "itemId": "fc_1"
        }),
        json!({ "id": "b", "name": "bad", "arguments": [] }),
        json!("not an object"),
        json!({ "id": "c", "name": "empty_item", "arguments": {}, "itemId": "" }),
        json!({ "id": 1, "name": "bad_id", "arguments": {} }),
    ]);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].id, "a");
    assert_eq!(calls[0].item_id.as_deref(), Some("fc_1"));
    assert_eq!(calls[1].id, "c");
    assert_eq!(calls[1].item_id, None);
}

#[tokio::test]
async fn create_user_message_without_images_returns_text() {
    let message = create_user_message("hi", &[], None, None).await.unwrap();
    assert_eq!(
        message,
        CanonicalMessage::User {
            content: UserContent::Text("hi".to_owned())
        }
    );
}
