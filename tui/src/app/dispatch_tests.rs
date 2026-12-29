use super::*;
use crate::app::state::ApprovalPrompt;
use std::path::PathBuf;

fn dummy_meta() -> moros_core::session::SessionMeta {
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
    }
}

fn test_app() -> App {
    App::new(
        "s".to_owned(),
        PathBuf::from("."),
        dummy_meta(),
        PathBuf::from("."),
    )
}

#[test]
fn incomplete_escape_start_matches_ts_rules() {
    assert_eq!(incomplete_escape_start("\x1b"), None);
    assert_eq!(incomplete_escape_start("\x1b["), Some(0));
    assert_eq!(incomplete_escape_start("ab\x1b[200"), Some(2));
    assert_eq!(incomplete_escape_start("\x1bO"), Some(0));
    assert_eq!(incomplete_escape_start("\x1b[A"), None);
    assert_eq!(incomplete_escape_start("\x1b]0;title"), Some(0));
    assert_eq!(incomplete_escape_start("\x1b]0;title\x07"), None);
}

#[test]
fn approval_single_key_only_ignores_multichar_chunk() {
    let mut app = test_app();
    app.approval = Some(ApprovalPrompt::new(moros_core::harness::ApprovalRequest {
        id: "r".to_owned(),
        tool: "bash".to_owned(),
        args: serde_json::json!({}),
        reason: String::new(),
        risk: moros_core::events::Risk::Medium,
    }));
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let actions = handle_raw_chunk(&mut app, "ly");
    assert!(actions.is_empty());
    assert!(app.approval.is_some());
    let actions = handle_raw_chunk(&mut app, "y");
    assert!(matches!(
        actions.as_slice(),
        [Action::ResolveApproval(ApprovalDecision::Allow)]
    ));
    assert!(app.approval.is_none());
}

#[test]
fn paste_block_folds_and_shift_enter_newlines() {
    let mut app = test_app();
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let body = (0..12)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let chunk = format!("{PASTE_START}{body}{PASTE_END}");
    handle_raw_chunk(&mut app, &chunk);
    assert!(app.input.text.contains("Pasted"), "got: {}", app.input.text);
    handle_raw_chunk(&mut app, "x");
    handle_raw_chunk(&mut app, "\x1b[13;2u");
    assert!(app.input.text.ends_with("x\n"));
    handle_raw_chunk(&mut app, "\x1b\r");
    assert!(app.input.text.ends_with("x\n"));
}

fn reset_machine() {
    MACHINE.with(|m| *m.borrow_mut() = InputMachine::default());
}

fn sample_approval_prompt() -> ApprovalPrompt {
    ApprovalPrompt::new(moros_core::harness::ApprovalRequest {
        id: "r1".to_owned(),
        tool: "bash".to_owned(),
        args: serde_json::json!({ "command": "cargo test" }),
        reason: String::new(),
        risk: moros_core::events::Risk::Medium,
    })
}

fn sample_question_request() -> crate::app::question::QuestionRequest {
    use crate::app::question::{QuestionItem, QuestionOption, QuestionRequest};
    let opt = |l: &str| QuestionOption {
        label: l.to_owned(),
        description: None,
    };
    QuestionRequest {
        id: "q1".to_owned(),
        tool_call_id: "tc1".to_owned(),
        questions: vec![
            QuestionItem {
                header: "Q0".to_owned(),
                question: "Pick one".to_owned(),
                options: vec![opt("Alpha"), opt("Beta")],
                multi_select: false,
            },
            QuestionItem {
                header: "Q1".to_owned(),
                question: "Pick many".to_owned(),
                options: vec![opt("Gamma"), opt("Delta")],
                multi_select: true,
            },
        ],
    }
}

#[test]
fn ctrl_c_clears_draft_allows_undo_then_arms_and_exits() {
    reset_machine();
    let mut app = test_app();
    app.set_input("hello draft", 11);
    app.input.cursor = app.input.char_count();
    let a1 = handle_raw_chunk(&mut app, "\x03");
    assert!(a1.is_empty());
    assert!(app.input.text.is_empty());
    assert_eq!(
        app.banner.active_tip_kind(),
        Some(crate::app::banner::TipKind::Undo)
    );
    assert_eq!(app.toast.active_text(), None);
    assert!(app.exit_armed_until.is_none());

    handle_raw_chunk(&mut app, "\x1a");
    assert_eq!(app.input.text, "hello draft");

    handle_raw_chunk(&mut app, "\x03");
    assert!(app.input.text.is_empty());
    let a2 = handle_raw_chunk(&mut app, "\x03");
    assert!(a2.is_empty());
    assert!(app.exit_armed_until.is_some());
    assert!(!app.exit_requested);
    assert_eq!(app.toast.active_text(), Some("Ctrl+C: press again to exit"));
    let a3 = handle_raw_chunk(&mut app, "\x03");
    assert!(matches!(a3.as_slice(), [Action::Quit]));
    assert!(app.exit_requested);
}

