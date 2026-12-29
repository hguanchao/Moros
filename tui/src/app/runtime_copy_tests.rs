use super::*;
use std::path::PathBuf;

use crate::app::copy;
use crate::app::state::App;

fn test_app() -> App {
    App::new(
        "s".to_owned(),
        PathBuf::from("."),
        moros_core::session::SessionMeta {
            id: "s".to_owned(),
            title: String::new(),
            project_root: ".".to_owned(),
            workspace_root: None,
            roots: None,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            mode: moros_core::events::Mode::Creator,
            archived: false,
            forked_from: None,
        },
        PathBuf::from("."),
    )
}

#[test]
fn copy_outcome_reports_confirmed_unconfirmed_and_failure() {
    let mut app = test_app();
    app.status.set_turn("Thinking…");
    apply_copy_outcome(&mut app, true, false);
    assert_eq!(app.toast.active_text(), Some(copy::COPIED));
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Success)
    );
    assert_eq!(app.status.text, "Thinking…");
    assert!(app.toast.transient_until().is_some());

    apply_copy_outcome(&mut app, false, true);
    assert_eq!(app.toast.active_text(), Some(copy::COPY_SENT_TO_TERMINAL));
    assert_eq!(app.status.text, "Thinking…");

    apply_copy_outcome(&mut app, false, false);
    assert_eq!(app.toast.active_text(), Some(copy::COPY_FAILED));
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Warning)
    );
    assert_eq!(app.status.text, "Thinking…");
    assert!(app.toast.transient_until().is_some());
}

#[test]
fn load_history_shows_transcript_with_empty_input() {
    let events: Vec<EventRecord> = serde_json::from_value(serde_json::json!([
        { "seq": 1, "ts": "t", "type": "user.input", "payload": { "text": "hi" } },
        { "seq": 2, "ts": "t", "type": "llm.response", "payload": {
            "text": "hello back", "toolCalls": [],
            "usage": { "inputTokens": 1, "outputTokens": 1 }, "stopReason": "stop"
        } }
    ]))
    .unwrap();
    let mut app = test_app();
    load_history(&mut app, &events);
    assert!(
        app.has_input,
        "restored history must stay visible when input is empty"
    );
    assert!(app.input.text.is_empty());
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain.iter().any(|line| line.contains("hi"))
            && plain.iter().any(|line| line.contains("hello back")),
        "history should render before any typing: {plain:?}"
    );

    let mut empty = test_app();
    load_history(&mut empty, &[]);
    assert!(!empty.has_input, "brand-new session keeps startup screen");
}

#[test]
fn approval_granted_does_not_emit_toast() {
    for payload in [
        serde_json::json!({ "tool": "web_fetch", "decisionMs": 0 }),
        serde_json::json!({ "tool": "web_fetch", "decisionMs": 1, "sessionApproved": true }),
        serde_json::json!({ "tool": "web_fetch", "decisionMs": 2, "reviewed": true }),
    ] {
        let record: EventRecord = serde_json::from_value(serde_json::json!({
            "seq": 1,
            "ts": "t",
            "type": "approval.granted",
            "payload": payload
        }))
        .unwrap();
        let mut app = test_app();
        apply_runtime_event(&mut app, RuntimeEvent::Core(record));
        assert!(
            app.toast.active().is_none(),
            "approval.granted must not show toast for payload {payload}"
        );
    }
}

#[test]
fn session_renamed_updates_title_without_toast() {
    let record: EventRecord = serde_json::from_value(serde_json::json!({
        "seq": 1,
        "ts": "t",
        "type": "session.renamed",
        "payload": { "title": "你能做什么" }
    }))
    .unwrap();
    let mut app = test_app();
    apply_runtime_event(&mut app, RuntimeEvent::Core(record));
    assert_eq!(app.meta.title, "你能做什么");
    assert!(
        app.toast.active().is_none(),
        "automatic session rename must not occupy the status line"
    );
}

#[test]
fn redundant_panel_and_file_notices_do_not_emit_toast() {
    for (ty, payload) in [
        (
            "approval.requested",
            serde_json::json!({
                "id": "approval-1",
                "tool": "bash",
                "args": { "command": "ls" },
                "reason": "run command"
            }),
        ),
        (
            "question.asked",
            serde_json::json!({
                "id": "question-1",
                "toolCallId": "call-1",
                "questions": [{
                    "header": "Pick one",
                    "question": "Which one?",
                    "options": [{ "label": "A" }],
                    "multiSelect": false
                }]
            }),
        ),
        (
            "file.changed",
            serde_json::json!({
                "path": "src/main.rs",
                "op": "modify",
                "snapshotId": "snapshot-1"
            }),
        ),
    ] {
        let record: EventRecord = serde_json::from_value(serde_json::json!({
            "seq": 7,
            "ts": "t",
            "type": ty,
            "payload": payload
        }))
        .unwrap();
        let mut app = test_app();
        apply_runtime_event(&mut app, RuntimeEvent::Core(record));
        assert!(
            app.toast.active().is_none(),
            "{ty} must not occupy the status line"
        );
    }
}

#[test]
fn background_task_events_track_active_watchers_and_emit_toast() {
    let mut app = test_app();
    let event = |seq: u64, ty: &str, payload: serde_json::Value| -> EventRecord {
        serde_json::from_value(serde_json::json!({
            "seq": seq,
            "ts": "t",
            "type": ty,
            "payload": payload
        }))
        .unwrap()
    };
    apply_runtime_event(
        &mut app,
        RuntimeEvent::Core(event(
            1,
            "background-task.started",
            serde_json::json!({ "taskId": "task-a" }),
        )),
    );
    apply_runtime_event(
        &mut app,
        RuntimeEvent::Core(event(
            2,
            "background-task.started",
            serde_json::json!({ "taskId": "task-b" }),
        )),
    );
    assert_eq!(app.background_tasks.len(), 2);
    assert!(
        app.toast
            .active_text()
            .is_some_and(|text| text.contains("Task started"))
    );

    apply_runtime_event(
        &mut app,
        RuntimeEvent::Core(event(
            3,
            "background-task.finished",
            serde_json::json!({ "taskId": "task-a", "status": "exited", "exitCode": 0 }),
        )),
    );
    assert_eq!(app.background_tasks.len(), 1);
    assert!(app.background_tasks.contains("task-b"));
    assert!(
        app.toast
            .active_text()
            .is_some_and(|text| text.contains("Task task-a"))
    );

    apply_runtime_event(
        &mut app,
        RuntimeEvent::Core(event(
            4,
            "background-task.finished",
            serde_json::json!({ "taskId": "task-b", "status": "stopped", "exitCode": 143 }),
        )),
    );
    assert!(app.background_tasks.is_empty());
}
