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
fn compaction_runtime_events_match_original_lines_and_status() {
    use crate::app::transcript::{NoteKind, TranscriptLine};

    let mut app = test_app();
    app.start_turn_without_history("/compact".to_owned());
    assert_eq!(app.turns.last().unwrap().prompt, "/compact");
    assert!(app.input.history.is_empty());

    apply_runtime_event(
        &mut app,
        RuntimeEvent::CompactionStart {
            messages: 4,
            tokens_before: 0,
        },
    );
    assert_eq!(app.status.text, crate::app::copy::COMPACTING);
    assert!(matches!(
        app.turns.last().unwrap().response.last(),
        Some(TranscriptLine::Plain(text)) if text == "Compacting context · 4 messages · ~0 tokens"
    ));

    apply_runtime_event(
        &mut app,
        RuntimeEvent::CompactionEnd {
            tokens_before: 1200,
            tokens_after: 400,
            degraded: true,
        },
    );
    assert!(matches!(
        app.turns.last().unwrap().response.last(),
        Some(TranscriptLine::Note { text, kind: NoteKind::Warning })
            if text
                == "Context compacted by dropping older messages · ~1200 → ~400 tokens (summary failed)"
    ));

    apply_runtime_event(
        &mut app,
        RuntimeEvent::CompactionSkipped("Nothing to compact yet.".to_owned()),
    );
    assert!(matches!(
        app.turns.last().unwrap().response.last(),
        Some(TranscriptLine::Plain(text))
            if text == "  Nothing to compact yet."
    ));

    apply_runtime_event(
        &mut app,
        RuntimeEvent::CompactionFailed("Operation aborted".to_owned()),
    );
    assert!(matches!(
        app.turns.last().unwrap().response.last(),
        Some(TranscriptLine::Note { text, kind: NoteKind::Error })
            if text == "Error: Operation aborted"
    ));

    let core = RuntimeEvent::Core(
        serde_json::from_value(serde_json::json!({
            "seq": 1,
            "ts": "2026-01-01T00:00:00Z",
            "type": "compaction.start",
            "payload": { "messageCount": 2 }
        }))
        .unwrap(),
    );
    assert!(is_core_runtime_event(&core));
    assert!(!is_core_runtime_event(&RuntimeEvent::CompactionSkipped(
        "Nothing to compact yet.".to_owned()
    )));
}

#[test]
fn compact_message_count_matches_conversation_events_only() {
    let events: Vec<moros_core::events::EventRecord> = serde_json::from_value(serde_json::json!([
        { "seq": 1, "ts": "t", "type": "user.input", "payload": { "text": "hi" } },
        { "seq": 2, "ts": "t", "type": "llm.response", "payload": {
            "text": "yo", "toolCalls": [],
            "usage": { "inputTokens": 1, "outputTokens": 1 }, "stopReason": "stop"
        } },
        { "seq": 3, "ts": "t", "type": "tool.result", "payload": {
            "tool": "bash", "result": "ok", "isError": false, "toolCallId": "c1"
        } },
        { "seq": 4, "ts": "t", "type": "compaction.start", "payload": { "messageCount": 1 } },
        { "seq": 5, "ts": "t", "type": "llm.request", "payload": {
            "endpoint": "e", "model": "m", "messageCount": 1
        } }
    ]))
    .unwrap();
    assert_eq!(compact_message_count(&events), 3);
    assert_eq!(compact_message_count(&[]), 0);
}

#[test]
fn review_runtime_events_match_original_failure_and_result() {
    use crate::app::transcript::{NoteKind, TranscriptLine, TurnOutcome};

    let mut app = test_app();
    app.review_running = true;
    app.review_cancel = Some(CancellationToken::new());
    apply_runtime_event(&mut app, RuntimeEvent::ReviewFailed("boom".to_owned()));
    assert!(!app.review_running);
    assert!(app.review_cancel.is_none());
    assert!(app.status.text.is_empty());
    assert_eq!(
        app.toast.active_text(),
        Some(crate::app::copy::REVIEW_FAILED)
    );
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Error)
    );
    assert!(app.toast.transient_until().is_some());
    let failed = app.turns.last().unwrap();
    assert_eq!(failed.prompt, "/review");
    assert_eq!(failed.outcome, TurnOutcome::Done);
    assert!(matches!(
        failed.response.as_slice(),
        [TranscriptLine::Note {
            text,
            kind: NoteKind::Error
        }] if text == "Error: review failed · boom"
    ));

    app.review_running = true;
    app.review_cancel = Some(CancellationToken::new());
    apply_runtime_event(
        &mut app,
        RuntimeEvent::ReviewDone {
            report: "# Findings".to_owned(),
            turns: 2,
            stop_reason: "steps".to_owned(),
            duration_ms: 1500,
        },
    );
    assert!(!app.review_running);
    assert!(app.review_cancel.is_none());
    assert!(app.status.text.is_empty());
    let done = app.turns.last().unwrap();
    assert_eq!(done.prompt, "/review");
    assert_eq!(done.outcome, TurnOutcome::Done);
    assert_eq!(done.response.len(), 3);
    assert!(matches!(
        &done.response[0],
        TranscriptLine::Note {
            text,
            kind: NoteKind::Info
        } if text == &crate::app::copy::review_result("Working tree", 2, 1500, "steps")
    ));
    assert!(matches!(
        &done.response[2],
        TranscriptLine::Markdown { text, streaming: false } if text == "# Findings"
    ));
}

fn mcps_test_app() -> App {
    use crate::app::state::McpServerRow;
    let mut app = test_app();
    app.mcp_cursor = 0;
    app.page = Some(PageState::Mcps {
        servers: vec![McpServerRow {
            name: "git".to_owned(),
            description: "connected".to_owned(),
            note: None,
        }],
        status: Some("Reconnecting git…".to_owned()),
        status_tone: None,
    });
    assert_eq!(
        app.page.as_ref().map(PageState::kind),
        Some(crate::app::state::PageKind::Mcps)
    );
    app
}