#[test]
fn ctrl_c_running_aborts_first_then_exits_and_page_dismisses_first() {
    reset_machine();
    let mut app = test_app();
    app.running = true;
    let a1 = handle_raw_chunk(&mut app, "\x03");
    assert!(matches!(a1.as_slice(), [Action::Abort]));
    assert_eq!(app.status.text, STOPPING);
    assert!(!app.exit_requested);
    let a2 = handle_raw_chunk(&mut app, "\x03");
    assert!(matches!(a2.as_slice(), [Action::Quit]));
    assert!(app.exit_requested);

    reset_machine();
    let mut page_app = test_app();
    page_app.page = Some(PageState::Help);
    handle_raw_chunk(&mut page_app, "\x03");
    assert!(page_app.page.is_none());
    assert!(!page_app.exit_requested);
    assert!(page_app.exit_armed_until.is_some());
    let a3 = handle_raw_chunk(&mut page_app, "\x03");
    assert!(matches!(a3.as_slice(), [Action::Quit]));
}

#[test]
fn escape_tail_buffered_and_completed_across_chunks_or_flushed_by_tick() {
    reset_machine();
    let mut app = test_app();
    app.input.history = vec!["earlier command".to_owned()];
    assert!(handle_raw_chunk(&mut app, "\x1b[").is_empty());
    assert_eq!(app.input.text, "");
    handle_raw_chunk(&mut app, "A");
    assert_eq!(
        app.input.text, "earlier command",
        "combined CSI A must be Up, not literal [A"
    );

    reset_machine();
    let mut app2 = test_app();
    handle_raw_chunk(&mut app2, "\x1b[");
    assert_eq!(app2.input.text, "");
    MACHINE.with(|m| {
        m.borrow_mut().input_tail_since = Some(Instant::now() - Duration::from_millis(100));
    });
    let ticked = tick(&mut app2);
    assert!(ticked.is_some());
    assert!(
        app2.input.text.ends_with('['),
        "50ms tail timeout must flush as text, got {:?}",
        app2.input.text
    );
}

#[test]
fn paste_split_across_chunks_folds_and_ctrl_z_undoes_whole_paste() {
    reset_machine();
    // 单块完整粘贴：一步撤销回空（对齐 TS recordUndo 对粘贴按 single 独立成步）
    let mut app = test_app();
    let body: String = (0..30)
        .map(|i| format!("row {i} of pasted content\n"))
        .collect();
    handle_raw_chunk(&mut app, &format!("{PASTE_START}{body}{PASTE_END}"));
    assert!(
        app.input.text.contains("Pasted #1"),
        "expected folded marker, got {:?}",
        app.input.text
    );
    handle_raw_chunk(&mut app, "\x1a");
    assert_eq!(
        app.input.text, "",
        "single-chunk paste undo restores pre-paste draft"
    );

    // 跨块粘贴：每块 pasteInsertion 各自折叠并 setInput，故每块是一步撤销（与 TS editInput 完全一致）
    reset_machine();
    let mut app2 = test_app();
    let bytes = body.as_bytes();
    let mid = bytes.len() / 2;
    handle_raw_chunk(&mut app2, &format!("{PASTE_START}{}", &body[..mid]));
    handle_raw_chunk(&mut app2, &format!("{}{PASTE_END}", &body[mid..]));
    assert!(
        app2.input.text.contains("Pasted #"),
        "chunked paste must fold"
    );
    handle_raw_chunk(&mut app2, "\x1a");
    assert!(
        app2.input.text.contains("Pasted #1"),
        "one Ctrl+Z undoes last paste chunk"
    );
    handle_raw_chunk(&mut app2, "\x1a");
    assert_eq!(
        app2.input.text, "",
        "second Ctrl+Z undoes first paste chunk"
    );
}

