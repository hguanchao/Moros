//! 会话事件流（`session/event_store`）集成测试：原 TS 事件流契约 + 恢复/分页/投影/脱敏/管线端口。

use std::io::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moros_core::events::{
    ApprovalRequestedPayload, ApprovalReviewedPayload, Event, EventRecord, LlmResponsePayload,
    ReviewDecision, Risk, SessionRenamedPayload, ToolCallPayload, ToolResultPayload, Usage,
    UserInputPayload,
};
use moros_core::harness::pipeline::PipelineEventSink;
use moros_core::session::{
    EventPageOptions, EventReadOptions, EventStore, EventStoreError, EventStoreOptions, NewEvent,
};
use serde_json::json;

fn user_input(text: &str) -> Event {
    Event::UserInput {
        payload: UserInputPayload {
            text: text.to_owned(),
            images: None,
            replaces_input_seq: None,
        },
    }
}

fn replacing_input(text: &str, target: u64) -> Event {
    Event::UserInput {
        payload: UserInputPayload {
            text: text.to_owned(),
            images: None,
            replaces_input_seq: Some(target),
        },
    }
}

fn event_line(seq: u64, event: Event) -> String {
    serde_json::to_string(&EventRecord {
        seq,
        ts: format!("2026-12-20T00:00:{seq:02}.000Z"),
        corr: None,
        event,
    })
    .unwrap()
}

fn fixed_clock() -> EventStoreOptions {
    EventStoreOptions::new().with_now(|| "2026-12-20T00:00:00.000Z".to_owned())
}

fn collecting_warnings() -> (
    Arc<Mutex<Vec<String>>>,
    impl Fn(&str) + Send + Sync + 'static,
) {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let collected = Arc::clone(&warnings);
    (warnings, move |message: &str| {
        collected.lock().unwrap().push(message.to_owned());
    })
}

#[tokio::test]
async fn append_is_immediately_readable_and_flush_durable_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::with_options(&path, fixed_clock());

    let first = store
        .append(NewEvent::new(user_input("第一条")))
        .await
        .unwrap();
    let second = store
        .append(NewEvent::new(user_input("第二条")).with_corr("corr-2"))
        .await
        .unwrap();

    assert_eq!(first.seq, 1);
    assert_eq!(first.ts, "2026-12-20T00:00:00.000Z");
    assert_eq!(first.corr, None);
    assert_eq!(second.seq, 2);
    assert_eq!(second.corr.as_deref(), Some("corr-2"));
    assert_eq!(store.last_seq(), 2);

    store.flush_durable().await.unwrap();
    store.flush_durable().await.unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.trim().split('\n').collect();
    assert_eq!(lines.len(), 2);
    let parsed: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(parsed["payload"]["text"], "第二条");
    assert_eq!(parsed["corr"], "corr-2");
    assert!(!lines[0].contains("corr"));
    assert_eq!(
        *store.read(EventReadOptions::default()).await.unwrap(),
        vec![first, second]
    );
    store.close().await;
}

#[tokio::test]
async fn truncated_trailing_bytes_are_discarded_with_warning_and_stream_continues() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let complete = event_line(1, user_input("完整事件"));
    std::fs::write(
        &path,
        format!("{complete}\n{{\"type\":\"user.input\",\"seq\":2,\"ts\":\"2026-"),
    )
    .unwrap();

    let (warnings, callback) = collecting_warnings();
    let store = EventStore::with_options(
        &path,
        EventStoreOptions::new()
            .with_now(|| "2026-12-20T00:00:00.000Z".to_owned())
            .with_recovery_warning(callback),
    );
    let events = store.read(EventReadOptions::default()).await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].seq, 1);
    assert!(warnings.lock().unwrap().iter().any(|message| {
        message.contains("Truncated")
            && message.contains("incomplete trailing event bytes in")
            && message.contains(&path.display().to_string())
    }));

    let appended = store
        .append(NewEvent::new(user_input("崩溃后继续")))
        .await
        .unwrap();
    assert_eq!(appended.seq, 2);
    let lines = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        lines.trim().split('\n').count(),
        2,
        "actual file: {lines:?}"
    );
    store.close().await;

    let reopened = EventStore::new(&path);
    let reloaded = reopened.read(EventReadOptions::default()).await.unwrap();
    assert_eq!(reloaded.len(), 2);
    assert_eq!(reloaded[1].seq, 2);
    reopened.close().await;
}