#[test]
fn mcp_reconnect_runtime_events_update_page_status_and_transcript() {
    use crate::app::state::McpStatusTone;
    use crate::app::transcript::{NoteKind, TranscriptLine};

    let mut app = mcps_test_app();
    app.status.set(crate::app::copy::reconnecting("git"), None);
    apply_runtime_event(
        &mut app,
        RuntimeEvent::McpReconnectDone {
            name: "git".to_owned(),
            result: Ok("Reconnected git: 2 tool(s)".to_owned()),
        },
    );
    let Some(PageState::Mcps {
        status,
        status_tone,
        ..
    }) = app.page.as_ref()
    else {
        panic!("mcps page should stay open");
    };
    assert_eq!(status.as_deref(), Some("Reconnected git: 2 tool(s)"));
    assert_eq!(*status_tone, Some(McpStatusTone::Notice));
    assert!(app.status.text.is_empty());
    let turn = app.turns.last().unwrap();
    assert_eq!(turn.prompt, "/mcps");
    assert!(matches!(
        turn.response.as_slice(),
        [TranscriptLine::Plain(text)] if text == "Reconnected git: 2 tool(s)"
    ));

    // `Could not` 归类为 warning；运行状态行若是别的状态则不清。
    app.status.set("Other status", None);
    apply_runtime_event(
        &mut app,
        RuntimeEvent::McpReconnectDone {
            name: "git".to_owned(),
            result: Ok("Could not reconnect git: rejected".to_owned()),
        },
    );
    let Some(PageState::Mcps {
        status,
        status_tone,
        ..
    }) = app.page.as_ref()
    else {
        panic!("mcps page should stay open");
    };
    assert_eq!(status.as_deref(), Some("Could not reconnect git: rejected"));
    assert_eq!(*status_tone, Some(McpStatusTone::Warning));
    assert_eq!(app.status.text, "Other status");

    apply_runtime_event(
        &mut app,
        RuntimeEvent::McpReconnectDone {
            name: "git".to_owned(),
            result: Err("Unknown MCP server: git".to_owned()),
        },
    );
    let Some(PageState::Mcps {
        status,
        status_tone,
        ..
    }) = app.page.as_ref()
    else {
        panic!("mcps page should stay open");
    };
    assert_eq!(
        status.as_deref(),
        Some(crate::app::copy::MCP_RECONNECT_FAILED)
    );
    assert_eq!(*status_tone, Some(McpStatusTone::Error));
    assert_eq!(app.status.text, "Other status");
    assert_eq!(
        app.toast.active_text(),
        Some(crate::app::copy::MCP_RECONNECT_FAILED)
    );
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Error)
    );
    assert!(app.toast.transient_until().is_some());
    assert!(matches!(
        app.turns.last().unwrap().response.as_slice(),
        [TranscriptLine::Note { text, kind: NoteKind::Error }]
            if text == "Error: MCP reconnect failed · Unknown MCP server: git"
    ));
}

#[test]
fn mcp_health_check_runtime_events_handle_results_empty_and_errors() {
    use crate::app::state::McpStatusTone;
    use crate::app::transcript::{NoteKind, TranscriptLine};

    let mut app = mcps_test_app();
    app.status.set(crate::app::copy::CHECKING_MCP, None);
    apply_runtime_event(
        &mut app,
        RuntimeEvent::McpHealthCheckDone {
            result: Ok(vec!["git: ok".to_owned(), "docs: failed (boom)".to_owned()]),
        },
    );
    let Some(PageState::Mcps {
        status,
        status_tone,
        ..
    }) = app.page.as_ref()
    else {
        panic!("mcps page should stay open");
    };
    assert_eq!(
        status.as_deref(),
        Some(crate::app::copy::MCP_HEALTH_CHECK_COMPLETE)
    );
    assert_eq!(*status_tone, Some(McpStatusTone::Notice));
    assert!(app.status.text.is_empty());
    assert!(matches!(
        app.turns.last().unwrap().response.as_slice(),
        [TranscriptLine::Plain(a), TranscriptLine::Plain(b)]
            if a == "git: ok" && b == "docs: failed (boom)"
    ));

    app.status.set(crate::app::copy::CHECKING_MCP, None);
    apply_runtime_event(
        &mut app,
        RuntimeEvent::McpHealthCheckDone {
            result: Ok(Vec::new()),
        },
    );
    assert!(matches!(
        app.turns.last().unwrap().response.as_slice(),
        [TranscriptLine::Plain(text)] if text == crate::app::copy::NO_MCP_SERVERS
    ));

    apply_runtime_event(
        &mut app,
        RuntimeEvent::McpHealthCheckDone {
            result: Err("boom".to_owned()),
        },
    );
    let Some(PageState::Mcps {
        status,
        status_tone,
        ..
    }) = app.page.as_ref()
    else {
        panic!("mcps page should stay open");
    };
    assert_eq!(
        status.as_deref(),
        Some(crate::app::copy::MCP_HEALTH_CHECK_FAILED)
    );
    assert_eq!(*status_tone, Some(McpStatusTone::Error));
    assert!(app.status.text.is_empty());
    assert_eq!(
        app.toast.active_text(),
        Some(crate::app::copy::MCP_HEALTH_CHECK_FAILED)
    );
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Error)
    );
    assert!(app.toast.transient_until().is_some());
    assert!(matches!(
        app.turns.last().unwrap().response.as_slice(),
        [TranscriptLine::Note { text, kind: NoteKind::Error }]
            if text == "Error: MCP health check failed · boom"
    ));
}

#[test]
fn command_menu_mouse_click_only_completes_command() {
    let mut app = test_app();
    app.set_input("/mo", usize::MAX);
    let _ = refresh_menu_after_input(&mut app);
    let _ = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let geom = crate::app::view_bridge::last_menu_geom().expect("inline command menu geom");
    let mut target_row1 = None;
    for r in geom.panel_top1..geom.panel_top1 + geom.height {
        if geom.hit_item(r) == Some(0) {
            target_row1 = Some(r);
            break;
        }
    }
    let row1 = target_row1.expect("item 0 visible row");
    let down = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 4,
        row: (row1 - 1) as u16,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let up = crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        ..down
    };
    let a1 = handle_mouse(&mut app, down);
    assert!(matches!(a1, Action::None));
    assert_eq!(app.input.text, "/mo");
    assert!(app.menu.is_some());
    let a2 = handle_mouse(&mut app, up);
    assert!(matches!(a2, Action::None));
    assert_eq!(app.input.text, "/model ");
    assert!(app.menu.is_none());
}