#[test]
fn question_single_cancel_digit_other_editing_skip_and_decline() {
    reset_machine();
    let mut app = test_app();
    app.question = Some(crate::app::question::QuestionPromptState::new(
        sample_question_request(),
    ));

    handle_raw_chunk(&mut app, " ");
    assert_eq!(
        app.question.as_ref().unwrap().drafts[0].selected,
        vec!["Alpha"]
    );
    handle_raw_chunk(&mut app, " ");
    assert!(
        app.question.as_ref().unwrap().drafts[0].selected.is_empty(),
        "re-selecting single option cancels"
    );

    handle_raw_chunk(&mut app, "1");
    assert_eq!(
        app.question.as_ref().unwrap().drafts[0].selected,
        vec!["Alpha"]
    );
    handle_raw_chunk(&mut app, "2");
    assert_eq!(
        app.question.as_ref().unwrap().drafts[0].selected,
        vec!["Beta"]
    );

    handle_raw_chunk(&mut app, "\x1b[B");
    handle_raw_chunk(&mut app, "\x1b[B");
    assert_eq!(
        app.question.as_ref().unwrap().selection,
        2,
        "selection reaches Other row"
    );
    handle_raw_chunk(&mut app, "\r");
    assert!(app.question.as_ref().unwrap().editing);
    handle_raw_chunk(&mut app, "custom answer");
    assert_eq!(
        app.question.as_ref().unwrap().drafts[0].custom,
        "custom answer"
    );
    let esc_actions = handle_raw_chunk(&mut app, "\x1b");
    assert!(esc_actions.is_empty());
    assert!(
        !app.question.as_ref().unwrap().editing,
        "Esc in editing only exits editing"
    );
    assert!(app.question.is_some());

    handle_raw_chunk(&mut app, "\t");
    assert_eq!(app.question.as_ref().unwrap().index, 1);
    handle_raw_chunk(&mut app, " ");
    assert_eq!(
        app.question.as_ref().unwrap().drafts[1].selected,
        vec!["Gamma"]
    );
    handle_raw_chunk(&mut app, " ");
    assert!(
        app.question.as_ref().unwrap().drafts[1].selected.is_empty(),
        "multi-select toggles off on second Space"
    );
    handle_raw_chunk(&mut app, "1");
    handle_raw_chunk(&mut app, "2");
    assert_eq!(
        app.question.as_ref().unwrap().drafts[1].selected.len(),
        2,
        "digits accumulate multi-select"
    );
}

#[test]
fn question_multiselect_skip_and_empty_submit_and_decline() {
    reset_machine();
    let mut app = test_app();
    app.question = Some(crate::app::question::QuestionPromptState::new(
        sample_question_request(),
    ));

    // 空答案 Tab 到最后一题不会提交也不会关闭（对齐 TS submitQuestion answers.length===0 return）
    handle_raw_chunk(&mut app, "\t");
    assert_eq!(app.question.as_ref().unwrap().index, 1);
    let tab_actions = handle_raw_chunk(&mut app, "\t");
    assert!(tab_actions.is_empty());
    assert!(
        app.question.is_some(),
        "empty submit must keep question open"
    );

    // 回到第 0 题填好答案，再 s 跳过第 0 题应清空草稿并前进
    handle_raw_chunk(&mut app, "\x1b[D");
    handle_raw_chunk(&mut app, "1");
    handle_raw_chunk(&mut app, "s");
    assert_eq!(app.question.as_ref().unwrap().index, 1);
    assert!(app.question.as_ref().unwrap().drafts[0].selected.is_empty());
    assert!(app.question.as_ref().unwrap().drafts[0].custom.is_empty());

    // 第 1 题多选两项后 Enter 提交成功
    handle_raw_chunk(&mut app, "1");
    handle_raw_chunk(&mut app, "2");
    let submit = handle_raw_chunk(&mut app, "\t");
    assert!(matches!(
        submit.as_slice(),
        [Action::ResolveQuestion(QuestionOutcome::Answered)]
    ));
    assert!(app.question.is_none());

    let mut app2 = test_app();
    app2.question = Some(crate::app::question::QuestionPromptState::new(
        sample_question_request(),
    ));
    let esc = handle_raw_chunk(&mut app2, "\x1b");
    assert!(matches!(
        esc.as_slice(),
        [Action::ResolveQuestion(QuestionOutcome::Declined)]
    ));
    assert!(app2.question.is_none());
    assert!(matches!(
        app2.pending_question_resolution,
        Some(QuestionOutcome::Declined)
    ));
}

