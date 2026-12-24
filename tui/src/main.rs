//! Moros 终端界面：基于 `moros-core` + ratatui/crossterm。
//!
//! 按原 `packages/terminal` 的行为完整复刻：对话流、思考区块、工具分组、子代理、
//! 任务面板、审批/提问面板、命令/模型/推理/会话/文件/技能菜单、整屏页、计划与规格
//! 审批、会话切换、检查点回滚、上下文压缩、审查与导出。

#![forbid(unsafe_code)]

pub mod app;
pub mod term;
pub mod ui;

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyEventKind, MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use moros_core::config::ReasoningEffort;
use moros_core::events::{Mode, QuestionOutcome};
use moros_core::harness::{
    ApprovalDecision, ApprovalMode, ApprovalRequest, HookEventName, HookTriggerInput,
    RequestApproval,
};
use moros_core::services::session::{
    ApproveSpecStageResult, ReviewSessionOptions, ReviewStopReason, RunSessionOptions,
    SessionService, SessionServiceOptions,
};
use moros_core::session::{CreateSessionOptions, Session, SessionImageInput, SessionManager};
use moros_core::tools::{RequestUserInput, ToolError};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::app::input::{Action, handle_key, refresh_menu_after_input};
use crate::app::menus::{ModelItem, SessionItem, SkillItem};
use crate::app::runtime::{
    RuntimeEvent, apply_runtime_event, load_history, question_state_from_request,
};
use crate::app::state::{
    App, PageState, PlanReview, SpecActive, SpecReview, StatusTone, TrustPrompt,
};
use crate::app::transcript::{SpecStage, TranscriptLine, toggle_last_expandable};

struct PendingApproval {
    responder: oneshot::Sender<ApprovalDecision>,
}

struct PendingQuestion {
    responder: oneshot::Sender<moros_core::harness::QuestionResult>,
}

#[derive(Default)]
struct Shared {
    approval: Mutex<Option<PendingApproval>>,
    question: Mutex<Option<PendingQuestion>>,
}

fn resolve_approval(shared: &Shared, decision: ApprovalDecision) {
    if let Some(pending) = shared
        .approval
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
    {
        let _ = pending.responder.send(decision);
    }
}

fn resolve_question(
    shared: &Shared,
    state: Option<&crate::app::question::QuestionPromptState>,
    outcome: QuestionOutcome,
) {
    let answers = state
        .map(|state| crate::app::question::build_question_answers(&state.request, &state.drafts))
        .unwrap_or_default();
    let id = state.map(|state| state.id.clone()).unwrap_or_default();
    if let Some(pending) = shared
        .question
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
    {
        let _ = pending.responder.send(moros_core::harness::QuestionResult {
            id,
            outcome,
            answers,
        });
    }
}

fn resolve_home() -> PathBuf {
    if let Some(value) = std::env::var_os("MOROS_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn hook_input(session_id: &str, project_root: &Path, prompt: Option<String>) -> HookTriggerInput {
    HookTriggerInput {
        session_id: session_id.to_owned(),
        project_root: project_root.to_path_buf(),
        cwd: None,
        timestamp: None,
        prompt,
        tool: None,
        tool_input: None,
        tool_result: None,
        is_error: None,
        reason: None,
        final_text: None,
    }
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(
            stdout,
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            EnableFocusChange
        )?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let mut stdout = io::stdout();
        let _ = execute!(
            stdout,
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste,
            DisableFocusChange
        );
        let _ = stdout.flush();
    }
}

type TuiTerminal = Terminal<CrosstermBackend<io::Stdout>>;
type Service = Arc<SessionService>;

fn draw(terminal: &mut TuiTerminal, app: &App) -> io::Result<()> {
    terminal.draw(|frame| ui::render(frame, app))?;
    Ok(())
}

fn terminal_action(app: &mut App, event: Event) -> Action {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            let action = handle_key(app, key);
            if matches!(action, Action::None) {
                refresh_menu_after_input(app);
            }
            action
        }
        Event::Paste(text) => {
            if app.approval.is_none()
                && app.question.is_none()
                && app.page.is_none()
                && app.trust.is_none()
            {
                if let Some((_, value)) =
                    crate::app::paste::pasted_image(&text, app.project_root.as_path())
                {
                    return Action::AttachImage(value);
                }
                app.insert_paste_text(&text);
                refresh_menu_after_input(app);
            }
            Action::None
        }
        Event::FocusLost => {
            app.window_focused = false;
            Action::None
        }
        Event::FocusGained => {
            app.window_focused = true;
            Action::None
        }
        Event::Mouse(mouse) => handle_mouse(app, mouse),
        _ => Action::None,
    }
}

fn scroll_transcript_by(app: &mut App, delta: isize) {
    let layout = app.layout.borrow().clone();
    let main_height = layout.main_height.max(1);
    let total = layout
        .transcript_total
        .max(app.transcript_visible_text(app.transcript_width).len());
    let max_scroll = total.saturating_sub(main_height);
    let current = if app.follow {
        max_scroll
    } else {
        app.scroll_top.min(max_scroll)
    } as isize;
    let next = (current + delta).clamp(0, max_scroll as isize) as usize;
    app.scroll_top = next;
    app.follow = next >= max_scroll;
}

fn selection_point(
    layout: &crate::app::state::RenderLayout,
    row: usize,
    col: usize,
) -> crate::app::state::TextPoint {
    let row = row.min(layout.main_height.saturating_sub(1));
    let total = layout.transcript_total.max(1);
    let line = (layout.scroll + row).min(total.saturating_sub(1));
    crate::app::state::TextPoint {
        line,
        col: col.min(layout.main_width.saturating_sub(1)),
    }
}

fn update_selection_focus(app: &mut App, row: usize, col: usize) {
    let layout = app.layout.borrow().clone();
    let row = row.min(app.layout.borrow().height.saturating_sub(1));
    if let Some(selection) = app.selection.as_mut()
        && selection.dragging
    {
        selection.focus = selection_point(&layout, row, col);
    }
}

fn scrollbar_scroll_to(app: &mut App, row: usize) {
    let layout = app.layout.borrow().clone();
    let Some((_, thumb_top, thumb_len)) = layout.scrollbar else {
        return;
    };
    let height = layout.main_height;
    let max_scroll = layout.transcript_total.saturating_sub(height);
    let track = height.saturating_sub(thumb_len as usize);
    if track == 0 || max_scroll == 0 {
        return;
    }
    let position = (row as isize - (thumb_len as isize / 2) - thumb_top as isize)
        .clamp(0, track as isize) as usize;
    let scroll = position * max_scroll / track;
    app.scroll_top = scroll;
    app.follow = scroll >= max_scroll;
}

fn update_drag_scroll(app: &mut App) -> bool {
    if !app
        .selection
        .as_ref()
        .is_some_and(|selection| selection.dragging)
    {
        return false;
    }
    let Some(row) = app.drag_mouse_row else {
        return false;
    };
    let layout = app.layout.borrow().clone();
    let main_height = layout.main_height;
    if main_height == 0 {
        return false;
    }
    let row = row as usize;
    let edge_rows = 2usize;
    let direction_speed = if row < edge_rows {
        let distance = edge_rows - row;
        Some((
            -1isize,
            match distance {
                1 => 1,
                _ => 2,
            },
        ))
    } else if row + edge_rows >= main_height {
        let distance = row + edge_rows - main_height + 1;
        Some((
            1isize,
            match distance {
                1 => 1,
                2..=3 => 2,
                4..=6 => 3,
                _ => 5,
            },
        ))
    } else {
        None
    };
    let Some((direction, speed)) = direction_speed else {
        return false;
    };
    let total = layout.transcript_total;
    let max_scroll = total.saturating_sub(main_height);
    let current = if app.follow {
        max_scroll
    } else {
        app.scroll_top.min(max_scroll)
    };
    let next = (current as isize + direction * speed).clamp(0, max_scroll as isize) as usize;
    if next == current {
        return false;
    }
    app.scroll_top = next;
    app.follow = next >= max_scroll;
    let new_layout = crate::app::state::RenderLayout {
        scroll: next,
        ..layout.clone()
    };
    let col = app.drag_mouse_col.unwrap_or(0) as usize;
    if let Some(selection) = app.selection.as_mut() {
        selection.focus = selection_point(&new_layout, row, col);
    }
    true
}