#[test]
fn terminal_action_enter_skips_refresh_and_escape_keeps_command_menu_hidden() {
    let mut app = test_app();
    app.set_input("/xyz", usize::MAX);
    let _ = refresh_menu_after_input(&mut app);
    assert!(matches!(
        app.menu,
        Some(crate::app::menus::Menu::Command { .. })
    ));
    let enter = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(
        terminal_action(&mut app, Event::Key(enter)),
        Action::None
    ));
    assert!(app.menu.is_none());
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Warning)
    );
    assert!(app.toast.has_transient());

    app.set_input("/he", usize::MAX);
    let _ = refresh_menu_after_input(&mut app);
    assert!(matches!(
        app.menu,
        Some(crate::app::menus::Menu::Command { .. })
    ));
    let esc = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(
        terminal_action(&mut app, Event::Key(esc)),
        Action::None
    ));
    assert!(app.menu.is_none());
    assert!(app.command_menu_dismissed);
}

#[test]
fn catalog_model_accepts_images_matches_provider_model_and_input() {
    let model =
        |id: &str, input: Vec<ModelInputType>| moros_core::services::session::ModelCatalogModel {
            id: id.to_owned(),
            name: None,
            max_tokens: 4096,
            context_window: None,
            reasoning: false,
            reasoning_efforts: None,
            input,
            capabilities: None,
        };
    let catalog = ModelCatalog {
        providers: vec![moros_core::services::session::ModelCatalogProvider {
            name: "p".to_owned(),
            models: vec![
                model("text", vec![ModelInputType::Text]),
                model("vision", vec![ModelInputType::Text, ModelInputType::Image]),
            ],
        }],
        selected: None,
    };
    assert!(!catalog_model_accepts_images(&catalog, "p", "text"));
    assert!(catalog_model_accepts_images(&catalog, "p", "vision"));
    assert!(!catalog_model_accepts_images(&catalog, "p", "missing"));
    assert!(!catalog_model_accepts_images(&catalog, "other", "vision"));
}

#[test]
fn clipboard_text_paste_returns_secondary_menu_actions() {
    let mut app = test_app();
    app.input.record_history("older");
    app.status.set(crate::app::copy::READING_CLIPBOARD, None);
    assert!(matches!(
        insert_clipboard_text(&mut app, "/model "),
        Some(Action::RefreshModels)
    ));
    assert_eq!(app.input.text, "/model ");
    assert_eq!(app.input.cursor, 7);
    assert!(app.menu.is_none());
    assert!(app.status.text.is_empty());

    for (text, check) in [("/effort ", "effort"), ("/session ", "session")] {
        app.set_input("", 0);
        app.status.set(crate::app::copy::READING_CLIPBOARD, None);
        let action = insert_clipboard_text(&mut app, text);
        match check {
            "effort" => assert!(matches!(action, Some(Action::OpenEffortMenu))),
            _ => assert!(matches!(action, Some(Action::RefreshSessions))),
        }
        assert_eq!(app.input.text, text);
        assert!(app.menu.is_none());
        assert!(app.status.text.is_empty());
    }

    app.set_input("", 0);
    app.status.set("Keep me", None);
    assert!(insert_clipboard_text(&mut app, "/help ").is_none());
    assert_eq!(app.input.text, "/help ");
    assert_eq!(app.status.text, "Keep me");
    assert!(app.menu.is_none());

    app.set_input("", 0);
    assert!(insert_clipboard_text(&mut app, "hello").is_none());
    assert_eq!(app.input.text, "hello");
    assert!(app.menu.is_none());
}

#[test]
fn terminal_focus_events_sync_input_focus_and_paste_refocuses() {
    let mut app = test_app();
    assert!(app.focused && app.window_focused);
    app.dragging_scrollbar = true;
    let _ = terminal_action(&mut app, Event::FocusLost);
    assert!(!app.window_focused && !app.focused);
    assert!(!app.dragging_scrollbar);
    let _ = terminal_action(&mut app, Event::FocusGained);
    assert!(app.window_focused && app.focused);

    app.focused = false;
    let _ = terminal_action(&mut app, Event::Paste("hello".to_owned()));
    assert!(app.focused);
    assert!(app.input.text.contains("hello"));
}

#[test]
fn double_click_input_paste_marker_expands_and_blank_click_does_not() {
    let mut app = test_app();
    let pasted = "one\ntwo\nthree\nfour";
    let (marker, _) = app.paste_store.insertion(pasted, "");
    app.input.text = format!("x {marker} y");
    app.input.cursor = app.input.char_count();
    let prefix = crate::term::text::display_width(app.input_prefix());
    let row = 8u16;
    let col = (prefix + 2) as u16;
    {
        let mut layout = app.layout.borrow_mut();
        layout.width = 40;
        layout.height = 10;
        layout.main_height = 8;
        layout.main_width = 39;
        layout.input_top = Some(row);
        layout.input_lines = 1;
        layout.input_rows = vec![app.input.text.clone()];
    }
    let click = |column: u16| crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = handle_mouse(&mut app, click(col));
    assert!(app.input.text.starts_with("x [Pasted #1"));
    let _ = handle_mouse(&mut app, click(col + 1));
    assert_eq!(app.input.text, format!("x {pasted} y"));
    assert_eq!(
        app.input.cursor,
        "x ".chars().count() + pasted.chars().count()
    );
    assert!(app.last_click.is_none());
    assert!(app.focused);

    let mut plain = test_app();
    plain.input.text = "plain".to_owned();
    {
        let mut layout = plain.layout.borrow_mut();
        layout.main_height = 8;
        layout.input_top = Some(row);
        layout.input_lines = 1;
        layout.input_rows = vec![plain.input.text.clone()];
    }
    let _ = handle_mouse(&mut plain, click(col));
    let _ = handle_mouse(&mut plain, click(col));
    assert_eq!(plain.input.text, "plain");
}