#[test]
fn approval_d_expand_escape_denies_and_shift_tab_cycles_mode() {
    reset_machine();
    let mut app = test_app();
    app.approval = Some(sample_approval_prompt());
    let _ = view_bridge::build_screen_frame(&mut app, 100, 24);
    handle_raw_chunk(&mut app, "d");
    assert!(
        app.approval.as_ref().unwrap().expanded,
        "d expands approval detail"
    );
    handle_raw_chunk(&mut app, "d");
    assert!(!app.approval.as_ref().unwrap().expanded);
    let esc = handle_raw_chunk(&mut app, "\x1b");
    assert!(matches!(
        esc.as_slice(),
        [Action::ResolveApproval(ApprovalDecision::Deny)]
    ));
    assert!(app.approval.is_none());

    reset_machine();
    let mut app2 = test_app();
    let mode_before = app2.approval_mode;
    let st = handle_raw_chunk(&mut app2, "\x1b[Z");
    assert_ne!(
        app2.approval_mode, mode_before,
        "Shift+Tab cycles approval mode in idle"
    );
    assert!(st.iter().any(|a| matches!(a, Action::SetApproval(_))) || !st.is_empty());
    assert_eq!(
        app2.banner.mode_text(),
        Some("Switched to mode: AUTO"),
        "Shift+Tab shows mode switch banner"
    );
    assert_eq!(
        app2.toast.active_text(),
        None,
        "mode switch must not use the toast channel"
    );
}

#[test]
fn modal_menu_escape_closes_and_clears_input_without_submitting() {
    reset_machine();
    let mut app = test_app();
    app.menu = Some(Menu::Model {
        state: Default::default(),
        items: Vec::new(),
    });
    app.set_input("/model", 6);
    app.input.cursor = app.input.char_count();
    let actions = handle_raw_chunk(&mut app, "\x1b");
    assert!(app.menu.is_none(), "Esc closes modal menu");
    assert!(app.input.text.is_empty(), "Esc clears modal filter input");
    assert!(!actions.iter().any(|a| matches!(a, Action::Submit { .. })));
}

#[test]
fn command_menu_tab_completes_command_without_submitting() {
    reset_machine();
    let mut app = test_app();
    app.set_input("/mod", 4);
    app.input.cursor = app.input.char_count();
    crate::app::input::refresh_menu_after_input(&mut app);
    assert!(
        matches!(app.menu, Some(Menu::Command { .. })),
        "slash prefix opens command menu"
    );
    handle_raw_chunk(&mut app, "\t");
    assert_eq!(app.input.text.trim_end(), "/model");
    assert!(
        matches!(app.menu, Some(Menu::Model { .. })),
        "TS completeCommandMenu(host, true) on Tab opens /model submenu"
    );
    assert!(app.page.is_none());
}

#[test]
fn clearing_command_input_closes_command_menu() {
    reset_machine();
    let mut app = test_app();
    app.set_input("/mod", 4);
    app.input.cursor = app.input.char_count();
    let _ = crate::app::input::refresh_menu_after_input(&mut app);
    assert!(matches!(app.menu, Some(Menu::Command { .. })));

    handle_raw_chunk(&mut app, "\x7f\x7f\x7f\x7f");
    assert!(app.input.text.is_empty());
    assert!(
        app.menu.is_none(),
        "deleting back to empty input must close the command menu"
    );

    // Ctrl+C 清空草稿同样收起命令补全。
    let mut cleared = test_app();
    cleared.set_input("/review", 7);
    cleared.input.cursor = cleared.input.char_count();
    let _ = crate::app::input::refresh_menu_after_input(&mut cleared);
    assert!(matches!(cleared.menu, Some(Menu::Command { .. })));
    handle_raw_chunk(&mut cleared, "\x03");
    assert!(cleared.input.text.is_empty());
    assert!(
        cleared.menu.is_none(),
        "Ctrl+C clearing input must close the command menu"
    );
}

#[test]
fn unavailable_config_submit_clears_input_and_keeps_error_turn() {
    reset_machine();
    let mut app = test_app();
    app.config_ready = false;
    app.set_input("hello", 5);
    app.input.cursor = 5;
    let actions = handle_raw_chunk(&mut app, "\r");
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Submit { .. })),
        "unavailable config must not submit turn"
    );
    assert!(
        app.input.text.is_empty(),
        "submitted draft must be cleared even when config is unavailable"
    );
    assert!(app.pending_images.is_empty());
    assert!(app.menu.is_none());
    assert_eq!(app.input.history.last().map(String::as_str), Some("hello"));
    let turn = app.turns.last().expect("error note turn");
    assert_eq!(turn.prompt, "hello");
    assert!(matches!(
        turn.response.first(),
        Some(crate::app::transcript::TranscriptLine::Note {
            kind: crate::app::transcript::NoteKind::Error,
            ..
        })
    ));
    assert!(app.has_input);
}