fn slice_columns(line: &str, start: usize, end: usize) -> String {
    let mut output = String::new();
    let mut col = 0usize;
    for ch in line.chars() {
        let width = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(0)
            .max(1);
        if col >= end {
            break;
        }
        if col >= start && col + width <= end {
            output.push(ch);
        }
        col += width;
    }
    output
}

fn selected_text(app: &App) -> Option<String> {
    let selection = app.selection.as_ref()?;
    let layout = app.layout.borrow().clone();
    let (start, end) = if (selection.anchor.line, selection.anchor.col)
        <= (selection.focus.line, selection.focus.col)
    {
        (selection.anchor, selection.focus)
    } else {
        (selection.focus, selection.anchor)
    };
    let lines = crate::ui::transcript_plain_lines(app, layout.main_width.max(1));
    if lines.is_empty() {
        return None;
    }
    let start_line = start.line.min(lines.len() - 1);
    let end_line = end.line.min(lines.len() - 1);
    let mut output = Vec::new();
    for (offset, line) in lines[start_line..=end_line].iter().enumerate() {
        let index = start_line + offset;
        let from = if index == start_line { start.col } else { 0 };
        let to = if index == end_line {
            end.col
        } else {
            usize::MAX
        };
        output.push(slice_columns(line, from, to));
    }
    let text = output.join("\n");
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn copy_to_clipboard(text: String) {
    std::thread::spawn(move || {
        use std::io::Write;
        #[cfg(windows)]
        {
            if let Ok(mut child) = hidden_command(
                "powershell.exe",
                &[
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "[Console]::InputEncoding=[System.Text.Encoding]::UTF8; $t=[Console]::In.ReadToEnd(); Set-Clipboard -Value $t",
                ],
            )
            .stdin(std::process::Stdio::piped())
            .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
        }
        #[cfg(not(windows))]
        {
            let command = ["wl-copy", "xclip"];
            for program in command {
                let args: &[&str] = if program == "xclip" {
                    &["-selection", "clipboard", "-i"]
                } else {
                    &[]
                };
                if let Ok(mut child) = hidden_command(program, args)
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                {
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.write_all(text.as_bytes());
                    }
                    let _ = child.wait();
                    break;
                }
            }
        }
    });
}

fn handle_menu_mouse_release(
    app: &mut App,
    layout: &crate::app::state::RenderLayout,
    row: u16,
) -> Action {
    let Some((_, item)) = layout
        .menu_rows
        .iter()
        .find(|(menu_row, _)| *menu_row == row)
    else {
        return Action::None;
    };
    if let Some(menu) = app.menu.as_mut() {
        let state = menu.state_mut();
        state.selected = *item;
    }
    let fake = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    let action = handle_key(app, fake);
    if matches!(action, Action::None) {
        refresh_menu_after_input(app);
    }
    action
}

fn handle_mouse(app: &mut App, mouse: crossterm::event::MouseEvent) -> Action {
    let layout = app.layout.borrow().clone();
    let col = mouse.column as usize;
    let row = mouse.row as usize;
    match mouse.kind {
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
            let delta = if mouse.kind == MouseEventKind::ScrollUp {
                -1isize
            } else {
                1
            };
            if let Some(trust) = app.trust.as_mut() {
                trust.scroll = (trust.scroll as isize + delta).max(0) as usize;
                return Action::None;
            }
            if let Some(page) = app.page.as_mut() {
                if let Some(scroll) = page.scroll_mut() {
                    *scroll = (*scroll as isize + delta * 3).max(0) as usize;
                } else if let PageState::Mcps { entries, cursor } = page {
                    let max = entries.len().saturating_sub(1);
                    *cursor = (*cursor as isize + delta).clamp(0, max as isize) as usize;
                }
                return Action::None;
            }
            if let Some(menu) = app.menu.as_mut() {
                menu.move_selection(delta);
                return Action::None;
            }
            if let Some(prompt) = app.approval.as_mut()
                && prompt.expanded
                && row >= layout.main_height
                && layout.main_height > 0
            {
                prompt.scroll = (prompt.scroll as isize + delta * 3).max(0) as usize;
                return Action::None;
            }
            if app.question.is_some() {
                return Action::None;
            }
            scroll_transcript_by(app, delta * 3);
            Action::None
        }
        MouseEventKind::Moved => {
            if let Some(menu) = app.menu.as_mut()
                && let Some((_, item)) = layout
                    .menu_rows
                    .iter()
                    .find(|(menu_row, _)| *menu_row as usize == row)
            {
                menu.state_mut().selected = *item;
            }
            if let Some(prompt) = app.approval.as_mut()
                && layout.approval_action_row == Some(row as u16)
                && let Some((_, _, action)) = layout
                    .approval_actions
                    .iter()
                    .find(|(start, end, _)| col >= *start && col < *end)
            {
                prompt.selection = *action;
            }
            if app
                .selection
                .as_ref()
                .is_some_and(|selection| selection.dragging)
            {
                app.drag_mouse_row = Some(row as u16);
                app.drag_mouse_col = Some(col as u16);
                update_selection_focus(app, row, col);
            }
            Action::None
        }
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(prompt) = app.approval.as_mut()
                && layout.approval_action_row == Some(row as u16)
                && let Some((_, _, action)) = layout
                    .approval_actions
                    .iter()
                    .find(|(start, end, _)| col >= *start && col < *end)
            {
                let decision = match action {
                    0 => ApprovalDecision::Allow,
                    1 => ApprovalDecision::AllowSession,
                    _ => ApprovalDecision::Deny,
                };
                prompt.selection = *action;
                app.approval = None;
                return Action::ResolveApproval(decision);
            }
            if app.menu.is_some()
                && let Some((_, item)) = layout
                    .menu_rows
                    .iter()
                    .find(|(menu_row, _)| *menu_row as usize == row)
            {
                if let Some(menu) = app.menu.as_mut() {
                    menu.state_mut().selected = *item;
                }
                app.last_click = Some((std::time::Instant::now(), mouse.row, mouse.column));
                return Action::None;
            }
            if let Some((bx, by, bw)) = layout.scroll_button
                && mouse.row == by
                && mouse.column >= bx
                && (mouse.column as usize) < bx as usize + bw as usize
            {
                app.follow = true;
                app.scroll_top = layout.transcript_total.saturating_sub(layout.main_height);
                return Action::None;
            }
            if let Some((x, _, _)) = layout.scrollbar
                && mouse.column == x
                && row < layout.main_height
                && app.approval.is_none()
            {
                app.dragging_scrollbar = true;
                scrollbar_scroll_to(app, row);
                return Action::None;
            }
            if row < layout.main_height && app.approval.is_none() && app.question.is_none() {
                let now = std::time::Instant::now();
                let is_double = app.last_click.is_some_and(|(at, last_row, last_col)| {
                    last_row == mouse.row
                        && last_col == mouse.column
                        && now.duration_since(at) < Duration::from_millis(400)
                });
                app.last_click = Some((now, mouse.row, mouse.column));
                if is_double {
                    if toggle_last_expandable(&mut app.turns) {
                        app.follow = true;
                    }
                    app.selection = None;
                    return Action::None;
                }
                let point = selection_point(&layout, row, col);
                app.selection = Some(crate::app::state::Selection {
                    anchor: point,
                    focus: point,
                    dragging: true,
                });
                app.dragging_scrollbar = false;
                app.drag_mouse_row = Some(mouse.row);
                app.drag_mouse_col = Some(mouse.column);
            }
            Action::None
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            if app.dragging_scrollbar {
                scrollbar_scroll_to(app, row);
                return Action::None;
            }
            if app
                .selection
                .as_ref()
                .is_some_and(|selection| selection.dragging)
            {
                app.drag_mouse_row = Some(mouse.row);
                app.drag_mouse_col = Some(mouse.column);
                update_selection_focus(app, row, col);
            }
            Action::None
        }
        MouseEventKind::Up(MouseButton::Left) => {
            if app.dragging_scrollbar {
                app.dragging_scrollbar = false;
                return Action::None;
            }
            if app.menu.is_some() && app.last_click.is_some() {
                // 单击菜单项后松开：选中并触发与 Enter 一致完成动作。
                if layout
                    .menu_rows
                    .iter()
                    .any(|(menu_row, _)| *menu_row as usize == row)
                {
                    app.last_click = None;
                    return handle_menu_mouse_release(app, &layout, mouse.row);
                }
            }
            if app
                .selection
                .as_ref()
                .is_some_and(|selection| selection.dragging)
            {
                update_selection_focus(app, row.min(layout.main_height.saturating_sub(1)), col);
                if let Some(selection) = app.selection.as_mut() {
                    selection.dragging = false;
                }
                app.drag_mouse_row = None;
                app.drag_mouse_col = None;
                if let Some(text) = selected_text(app) {
                    copy_to_clipboard(text);
                    app.status.notice(crate::app::copy::COPIED);
                }
            }
            Action::None
        }
        _ => Action::None,
    }
}
fn reset_conversation_attachments(app: &mut App) {
    app.clear_attachments();
    app.paste_store = Default::default();
    app.pending_turn_images.clear();
    app.selection = None;
    let text = std::mem::take(&mut app.input.text);
    app.input.text = crate::app::paste::strip_image_markers(&text);
    app.input.cursor = app.input.cursor.min(app.input.text.chars().count());
}