#[test]
fn tool_header_click_selects_viewer_target() {
    let mut app = test_app();
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: "hi".to_owned(),
        response: vec![TranscriptLine::Tool(
            crate::app::transcript::TranscriptTool {
                name: "bash".to_owned(),
                detail: "git status".to_owned(),
                full_detail: None,
                detail_kind: "command",
                link_target: None,
                detail_expanded: false,
                metric: None,
                is_error: false,
                duration_ms: Some(12),
                started_at: None,
                call_id: "call-1".to_owned(),
                group: None,
                result: Some("on branch main".to_owned()),
                result_expanded: false,
            },
        )],
        started_at: std::time::Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 20);
    let main_height = app.layout.borrow().main_height;
    let mut header_row0 = None;
    for r1 in 1..=main_height {
        if crate::app::view_bridge::tool_call_id_at_tool_header(
            &app.turns,
            main_height,
            app.scroll_top,
            r1,
        )
        .as_deref()
            == Some("call-1")
        {
            header_row0 = Some(r1 - 1);
            break;
        }
    }
    let _ = frame;
    let header_row0 = header_row0.expect("tool header visible on screen");
    let click = |row: u16| crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = handle_mouse(&mut app, click(header_row0 as u16));
    assert_eq!(app.viewer_tool.as_deref(), Some("call-1"));
    let bottom_row = (app.layout.borrow().height - 2) as u16;
    let _ = handle_mouse(&mut app, click(bottom_row));
    assert_eq!(app.viewer_tool.as_deref(), Some("call-1"));
}

async fn plugin_test_setup(
    tag: &str,
) -> (
    Arc<SessionService>,
    Session,
    App,
    Arc<Shared>,
    mpsc::Sender<RuntimeEvent>,
    PathBuf,
) {
    let root = std::env::temp_dir().join(format!(
        "moros-tui-plugin-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let home = root.join("home");
    let cwd = root.join("project");
    let _ = std::fs::create_dir_all(&home);
    let _ = std::fs::create_dir_all(&cwd);
    let service: Service = Arc::new(SessionService::with_options(
        SessionManager::new(home.join(".moros")),
        SessionServiceOptions {
            host_kind: Some("test".to_owned()),
            home_dir: Some(home.clone()),
            lease_heartbeat_ms: Some(300_000),
            lease_stale_ms: Some(600_000),
            ..Default::default()
        },
    ));
    let session = service
        .create_session(
            &cwd,
            CreateSessionOptions {
                mode: Some(Mode::Creator),
                ..Default::default()
            },
        )
        .await
        .expect("create session");
    service
        .acquire_session_lease(&session, false)
        .await
        .expect("acquire lease");
    let mut app = test_app();
    app.session_id = session.meta().id.clone();
    app.meta = session.meta().clone();
    app.project_root = cwd;
    app.created_session_ids.insert(session.meta().id.clone());
    let shared = Arc::new(Shared::default());
    let (tx, _rx) = mpsc::channel();
    (service, session, app, shared, tx, root)
}

#[tokio::test]
async fn plugin_diff_command_sets_usage_error_and_success_turn_states() {
    use crate::app::transcript::{NoteKind, TranscriptLine, TurnOutcome};

    let (service, mut session, mut app, shared, tx, root) = plugin_test_setup("diff").await;

    let resubscribe = process_action(
        &service,
        &mut session,
        &mut app,
        &shared,
        &tx,
        Action::PluginCommand {
            name: "diff".to_owned(),
            args: String::new(),
        },
    )
    .await
    .expect("usage action");
    assert!(!resubscribe);
    let turn = app.turns.last().expect("usage turn");
    assert_eq!(turn.prompt, "/diff");
    assert_eq!(turn.outcome, TurnOutcome::Done);
    assert!(matches!(
        turn.response.as_slice(),
        [TranscriptLine::Plain(line)] if line == crate::app::plugin::DIFF_USAGE
    ));
    assert!(app.status.text.is_empty());

    let _ = process_action(
        &service,
        &mut session,
        &mut app,
        &shared,
        &tx,
        Action::PluginCommand {
            name: "diff".to_owned(),
            args: "1".to_owned(),
        },
    )
    .await
    .expect("missing seq action");
    let turn = app.turns.last().expect("error turn");
    assert_eq!(turn.prompt, "/diff");
    assert_eq!(turn.outcome, TurnOutcome::Error);
    assert!(matches!(
        turn.response.as_slice(),
        [TranscriptLine::Note {
            text,
            kind: NoteKind::Error
        }] if text == "Error: No file change event at seq 1"
    ));
    assert!(app.status.text.is_empty());
    assert_eq!(app.toast.active_text(), Some(crate::app::copy::ERROR));
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Error)
    );
    assert!(app.toast.transient_until().is_some());

    service.release_session_lease(&app.session_id).await;
    service.dispose().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn plugin_new_command_switches_session_and_clears_old_state() {
    use crate::app::transcript::{NoteKind, TranscriptLine, TurnOutcome};

    let (service, mut session, mut app, shared, tx, root) = plugin_test_setup("new").await;
    let old_id = app.session_id.clone();
    app.start_turn_without_history("old".to_owned());
    app.plan_mode = true;
    app.page = Some(PageState::Viewer(Viewer {
        title: "old".to_owned(),
        text: "old".to_owned(),
    }));
    app.queued.push(crate::app::state::QueuedMessage {
        text: "queued".to_owned(),
        images: Vec::new(),
    });

    let resubscribe = process_action(
        &service,
        &mut session,
        &mut app,
        &shared,
        &tx,
        Action::PluginCommand {
            name: "new".to_owned(),
            args: String::new(),
        },
    )
    .await
    .expect("new action");
    assert!(resubscribe);
    assert_ne!(app.session_id, old_id);
    assert_eq!(app.meta.id, app.session_id);
    assert!(app.turns.is_empty());
    assert!(app.queued.is_empty());
    assert!(app.page.is_none());
    assert!(!app.plan_mode);
    assert!(app.status.text.is_empty());
    assert!(service.open_session(&old_id).await.is_err());
    assert!(!app.created_session_ids.contains(&old_id));
    assert!(app.created_session_ids.contains(&app.session_id));

    app.review_running = true;
    let _ = process_action(
        &service,
        &mut session,
        &mut app,
        &shared,
        &tx,
        Action::PluginCommand {
            name: "new".to_owned(),
            args: String::new(),
        },
    )
    .await
    .expect("review rejection");
    let turn = app.turns.last().expect("review rejection turn");
    assert_eq!(turn.outcome, TurnOutcome::Error);
    assert!(matches!(
        turn.response.as_slice(),
        [TranscriptLine::Note {
            text,
            kind: NoteKind::Error
        }] if text == "Error: Wait for the current turn to finish"
    ));
    assert!(app.status.text.is_empty());
    assert_eq!(app.toast.active_text(), Some(crate::app::copy::ERROR));
    assert_eq!(
        app.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Error)
    );

    service.release_session_lease(&app.session_id).await;
    service.dispose().await;
    let _ = std::fs::remove_dir_all(root);
}