#[test]
fn multiline_up_moves_cursor_to_previous_row_before_history_recall() {
    reset_machine();
    let mut app = test_app();
    app.input.history = vec!["history item".to_owned()];
    app.set_input("ab\ncd", 5);
    app.input.cursor = 5;
    handle_raw_chunk(&mut app, "\x1b[A");
    assert_eq!(
        app.input.text, "ab\ncd",
        "Up on second line moves cursor, not history"
    );
    assert!(app.input.history_index.is_none());
    assert_eq!(app.input.cursor, 2);

    handle_raw_chunk(&mut app, "\x1b[A");
    assert_eq!(
        app.input.text, "ab\ncd",
        "TS: non-browsing multi-line draft never recalls history via Up"
    );

    app.set_input("cd", 2);
    app.input.cursor = 2;
    handle_raw_chunk(&mut app, "\x1b[A");
    assert_eq!(
        app.input.text, "history item",
        "single-line draft recalls history via Up"
    );
}

#[test]
fn tick_expires_exit_confirmation_and_clears_status() {
    reset_machine();
    let mut app = test_app();
    handle_raw_chunk(&mut app, "\x03");
    assert!(app.exit_armed_until.is_some());
    app.exit_armed_until = Some(Instant::now() - Duration::from_millis(1));
    let changed = tick(&mut app);
    assert!(changed.is_some());
    assert!(app.exit_armed_until.is_none());
    assert!(
        app.status.text.is_empty(),
        "expired exit confirm clears status"
    );
}

#[test]
fn sgr_mouse_drag_release_copies_selection_to_clipboard_buffer() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: String::new(),
        response: vec![crate::app::transcript::TranscriptLine::Plain(
            "hello world from moros".to_owned(),
        )],
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Running,
    });
    let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
    let mut target: Option<(usize, usize)> = None;
    for (r0, line) in frame.lines.iter().enumerate() {
        let plain = crate::term::text::strip_ansi(line);
        if let Some(pos) = plain.find("hello world") {
            let x0 = crate::term::text::display_width(&plain[..pos]);
            target = Some((r0, x0));
            break;
        }
    }
    let (r0, x0) = target.expect("rendered hello world line");
    let y1 = r0 + 1;
    let press = format!("\x1b[<0;{};{y1}M", x0 + 1);
    let drag = format!("\x1b[<32;{};{y1}M", x0 + 11);
    let release = format!("\x1b[<0;{};{y1}m", x0 + 11);
    handle_raw_chunk(&mut app, &press);
    handle_raw_chunk(&mut app, &drag);
    handle_raw_chunk(&mut app, &release);
    assert!(
        app.selection.is_none(),
        "selection highlight clears on release after copy"
    );
    let copied = app
        .pending_copy_text
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_owned();
    assert!(!copied.is_empty(), "mouse release must queue copied text");
    assert!(
        "hello world from moros".contains(&copied),
        "copied text {copied:?} should come from the line"
    );
}

fn link_test_app() -> App {
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: "ask".to_owned(),
        response: vec![crate::app::transcript::TranscriptLine::Markdown {
            text: "See [first](https://one.test) and [second](https://two.test).".to_owned(),
            streaming: false,
        }],
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    app
}

fn find_plain_position(app: &mut App, needle: &str) -> (usize, usize) {
    let frame = view_bridge::build_screen_frame(app, 80, 24);
    for (row0, line) in frame.lines.iter().enumerate() {
        let plain = crate::render::transcript::selection::strip_terminal_styles(line);
        if let Some(pos) = plain.find(needle) {
            let col1 = crate::term::text::display_width(&plain[..pos]) + 1;
            return (row0 + 1, col1);
        }
    }
    panic!("missing rendered text {needle:?}");
}