fn drain_events(app: &mut App, rx: &mpsc::Receiver<RuntimeEvent>) -> bool {
    let mut any = false;
    while let Ok(event) = rx.try_recv() {
        apply_runtime_event(app, event);
        any = true;
    }
    any
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    service: &Service,
    session: &mut Session,
    app: &mut App,
    shared: &Arc<Shared>,
    rx: &mpsc::Receiver<RuntimeEvent>,
    terminal: &mut TuiTerminal,
    prompt: String,
    images: Vec<SessionImageInput>,
    cancel: CancellationToken,
) -> Result<Vec<Action>, String> {
    app.running = true;
    app.paused = false;
    app.status.set(crate::app::copy::WAITING_FOR_MODEL, None);
    app.start_turn(prompt.clone());
    app.tokens_used = 0;
    app.transcript_width = terminal
        .size()
        .map(|size| size.width as usize)
        .unwrap_or(80);
    app.page_height = terminal
        .size()
        .map(|size| size.height as usize)
        .unwrap_or(24);
    let session_id = session.meta().id.clone();
    let project_root = PathBuf::from(&session.meta().project_root);

    let sender = app
        .events_sender
        .clone()
        .ok_or_else(|| "Event channel is not configured".to_owned())?;
    let text_tx = sender.clone();
    let reasoning_tx = sender.clone();
    let warning_tx = sender.clone();
    let retry_tx = sender;
    let options = RunSessionOptions {
        signal: Some(cancel.clone()),
        images,
        on_text: Some(Arc::new(move |delta| {
            let _ = text_tx.send(RuntimeEvent::Text(delta.to_owned()));
        })),
        on_reasoning: Some(Arc::new(move |delta| {
            let _ = reasoning_tx.send(RuntimeEvent::Reasoning(delta.to_owned()));
        })),
        on_warning: Some(Arc::new(move |message| {
            let _ = warning_tx.send(RuntimeEvent::Warning(message.to_owned()));
        })),
        on_retry: Some(Arc::new(move || {
            let _ = retry_tx.send(RuntimeEvent::Retry);
        })),
        ..Default::default()
    };
    let mut deferred: Vec<Action> = Vec::new();
    let aborted_flag = Arc::new(Mutex::new(false));
    let result = {
        let mut run_fut = Box::pin(service.run_session(session, &prompt, options));
        loop {
            tokio::select! {
                result = &mut run_fut => break result,
                _ = tokio::time::sleep(Duration::from_millis(33)) => {
                    drain_events(app, rx);
                    let _ = update_drag_scroll(app);
                    app.status.expire_notice();
                    draw(terminal, app).map_err(|error| error.to_string())?;
                    while event::poll(Duration::ZERO).map_err(|error| error.to_string())? {
                        let event = event::read().map_err(|error| error.to_string())?;
                        let action = terminal_action(app, event);
                        match handle_live_action(app, service, shared, &session_id, &cancel, &aborted_flag, action, &mut deferred).await {
                            LiveFlow::Continue => {}
                            LiveFlow::Quit => { cancel.cancel(); }
                        }
                    }
                    if cancel.is_cancelled() && !*aborted_flag.lock().unwrap_or_else(|e| e.into_inner()) {
                        app.status.set(crate::app::copy::STOPPING, None);
                    }
                }
            }
        }
    };
    app.running = false;
    app.cancel = None;
    drain_events(app, rx);
    let aborted = cancel.is_cancelled();
    let (error, loop_result) = match result {
        Ok(loop_result) => (loop_result.error.clone(), Some(loop_result)),
        Err(error) => (Some(error.to_string()), None),
    };
    apply_runtime_event(app, RuntimeEvent::RunEnd { aborted, error });
    if let Some(loop_result) = loop_result {
        let _ = loop_result;
    }
    let _ = service
        .run_hooks(
            HookEventName::SessionEnd,
            hook_input(&session_id, &project_root, None),
            None,
        )
        .await;
    Ok(deferred)
}

enum LiveFlow {
    Continue,
    Quit,
}

#[allow(clippy::too_many_arguments)]
async fn handle_live_action(
    app: &mut App,
    service: &Service,
    shared: &Arc<Shared>,
    session_id: &str,
    cancel: &CancellationToken,
    aborted_flag: &Arc<Mutex<bool>>,
    action: Action,
    deferred: &mut Vec<Action>,
) -> LiveFlow {
    match action {
        Action::None => LiveFlow::Continue,
        Action::Quit => LiveFlow::Quit,
        Action::Abort | Action::AbortAndSend => {
            *aborted_flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cancel.cancel();
            app.status.set(crate::app::copy::STOPPING, None);
            LiveFlow::Continue
        }
        Action::ResolveApproval(decision) => {
            resolve_approval(shared, decision);
            LiveFlow::Continue
        }
        Action::ResolveQuestion(outcome) => {
            let state = app.pending_question.take();
            resolve_question(shared, state.as_ref(), outcome);
            LiveFlow::Continue
        }
        Action::Pause => {
            if app.paused {
                let _ = service.resume_session(session_id);
                app.paused = false;
                app.status.clear();
            } else {
                let _ = service.pause_session(session_id);
                app.paused = true;
                app.status.set("Paused", Some(StatusTone::Notice));
            }
            LiveFlow::Continue
        }
        Action::SetApproval(mode) => {
            app.approval_mode = mode;
            app.info.approval = Some(mode);
            LiveFlow::Continue
        }
        Action::Submit { prompt, images, .. } => {
            app.queued.push(crate::app::state::QueuedMessage {
                text: prompt,
                images,
            });
            LiveFlow::Continue
        }
        Action::ReadClipboard => {
            attach_clipboard(app, service).await;
            LiveFlow::Continue
        }
        Action::AttachImage(source) => {
            attach_image(app, service, &source).await;
            LiveFlow::Continue
        }
        Action::OpenLatestPlan => {
            if let Some(plan) = app.latest_plan.clone() {
                app.page = Some(PageState::Plan(PlanReview { plan, scroll: 0 }));
            }
            LiveFlow::Continue
        }
        Action::OpenLatestSpec => {
            if let Some(spec) = app.latest_spec.clone() {
                app.page = Some(PageState::Spec(SpecReview { spec, scroll: 0 }));
            }
            LiveFlow::Continue
        }
        other => {
            deferred.push(other);
            LiveFlow::Continue
        }
    }
}

fn make_event_listener(
    tx: mpsc::Sender<RuntimeEvent>,
) -> impl Fn(&moros_core::events::EventRecord) + Send + Sync + 'static {
    move |record| {
        let _ = tx.send(RuntimeEvent::Core(record.clone()));
    }
}

fn collect_workspace_files(root: &Path) -> Vec<String> {
    fn walk(root: &Path, current: &Path, output: &mut Vec<String>, depth: usize) {
        if depth > 8 || output.len() >= 4000 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(current) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | "dist" | ".next"
            ) || name.starts_with('.') && name != ".moros"
            {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, output, depth + 1);
            } else if let Ok(relative) = path.strip_prefix(root) {
                output.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files, 0);
    files
}

async fn refresh_models(service: &Service, app: &mut App, session: &Session) {
    match service.list_models(Some(app.project_root.as_path())).await {
        Ok(catalog) => {
            let selected = service
                .get_selected_model(session)
                .await
                .ok()
                .flatten()
                .or(catalog.selected);
            let mut items = Vec::new();
            for provider in catalog.providers {
                for model in provider.models {
                    let current = selected.as_ref().is_some_and(|choice| {
                        choice.provider == provider.name && choice.model == model.id
                    });
                    items.push(ModelItem {
                        provider: provider.name.clone(),
                        model: model.id.clone(),
                        name: model.name.clone(),
                        current,
                    });
                }
            }
            if let Some(choice) = &selected {
                app.model_label = format!("{}/{}", choice.provider, choice.model);
                app.info.model = app.model_label.clone();
            }
            let selected_index = items.iter().position(|item| item.current).unwrap_or(0);
            app.menu = Some(crate::app::menus::Menu::Model {
                state: crate::app::menus::MenuListState {
                    selected: selected_index,
                    scroll: 0,
                },
                items,
            });
        }
        Err(error) => app.status.notice(format!("Error: {error}")),
    }
}