fn approval_prompt(tool: &str, args: serde_json::Value) -> crate::app::state::ApprovalPrompt {
    crate::app::state::ApprovalPrompt::new(moros_core::harness::ApprovalRequest {
        id: "req".to_owned(),
        tool: tool.to_owned(),
        args,
        reason: String::new(),
        risk: moros_core::events::Risk::Medium,
    })
}

#[test]
fn approval_mouse_action_uses_two_action_mapping() {
    let mut app = test_app();
    let mut prompt = approval_prompt("bash", serde_json::json!({"command": "git status"}));
    prompt.save_short = None;
    let mut deny_col0 = None;
    for col in 0..100 {
        if let Some(answer) = crate::app::view_bridge::approval_action_at_column(100, &prompt, col)
            && crate::app::view_bridge::answer_to_decision(answer)
                == moros_core::harness::ApprovalDecision::Deny
        {
            deny_col0 = Some(col);
            break;
        }
    }
    let deny_col0 = deny_col0.expect("deny action column exists");
    app.approval = Some(prompt);
    let _ = crate::app::view_bridge::build_screen_frame(&mut app, 100, 20);
    let geom = crate::app::view_bridge::last_approval_geom().expect("approval geom");
    let action = handle_mouse(
        &mut app,
        crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: deny_col0 as u16,
            row: (geom.action_row1 - 1) as u16,
            modifiers: crossterm::event::KeyModifiers::NONE,
        },
    );
    assert!(matches!(
        action,
        Action::ResolveApproval(moros_core::harness::ApprovalDecision::Deny)
    ));
    assert!(app.approval.is_none());
}

#[test]
fn approval_mouse_wheel_scrolls_preview_only_inside_expanded_detail_and_clamps() {
    let mut app = test_app();
    let mut prompt = approval_prompt("bash", serde_json::Value::String("line\n".repeat(60)));
    prompt.expanded = true;
    app.approval = Some(prompt);
    let _ = crate::app::view_bridge::build_screen_frame(&mut app, 80, 20);
    let geom = crate::app::view_bridge::last_approval_geom().expect("approval geom");
    let limit = crate::app::view_bridge::approval_scroll_limit(&app, 80, 20);
    assert!(limit > 3);
    let detail_row0 = (geom.panel_top + 1) as u16; // 1 基 row1 = panel_top + 2 > panel_top
    let border_row0 = geom.panel_top.saturating_sub(1) as u16; // 1 基 row1 = panel_top（上边框）
    let wheel = |row: u16, down: bool| crossterm::event::MouseEvent {
        kind: if down {
            MouseEventKind::ScrollDown
        } else {
            MouseEventKind::ScrollUp
        },
        column: 0,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = handle_mouse(&mut app, wheel(detail_row0, true));
    assert_eq!(app.approval.as_ref().unwrap().scroll, 3);
    for _ in 0..40 {
        let _ = handle_mouse(&mut app, wheel(detail_row0, true));
    }
    assert_eq!(app.approval.as_ref().unwrap().scroll, limit);
    let _ = handle_mouse(&mut app, wheel(border_row0, false));
    assert_eq!(app.approval.as_ref().unwrap().scroll, limit);
    let _ = handle_mouse(&mut app, wheel(detail_row0, false));
    assert_eq!(app.approval.as_ref().unwrap().scroll, limit - 3);
}

#[test]
fn approval_waits_for_resolution_but_still_allows_transcript_double_click() {
    let mut app = test_app();
    app.approval = Some(approval_prompt(
        "bash",
        serde_json::json!({"command": "ls"}),
    ));
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: "hello".to_owned(),
        response: vec![crate::app::transcript::TranscriptLine::Thinking(
            crate::app::transcript::TranscriptThinking {
                header: "Thought".to_owned(),
                started_at: None,
                body: vec!["deep".to_owned()],
                partial: String::new(),
                running: false,
                expanded: false,
            },
        )],
        started_at: std::time::Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    app.has_input = true;
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 20);
    let thinking_row0 = frame
        .lines
        .iter()
        .take(app.layout.borrow().main_height)
        .position(|l| l.contains("Thought"))
        .expect("thinking header visible") as u16;
    let click = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row: thinking_row0,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = handle_mouse(&mut app, click);
    std::thread::sleep(std::time::Duration::from_millis(10));
    let _ = handle_mouse(&mut app, click);
    let crate::app::transcript::TranscriptLine::Thinking(thinking) = &app.turns[0].response[0]
    else {
        unreachable!()
    };
    assert!(thinking.expanded);
    assert!(app.approval.is_some());
}

#[test]
fn osc52_sequence_encodes_text_and_empty_copy_is_ignored() {
    assert_eq!(osc52_sequence("hi"), "\x1b]52;c;aGk=\x07");
    assert_eq!(osc52_sequence(""), "\x1b]52;c;\x07");

    let mut app = test_app();
    begin_copy(&mut app, "   ".to_owned());
    assert!(app.toast.active().is_none());
}