#[test]
fn single_click_on_link_opens_after_double_click_window() {
    reset_machine();
    let mut app = link_test_app();
    let (row1, col1) = find_plain_position(&mut app, "first");
    handle_raw_chunk(&mut app, &format!("\x1b[<0;{col1};{row1}M"));
    let actions = handle_raw_chunk(&mut app, &format!("\x1b[<0;{col1};{row1}m"));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::OpenLink(_))),
        "single click waits for the double-click window: {actions:?}"
    );
    assert!(app.pending_copy_text.is_none());
    assert!(app.selection.is_none());
    assert_eq!(
        app.pending_link_open.as_ref().map(|p| p.target.as_str()),
        Some("https://one.test")
    );

    app.pending_link_open.as_mut().unwrap().at =
        Instant::now() - DOUBLE_CLICK_WINDOW - Duration::from_millis(1);
    let actions = tick(&mut app).expect("tick must flush the pending link click");
    assert!(
        matches!(actions.as_slice(), [Action::OpenLink(target)] if target == "https://one.test"),
        "unexpected actions: {actions:?}"
    );
    assert!(app.pending_link_open.is_none());
}

#[test]
fn drag_starting_on_link_copies_without_opening() {
    reset_machine();
    let mut app = link_test_app();
    let (row1, col1) = find_plain_position(&mut app, "first");
    handle_raw_chunk(&mut app, &format!("\x1b[<0;{col1};{row1}M"));
    handle_raw_chunk(&mut app, &format!("\x1b[<32;{};{row1}M", col1 + 3));
    let actions = handle_raw_chunk(&mut app, &format!("\x1b[<0;{};{row1}m", col1 + 3));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::OpenLink(_))),
        "drag must not open a link: {actions:?}"
    );
    assert!(app.pending_copy_text.is_some());
    assert!(app.pending_link_open.is_none());
    assert!(tick(&mut app).is_none());
}

#[test]
fn keyboard_cycles_highlights_and_opens_visible_links() {
    reset_machine();
    let mut app = link_test_app();
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    handle_raw_chunk(&mut app, "\x1bo");
    assert_eq!(
        app.highlighted_link.as_ref().map(|l| l.target.as_str()),
        Some("https://one.test")
    );
    let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
    assert!(frame.lines.iter().any(|line| line.contains("\x1b[7m")));
    assert!(frame.lines.iter().any(|line| {
        crate::render::transcript::selection::strip_terminal_styles(line).contains("Alt+Enter open")
    }));

    assert_eq!(view_bridge::last_visible_link_count(), 2);
    assert_eq!(
        view_bridge::last_visible_link_target(1).as_deref(),
        Some("https://two.test")
    );
    handle_raw_chunk(&mut app, "\x1bo");
    assert_eq!(
        app.highlighted_link.as_ref().map(|l| l.target.as_str()),
        Some("https://two.test")
    );
    // Kitty 编码的 Alt+Shift+O 回到上一条。
    handle_raw_chunk(&mut app, "\x1b[111;4u");
    assert_eq!(
        app.highlighted_link.as_ref().map(|l| l.target.as_str()),
        Some("https://one.test")
    );

    let actions = handle_raw_chunk(&mut app, "\x1b\r");
    assert!(
        matches!(actions.as_slice(), [Action::OpenLink(target)] if target == "https://one.test"),
        "unexpected actions: {actions:?}"
    );
    assert!(app.highlighted_link.is_none());

    handle_raw_chunk(&mut app, "\x1bo");
    assert!(app.highlighted_link.is_some());
    handle_raw_chunk(&mut app, "\x1b");
    assert!(app.highlighted_link.is_none());
}

fn click_mouse(app: &mut App, row1: usize, col1: usize, count: u8) -> Vec<Action> {
    let mut actions = Vec::new();
    for _ in 0..count {
        let _ = handle_raw_chunk(app, &format!("\x1b[<0;{col1};{row1}M"));
        actions = handle_raw_chunk(app, &format!("\x1b[<0;{col1};{row1}m"));
    }
    actions
}

fn word_select_text_app() -> App {
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: String::new(),
        response: vec![crate::app::transcript::TranscriptLine::Plain(
            "alpha beta gamma".to_owned(),
        )],
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    app
}

fn table_test_app() -> App {
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: String::new(),
        response: vec![crate::app::transcript::TranscriptLine::Markdown {
            text: "| Name | Role |\n| --- | --- |\n| Alice | Eng |\n| Bob | Design |".to_owned(),
            streaming: false,
        }],
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    app
}

