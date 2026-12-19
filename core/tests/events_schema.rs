//! 事件模型（`events/schema.ts`）的 wire 兼容测试。

use moros_core::events::{
    EVENT_TYPES, Event, EventRecord, MessageFeedbackPayload, Mode, Rating, SessionCreatedPayload,
    UserInputPayload,
};
use serde_json::json;

const SAMPLE: &str = include_str!("fixtures/events-sample.jsonl");

#[test]
fn sample_events_round_trip_byte_for_byte() {
    let lines: Vec<&str> = SAMPLE
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), EVENT_TYPES.len());

    for (index, line) in lines.iter().enumerate() {
        let record: EventRecord = serde_json::from_str(line)
            .unwrap_or_else(|error| panic!("第 {} 行解析失败: {error}", index + 1));
        assert_eq!(record.seq, index as u64 + 1);
        assert_eq!(
            serde_json::to_string(&record).unwrap(),
            *line,
            "第 {} 行序列化结果不一致",
            index + 1
        );
    }
}

#[test]
fn sample_covers_every_event_type_in_declared_order() {
    let mut actual = Vec::new();
    for line in SAMPLE.lines().filter(|line| !line.trim().is_empty()) {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        actual.push(value["type"].as_str().unwrap().to_string());
    }
    assert_eq!(actual, EVENT_TYPES);
}

#[test]
fn absent_optional_fields_are_omitted() {
    let record = EventRecord {
        seq: 1,
        ts: "2026-12-19T08:00:00.000Z".into(),
        corr: None,
        event: Event::SessionCreated {
            payload: SessionCreatedPayload {
                title: "标题".into(),
                project_root: "/work/moros".into(),
                workspace_root: None,
                roots: None,
                mode: Mode::Standard,
                forked_from: None,
            },
        },
    };
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(value["type"], "session.created");
    let payload = value["payload"].as_object().unwrap();
    assert!(!payload.contains_key("workspaceRoot"));
    assert!(!payload.contains_key("roots"));
    assert!(!payload.contains_key("forkedFrom"));
    assert!(!value.as_object().unwrap().contains_key("corr"));
}

#[test]
fn nullable_fields_stay_present_as_null() {
    let line = r#"{"seq":19,"ts":"2026-12-19T08:00:18.000Z","type":"file.changed","payload":{"path":"README.md","op":"modify","before":"old","after":null,"snapshotId":"snap-1"}}"#;
    let record: EventRecord = serde_json::from_str(line).unwrap();
    let value = serde_json::to_value(&record).unwrap();
    let payload = value["payload"].as_object().unwrap();
    assert_eq!(payload.get("before"), Some(&json!("old")));
    assert_eq!(payload.get("after"), Some(&serde_json::Value::Null));
}

#[test]
fn unknown_event_type_is_rejected() {
    let line = r#"{"seq":1,"ts":"2026-12-19T08:00:00.000Z","type":"unknown.event","payload":{}}"#;
    assert!(serde_json::from_str::<EventRecord>(line).is_err());
}

#[test]
fn invalid_enum_value_is_rejected() {
    let line = r#"{"seq":1,"ts":"2026-12-19T08:00:00.000Z","type":"message.feedback","payload":{"targetSeq":1,"rating":"love"}}"#;
    assert!(serde_json::from_str::<EventRecord>(line).is_err());
}

#[test]
fn non_positive_seq_and_target_seq_are_rejected() {
    let zero_seq =
        r#"{"seq":0,"ts":"2026-12-19T08:00:00.000Z","type":"user.input","payload":{"text":"x"}}"#;
    assert!(serde_json::from_str::<EventRecord>(zero_seq).is_err());

    let zero_target = r#"{"seq":1,"ts":"2026-12-19T08:00:00.000Z","type":"message.feedback","payload":{"targetSeq":0,"rating":"up"}}"#;
    assert!(serde_json::from_str::<EventRecord>(zero_target).is_err());

    let zero_replace = r#"{"seq":1,"ts":"2026-12-19T08:00:00.000Z","type":"user.input","payload":{"text":"x","replacesInputSeq":0}}"#;
    assert!(serde_json::from_str::<EventRecord>(zero_replace).is_err());
}

#[test]
fn message_feedback_accepts_all_ratings() {
    for rating in ["up", "down", "none"] {
        let record = EventRecord {
            seq: 1,
            ts: "2026-12-19T08:00:00.000Z".into(),
            corr: None,
            event: Event::MessageFeedback {
                payload: MessageFeedbackPayload {
                    target_seq: 7,
                    rating: match rating {
                        "up" => Rating::Up,
                        "down" => Rating::Down,
                        _ => Rating::None,
                    },
                },
            },
        };
        let text = serde_json::to_string(&record).unwrap();
        assert!(text.contains(&format!(r#""rating":"{rating}""#)));
        let parsed: EventRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, record);
    }
}

#[test]
fn user_input_replaces_input_seq_round_trips() {
    let record = EventRecord {
        seq: 2,
        ts: "2026-12-19T08:00:00.000Z".into(),
        corr: None,
        event: Event::UserInput {
            payload: UserInputPayload {
                text: "改一下".into(),
                images: None,
                replaces_input_seq: Some(1),
            },
        },
    };
    let text = serde_json::to_string(&record).unwrap();
    assert!(text.contains(r#""replacesInputSeq":1"#));
    assert_eq!(serde_json::from_str::<EventRecord>(&text).unwrap(), record);
}