#[test]
fn toast_messages_render_in_status_line_without_overlay() {
    let mut app = test_app();
    app.start_turn_without_history("hello".to_owned());
    app.has_input = true;
    app.status.set("Thinking…", None);

    app.toast.copy_success(crate::app::copy::COPIED);
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let copied = plain
        .iter()
        .find(|line| line.contains("Copied!"))
        .unwrap_or_else(|| panic!("toast left the status line: {plain:?}"));
    assert!(
        copied.trim_start().starts_with("· Copied!"),
        "success toast uses neutral status symbol: {copied:?}"
    );
    assert!(
        copied.ends_with("· Copied!  "),
        "idle toast sits on the right edge with 2-column right margin: {copied:?}"
    );
    assert!(
        plain.iter().all(|line| !line.contains("Thinking…")),
        "toast temporarily occupies the runtime status row: {plain:?}"
    );
    assert!(
        frame
            .cells
            .iter()
            .all(|cell| !crate::term::text::strip_ansi(&cell.text).contains("Copied!")),
        "toast must never render as an overlay cell"
    );

    app.toast.error("Copy failed");
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let failed = frame
        .lines
        .iter()
        .find(|line| line.contains("Copy failed"))
        .expect("error toast line");
    assert!(
        crate::term::text::strip_ansi(failed)
            .trim_start()
            .starts_with("! Copy failed"),
        "error toast uses warning symbol: {failed:?}"
    );
    assert!(
        crate::term::text::strip_ansi(failed).ends_with("! Copy failed  "),
        "error toast sits on the right edge: {failed:?}"
    );
    assert!(failed.contains(crate::term::theme::ERROR));
    assert!(
        frame
            .cells
            .iter()
            .all(|cell| !crate::term::text::strip_ansi(&cell.text).contains("Copy failed"))
    );

    app.toast.notice("x".repeat(200));
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 30, 20);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain
            .iter()
            .any(|line| line.trim_start().starts_with("· xxx")),
        "long toast stays in status line: {plain:?}"
    );
    assert!(
        plain
            .iter()
            .all(|line| crate::term::text::display_width(line) <= 30),
        "long toast truncates to screen width: {plain:?}"
    );
    assert!(
        frame
            .cells
            .iter()
            .all(|cell| !crate::term::text::strip_ansi(&cell.text).contains("xxx")),
        "long toast must not become an overlay"
    );

    app.toast.clear_transient();
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain.iter().any(|line| line.contains("Thinking…")),
        "underlying status returns after toast expires: {plain:?}"
    );

    app.toast.sticky("Reconnecting…");
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 20);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain.iter().any(|line| line.contains("Reconnecting…")),
        "sticky toast stays visible in status line: {plain:?}"
    );
    assert!(
        frame
            .cells
            .iter()
            .all(|cell| !crate::term::text::strip_ansi(&cell.text).contains("Reconnecting…"))
    );
}

#[test]
fn toast_moves_to_right_of_turn_row_and_outranks_elapsed_and_tokens() {
    let mut app = test_app();
    app.running = true;
    app.start_turn_without_history("hello".to_owned());
    app.has_input = true;
    app.status.set_turn("Waiting for response…");
    let turn = app.turns.last_mut().unwrap();
    turn.tokens_used = 12_000;
    turn.started_at = std::time::Instant::now() - std::time::Duration::from_secs(80);
    app.toast.copy_success(crate::app::copy::COPIED);

    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let turn_line = plain
        .iter()
        .find(|line| line.contains("Waiting for response…"))
        .unwrap_or_else(|| panic!("turn row missing: {plain:?}"));
    assert!(
        turn_line.ends_with("· Copied!"),
        "toast should sit on the right of the turn row: {turn_line:?}"
    );
    assert!(
        !turn_line.contains("⇣") && !turn_line.contains("1m20s"),
        "toast outranks elapsed/tokens on the right: {turn_line:?}"
    );
    assert_eq!(
        plain.iter().filter(|line| line.contains("Copied!")).count(),
        1,
        "toast must not duplicate on runtime status row: {plain:?}"
    );
    assert!(
        frame
            .cells
            .iter()
            .all(|cell| !crate::term::text::strip_ansi(&cell.text).contains("Copied!")),
        "toast must never render as an overlay cell"
    );

    app.toast.clear_transient();
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain.iter().all(|line| !line.contains("Copied!")),
        "toast disappears after expiry: {plain:?}"
    );
    let restored = plain
        .iter()
        .find(|line| line.contains("Waiting for response…"))
        .expect("turn row restored");
    assert!(
        restored.contains("1m20s") && restored.contains("⇣12K"),
        "elapsed/tokens return after toast expires: {restored:?}"
    );
}

#[test]
fn banner_row_sits_directly_above_input_border_and_shifts_transcript() {
    let mut app = test_app();
    app.has_input = true;
    let _ = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let height_without = app.layout.borrow().main_height;

    app.banner.show_mode_switch("AUTO");
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    assert_eq!(
        app.layout.borrow().main_height + 1,
        height_without,
        "active banner consumes one footer row"
    );
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let idx = plain
        .iter()
        .position(|line| line.contains("Switched to mode: AUTO"))
        .unwrap_or_else(|| panic!("mode banner line missing: {plain:?}"));
    assert_eq!(idx + 1, plain.len() - 4, "banner directly above border");
    assert!(
        plain[idx + 1].trim().starts_with("────"),
        "next line is input top border: {:?}",
        plain[idx + 1]
    );
}

#[test]
fn small_screen_tip_stays_ambient_while_typing() {
    let mut app = test_app();
    app.has_input = true;
    let _ = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let height_without = app.layout.borrow().main_height;

    app.banner.maybe_trigger_small_screen_tip(24, true);
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    assert_eq!(app.layout.borrow().main_height + 1, height_without);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain.iter().any(|line| line.contains("Tight on space?")),
        "small-screen tip visible: {plain:?}"
    );

    app.set_input("typing", 6);
    app.note_input_edited();
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain.iter().any(|line| line.contains("Tight on space?")),
        "ambient small-screen tip survives typing: {plain:?}"
    );
}

