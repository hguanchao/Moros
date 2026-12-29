use super::*;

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
fn notice_text_combines_launch_and_runtime_warnings_with_blank_line() {
    let mut app = test_app();
    assert_eq!(app.notice_text(), None);
    app.launch_warnings
        .push("Skipped invalid config entry at providers.x: bad".to_owned());
    assert_eq!(
        app.notice_text().as_deref(),
        Some("Skipped invalid config entry at providers.x: bad")
    );
    app.push_runtime_warning("Session lease heartbeat failed");
    assert_eq!(
        app.notice_text().as_deref(),
        Some(
            "Skipped invalid config entry at providers.x: bad\n\nWarning: Session lease heartbeat failed"
        )
    );
    assert_eq!(
        app.toast.active_text(),
        Some("Session lease heartbeat failed")
    );
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Warning)
    );
    assert_eq!(app.runtime_warnings.len(), 1);
}

#[test]
fn notice_text_prefers_settled_startup_problems_over_raw_launch_warnings() {
    let mut app = test_app();
    app.launch_warnings
        .push("Skipped invalid config entry at providers.x: bad".to_owned());
    app.startup_problems = Some(
        "Warning: Skipped invalid config entry at providers.x: bad\nMCP server docs: spawn failed"
            .to_owned(),
    );
    app.push_runtime_warning("Session lease heartbeat failed");
    assert_eq!(
        app.notice_text().as_deref(),
        Some(
            "Warning: Skipped invalid config entry at providers.x: bad\nMCP server docs: spawn failed\n\nWarning: Session lease heartbeat failed"
        )
    );
}

#[test]
fn configuration_reason_prefers_recorded_error_and_falls_back() {
    let mut app = test_app();
    assert!(app.config_ready);
    assert_eq!(
        app.configuration_reason(),
        crate::app::copy::CONFIGURATION_FALLBACK_REASON
    );
    app.record_config_problem("bad providers.json");
    assert!(!app.config_ready);
    assert_eq!(app.configuration_reason(), "bad providers.json");
}

#[test]
fn status_line_and_toast_layer_do_not_overwrite_each_other() {
    let mut app = test_app();
    app.status.set("Thinking…", None);
    app.toast.copy_success(crate::app::copy::COPIED);
    assert_eq!(app.toast.active_text(), Some(crate::app::copy::COPIED));

    app.status.set("Running tool…", None);
    assert_eq!(app.status.text, "Running tool…");
    assert_eq!(app.toast.active_text(), Some(crate::app::copy::COPIED));
    assert!(app.toast.transient_until().is_some());

    app.toast.notice("Saved");
    assert_eq!(app.toast.active_text(), Some("Saved"));
    assert_eq!(app.status.text, "Running tool…");

    app.status.clear();
    assert!(app.status.text.is_empty());
    assert_eq!(app.toast.active_text(), Some("Saved"));
}

#[test]
fn start_next_queued_moves_head_with_images_and_guards_pending_prompt() {
    let mut app = test_app();
    let image = crate::app::paste::pending_image(
        "queued.png",
        moros_core::session::SessionImageInput {
            media_type: moros_core::events::ImageMediaType::Png,
            data: "QkJCQg==".to_owned(),
            width: 2,
            height: 2,
            source_url: None,
        },
    );
    app.queued.push(QueuedMessage {
        text: "first".to_owned(),
        images: vec![image],
    });
    app.queued.push(QueuedMessage {
        text: "second".to_owned(),
        images: Vec::new(),
    });
    assert!(app.start_next_queued());
    assert_eq!(app.pending_prompt.as_deref(), Some("first"));
    assert_eq!(app.pending_turn_images.len(), 1);
    assert_eq!(app.pending_turn_images[0].data, "QkJCQg==");
    assert_eq!(app.queued.len(), 1);
    assert_eq!(app.queued[0].text, "second");

    assert!(!app.start_next_queued());
    assert_eq!(app.pending_prompt.as_deref(), Some("first"));
    assert_eq!(app.queued.len(), 1);

    let mut empty = test_app();
    assert!(!empty.start_next_queued());
    assert!(empty.pending_prompt.is_none());
}

#[test]
fn queue_approval_prompt_clears_draft_and_keeps_undo_snapshot() {
    let mut app = test_app();
    app.set_input("draft before approval", 7);
    app.queue_approval_prompt("implement the approved plan".to_owned());
    assert_eq!(app.input.text, "");
    assert_eq!(app.input.cursor, 0);
    assert_eq!(
        app.pending_prompt.as_deref(),
        Some("implement the approved plan")
    );
    assert!(app.undo_input());
    assert_eq!(app.input.text, "draft before approval");
    assert_eq!(app.input.cursor, 7);
}

#[test]
fn start_turn_without_history_skips_history_while_start_turn_records() {
    let mut app = test_app();
    app.input.record_history("/plan fix tests");
    let before = app.input.history.clone();
    app.start_turn_without_history("fix tests".to_owned());
    assert!(app.has_input);
    assert_eq!(app.input.history, before);
    assert_eq!(
        app.turns.last().map(|turn| turn.prompt.as_str()),
        Some("fix tests")
    );
    assert_eq!(
        app.turns.last().map(|turn| turn.outcome),
        Some(crate::app::transcript::TurnOutcome::Running)
    );

    let mut typed = test_app();
    typed.start_turn("typed prompt".to_owned());
    assert_eq!(
        typed.input.history.last().map(String::as_str),
        Some("typed prompt")
    );
}

#[test]
fn command_turns_and_notes_keep_transcript_visible_with_empty_input() {
    let mut app = test_app();
    app.append_command_turn("/model", vec![TranscriptLine::Plain("m".to_owned())]);
    assert!(
        app.has_input,
        "command reply must not disappear with empty input"
    );
    assert!(app.input.text.is_empty());

    let mut noted = test_app();
    noted.push_note(
        "Undid previous step",
        crate::app::transcript::NoteKind::Info,
    );
    assert!(
        noted.has_input,
        "standalone note turn must keep transcript shown"
    );
}