async fn refresh_sessions(service: &Service, app: &mut App) {
    let mut sessions = service
        .list_sessions(Some(app.project_root.as_path()))
        .await;
    sessions.reverse();
    let items: Vec<SessionItem> = sessions
        .into_iter()
        .filter(|session| session.id != app.session_id)
        .map(|session| {
            let title = if session.title.is_empty() {
                "Untitled session".to_owned()
            } else {
                session.title.clone()
            };
            let time = session
                .updated_at
                .replace('T', " ")
                .chars()
                .take(19)
                .collect::<String>();
            SessionItem {
                id: session.id.clone(),
                title,
                time,
                current: false,
                forked_from: session.forked_from.clone(),
            }
        })
        .collect();
    app.menu = Some(crate::app::menus::Menu::Session {
        state: Default::default(),
        items,
    });
}

async fn open_effort_menu(app: &mut App) {
    let levels: Vec<String> = crate::app::copy::THINKING_LEVELS
        .iter()
        .map(|level| (*level).to_owned())
        .collect();
    let current = app.effort.clone();
    let selected = levels
        .iter()
        .position(|level| level == &current)
        .unwrap_or(3);
    app.menu = Some(crate::app::menus::Menu::Effort {
        state: crate::app::menus::MenuListState {
            selected,
            scroll: 0,
        },
        items: levels,
        current,
    });
}

async fn load_current_history(service: &Service, app: &mut App, session: &Session) {
    let events = service
        .read_conversation_events(session)
        .await
        .unwrap_or_default();
    load_history(app, &events);
    if let Ok(Some(choice)) = service.get_selected_model(session).await {
        app.model_label = format!("{}/{}", choice.provider, choice.model);
        app.info.model = app.model_label.clone();
    }
    if let Some(effort) = service.get_selected_effort(session) {
        app.effort = effort_label(effort).to_owned();
        app.info.effort = app.effort.clone();
    }
    app.plan_mode = service.is_session_plan(session);
    app.info.plan_mode = app.plan_mode;
    if let Some(spec) = service.get_active_spec(session) {
        app.spec_active = Some(SpecActive {
            slug: spec.slug.clone(),
            stage: map_spec_stage(spec.stage),
        });
        app.info.spec = app.spec_active.clone();
    }
    if let Some(mode) = service.get_selected_approval(session) {
        app.approval_mode = mode;
        app.info.approval = Some(mode);
    }
}

fn map_spec_stage(stage: moros_core::specs::SpecStage) -> SpecStage {
    match stage {
        moros_core::specs::SpecStage::Requirements => SpecStage::Requirements,
        moros_core::specs::SpecStage::Design => SpecStage::Design,
        moros_core::specs::SpecStage::Tasks => SpecStage::Tasks,
    }
}

fn effort_label(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Off => "off",
        ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::Xhigh => "max",
        ReasoningEffort::Max => "max",
    }
}

fn parse_effort(level: &str) -> ReasoningEffort {
    match level {
        "off" => ReasoningEffort::Off,
        "minimal" => ReasoningEffort::Minimal,
        "low" => ReasoningEffort::Low,
        "high" => ReasoningEffort::High,
        "max" => ReasoningEffort::Max,
        _ => ReasoningEffort::Medium,
    }
}

const HELP: &str = "\
Usage: moros-tui [--help]

Moros Harness interactive terminal interface.

Keys:
  Enter            Send the prompt · queue it while a turn runs
  Shift+Enter      Insert a newline without sending
  Tab              Complete the selected item into the prompt
  Shift+Tab        Cycle the approval mode (ask → auto → yolo)
  Esc              Close a menu or page, deny approval, interrupt the turn, or clear input
  Ctrl+C twice     Exit the interface · a draft is cleared first
  Ctrl+Z           Undo the last input change
  Ctrl+P           Pause or resume the running session
  Ctrl+R           Roll back the previous step
  Ctrl+L           Open the session list
  Ctrl+N           Create and switch to a new session
  Ctrl+D twice     Delete the current session
  Ctrl+E           Expand or collapse the latest thinking or tool group
  Ctrl+G           View the selected tool full-screen, or the latest long block
  Ctrl+V           Paste the clipboard
  Up / Down        Prompt cursor, history, or scroll
  PgUp / PgDn      Scroll the conversation or page
  y / a / n        Answer an approval: proceed once, always allow, or deny
  @ / $ / /        Complete files, skills, or commands
  Mouse wheel      Scroll the conversation
";