#[tokio::test]
async fn non_contiguous_sequences_fail_load_with_expected_message() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let first = event_line(1, user_input("第 1 条"));
    let third = event_line(3, user_input("第 3 条"));
    std::fs::write(&path, format!("{first}\n{third}\n")).unwrap();

    let store = EventStore::new(&path);
    let error = store.read(EventReadOptions::default()).await.unwrap_err();
    match &error {
        EventStoreError::InvalidSequence {
            line,
            expected,
            received,
        } => {
            assert_eq!((*line, *expected, *received), (2, 2, 3));
        }
        other => panic!("expected InvalidSequence, got {other:?}"),
    }
    assert_eq!(
        error.to_string(),
        "Invalid event sequence at line 2: expected 2, received 3"
    );

    // 解析失败不缓存坏状态：修正文件后重新读取可恢复。
    let second = event_line(2, user_input("第 2 条"));
    std::fs::write(&path, format!("{first}\n{second}\n")).unwrap();
    let recovered = store.read(EventReadOptions::default()).await.unwrap();
    assert_eq!(recovered.len(), 2);
    assert_eq!(store.last_seq(), 2);
    store.close().await;
}

#[tokio::test]
async fn close_discards_handle_and_allows_continuing_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::new(&path);
    store
        .append(NewEvent::new(user_input("第一条")))
        .await
        .unwrap();
    store.close().await;
    store.close().await;
    let second = store
        .append(NewEvent::new(user_input("第二条")))
        .await
        .unwrap();
    store.close().await;

    assert_eq!(second.seq, 2);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.trim().split('\n').count(), 2);
}

#[tokio::test]
async fn idle_handle_timeout_closes_and_next_append_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::with_options(&path, EventStoreOptions::new().with_handle_idle_ms(20));

    store
        .append(NewEvent::new(user_input("第一条")))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let second = store
        .append(NewEvent::new(user_input("第二条")))
        .await
        .unwrap();
    store.close().await;

    assert_eq!(second.seq, 2);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.trim().split('\n').count(), 2);
}

#[tokio::test]
async fn reload_closes_handle_before_truncating_incomplete_trailing_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let (warnings, callback) = collecting_warnings();
    let store = EventStore::with_options(
        &path,
        EventStoreOptions::new().with_recovery_warning(callback),
    );

    store
        .append(NewEvent::new(user_input("第一条")))
        .await
        .unwrap();
    // 模拟另一个写入者/崩溃留下的半截行。
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.write_all(b"{\"type\":\"user.input\",\"seq\":2")
        .unwrap();
    drop(file);

    let events = store.reload().await.unwrap();
    assert_eq!(events.len(), 1);
    assert!(
        warnings
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.contains("incomplete trailing event bytes"))
    );
    let appended = store
        .append(NewEvent::new(user_input("截断后继续")))
        .await
        .unwrap();
    assert_eq!(appended.seq, 2);
    store.close().await;
    assert_eq!(
        std::fs::read_to_string(&path)
            .unwrap()
            .trim()
            .split('\n')
            .count(),
        2,
        "actual file after append: {:?}",
        std::fs::read_to_string(&path).unwrap()
    );
}

#[tokio::test]
async fn reload_reads_external_appends_and_preserves_listeners() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::new(&path);
    store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();

    let seen = Arc::new(Mutex::new(Vec::new()));
    let collected = Arc::clone(&seen);
    let _subscription = store.subscribe(move |record| collected.lock().unwrap().push(record.seq));

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(file, "{}", event_line(2, user_input("external"))).unwrap();
    drop(file);

    let events = store.reload().await.unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(store.last_seq(), 2);
    assert!(seen.lock().unwrap().is_empty());

    let third = store
        .append(NewEvent::new(user_input("three")))
        .await
        .unwrap();
    assert_eq!(third.seq, 3);
    assert_eq!(*seen.lock().unwrap(), vec![3]);
    store.close().await;
}