#[test]
fn double_click_selects_word_persistently_and_esc_clears_before_draft() {
    reset_machine();
    let mut app = word_select_text_app();

    app.set_input("draft", 5);
    app.running = true;
    let (row1, col1) = find_plain_position(&mut app, "beta");
    let actions = click_mouse(&mut app, row1, col1, 2);
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Abort | Action::OpenLink(_))),
        "double click must not abort or open links: {actions:?}"
    );
    assert!(
        app.selection.as_ref().is_some_and(|s| s.persistent),
        "word selection must persist after release"
    );
    assert_eq!(app.pending_copy_text.as_deref(), Some("beta"));
    assert_eq!(app.input.text, "draft");
    assert_eq!(
        app.banner.active_tip_kind(),
        Some(crate::app::banner::TipKind::WordSelect),
        "double-click selection shows the word-select tip"
    );
    let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
    assert!(
        frame
            .lines
            .iter()
            .any(|line| line.contains(crate::term::theme::SELECTION_BG)),
        "persistent selection must stay highlighted"
    );

    app.pending_copy_text = None;
    let actions = handle_raw_chunk(&mut app, "\x1b");
    assert!(app.selection.is_none(), "Esc clears persistent selection");
    assert_eq!(app.input.text, "draft", "Esc must not clear the draft");
    assert!(app.running, "Esc must not abort the running turn");
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Abort | Action::AbortAndSend)),
        "Esc clearing selection must not interrupt: {actions:?}"
    );
}

#[test]
fn single_cell_word_highlight_persists() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: String::new(),
        response: vec![crate::app::transcript::TranscriptLine::Plain(
            "x y z".to_owned(),
        )],
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    let (row1, col1) = find_plain_position(&mut app, "x y");
    click_mouse(&mut app, row1, col1, 2);
    assert_eq!(app.pending_copy_text.as_deref(), Some("x"));
    let selection = app.selection.as_ref().expect("single-cell selection");
    assert!(selection.persistent);
    assert_eq!(selection.anchor, selection.focus);
    let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
    assert!(
        frame
            .lines
            .iter()
            .any(|line| line.contains(crate::term::theme::SELECTION_BG)),
        "single-character word selection must render highlight"
    );
}

#[test]
fn triple_click_selects_cell_and_border_whole_table() {
    reset_machine();
    let mut app = table_test_app();
    let (row1, col1) = find_plain_position(&mut app, "Eng");
    click_mouse(&mut app, row1, col1, 3);
    assert_eq!(app.pending_copy_text.as_deref(), Some("Eng"));
    assert!(app.selection.as_ref().is_some_and(|s| s.persistent));

    app.pending_copy_text = None;
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let (row1, col1) = find_plain_position(&mut app, "├");
    click_mouse(&mut app, row1, col1, 3);
    assert_eq!(
        app.pending_copy_text.as_deref(),
        Some("Name\tRole\nAlice\tEng\nBob\tDesign")
    );
}

#[test]
fn double_click_suppresses_direct_link_open() {
    reset_machine();
    let mut app = link_test_app();
    let (row1, col1) = find_plain_position(&mut app, "first");
    let actions = click_mouse(&mut app, row1, col1, 2);
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::OpenLink(_))),
        "double click must copy instead of opening: {actions:?}"
    );
    let tick_actions = tick(&mut app).unwrap_or_default();
    assert!(
        !tick_actions
            .iter()
            .any(|action| matches!(action, Action::OpenLink(_))),
        "double click must cancel the pending single-click open: {tick_actions:?}"
    );
    assert_eq!(app.pending_copy_text.as_deref(), Some("first"));
    assert!(app.selection.as_ref().is_some_and(|s| s.persistent));
}

#[test]
fn double_click_folds_thinking_block() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: "ask".to_owned(),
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
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    let (row1, col1) = find_plain_position(&mut app, "Thought");
    click_mouse(&mut app, row1, col1, 2);
    let crate::app::transcript::TranscriptLine::Thinking(thinking) = &app.turns[0].response[0]
    else {
        unreachable!()
    };
    assert!(
        thinking.expanded,
        "double-click expands a collapsed thinking block"
    );

    let (row1, col1) = find_plain_position(&mut app, "Thought");
    click_mouse(&mut app, row1, col1, 2);
    let crate::app::transcript::TranscriptLine::Thinking(thinking) = &app.turns[0].response[0]
    else {
        unreachable!()
    };
    assert!(
        !thinking.expanded,
        "double-click collapses an expanded thinking block"
    );
}