fn hidden_command(program: &str, args: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

async fn read_clipboard_text() -> Result<String, String> {
    tokio::task::spawn_blocking(|| {
        #[cfg(windows)]
        let output = hidden_command(
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $t=Get-Clipboard -Raw -ErrorAction SilentlyContinue; if ($null -ne $t) { [Console]::Out.Write($t) }",
            ],
        )
        .output()
        .map_err(|error| error.to_string())?;
        #[cfg(not(windows))]
        let output = hidden_command("wl-paste", &["--no-newline"])
            .output()
            .or_else(|_| hidden_command("xclip", &["-selection", "clipboard", "-o"]).output())
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err("Clipboard text is unavailable".to_owned());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn read_clipboard_image() -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(|| {
        #[cfg(windows)]
        {
            let path = std::env::temp_dir().join(format!(
                "moros-clipboard-{}-{}.png",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_nanos())
                    .unwrap_or(0)
            ));
            let mut command = hidden_command(
                "powershell.exe",
                &[
                    "-Sta",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; $img=[System.Windows.Forms.Clipboard]::GetImage(); if ($null -eq $img) { exit 3 }; $img.Save($env:MOROS_CLIPBOARD_IMAGE,[System.Drawing.Imaging.ImageFormat]::Png); $img.Dispose()",
                ],
            );
            command.env("MOROS_CLIPBOARD_IMAGE", &path);
            let status = command.output().map_err(|error| error.to_string())?;
            if !status.status.success() {
                return Err("Clipboard does not contain an image".to_owned());
            }
            let bytes = std::fs::read(&path).map_err(|error| error.to_string());
            let _ = std::fs::remove_file(&path);
            bytes
        }
        #[cfg(not(windows))]
        {
            Err("Clipboard image reading is unavailable".to_owned())
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn attach_image(app: &mut App, service: &Service, source: &str) {
    if app.image_loading {
        app.status.notice(crate::app::copy::IMAGE_STILL_READING);
        return;
    }
    let is_url = crate::app::paste::is_image_url(source);
    let name = if is_url {
        source
            .split(['?', '#'])
            .next()
            .unwrap_or(source)
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("image")
            .to_owned()
    } else {
        Path::new(source)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".to_owned())
    };
    let epoch = app.attachment_epoch;
    app.image_loading = true;
    let status = if is_url {
        crate::app::copy::DOWNLOADING_IMAGE
    } else {
        crate::app::copy::READING_IMAGE
    };
    app.status.set(status, None);
    let result = if is_url {
        service.prepare_image_url(source).await
    } else {
        service
            .prepare_image(app.project_root.as_path(), Path::new(source))
            .await
    };
    app.image_loading = false;
    if epoch != app.attachment_epoch {
        return;
    }
    if app.status.text == status {
        app.status.clear();
    }
    match result {
        Ok(image) => {
            if let Err(error) = app.insert_image_marker(&name, image) {
                app.status.warning(error);
            }
        }
        Err(error) => app
            .status
            .error(crate::app::copy::image_error(&error.to_string())),
    }
}

async fn attach_clipboard(app: &mut App, service: &Service) {
    let epoch = app.attachment_epoch;
    app.status.notice(crate::app::copy::READING_CLIPBOARD);
    let text = read_clipboard_text().await.unwrap_or_default();
    if epoch != app.attachment_epoch {
        return;
    }
    if crate::app::paste::is_image_url(&text) {
        attach_image(app, service, text.trim()).await;
        return;
    }
    if !text.is_empty() {
        app.insert_paste_text(&text);
        if app.status.text == crate::app::copy::READING_CLIPBOARD {
            app.status.clear();
        }
        refresh_menu_after_input(app);
        return;
    }
    if app.image_loading {
        app.status.notice(crate::app::copy::IMAGE_STILL_READING);
        return;
    }
    app.image_loading = true;
    app.status
        .set(crate::app::copy::READING_CLIPBOARD_IMAGE, None);
    let bytes = read_clipboard_image().await;
    if epoch != app.attachment_epoch {
        app.image_loading = false;
        return;
    }
    let result = match bytes {
        Ok(bytes) => service
            .prepare_image_bytes(&bytes)
            .map_err(|error| error.to_string()),
        Err(error) => Err(error),
    };
    app.image_loading = false;
    if app.status.text == crate::app::copy::READING_CLIPBOARD_IMAGE {
        app.status.clear();
    }
    match result {
        Ok(image) => {
            if let Err(error) = app.insert_image_marker("clipboard.png", image) {
                app.status.warning(error);
            }
        }
        Err(error) => app.status.error(crate::app::copy::image_error(&error)),
    }
}

async fn process_action(
    service: &Service,
    session: &mut Session,
    app: &mut App,
    shared: &Arc<Shared>,
    tx: &mpsc::Sender<RuntimeEvent>,
    action: Action,
) -> Result<bool, String> {
    let mut resubscribe = false;
    match action {
        Action::None => {}
        Action::Quit => {}
        Action::Submit { prompt, images, .. } => {
            app.input.record_history(&prompt);
            let _ = service
                .run_hooks(
                    HookEventName::SessionStart,
                    hook_input(&app.session_id, &app.project_root, Some(prompt.clone())),
                    None,
                )
                .await;
            app.pending_prompt = Some(prompt);
            app.pending_turn_images = images;
        }
        Action::ReadClipboard => attach_clipboard(app, service).await,
        Action::AttachImage(source) => attach_image(app, service, &source).await,
        Action::ResolveApproval(decision) => resolve_approval(shared, decision),
        Action::ResolveQuestion(outcome) => {
            let state = app.pending_question.take();
            resolve_question(shared, state.as_ref(), outcome);
        }
        Action::RefreshModels => refresh_models(service, app, session).await,
        Action::OpenEffortMenu => open_effort_menu(app).await,
        Action::RefreshSessions => refresh_sessions(service, app).await,
        Action::RefreshFiles => {
            app.workspace_files = collect_workspace_files(&app.project_root);
        }
        Action::SelectModel { provider, model } => {
            match service.select_model(session, &provider, &model).await {
                Ok(()) => {
                    app.model_label = format!("{provider}/{model}");
                    app.info.model = app.model_label.clone();
                    app.status
                        .notice(crate::app::copy::model_switched(&app.model_label));
                }
                Err(error) => {
                    app.command_note(
                        "/model",
                        format!("Error: model switch failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    );
                    app.status.notice("Error: model switch failed");
                }
            }
        }
        Action::ModelCommand(target) => {
            let target = target.trim().to_owned();
            if target.is_empty() {
                refresh_models(service, app, session).await;
                return Ok(false);
            }
            let catalog = service.list_models(Some(app.project_root.as_path())).await;
            match catalog {
                Ok(catalog) => {
                    let mut found: Option<(String, String)> = None;
                    let mut count = 0usize;
                    for provider in &catalog.providers {
                        for model in &provider.models {
                            count += 1;
                            if format!("{}/{}", provider.name, model.id) == target {
                                found = Some((provider.name.clone(), model.id.clone()));
                            }
                        }
                    }
                    if let Some((provider, model)) = found {
                        match service.select_model(session, &provider, &model).await {
                            Ok(()) => {
                                app.model_label = format!("{provider}/{model}");
                                app.info.model = app.model_label.clone();
                                app.status
                                    .notice(crate::app::copy::model_switched(&app.model_label));
                            }
                            Err(error) => {
                                app.command_note(
                                    "/model",
                                    format!("Error: model switch failed · {error}"),
                                    crate::app::transcript::NoteKind::Error,
                                );
                                app.status.notice("Error: model switch failed");
                            }
                        }
                    } else {
                        let message = if count == 0 {
                            crate::app::copy::NO_MODELS.to_owned()
                        } else {
                            crate::app::copy::unknown_model(&target)
                        };
                        app.command_note(
                            "/model",
                            message,
                            crate::app::transcript::NoteKind::Error,
                        );
                    }
                }
                Err(error) => app.command_note(
                    "/model",
                    format!("Error: model switch failed · {error}"),
                    crate::app::transcript::NoteKind::Error,
                ),
            }
        }
        Action::SelectEffort(level) => {
            service.select_effort(session, parse_effort(&level));
            app.effort = level.clone();
            app.info.effort = level.clone();
            app.status.notice(crate::app::copy::effort_set(&level));
        }
        Action::EffortCommand(target) => {
            let target = target.trim().to_owned();
            if target.is_empty() {
                open_effort_menu(app).await;
            } else if crate::app::copy::THINKING_LEVELS.contains(&target.as_str()) {
                service.select_effort(session, parse_effort(&target));
                app.effort = target.clone();
                app.info.effort = target.clone();
                app.status.notice(crate::app::copy::effort_set(&target));
            } else {
                let message =
                    crate::app::copy::unknown_effort(&target, crate::app::copy::THINKING_LEVELS);
                app.command_note("/effort", message, crate::app::transcript::NoteKind::Error);
            }
        }
        Action::SetApproval(mode) => {
            service.set_session_approval(session, mode);
            app.approval_mode = mode;
            app.info.approval = Some(mode);
            app.status
                .notice(format!("Approval mode: {}", app.approval_badge()));
        }
        Action::Pause => {
            if app.paused {
                let _ = service.resume_session(&app.session_id);
                app.paused = false;
                app.status.clear();
            } else {
                let _ = service.pause_session(&app.session_id);
                app.paused = true;
                app.status.set("Paused", Some(StatusTone::Notice));
            }
        }
        Action::Abort | Action::AbortAndSend => {
            let _ = service.abort_session(&app.session_id, None);
        }
        Action::Rollback => match service.rollback_step(session, false).await {
            Ok(plan) => {
                let summary = format!(
                    "Undid previous step · {} restored{}",
                    plan.restored,
                    if plan.removed > 0 {
                        format!(" · {} removed", plan.removed)
                    } else {
                        String::new()
                    }
                );
                app.push_note(summary, crate::app::transcript::NoteKind::Info);
                app.status.notice("Rolled back the previous step");
            }
            Err(error) => app.status.notice(format!("Error: {error}")),
        },
        Action::Compact => {
            app.status.set(crate::app::copy::COMPACTING, None);
            match service.compact_session(session, None).await {
                Ok(result) => {
                    if result.compacted {
                        let text = if result.degraded {
                            format!(
                                "Context compacted by dropping older messages · ~{} → ~{} tokens (summary failed)",
                                result.tokens_before, result.tokens_after
                            )
                        } else {
                            format!(
                                "Context compacted · ~{} → ~{} tokens",
                                result.tokens_before, result.tokens_after
                            )
                        };
                        let kind = if result.degraded {
                            crate::app::transcript::NoteKind::Warning
                        } else {
                            crate::app::transcript::NoteKind::Info
                        };
                        app.command_note("/compact", text, kind);
                    } else {
                        app.command_note(
                            "/compact",
                            "Nothing to compact yet.",
                            crate::app::transcript::NoteKind::Info,
                        );
                    }
                    app.status.clear();
                }
                Err(error) => {
                    app.command_note(
                        "/compact",
                        format!("Error: compact failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    );
                    app.status.clear();
                }
            }
        }
        Action::Review => {
            if app.running {
                app.status
                    .notice(crate::app::copy::wait_for_turn("/review"));
            } else if app.review_running {
                app.status.notice(crate::app::copy::REVIEW_ALREADY_RUNNING);
            } else {
                app.review_running = true;
                app.status.set(crate::app::copy::REVIEWING, None);
                let token = CancellationToken::new();
                app.review_cancel = Some(token.clone());
                let root = app.project_root.clone();
                let service = service.clone();
                let tx_review = tx.clone();
                let progress_tx = tx.clone();
                tokio::spawn(async move {
                    let started = std::time::Instant::now();
                    let mut options = ReviewSessionOptions {
                        signal: Some(token),
                        ..Default::default()
                    };
                    options.on_text = Some(Arc::new(move |delta: &str| {
                        if let Some(line) = delta.trim().lines().rev().find(|line| !line.is_empty())
                        {
                            let _ = progress_tx.send(RuntimeEvent::ReviewProgress(line.to_owned()));
                        }
                    }));
                    match service.review_session(&root, "", options).await {
                        Ok(result) => {
                            let stop_reason = match result.stop_reason {
                                ReviewStopReason::Done => "done",
                                ReviewStopReason::Steps => "steps",
                                ReviewStopReason::Aborted => "aborted",
                            };
                            let _ = tx_review.send(RuntimeEvent::ReviewDone {
                                report: result.report,
                                turns: result.turns,
                                stop_reason: stop_reason.to_owned(),
                                duration_ms: started.elapsed().as_millis() as u64,
                            });
                        }
                        Err(error) => {
                            let _ = tx_review.send(RuntimeEvent::ReviewFailed(error.to_string()));
                        }
                    }
                });
            }
        }
        Action::CancelReview => {
            if let Some(token) = app.review_cancel.take() {
                token.cancel();
                app.status.notice(crate::app::copy::CANCELLING_REVIEW);
            }
        }
        Action::UndoCheckpoint => match service.rollback_step(session, false).await {
            Ok(plan) => {
                app.push_note(
                    format!(
                        "Restored checkpoint · {} restored{}",
                        plan.restored,
                        if plan.removed > 0 {
                            format!(" · {} removed", plan.removed)
                        } else {
                            String::new()
                        }
                    ),
                    crate::app::transcript::NoteKind::Info,
                );
                app.status.notice("Restored checkpoint");
            }
            Err(error) => app.status.notice(format!("Error: {error}")),
        },
        Action::Export(target) => {
            if app.running {
                app.status
                    .notice(crate::app::copy::wait_for_turn("/export"));
            } else if app.review_running {
                app.status
                    .notice(crate::app::copy::review_blocks("/export"));
            } else {
                app.status.set("Exporting…", None);
                let target = if target.is_empty() {
                    None
                } else {
                    Some(target.as_str())
                };
                match service.export_session(session, target, true).await {
                    Ok(result) => {
                        app.command_note(
                            "/export",
                            format!("Exported to {}", result.path),
                            crate::app::transcript::NoteKind::Info,
                        );
                        app.status.clear();
                    }
                    Err(error) => {
                        app.command_note(
                            "/export",
                            format!("Error: export failed · {error}"),
                            crate::app::transcript::NoteKind::Error,
                        );
                        app.status.notice("Export failed");
                    }
                }
            }
        }
        Action::PlanCommand(task) => {
            let task = task.trim().to_owned();
            if app.running {
                app.status.notice(crate::app::copy::wait_for_turn("/plan"));
            } else {
                let enabled = !task.is_empty() || !app.plan_mode;
                match service.set_session_plan(session, enabled) {
                    Ok(()) => {
                        app.plan_mode = enabled;
                        app.info.plan_mode = enabled;
                        if task.is_empty() {
                            app.status.clear();
                        } else {
                            app.input.record_history(&task);
                            app.pending_prompt = Some(task);
                        }
                    }
                    Err(error) => app
                        .status
                        .notice(format!("Error: plan mode switch failed · {error}")),
                }
            }
        }
        Action::SpecCommand(arg) => {
            let arg = arg.trim().to_owned();
            if arg.is_empty() {
                match app.spec_active.as_ref() {
                    Some(active) => app.status.notice(crate::app::copy::spec_in_progress(
                        &active.slug,
                        active.stage.slug(),
                    )),
                    None => app.status.notice(crate::app::copy::SPEC_USAGE),
                }
            } else if app.running {
                app.status.notice(crate::app::copy::wait_for_turn("/spec"));
            } else if arg == "leave" || arg == "off" {
                if service.leave_spec(session) {
                    app.spec_active = None;
                    app.info.spec = None;
                    app.status.clear();
                } else {
                    app.status.notice(crate::app::copy::SPEC_USAGE);
                }
            } else if let Some(rest) = arg.strip_prefix("resume") {
                let slug = rest.trim();
                if slug.is_empty() {
                    app.status.notice(crate::app::copy::SPEC_USAGE);
                } else {
                    match service.resume_spec(session, slug).await {
                        Ok(result) => {
                            let stage = match result.stage {
                                moros_core::specs::SpecProgress::Requirements => {
                                    SpecStage::Requirements
                                }
                                moros_core::specs::SpecProgress::Design => SpecStage::Design,
                                moros_core::specs::SpecProgress::Tasks => SpecStage::Tasks,
                                _ => SpecStage::Tasks,
                            };
                            app.spec_active = Some(SpecActive {
                                slug: result.slug,
                                stage,
                            });
                            app.info.spec = app.spec_active.clone();
                            app.pending_prompt = Some(result.prompt);
                        }
                        Err(error) => app.status.notice(format!("Error: spec failed · {error}")),
                    }
                }
            } else {
                match service.start_spec(session, &arg).await {
                    Ok(result) => {
                        app.spec_active = Some(SpecActive {
                            slug: result.slug,
                            stage: SpecStage::Requirements,
                        });
                        app.info.spec = app.spec_active.clone();
                        app.pending_prompt = Some(arg);
                    }
                    Err(error) => app.status.notice(format!("Error: spec failed · {error}")),
                }
            }
        }
        Action::PlanToggle(enabled) => match service.set_session_plan(session, enabled) {
            Ok(()) => {
                app.plan_mode = enabled;
                app.info.plan_mode = enabled;
                app.status.notice(if enabled {
                    "Plan mode enabled · read-only until approved"
                } else {
                    "Plan mode disabled"
                });
            }
            Err(error) => app.status.notice(format!("Error: {error}")),
        },
        Action::PlanApprove => match service.approve_plan(session).await {
            Ok(result) => {
                app.plan_mode = false;
                app.info.plan_mode = false;
                let _ = result.path;
                app.pending_prompt = Some(result.prompt);
            }
            Err(error) => app.status.notice(format!("Error: {error}")),
        },
        Action::PlanRevise(prefix) => {
            app.page = None;
            app.input.text = prefix;
            app.input.cursor = app.input.char_count();
        }
        Action::SpecStart(goal) => match service.start_spec(session, &goal).await {
            Ok(result) => {
                app.spec_active = Some(SpecActive {
                    slug: result.slug.clone(),
                    stage: SpecStage::Requirements,
                });
                app.info.spec = app.spec_active.clone();
                app.page = None;
                app.pending_prompt = Some(goal);
            }
            Err(error) => app.status.notice(format!("Error: spec failed · {error}")),
        },
        Action::SpecResume(slug) => match service.resume_spec(session, &slug).await {
            Ok(result) => {
                let stage = match result.stage {
                    moros_core::specs::SpecProgress::Requirements => SpecStage::Requirements,
                    moros_core::specs::SpecProgress::Design => SpecStage::Design,
                    moros_core::specs::SpecProgress::Tasks => SpecStage::Tasks,
                    _ => SpecStage::Tasks,
                };
                app.spec_active = Some(SpecActive {
                    slug: result.slug,
                    stage,
                });
                app.info.spec = app.spec_active.clone();
                app.pending_prompt = Some(result.prompt);
            }
            Err(error) => app.status.notice(format!("Error: {error}")),
        },
        Action::SpecLeave => {
            if service.leave_spec(session) {
                app.spec_active = None;
                app.info.spec = None;
                app.status.notice("Left spec");
            } else {
                app.status.notice("No active spec");
            }
        }
        Action::SpecApprove => match service.approve_spec_stage(session).await {
            Ok(ApproveSpecStageResult {
                slug,
                next_stage,
                prompt,
            }) => {
                let stage = match next_stage {
                    moros_core::specs::SpecProgress::Design => Some(SpecStage::Design),
                    moros_core::specs::SpecProgress::Tasks => Some(SpecStage::Tasks),
                    moros_core::specs::SpecProgress::Requirements => Some(SpecStage::Requirements),
                    moros_core::specs::SpecProgress::Implementation => None,
                };
                if let Some(stage) = stage {
                    app.spec_active = Some(SpecActive { slug, stage });
                    app.info.spec = app.spec_active.clone();
                } else {
                    app.spec_active = None;
                    app.info.spec = None;
                }
                app.pending_prompt = Some(prompt);
            }
            Err(error) => app.status.notice(format!("Error: {error}")),
        },
        Action::SpecRevise(prefix) => {
            app.page = None;
            app.input.text = prefix;
            app.input.cursor = app.input.char_count();
        }
        Action::ResolveTrust(answer) => {
            use crate::app::state::TrustAnswer;
            if app.trust.as_ref().is_some_and(|trust| trust.pending) {
                return Ok(false);
            }
            match answer {
                TrustAnswer::Skip => {
                    let files_empty = app
                        .trust
                        .as_ref()
                        .is_none_or(|trust| trust.files.is_empty());
                    app.trust = None;
                    if files_empty {
                        app.status
                            .warning("Workspace skills skipped · this workspace isn't trusted");
                    } else {
                        let _ = service.deny_workspace_trust(&app.project_root, None).await;
                        app.exit_requested = true;
                    }
                }
                TrustAnswer::Trust | TrustAnswer::Session => {
                    if let Some(trust) = app.trust.as_mut() {
                        trust.pending = true;
                    }
                    let remember = answer == TrustAnswer::Trust;
                    match service
                        .accept_workspace_trust(&app.project_root, remember, None)
                        .await
                    {
                        Ok(()) => {
                            app.trust = None;
                            app.status.notice(if remember {
                                "Workspace trusted"
                            } else {
                                "Workspace trusted for this session"
                            });
                        }
                        Err(error) => {
                            app.trust = None;
                            app.status
                                .error(format!("Could not record trust decision: {error}"));
                        }
                    }
                }
            }
        }
        Action::SkillsPage => {
            let (user, project) = match service.list_skills(Some(&app.project_root), None).await {
                Ok(skills) => {
                    let mut user = Vec::new();
                    let mut project = Vec::new();
                    let mut menu_skills = Vec::new();
                    for skill in &skills {
                        let scope = match skill.scope {
                            moros_core::skills::SkillScope::User => "user",
                            _ => "project",
                        };
                        let line = format!("{}  {}", skill.name, skill.description);
                        if scope == "user" {
                            user.push(line);
                        } else {
                            project.push(line);
                        }
                        menu_skills.push(SkillItem {
                            name: skill.name.clone(),
                            description: skill.description.clone(),
                            scope: scope.to_owned(),
                        });
                    }
                    app.skills = menu_skills;
                    (user, project)
                }
                Err(error) => {
                    app.status.notice(format!("Error: {error}"));
                    (Vec::new(), Vec::new())
                }
            };
            app.page = Some(PageState::Skills { user, project });
        }
        Action::McpsPage => {
            let statuses = service.mcp_status(&app.project_root, None);
            let entries: Vec<String> = statuses
                .into_iter()
                .map(|status| format!("{}  {:?}  {}", status.name, status.status, status.detail))
                .collect();
            app.mcp_entries = entries.clone();
            app.page = Some(PageState::Mcps { entries, cursor: 0 });
        }
        Action::McpHealthCheck => {
            app.status.set(crate::app::copy::CHECKING_MCP, None);
            let _ = service.health_check_mcp(&app.project_root, None).await;
            let statuses = service.mcp_status(&app.project_root, None);
            let entries: Vec<String> = statuses
                .into_iter()
                .map(|status| format!("{}  {:?}  {}", status.name, status.status, status.detail))
                .collect();
            app.mcp_entries = entries.clone();
            app.page = Some(PageState::Mcps { entries, cursor: 0 });
            app.status.notice("MCP health check complete");
        }
        Action::McpReconnect(name) => {
            app.status.notice(format!("Reconnecting {name}…"));
            let _ = service.reconnect_mcp(&app.project_root, &name, None).await;
        }
        Action::NewSession => {
            if app.review_running {
                app.status
                    .notice(crate::app::copy::review_blocks("/session new"));
                return Ok(false);
            }
            let old_id = app.session_id.clone();
            service.release_session_lease(&old_id).await;
            match service
                .create_session(
                    &app.project_root,
                    CreateSessionOptions {
                        mode: Some(Mode::Creator),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(new_session) => {
                    if let Err(error) = service.acquire_session_lease(&new_session, false).await {
                        app.status.notice(format!("Error: {error}"));
                    } else {
                        *session = new_session;
                        app.session_id = session.meta().id.clone();
                        app.meta = session.meta().clone();
                        app.turns.clear();
                        app.current_todo = None;
                        app.latest_plan = None;
                        app.latest_spec = None;
                        app.pending_plan = None;
                        app.pending_spec = None;
                        app.spec_active = None;
                        app.info.spec = None;
                        app.queued.clear();
                        app.page = None;
                        reset_conversation_attachments(app);
                        app.status.notice(format!("New session {}", app.session_id));
                        resubscribe = true;
                    }
                }
                Err(error) => app.status.notice(format!("Error: {error}")),
            }
        }
        Action::DeleteSession => {
            if app.review_running {
                app.status
                    .notice(crate::app::copy::review_blocks("/session delete"));
                return Ok(false);
            }
            let old_id = app.session_id.clone();
            service.release_session_lease(&old_id).await;
            match service.delete_session(&old_id).await {
                Ok(()) => {
                    app.status.notice(format!("Deleted session {old_id}"));
                    // 删除后自动创建新会话，保证界面仍有活动会话。
                    match service
                        .create_session(
                            &app.project_root,
                            CreateSessionOptions {
                                mode: Some(Mode::Creator),
                                ..Default::default()
                            },
                        )
                        .await
                    {
                        Ok(new_session) => {
                            if service
                                .acquire_session_lease(&new_session, false)
                                .await
                                .is_ok()
                            {
                                *session = new_session;
                                app.session_id = session.meta().id.clone();
                                app.meta = session.meta().clone();
                                app.turns.clear();
                                app.current_todo = None;
                                app.latest_plan = None;
                                app.latest_spec = None;
                                app.pending_plan = None;
                                app.pending_spec = None;
                                app.spec_active = None;
                                app.info.spec = None;
                                app.queued.clear();
                                app.page = None;
                                reset_conversation_attachments(app);
                                resubscribe = true;
                            }
                        }
                        Err(error) => app.status.notice(format!("Error: {error}")),
                    }
                }
                Err(error) => app.status.notice(format!("Error: {error}")),
            }
        }
        Action::SwitchSession(target) => {
            if app.review_running {
                app.status
                    .notice(crate::app::copy::review_blocks("/session"));
            } else if app.running {
                app.status
                    .notice(crate::app::copy::wait_for_turn("/session"));
            } else {
                match service.open_session(&target).await {
                    Ok(new_session) => {
                        let old_id = app.session_id.clone();
                        service.release_session_lease(&old_id).await;
                        if let Err(error) = service.acquire_session_lease(&new_session, false).await
                        {
                            app.status.notice(format!("Error: {error}"));
                        } else {
                            *session = new_session;
                            app.session_id = session.meta().id.clone();
                            app.meta = session.meta().clone();
                            app.project_root = PathBuf::from(&session.meta().project_root);
                            app.page = None;
                            app.current_todo = None;
                            app.latest_plan = None;
                            app.latest_spec = None;
                            app.pending_plan = None;
                            app.pending_spec = None;
                            app.spec_active = None;
                            app.info.spec = None;
                            app.queued.clear();
                            reset_conversation_attachments(app);
                            app.status.clear();
                            load_current_history(service, app, session).await;
                            app.command_note(
                                "/session",
                                crate::app::copy::switched_session(&app.session_id),
                                crate::app::transcript::NoteKind::Info,
                            );
                            resubscribe = true;
                        }
                    }
                    Err(error) => app.command_note(
                        "/session",
                        format!("Error: session switch failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    ),
                }
            }
        }
        Action::ForkSession(source_id) => {
            if app.review_running {
                app.status
                    .notice(crate::app::copy::review_blocks("/session fork"));
            } else if app.running {
                app.status
                    .notice(crate::app::copy::wait_for_turn("/session fork"));
            } else {
                match service.open_session(&source_id).await {
                    Ok(mut source) => match service.fork_session(&mut source, None).await {
                        Ok(result) => {
                            let copied = result.copied;
                            let forked = result.session;
                            if let Err(error) = service.acquire_session_lease(&forked, false).await
                            {
                                app.command_note(
                                    "/session",
                                    format!("Error: session fork failed · {error}"),
                                    crate::app::transcript::NoteKind::Error,
                                );
                            } else {
                                let old_id = app.session_id.clone();
                                service.release_session_lease(&old_id).await;
                                app.session_id = forked.meta().id.clone();
                                app.meta = forked.meta().clone();
                                app.project_root = PathBuf::from(&forked.meta().project_root);
                                *session = forked;
                                app.page = None;
                                app.current_todo = None;
                                app.latest_plan = None;
                                app.latest_spec = None;
                                app.pending_plan = None;
                                app.pending_spec = None;
                                app.spec_active = None;
                                app.info.spec = None;
                                app.queued.clear();
                                reset_conversation_attachments(app);
                                app.status.clear();
                                load_current_history(service, app, session).await;
                                app.command_note(
                                    "/session",
                                    format!(
                                        "Forked from {source_id} · {copied} {} copied",
                                        if copied == 1 { "entry" } else { "entries" }
                                    ),
                                    crate::app::transcript::NoteKind::Info,
                                );
                                app.append_line(TranscriptLine::Note {
                                    text: "Workspace unchanged · checkpoints start fresh within the fork".to_owned(),
                                    kind: crate::app::transcript::NoteKind::Info,
                                });
                                resubscribe = true;
                            }
                        }
                        Err(error) => app.command_note(
                            "/session",
                            format!("Error: session fork failed · {error}"),
                            crate::app::transcript::NoteKind::Error,
                        ),
                    },
                    Err(error) => app.command_note(
                        "/session",
                        format!("Error: session fork failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    ),
                }
            }
        }
        Action::OpenLatestPlan => {
            if let Some(plan) = app.latest_plan.clone() {
                app.page = Some(PageState::Plan(PlanReview { plan, scroll: 0 }));
            }
        }
        Action::OpenLatestSpec => {
            if let Some(spec) = app.latest_spec.clone() {
                app.page = Some(PageState::Spec(SpecReview { spec, scroll: 0 }));
            }
        }
    }
    let _ = tx;
    Ok(resubscribe)
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return std::process::ExitCode::SUCCESS;
    }
    if let Err(error) = run().await {
        eprintln!("Error: {error}");
        return std::process::ExitCode::from(1);
    }
    std::process::ExitCode::SUCCESS
}

async fn run() -> Result<(), String> {
    let home = resolve_home();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (tx, rx) = mpsc::channel::<RuntimeEvent>();
    let shared = Arc::new(Shared::default());

    let approval_tx = tx.clone();
    let approval_shared = Arc::clone(&shared);
    let request_approval = RequestApproval::new(
        move |request: ApprovalRequest, _session_id: String, _signal| {
            let tx = approval_tx.clone();
            let shared = Arc::clone(&approval_shared);
            async move {
                let (responder, receiver) = oneshot::channel();
                if let Ok(mut guard) = shared.approval.lock() {
                    *guard = Some(PendingApproval { responder });
                }
                let _ = tx.send(RuntimeEvent::Approval(request));
                receiver.await.map_err(|_| "Approval UI closed".to_owned())
            }
        },
    );

    let question_tx = tx.clone();
    let question_shared = Arc::clone(&shared);
    let request_user_input = RequestUserInput::new(move |request, _session_id: String, _signal| {
        let tx = question_tx.clone();
        let shared = Arc::clone(&question_shared);
        async move {
            let state = question_state_from_request(&request);
            let (responder, receiver) = oneshot::channel();
            if let Ok(mut guard) = shared.question.lock() {
                *guard = Some(PendingQuestion { responder });
            }
            let _ = tx.send(RuntimeEvent::Question(state));
            receiver
                .await
                .map_err(|_| ToolError::new("Question UI closed"))
        }
    });

    let service: Service = Arc::new(SessionService::with_options(
        SessionManager::new(home.join(".moros")),
        SessionServiceOptions {
            host_kind: Some("tui".to_owned()),
            home_dir: Some(home.clone()),
            request_approval: Some(request_approval),
            request_user_input: Some(request_user_input),
            ..Default::default()
        },
    ));

    let mut session = if let Some(latest) = service.latest_session_id(&cwd).await {
        service
            .open_session(&latest)
            .await
            .map_err(|error| error.to_string())?
    } else {
        service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| error.to_string())?
    };
    service
        .acquire_session_lease(&session, false)
        .await
        .map_err(|error| error.to_string())?;
    let initial_approval = service.get_selected_approval(&session);
    if initial_approval.is_none() {
        service.set_session_approval(&session, ApprovalMode::Ask);
    }
    let initial_approval = initial_approval.unwrap_or(ApprovalMode::Ask);

    let meta = session.meta().clone();
    let session_id = meta.id.clone();
    let project_root = PathBuf::from(&meta.project_root);
    let mut app = App::new(session_id, project_root, meta, home.join(".moros"));
    app.approval_mode = initial_approval;
    app.info.approval = Some(initial_approval);
    app.events_sender = Some(tx.clone());
    load_current_history(&service, &mut app, &session).await;
    app.workspace_files = collect_workspace_files(&app.project_root);
    if let Ok(skills) = service.list_skills(Some(&app.project_root), None).await {
        app.skills = skills
            .into_iter()
            .map(|skill| SkillItem {
                name: skill.name.clone(),
                description: skill.description.clone(),
                scope: match skill.scope {
                    moros_core::skills::SkillScope::User => "user".to_owned(),
                    _ => "project".to_owned(),
                },
            })
            .collect();
    }

    // 工作区信任：需要询问时展示信任页。
    if let Ok(trust) = service.get_workspace_trust(&app.project_root, None).await
        && trust.required
        && trust.decision.is_none()
    {
        app.trust = Some(TrustPrompt::new(
            trust
                .files
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            trust
                .skill_directories
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
        ));
    }

    let _guard = TerminalGuard::enter().map_err(|error| error.to_string())?;
    let mut terminal =
        Terminal::new(CrosstermBackend::new(io::stdout())).map_err(|error| error.to_string())?;
    let mut event_subscription =
        service.subscribe_events(&session, make_event_listener(tx.clone()));

    let mut dirty = true;
    loop {
        if let Some(action) = app.pending_prompt.take() {
            // 由提交流程触发的一轮运行。
            let cancel = CancellationToken::new();
            app.cancel = Some(cancel.clone());
            let turn_images = std::mem::take(&mut app.pending_turn_images);
            let deferred = run_turn(
                &service,
                &mut session,
                &mut app,
                &shared,
                &rx,
                &mut terminal,
                action,
                turn_images,
                cancel,
            )
            .await?;
            for action in deferred {
                let resubscribe =
                    process_action(&service, &mut session, &mut app, &shared, &tx, action).await?;
                if resubscribe {
                    event_subscription =
                        service.subscribe_events(&session, make_event_listener(tx.clone()));
                }
            }
            // 队列续发：中止时不自动发送。
            if !app.queued.is_empty() && app.status.tone != Some(StatusTone::Error) {
                let next = app.queued.remove(0);
                app.pending_prompt = Some(next.text);
                app.pending_turn_images = next.images;
            }
            dirty = true;
            continue;
        }
        if app.exit_requested {
            break;
        }
        if app.status.expire_notice() {
            dirty = true;
        }
        if update_drag_scroll(&mut app) {
            dirty = true;
        }
        if dirty {
            draw(&mut terminal, &app).map_err(|error| error.to_string())?;
            dirty = false;
        }
        let needs_tick = app.review_running
            || app.status.notice_until.is_some()
            || app
                .selection
                .as_ref()
                .is_some_and(|selection| selection.dragging)
            || app.dragging_scrollbar;
        let timeout = if needs_tick { 33 } else { 250 };
        if !event::poll(Duration::from_millis(timeout)).map_err(|error| error.to_string())? {
            if drain_events(&mut app, &rx) {
                dirty = true;
            }
            if update_drag_scroll(&mut app) {
                dirty = true;
            }
            continue;
        }
        let event = event::read().map_err(|error| error.to_string())?;
        let mut actions = vec![terminal_action(&mut app, event)];
        while event::poll(Duration::ZERO).map_err(|error| error.to_string())? {
            let event = event::read().map_err(|error| error.to_string())?;
            actions.push(terminal_action(&mut app, event));
        }
        if drain_events(&mut app, &rx) {
            dirty = true;
        }
        for action in actions {
            if matches!(action, Action::Quit) {
                app.exit_requested = true;
                break;
            }
            let resubscribe =
                process_action(&service, &mut session, &mut app, &shared, &tx, action).await?;
            if resubscribe {
                event_subscription =
                    service.subscribe_events(&session, make_event_listener(tx.clone()));
            }
            dirty = true;
        }
    }

    drop(event_subscription);
    drop(_guard);
    service.release_session_lease(&app.session_id).await;
    service.dispose().await;
    Ok(())
}