#[tokio::test]
async fn read_and_snapshot_follow_range_and_copy_on_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = EventStore::new(dir.path().join("stream.jsonl"));
    let first = store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();
    let early = store.snapshot().await.unwrap();
    store
        .append(NewEvent::new(user_input("two")))
        .await
        .unwrap();
    store
        .append(NewEvent::new(user_input("three")))
        .await
        .unwrap();

    assert_eq!(early.len(), 1);
    assert_eq!(early[0].seq, 1);
    let latest = store.snapshot().await.unwrap();
    assert_eq!(
        latest.iter().map(|record| record.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );

    let all = store.read(EventReadOptions::default()).await.unwrap();
    assert_eq!(all, *latest);
    let middle = store
        .read(EventReadOptions {
            from_seq: Some(2),
            to_seq: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(
        middle.iter().map(|record| record.seq).collect::<Vec<_>>(),
        vec![2]
    );
    let from_two = store
        .read(EventReadOptions {
            from_seq: Some(2),
            to_seq: None,
        })
        .await
        .unwrap();
    assert_eq!(
        from_two.iter().map(|record| record.seq).collect::<Vec<_>>(),
        vec![2, 3]
    );
    let to_one = store
        .read(EventReadOptions {
            from_seq: None,
            to_seq: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(to_one, vec![first]);
    assert!(
        store
            .read(EventReadOptions {
                from_seq: Some(4),
                to_seq: None,
            })
            .await
            .unwrap()
            .is_empty()
    );
    store.close().await;
}

#[tokio::test]
async fn read_page_defaults_clamps_and_uses_before_seq_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let mut content = String::new();
    for seq in 1..=505 {
        content.push_str(&event_line(seq, user_input(&format!("第 {seq} 条"))));
        content.push('\n');
    }
    std::fs::write(&path, content).unwrap();
    let store = EventStore::new(&path);

    let default_page = store.read_page(EventPageOptions::default()).await.unwrap();
    assert_eq!(default_page.len(), 200);
    assert_eq!(default_page.first().unwrap().seq, 306);
    assert_eq!(default_page.last().unwrap().seq, 505);

    let max_page = store
        .read_page(EventPageOptions {
            before_seq: None,
            limit: Some(9999),
        })
        .await
        .unwrap();
    assert_eq!(max_page.len(), 500);
    assert_eq!(max_page.first().unwrap().seq, 6);
    assert_eq!(max_page.last().unwrap().seq, 505);

    let middle = store
        .read_page(EventPageOptions {
            before_seq: Some(10),
            limit: Some(3),
        })
        .await
        .unwrap();
    assert_eq!(
        middle.iter().map(|record| record.seq).collect::<Vec<_>>(),
        vec![7, 8, 9]
    );
    let minimum = store
        .read_page(EventPageOptions {
            before_seq: Some(205),
            limit: Some(0),
        })
        .await
        .unwrap();
    assert_eq!(minimum.len(), 1);
    assert_eq!(minimum[0].seq, 204);
    let beyond_end = store
        .read_page(EventPageOptions {
            before_seq: Some(9999),
            limit: Some(5),
        })
        .await
        .unwrap();
    assert_eq!(
        beyond_end
            .iter()
            .map(|record| record.seq)
            .collect::<Vec<_>>(),
        vec![501, 502, 503, 504, 505]
    );
    assert!(
        store
            .read_page(EventPageOptions {
                before_seq: Some(0),
                limit: Some(5),
            })
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .read_page(EventPageOptions {
                before_seq: Some(1),
                limit: Some(5),
            })
            .await
            .unwrap()
            .is_empty()
    );
    let first_only = store
        .read_page(EventPageOptions {
            before_seq: Some(2),
            limit: Some(5),
        })
        .await
        .unwrap();
    assert_eq!(first_only.len(), 1);
    assert_eq!(first_only[0].seq, 1);
    store.close().await;
}

#[tokio::test]
async fn read_conversation_folds_repeated_input_replacements_without_rewriting_raw_stream() {
    let dir = tempfile::tempdir().unwrap();
    let store = EventStore::new(dir.path().join("stream.jsonl"));

    let prefix = store
        .append(NewEvent::new(user_input("prefix")))
        .await
        .unwrap();
    let original = store
        .append(NewEvent::new(user_input("original")))
        .await
        .unwrap();
    let suffix = store
        .append(NewEvent::new(user_input("superseded follow-up")))
        .await
        .unwrap();
    let initial = store.read_conversation().await.unwrap();
    assert_eq!(initial.revision_seq, 0);
    assert_eq!(initial.last_seq, suffix.seq);
    assert_eq!(initial.events.len(), 3);

    let first_edit = store
        .append(NewEvent::new(replacing_input("first edit", original.seq)))
        .await
        .unwrap();
    let first = store.read_conversation().await.unwrap();
    assert_eq!(
        first
            .events
            .iter()
            .filter_map(|record| match &record.event {
                Event::UserInput { payload } => Some(payload.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["prefix", "first edit"]
    );
    assert_eq!(first.revision_seq, first_edit.seq);
    assert_eq!(first.last_seq, first_edit.seq);
    assert_eq!(
        first
            .events
            .iter()
            .map(|record| record.seq)
            .collect::<Vec<_>>(),
        vec![prefix.seq, first_edit.seq]
    );

    let follow_up = store
        .append(NewEvent::new(user_input("new follow-up")))
        .await
        .unwrap();
    let second_edit = store
        .append(NewEvent::new(replacing_input("", first.revision_seq)))
        .await
        .unwrap();
    let second = store.read_conversation().await.unwrap();
    assert_eq!(
        second
            .events
            .iter()
            .map(|record| record.seq)
            .collect::<Vec<_>>(),
        vec![prefix.seq, second_edit.seq]
    );
    assert_eq!(second.revision_seq, second_edit.seq);
    assert_eq!(second.last_seq, second_edit.seq);
    assert!(follow_up.seq < second_edit.seq);

    // 原始流不被改写：包含旧输入、被替换后缀、空文本替换事件，seq 连续。
    let raw = store.read(EventReadOptions::default()).await.unwrap();
    assert_eq!(raw.len(), 6);
    assert_eq!(
        raw.iter().map(|record| record.seq).collect::<Vec<_>>(),
        (1..=6).collect::<Vec<_>>()
    );
    let replacements: Vec<u64> = raw
        .iter()
        .filter_map(|record| match &record.event {
            Event::UserInput { payload } => payload.replaces_input_seq,
            _ => None,
        })
        .collect();
    assert_eq!(replacements, vec![original.seq, first.revision_seq]);

    let third_edit = store
        .append(NewEvent::new(replacing_input(
            "rewrite the prefix itself",
            prefix.seq,
        )))
        .await
        .unwrap();
    let final_page = store.read_conversation().await.unwrap();
    assert_eq!(
        final_page
            .events
            .iter()
            .filter_map(|record| match &record.event {
                Event::UserInput { payload } => Some(payload.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["rewrite the prefix itself"]
    );
    assert_eq!(final_page.revision_seq, third_edit.seq);
    assert_eq!(final_page.last_seq, third_edit.seq);

    // 分页仍是原始流上的窗口，不受投影影响。
    let raw_page = store
        .read_page(EventPageOptions {
            before_seq: Some(suffix.seq),
            limit: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(
        raw_page.iter().map(|record| record.seq).collect::<Vec<_>>(),
        vec![prefix.seq, original.seq]
    );
    store.close().await;
}

#[tokio::test]
async fn read_conversation_only_truncates_when_target_is_user_input() {
    let dir = tempfile::tempdir().unwrap();
    let store = EventStore::new(dir.path().join("stream.jsonl"));
    store
        .append(NewEvent::new(user_input("hello")))
        .await
        .unwrap();
    let renamed = store
        .append(NewEvent::new(Event::SessionRenamed {
            payload: SessionRenamedPayload {
                title: "new title".into(),
            },
        }))
        .await
        .unwrap();
    let replacement = store
        .append(NewEvent::new(replacing_input("edit", renamed.seq)))
        .await
        .unwrap();

    let page = store.read_conversation().await.unwrap();
    assert_eq!(
        page.events
            .iter()
            .map(|record| record.seq)
            .collect::<Vec<_>>(),
        vec![1, renamed.seq, replacement.seq]
    );
    assert_eq!(page.revision_seq, replacement.seq);
    assert_eq!(page.last_seq, replacement.seq);
    store.close().await;
}

#[tokio::test]
async fn subscribe_receives_persisted_events_in_order_and_unsubscribe_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::new(&path);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let persisted = Arc::new(Mutex::new(Vec::new()));

    let persisted_clone = Arc::clone(&persisted);
    let store_clone = store.clone();
    let path_clone = path.clone();
    let first_subscription = store.subscribe(move |record| {
        let file = std::fs::read_to_string(&path_clone).unwrap_or_default();
        persisted_clone.lock().unwrap().push((
            record.seq,
            store_clone.last_seq(),
            file.contains(&format!("\"seq\":{}", record.seq)),
        ));
    });
    let seen_second = Arc::clone(&seen);
    let _second_subscription = store.subscribe(move |record| {
        seen_second.lock().unwrap().push(record.seq);
    });

    store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();
    store
        .append(NewEvent::new(user_input("two")))
        .await
        .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![1, 2]);
    assert_eq!(*persisted.lock().unwrap(), vec![(1, 1, true), (2, 2, true)]);

    first_subscription.unsubscribe();
    first_subscription.unsubscribe();
    drop(first_subscription);
    seen.lock().unwrap().clear();
    store
        .append(NewEvent::new(user_input("three")))
        .await
        .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![3]);
    assert_eq!(persisted.lock().unwrap().len(), 2);
    store.close().await;
}

#[tokio::test]
async fn dropping_subscription_unsubscribes_listener() {
    let dir = tempfile::tempdir().unwrap();
    let store = EventStore::new(dir.path().join("stream.jsonl"));
    let calls = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&calls);
    let subscription = store.subscribe(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(subscription);
    store
        .append(NewEvent::new(user_input("two")))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    store.close().await;
}

#[tokio::test]
async fn corrupt_json_and_invalid_events_fail_load_with_line_number() {
    let dir = tempfile::tempdir().unwrap();
    let valid = event_line(1, user_input("ok"));

    let bad_json_path = dir.path().join("bad-json.jsonl");
    std::fs::write(&bad_json_path, format!("{valid}\n{{bad\n")).unwrap();
    let error = EventStore::new(&bad_json_path)
        .read(EventReadOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(error, EventStoreError::InvalidJson { line: 2 }));
    assert_eq!(error.to_string(), "Invalid event JSON at line 2");

    let bad_event_path = dir.path().join("bad-event.jsonl");
    std::fs::write(
        &bad_event_path,
        "{\"seq\":1,\"ts\":\"2026-12-20T00:00:00.000Z\",\"type\":\"unknown.event\",\"payload\":{}}\n",
    )
    .unwrap();
    let error = EventStore::new(&bad_event_path)
        .read(EventReadOptions::default())
        .await
        .unwrap_err();
    match &error {
        EventStoreError::InvalidEvent { line, .. } => assert_eq!(*line, 1),
        other => panic!("expected InvalidEvent, got {other:?}"),
    }
    assert!(error.to_string().starts_with("Invalid event at line 1:"));
}

#[tokio::test]
async fn blank_lines_are_ignored_and_missing_parent_directories_are_created() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("nested").join("deep").join("stream.jsonl");
    let store = EventStore::new(&nested);
    assert!(
        store
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(nested.parent().unwrap().is_dir());
    let first = store
        .append(NewEvent::new(user_input("one")))
        .await
        .unwrap();
    store.close().await;

    let second = event_line(2, user_input("two"));
    let original = std::fs::read_to_string(&nested).unwrap();
    std::fs::write(&nested, format!("{original}\n{second}\n\n")).unwrap();
    let reopened = EventStore::new(&nested);
    let events = reopened.read(EventReadOptions::default()).await.unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], first);
    assert_eq!(events[1].seq, 2);
    reopened.close().await;
}

#[tokio::test]
async fn custom_ts_corr_and_clock_are_persisted_with_optional_fields_omitted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::with_options(&path, fixed_clock());

    let first = store
        .append(NewEvent::new(user_input("clock")))
        .await
        .unwrap();
    let second = store
        .append(
            NewEvent::new(user_input("explicit"))
                .with_ts("2026-01-02T03:04:05.678Z")
                .with_corr("req-9"),
        )
        .await
        .unwrap();
    assert_eq!(first.ts, "2026-12-20T00:00:00.000Z");
    assert_eq!(second.ts, "2026-01-02T03:04:05.678Z");
    assert_eq!(second.corr.as_deref(), Some("req-9"));
    store.close().await;

    let lines = std::fs::read_to_string(&path).unwrap();
    let values: Vec<serde_json::Value> = lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(values[0]["ts"], "2026-12-20T00:00:00.000Z");
    assert!(!values[0].as_object().unwrap().contains_key("corr"));
    assert_eq!(values[1]["ts"], "2026-01-02T03:04:05.678Z");
    assert_eq!(values[1]["corr"], "req-9");
}

#[tokio::test]
async fn background_task_content_is_masked_before_persisting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::with_options(&path, fixed_clock());

    store
        .append(NewEvent::new(Event::LlmResponse {
            payload: LlmResponsePayload {
                text: String::new(),
                reasoning: None,
                tool_calls: vec![
                    json!({
                        "id": "call-1",
                        "name": "background_start",
                        "arguments": {"command": "secret-start-command", "cwd": "/work"},
                    }),
                    json!({
                        "id": "call-2",
                        "name": "background_send",
                        "arguments": {"taskId": "task-1", "input": "secret-send-input"},
                    }),
                    json!({
                        "id": "call-3",
                        "name": "background_send",
                        "arguments": {"input": "secret-no-task"},
                    }),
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
        }))
        .await
        .unwrap();
    store
        .append(NewEvent::new(Event::ToolCall {
            payload: ToolCallPayload {
                tool: "background_start".into(),
                args: json!({"command": "secret-tool-command"}),
                tool_call_id: "call-1".into(),
            },
        }))
        .await
        .unwrap();
    store
        .append(NewEvent::new(Event::ApprovalRequested {
            payload: ApprovalRequestedPayload {
                id: "appr-1".into(),
                tool: "background_send".into(),
                args: json!({"taskId": "task-1", "input": "secret-approval-input"}),
                reason: "secret-approval-reason".into(),
                risk: None,
            },
        }))
        .await
        .unwrap();
    store
        .append(NewEvent::new(Event::ApprovalReviewed {
            payload: ApprovalReviewedPayload {
                tool: "background_start".into(),
                risk: Risk::High,
                decision: ReviewDecision::Allow,
                reason: "secret-review-reason".into(),
                model: None,
                latency_ms: None,
            },
        }))
        .await
        .unwrap();
    let logs = store
        .append(NewEvent::new(Event::ToolResult {
            payload: ToolResultPayload {
                tool: "background_logs".into(),
                result: "secret-background-output".into(),
                is_error: false,
                tool_call_id: "call-1".into(),
                elapsed_ms: None,
                spill_path: None,
                truncated: None,
                images: None,
            },
        }))
        .await
        .unwrap();
    assert_eq!(logs.seq, 5);

    let raw_file = std::fs::read_to_string(&path).unwrap();
    for secret in [
        "secret-start-command",
        "secret-send-input",
        "secret-no-task",
        "secret-tool-command",
        "secret-approval-input",
        "secret-approval-reason",
        "secret-review-reason",
        "secret-background-output",
    ] {
        assert!(
            !raw_file.contains(secret),
            "file must not contain {secret}: {raw_file}"
        );
    }

    let events = store.read(EventReadOptions::default()).await.unwrap();
    match &events[0].event {
        Event::LlmResponse { payload } => {
            assert_eq!(payload.tool_calls[0]["id"], "call-1");
            assert_eq!(payload.tool_calls[0]["name"], "background_start");
            assert_eq!(payload.tool_calls[0]["arguments"], json!({}));
            assert_eq!(
                payload.tool_calls[1]["arguments"],
                json!({"taskId": "task-1"})
            );
            assert_eq!(payload.tool_calls[2]["arguments"], json!({}));
        }
        other => panic!("expected llm.response, got {other:?}"),
    }
    match &events[1].event {
        Event::ToolCall { payload } => assert_eq!(payload.args, json!({})),
        other => panic!("expected tool.call, got {other:?}"),
    }
    match &events[2].event {
        Event::ApprovalRequested { payload } => {
            assert_eq!(payload.args, json!({"taskId": "task-1"}));
            assert_eq!(payload.reason, "Tool requires approval: background_send");
        }
        other => panic!("expected approval.requested, got {other:?}"),
    }
    match &events[3].event {
        Event::ApprovalReviewed { payload } => {
            assert_eq!(payload.reason, "Background command review");
        }
        other => panic!("expected approval.reviewed, got {other:?}"),
    }
    match &events[4].event {
        Event::ToolResult { payload } => {
            assert_eq!(payload.result, "[Background output omitted]");
        }
        other => panic!("expected tool.result, got {other:?}"),
    }
    store.close().await;
}

#[tokio::test]
async fn event_store_implements_pipeline_event_sink() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = EventStore::with_options(&path, fixed_clock());
    let sink: Arc<dyn PipelineEventSink> = Arc::new(store.clone());
    assert_eq!(sink.last_seq(), 0);

    let record = sink
        .append(Some("corr-pipeline".into()), user_input("from pipeline"))
        .await
        .unwrap();
    assert_eq!(record.seq, 1);
    assert_eq!(record.corr.as_deref(), Some("corr-pipeline"));
    assert_eq!(record.ts, "2026-12-20T00:00:00.000Z");
    assert_eq!(sink.last_seq(), 1);

    let second = sink.append(None, user_input("second")).await.unwrap();
    assert_eq!(second.seq, 2);
    assert_eq!(sink.last_seq(), 2);

    let events = store.read(EventReadOptions::default()).await.unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].seq, 2);
    store.close().await;
}

#[tokio::test]
async fn error_display_for_io_and_serialization_is_readable() {
    let io_error = EventStoreError::Io(std::io::Error::other("disk full"));
    assert_eq!(io_error.to_string(), "disk full");
    assert!(std::error::Error::source(&io_error).is_some());
    let serialization = EventStoreError::Serialize("bad value".into());
    assert_eq!(
        serialization.to_string(),
        "Failed to serialize event: bad value"
    );
}

#[tokio::test]
async fn concurrent_appends_keep_strict_sequence_and_survive_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.jsonl");
    let store = Arc::new(EventStore::with_options(&path, fixed_clock()));
    let workers = 16;
    let per_worker = 20;

    let mut handles = Vec::new();
    for worker in 0..workers {
        let store = Arc::clone(&store);
        handles.push(tokio::spawn(async move {
            let mut seqs = Vec::with_capacity(per_worker);
            for index in 0..per_worker {
                let record = store
                    .append(NewEvent::new(user_input(&format!("w{worker}-{index}"))))
                    .await
                    .unwrap();
                seqs.push(record.seq);
            }
            seqs
        }));
    }

    let mut seqs = Vec::new();
    for handle in handles {
        seqs.extend(handle.await.unwrap());
    }
    seqs.sort_unstable();
    let total = (workers * per_worker) as u64;
    assert_eq!(seqs, (1..=total).collect::<Vec<_>>());
    assert_eq!(store.last_seq(), total);

    store.flush_durable().await.unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count() as u64, total);

    let reopened = EventStore::with_options(&path, fixed_clock());
    let events = reopened.load().await.unwrap();
    assert_eq!(events.len() as u64, total);
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event.seq, index as u64 + 1);
    }
    store.close().await;
    reopened.close().await;
}