#[test]
fn double_click_folds_tool_row() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: "ask".to_owned(),
        response: vec![crate::app::transcript::TranscriptLine::Tool(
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
                result: Some("clean".to_owned()),
                result_expanded: false,
            },
        )],
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    let (row1, col1) = find_plain_position(&mut app, "bash");
    click_mouse(&mut app, row1, col1, 2);
    let crate::app::transcript::TranscriptLine::Tool(tool) = &app.turns[0].response[0] else {
        unreachable!()
    };
    assert!(
        tool.detail_expanded && tool.result_expanded,
        "double-click expands tool row"
    );

    let (row1, col1) = find_plain_position(&mut app, "bash");
    click_mouse(&mut app, row1, col1, 2);
    let crate::app::transcript::TranscriptLine::Tool(tool) = &app.turns[0].response[0] else {
        unreachable!()
    };
    assert!(
        !tool.detail_expanded && !tool.result_expanded,
        "double-click collapses tool row"
    );
}

#[test]
fn double_click_folds_todo_panel_header() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.current_todo = Some(crate::app::transcript::TranscriptTodo {
        items: vec![crate::app::transcript::TodoItem {
            content: "ship fix".to_owned(),
            status: crate::app::transcript::TodoStatus::Pending,
        }],
        explanation: None,
        running: false,
        collapsed: false,
        task_started_at: None,
    });
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let row1 = view_bridge::last_todo_panel_header_row1().expect("todo panel header");
    click_mouse(&mut app, row1, 4, 2);
    assert!(
        app.current_todo.as_ref().is_some_and(|todo| todo.collapsed),
        "double-click collapses todo panel header"
    );
}

#[test]
fn page_scroll_rows_match_grok_formula() {
    assert_eq!(page_scroll_rows(20, 0), 18);
    assert_eq!(page_scroll_rows(20, 5), 13);
    assert_eq!(page_scroll_rows(3, 5), 1);
}

#[test]
fn page_keys_subtract_sticky_header_height() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.turns.push(crate::app::transcript::TranscriptTurn {
        prompt: "pinned prompt".to_owned(),
        response: (0..60)
            .map(|i| crate::app::transcript::TranscriptLine::Plain(format!("row {i}")))
            .collect(),
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: crate::app::transcript::TurnOutcome::Done,
    });
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let main_height = main_height_of(&app);
    app.follow = false;
    app.scroll_top = 8;
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let sticky = view_bridge::sticky_header_rows_for_scroll(app.scroll_top);
    assert!(
        sticky > 0,
        "prompt should be pinned after scrolling past it"
    );
    let step = page_scroll_rows(main_height, sticky);
    assert!(step < main_height);

    let before = app.scroll_top;
    handle_raw_chunk(&mut app, "\x1b[6~");
    assert_eq!(
        app.scroll_top,
        (before + step).min(app.transcript_max_scroll)
    );
    let after_down = app.scroll_top;
    let sticky_down = view_bridge::sticky_header_rows_for_scroll(after_down);
    let up_step = page_scroll_rows(main_height, sticky_down);
    handle_raw_chunk(&mut app, "\x1b[5~");
    assert_eq!(app.scroll_top, after_down.saturating_sub(up_step));
}

#[test]
fn mouse_click_input_focuses_after_inline_completion_menu_opens() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.set_input("/mo", 3);
    app.input.cursor = app.input.char_count();
    let _ = refresh_menu_after_input(&mut app);
    assert!(matches!(app.menu, Some(Menu::Command { .. })));
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let geom = view_bridge::last_menu_geom().expect("inline command menu geom");
    let input_top0 = app.layout.borrow().input_top.expect("input box row");
    let input_row1 = usize::from(input_top0) + 1;
    assert!(
        input_row1 >= geom.panel_top1 + geom.height,
        "input box must sit below the completion menu"
    );

    // 单击对话流让输入框失焦；补全菜单仍打开。
    click_mouse(&mut app, 1, 4, 1);
    assert!(!app.focused, "clicking transcript blurs the input");
    assert!(matches!(app.menu, Some(Menu::Command { .. })));

    click_mouse(&mut app, input_row1, 4, 1);
    assert!(app.focused, "clicking the input box must focus it");
}

#[test]
fn mouse_click_input_focuses_after_modal_menu_opens() {
    reset_machine();
    let mut app = test_app();
    app.has_input = true;
    app.menu = Some(Menu::Model {
        state: Default::default(),
        items: vec![crate::app::menus::ModelItem {
            provider: "test-provider".to_owned(),
            model: "test-model".to_owned(),
            name: Some("Test Model".to_owned()),
            current: true,
        }],
    });
    let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
    let input_top0 = app.layout.borrow().input_top.expect("input box row");
    app.focused = false;
    click_mouse(&mut app, usize::from(input_top0) + 1, 4, 1);
    assert!(app.focused, "clicking the input box must focus it");
}