#[test]
fn turn_status_row_hidden_idle_and_appears_when_running() {
    let mut app = test_app();
    app.has_input = true;
    let idle_frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let idle_height = app.layout.borrow().main_height;
    let idle_plain: Vec<String> = idle_frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(!idle_plain.iter().any(|line| line.contains("[stop]")));

    app.running = true;
    app.status.set_turn(crate::app::copy::THINKING);
    let running_frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    assert_eq!(
        app.layout.borrow().main_height + 1,
        idle_height,
        "turn status row consumes one footer row while running"
    );
    let plain: Vec<String> = running_frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let idx = plain
        .iter()
        .position(|line| line.contains("Thinking…"))
        .unwrap_or_else(|| panic!("turn status row missing: {plain:?}"));
    assert!(
        !plain[idx].contains("[stop]"),
        "[stop] button is removed from turn row: {:?}",
        plain[idx]
    );
    assert!(
        plain[idx - 1].trim().is_empty(),
        "bottom status line stays blank when only turn activity exists: {:?}",
        plain[idx - 1]
    );
    assert!(
        plain[idx + 1].trim().starts_with("────"),
        "turn row sits directly above input top border: {:?}",
        plain[idx + 1]
    );

    app.running = false;
    let stopped_frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    assert_eq!(app.layout.borrow().main_height, idle_height);
    assert!(
        !stopped_frame
            .lines
            .iter()
            .map(|line| crate::term::text::strip_ansi(line))
            .any(|line| line.contains("Thinking…")),
        "turn row disappears after turn ends"
    );
}

#[test]
fn idle_background_tasks_show_grok_watcher_cue_and_clear_when_done() {
    let mut app = test_app();
    app.has_input = true;
    let _ = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    let idle_height = app.layout.borrow().main_height;

    app.background_tasks.insert("task-1".to_owned());
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    assert_eq!(app.layout.borrow().main_height + 1, idle_height);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let watcher = plain
        .iter()
        .find(|line| line.contains("1 command still running"))
        .unwrap_or_else(|| panic!("watcher cue missing: {plain:?}"));
    assert!(watcher.contains('○'), "first pulse frame: {watcher:?}");
    assert!(
        watcher
            .trim_start()
            .starts_with("○ 1 command still running")
    );
    assert!(!plain.iter().any(|line| line.contains("[stop]")));
    assert!(
        plain.last().is_some_and(|line| line.contains("◆ 1 task")),
        "tasks chip counts background commands: {:?}",
        plain.last()
    );

    app.spinner_frame = 4;
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let watcher = plain
        .iter()
        .find(|line| line.contains("1 command still running"))
        .unwrap();
    assert!(watcher.contains('◎'), "pulse advances: {watcher:?}");

    app.background_tasks.insert("task-2".to_owned());
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain
            .iter()
            .any(|line| line.contains("2 commands still running")),
        "plural watcher cue: {plain:?}"
    );

    app.running = true;
    app.status.set_turn(crate::app::copy::THINKING);
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(plain.iter().any(|line| line.contains("Thinking…")));
    assert!(
        plain.iter().all(|line| !line.contains("still running")),
        "active turn activity takes over the row: {plain:?}"
    );

    app.running = false;
    app.background_tasks.clear();
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 100, 24);
    assert_eq!(app.layout.borrow().main_height, idle_height);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(plain.iter().all(|line| !line.contains("still running")));
}

#[test]
fn turn_status_row_follows_queue_and_precedes_banner_with_queued_hint() {
    let mut app = test_app();
    app.has_input = true;
    app.running = true;
    app.status.set_turn(crate::app::copy::RUNNING_TOOL);
    app.queued.push(crate::app::state::QueuedMessage {
        text: "queued follow-up".to_owned(),
        images: Vec::new(),
    });
    app.banner.show_mode_switch("AUTO");
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let queue_idx = plain
        .iter()
        .position(|line| line.contains("queued follow-up"))
        .expect("queue line");
    let turn_idx = plain
        .iter()
        .position(|line| line.contains("Running…"))
        .expect("turn row");
    let banner_idx = plain
        .iter()
        .position(|line| line.contains("Switched to mode: AUTO"))
        .expect("banner row");
    assert!(queue_idx < turn_idx && turn_idx < banner_idx);
    assert!(
        plain[turn_idx].contains("1 queued, Enter to send now"),
        "turn row shows queued count and hint: {:?}",
        plain[turn_idx]
    );
    assert!(!plain[turn_idx].contains("[stop]"));
}

#[test]
fn non_turn_notice_stays_in_bottom_status_line_without_spinner_or_timers() {
    let mut app = test_app();
    app.has_input = true;
    app.running = true;
    app.status.set(crate::app::copy::READING_CLIPBOARD, None);
    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let notice = plain
        .iter()
        .find(|line| line.contains("Reading clipboard…"))
        .expect("clipboard notice");
    assert!(
        notice.trim_start().starts_with("· Reading clipboard…"),
        "footer notice uses static dot symbol: {notice:?}"
    );
    assert!(!notice.contains("[stop]"));
    assert!(!notice.contains("0.0s"));
    assert!(!notice.contains("⇣"));
    let turn = plain
        .iter()
        .find(|line| line.contains("Waiting…"))
        .unwrap_or_else(|| panic!("turn row fallback missing: {plain:?}"));
    assert!(turn.contains('⠋') || turn.contains('⠙') || turn.contains('⠹'));
    assert!(!turn.contains("Reading clipboard…"));
    assert!(!turn.contains("[stop]"));
}

#[test]
fn review_turn_row_shows_and_menu_or_narrow_width_hides_it() {
    let mut app = test_app();
    app.has_input = true;
    app.running = true;
    app.status.set_turn(crate::app::copy::THINKING);
    app.menu = Some(crate::app::menus::Menu::Model {
        state: crate::app::menus::MenuListState {
            selected: 0,
            scroll: 0,
            hover: None,
            pressed: None,
        },
        items: Vec::new(),
    });
    assert!(!crate::app::view_bridge::turn_status_visible(&app, 80));
    assert!(!crate::app::view_bridge::turn_status_visible(&app, 15));
    app.menu = None;
    assert!(crate::app::view_bridge::turn_status_visible(&app, 80));
    assert!(!crate::app::view_bridge::turn_status_visible(&app, 15));

    let mut review = test_app();
    review.has_input = true;
    review.review_running = true;
    review.review_started_at = Some(std::time::Instant::now());
    review.status.set_turn(crate::app::copy::REVIEWING);
    let frame = crate::app::view_bridge::build_screen_frame(&mut review, 80, 24);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    assert!(
        plain
            .iter()
            .any(|line| line.contains("Reviewing changes…") && !line.contains("[stop]")),
        "review uses turn row without stop button: {plain:?}"
    );
    assert!(plain.iter().all(|line| !line.contains("[stop]")));

    let mut idle = test_app();
    assert!(!crate::app::view_bridge::turn_status_visible(&idle, 80));
    idle.background_tasks.insert("task-1".to_owned());
    assert!(crate::app::view_bridge::turn_status_visible(&idle, 80));
    assert!(!crate::app::view_bridge::turn_status_visible(&idle, 15));
}

#[test]
fn footer_info_line_shows_status_chips_and_link_hint_stays_in_status_line() {
    use crate::app::state::{HighlightedLink, McpSummary, QueuedMessage};

    let mut app = test_app();
    app.has_input = true;
    app.info.project = "Moros".to_owned();
    app.info.branch = Some("main".to_owned());
    app.model_label = "gpt-5".to_owned();
    app.effort = "high".to_owned();
    app.info.context_used = 12_000;
    app.info.context_window = Some(128_000);
    app.info.cache_hit_rate = 0.98;
    app.review_running = true;
    app.queued.push(QueuedMessage {
        text: "follow-up".to_owned(),
        images: Vec::new(),
    });
    app.mcp_summary = Some(McpSummary {
        connected: 2,
        total: 3,
    });
    app.highlighted_link = Some(HighlightedLink {
        index: 0,
        target: "https://example.com/docs".to_owned(),
    });

    let frame = crate::app::view_bridge::build_screen_frame(&mut app, 120, 30);
    let plain: Vec<String> = frame
        .lines
        .iter()
        .map(|line| crate::term::text::strip_ansi(line))
        .collect();
    let status = plain
        .iter()
        .find(|line| line.contains("Alt+Enter open"))
        .unwrap_or_else(|| panic!("link hint missing: {plain:?}"));
    assert!(status.contains("Alt+Enter open · Esc"));
    assert!(!status.contains("https://example.com/docs"));

    let info = plain
        .iter()
        .find(|line| line.contains("📊 12K / 128K"))
        .unwrap_or_else(|| panic!("info chips line missing: {plain:?}"));
    for expected in [
        "↗ https://example.com/docs",
        "1 queued",
        "◆ 1 task",
        "MCP 2/3",
        "📊 12K / 128K",
        "ASK",
    ] {
        assert!(info.contains(expected), "missing {expected:?}: {info:?}");
    }
    let link = info.find("↗ https://example.com/docs").unwrap();
    let queue = info.find("1 queued").unwrap();
    let tasks = info.find("◆ 1 task").unwrap();
    let mcp = info.find("MCP 2/3").unwrap();
    let context = info.find("📊 12K / 128K").unwrap();
    let badge = info.find("ASK").unwrap();
    assert!(
        context < link && link < queue && queue < tasks && tasks < mcp && mcp < badge,
        "context stays on left, chips precede badge: {info:?}"
    );
    assert!(crate::term::text::display_width(info) <= 120);
}

#[test]
fn queue_resume_waits_for_explicit_send_or_non_aborted_turn_and_pauses_on_approval() {
    use crate::app::state::{PlanReview, QueuedMessage, SpecReview};
    use crate::app::transcript::{SpecStage, TranscriptPlan, TranscriptSpec};

    let push = |app: &mut App, text: &str| {
        app.queued.push(QueuedMessage {
            text: text.to_owned(),
            images: Vec::new(),
        });
    };
    let mut app = test_app();
    push(&mut app, "first");
    drain_queue_after_turn(&mut app, true);
    assert!(app.pending_prompt.is_none());
    assert_eq!(app.queued.len(), 1);

    app.send_queued_after_abort = true;
    drain_queue_after_turn(&mut app, true);
    assert_eq!(app.pending_prompt.as_deref(), Some("first"));
    assert!(app.queued.is_empty());
    assert!(!app.send_queued_after_abort);

    app.pending_prompt = None;
    push(&mut app, "after error");
    drain_queue_after_turn(&mut app, false);
    assert_eq!(app.pending_prompt.as_deref(), Some("after error"));
    assert!(app.queued.is_empty());

    app.pending_prompt = None;
    push(&mut app, "behind plan");
    app.page = Some(PageState::Plan(PlanReview {
        plan: TranscriptPlan {
            text: "plan".to_owned(),
        },
    }));
    app.send_queued_after_abort = true;
    drain_queue_after_turn(&mut app, false);
    assert!(app.pending_prompt.is_none());
    assert_eq!(app.queued.len(), 1);
    assert!(!app.send_queued_after_abort);

    app.page = Some(PageState::Spec(SpecReview {
        spec: TranscriptSpec {
            stage: SpecStage::Design,
            text: "design".to_owned(),
        },
    }));
    drain_queue_after_turn(&mut app, false);
    assert!(app.pending_prompt.is_none());
    assert_eq!(app.queued.len(), 1);

    app.page = None;
    app.review_completed = true;
    app.queued.clear();
    push(&mut app, "behind deferred review");
    drain_queue_after_turn(&mut app, false);
    assert!(app.pending_prompt.is_none());
    assert_eq!(app.queued.len(), 1);

    app.start_turn("draft turn".to_owned());
    assert!(!app.review_completed);
    drain_queue_after_turn(&mut app, false);
    assert_eq!(
        app.pending_prompt.as_deref(),
        Some("behind deferred review")
    );
    assert!(app.queued.is_empty());
}
