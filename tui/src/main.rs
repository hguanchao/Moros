//! Moros 终端界面：基于 `moros-core` 与 `term`/`render` 自绘渲染协议（对齐原 `packages/terminal`）。

#![deny(unsafe_code)]

pub mod app;
pub mod kit;
pub mod render;
pub mod term;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use crate::app::state::Viewer;
#[cfg(not(windows))]
use crossterm::event;
#[cfg(test)]
use crossterm::event::{Event, MouseButton, MouseEventKind};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use moros_core::config::{ModelInputType, ReasoningEffort};
use moros_core::events::{Mode, QuestionOutcome};
use moros_core::harness::{ApprovalDecision, ApprovalMode, ApprovalRequest, RequestApproval};
use moros_core::services::session::{
    ApproveSpecStageResult, ModelCatalog, ModelCatalogModel, ReviewSessionOptions,
    ReviewStopReason, RunSessionOptions, SelectedModel, SessionService, SessionServiceOptions,
};
use moros_core::session::{
    CreateSessionOptions, Session, SessionImageInput, SessionManager, SessionMeta,
};
use moros_core::tools::{RequestUserInput, ToolError};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::app::input::Action;

#[cfg(test)]
use crate::app::input::refresh_menu_after_input;
use crate::app::menus::{ModelItem, SessionItem, SkillItem};
use crate::app::runtime::{
    RuntimeEvent, apply_runtime_event, is_core_runtime_event, load_history,
    question_state_from_request,
};
use crate::app::state::{
    App, PageKind, PageState, PlanReview, SpecActive, SpecReview, StatusTone, TrustPrompt,
};
use crate::app::transcript::{SpecStage, TranscriptLine};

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

struct TerminalGuard {
    inner: crate::term::screen::TerminalGuard,
    #[cfg(windows)]
    saved_mode: Option<u32>,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        #[cfg(windows)]
        let saved_mode = crate::term::win_input::save_stdin_mode();
        enable_raw_mode()?;
        #[cfg(windows)]
        let _ = crate::term::win_input::enable_vt_input();
        let mut stdout = io::stdout();
        match crate::term::screen::TerminalGuard::enter(&mut stdout) {
            Ok(inner) => Ok(Self {
                inner,
                #[cfg(windows)]
                saved_mode,
            }),
            Err(error) => {
                let _ = disable_raw_mode();
                Err(error)
            }
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = self.inner.leave(&mut stdout);
        #[cfg(windows)]
        if let Some(mode) = self.saved_mode {
            crate::term::win_input::restore_stdin_mode(mode);
        }
        let _ = disable_raw_mode();
        let _ = stdout.flush();
    }
}

struct TuiTerminal {
    writer: io::BufWriter<io::Stdout>,
    title: String,
    last_spin: Instant,
}

impl TuiTerminal {
    fn new() -> Self {
        Self {
            writer: io::BufWriter::new(io::stdout()),
            title: String::new(),
            last_spin: Instant::now(),
        }
    }

    fn cols_rows(&self) -> (usize, usize) {
        let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        (cols as usize, rows as usize)
    }
}
type Service = Arc<SessionService>;

fn advance_animation_if_due(app: &mut App, last_spin: &mut Instant) -> bool {
    let active = app.running
        || app.review_running
        || app.mcp_startup.is_some()
        || !app.background_tasks.is_empty();
    if !active {
        *last_spin = Instant::now();
        return false;
    }
    let elapsed = last_spin.elapsed();
    if elapsed < Duration::from_millis(100) {
        return false;
    }
    let steps = (elapsed.as_millis() / 100).max(1) as usize;
    *last_spin = Instant::now();
    app.spinner_frame = (app.spinner_frame + steps) % crate::term::theme::SPINNER_FRAMES.len();
    app.sweep_phase = (app.sweep_phase + 0.08 * steps as f64) % 1.0;
    true
}

fn draw(terminal: &mut TuiTerminal, app: &mut App) -> io::Result<()> {
    advance_animation_if_due(app, &mut terminal.last_spin);
    let (cols, rows) = terminal.cols_rows();
    app.banner.maybe_trigger_small_screen_tip(
        rows,
        app.trust.is_none()
            && app.page.is_none()
            && app.approval.is_none()
            && app.question.is_none()
            && app.menu.is_none(),
    );
    let frame = crate::app::view_bridge::build_screen_frame(app, cols, rows);
    crate::term::screen::paint_to(&mut terminal.writer, &frame)?;

    // 与原版 syncTerminalTitle 一致：会话标题（空闲）或 spinner 前缀 + 会话标题（运行中）。
    let clean: String = app
        .meta
        .title
        .chars()
        .map(|ch| {
            if ch <= '\u{1f}' || ch == '\u{7f}' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let trimmed = clean.trim();
    let title_text = if trimmed.is_empty() {
        "Untitled session"
    } else {
        trimmed
    };
    let next_title = if app.running {
        let sp = crate::term::theme::SPINNER_FRAMES
            [app.spinner_frame % crate::term::theme::SPINNER_FRAMES.len()];
        format!("{sp} {title_text}")
    } else {
        title_text.to_owned()
    };
    if next_title != terminal.title {
        terminal.title = next_title.clone();
        write!(terminal.writer, "\x1b]0;{next_title}\x07")?;
        terminal.writer.flush()?;
    }
    Ok(())
}

#[cfg(test)]
fn terminal_action(app: &mut App, event: Event) -> Action {
    crate::app::dispatch::handle_crossterm_event(app, event)
        .into_iter()
        .find(|a| !matches!(a, Action::None))
        .unwrap_or(Action::None)
}

#[cfg(test)]
fn handle_mouse(app: &mut App, mouse: crossterm::event::MouseEvent) -> Action {
    terminal_action(app, Event::Mouse(mouse))
}
fn osc52_sequence(text: &str) -> String {
    use base64::Engine;
    format!(
        "\x1b]52;c;{}\x07",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    )
}

fn write_osc52(text: &str) -> bool {
    use std::io::Write;
    let sequence = osc52_sequence(text);
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(sequence.as_bytes())
        .and_then(|_| stdout.flush())
        .is_ok()
}

#[cfg(not(windows))]
fn run_clipboard_writer(program: &str, args: &[&str], text: &str) -> bool {
    use std::io::Write;
    let Ok(mut child) = hidden_command(program, args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(text.as_bytes()).is_err()
    {
        let _ = child.wait();
        return false;
    }
    child.wait().is_ok_and(|status| status.success())
}

/// 文本写入系统剪贴板；失败返回 false，由界面退回 OSC 52。
#[cfg(windows)]
fn write_system_clipboard(text: &str) -> bool {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(text))
        .is_ok()
}

#[cfg(not(windows))]
fn write_system_clipboard(text: &str) -> bool {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    };
    candidates
        .iter()
        .any(|(program, args)| run_clipboard_writer(program, args, text))
}

/// 选区复制入口：与 Grok Build 一致，直接同步写入剪贴板并立即显示结果提示。
fn begin_copy(app: &mut App, text: String) {
    if text.trim().is_empty() {
        return;
    }
    let system_clipboard = write_system_clipboard(&text);
    let osc52_written = !system_clipboard && write_osc52(&text);
    crate::app::runtime::apply_copy_outcome(app, system_clipboard, osc52_written);
}

fn reset_conversation_attachments(app: &mut App) {
    app.clear_attachments();
    app.paste_store = Default::default();
    app.pending_turn_images.clear();
    app.selection = None;
    app.viewer_tool = None;
    app.file_menu_scan_start = None;
    let text = std::mem::take(&mut app.input.text);
    app.input.text = crate::app::paste::strip_image_markers(&text);
    app.input.cursor = app.input.cursor.min(app.input.text.chars().count());
}

fn drain_live_events(
    app: &mut App,
    rx: &mpsc::Receiver<RuntimeEvent>,
    skip_core_events: bool,
) -> bool {
    let mut any = false;
    while let Ok(event) = rx.try_recv() {
        if skip_core_events && is_core_runtime_event(&event) {
            continue;
        }
        apply_runtime_event(app, event);
        any = true;
    }
    any
}

fn drain_events(app: &mut App, rx: &mpsc::Receiver<RuntimeEvent>) -> bool {
    drain_live_events(app, rx, false)
}

#[allow(clippy::too_many_arguments)]
async fn drive_live_events<F>(
    service: &Service,
    app: &mut App,
    shared: &Arc<Shared>,
    session_id: &str,
    cancel: &CancellationToken,
    aborted_flag: &Arc<Mutex<bool>>,
    rx: &mpsc::Receiver<RuntimeEvent>,
    terminal: &mut TuiTerminal,
    deferred: &mut Vec<Action>,
    future: F,
    skip_core_events: bool,
) -> Result<F::Output, String>
where
    F: std::future::Future,
{
    tokio::pin!(future);
    loop {
        tokio::select! {
            result = &mut future => return Ok(result),
            _ = tokio::time::sleep(Duration::from_millis(33)) => {
                drain_live_events(app, rx, skip_core_events);
                app.toast.expire();
                if let Some(tick_actions) = crate::app::dispatch::tick(app) {
                    for action in tick_actions {
                        match handle_live_action(app, service, shared, session_id, cancel, aborted_flag, action, deferred).await {
                            LiveFlow::Continue => {}
                            LiveFlow::Quit => {
                                app.exit_requested = true;
                                cancel.cancel();
                            }
                        }
                    }
                }
                let live_actions = {
                    #[cfg(windows)]
                    {
                        let chunk = crate::term::win_input::drain_nonblocking();
                        if chunk.is_empty() {
                            Vec::new()
                        } else {
                            crate::app::dispatch::handle_raw_chunk(app, &chunk)
                        }
                    }
                    #[cfg(not(windows))]
                    {
                        let mut batch = Vec::new();
                        while event::poll(Duration::ZERO).map_err(|error| error.to_string())? {
                            batch.push(event::read().map_err(|error| error.to_string())?);
                        }
                        if batch.is_empty() {
                            Vec::new()
                        } else {
                            crate::app::dispatch::handle_crossterm_events(app, &batch)
                        }
                    }
                };
                for action in live_actions {
                    match handle_live_action(app, service, shared, session_id, cancel, aborted_flag, action, deferred).await {
                        LiveFlow::Continue => {}
                        LiveFlow::Quit => {
                            app.exit_requested = true;
                            cancel.cancel();
                        }
                    }
                }
                if let Some(copy_text) = app.pending_copy_text.take() {
                    begin_copy(app, copy_text);
                }
                draw(terminal, app).map_err(|error| error.to_string())?;
                if cancel.is_cancelled() && !*aborted_flag.lock().unwrap_or_else(|e| e.into_inner()) {
                    app.status.set_turn(crate::app::copy::STOPPING);
                }
            }
        }
    }
}

/// 回合收尾的队列续发：主动中止默认不续发（Esc 带队列除外），审批页或有待审批产出时暂停。
fn drain_queue_after_turn(app: &mut App, aborted: bool) {
    let send_queued = app.send_queued_after_abort;
    app.send_queued_after_abort = false;
    let approval_open = matches!(
        app.page.as_ref().map(PageState::kind),
        Some(PageKind::Plan | PageKind::Spec)
    );
    if !approval_open && !app.review_completed && (!aborted || send_queued) {
        let _ = app.start_next_queued();
    }
}

/// 离开规格审批页 / `/spec leave`：幂等移除叠加层、同步界面并静默清状态行。
fn leave_spec_quietly(service: &Service, session: &Session, app: &mut App) {
    let _ = service.leave_spec(session);
    app.spec_active = None;
    app.info.spec = None;
    app.status.clear();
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
) -> Result<(Vec<Action>, bool), String> {
    app.running = true;
    app.paused = false;
    app.status.set_turn(crate::app::copy::WAITING_FOR_MODEL);
    app.start_turn_without_history(prompt.clone());
    app.tokens_used = 0;
    app.transcript_width = terminal.cols_rows().0;
    app.page_height = terminal.cols_rows().1;
    let session_id = session.meta().id.clone();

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
    let result = drive_live_events(
        service,
        app,
        shared,
        &session_id,
        &cancel,
        &aborted_flag,
        rx,
        terminal,
        &mut deferred,
        service.run_session(session, &prompt, options),
        false,
    )
    .await?;
    app.running = false;
    app.cancel = None;
    drain_events(app, rx);
    let aborted = cancel.is_cancelled();
    let (error, loop_result) = match result {
        Ok(loop_result) => (loop_result.error.clone(), Some(loop_result)),
        Err(error) => (Some(error.to_string()), None),
    };
    let failed = error.is_some();
    apply_runtime_event(app, RuntimeEvent::RunEnd { aborted, error });
    refresh_metrics(service, session, app).await;
    if let Some(message) = crate::app::notify::run_end_message(aborted, failed) {
        crate::app::notify::notify(app, message);
    }
    if let Some(loop_result) = loop_result {
        let _ = loop_result;
    }
    Ok((deferred, aborted))
}

fn compact_message_count(events: &[moros_core::events::EventRecord]) -> usize {
    events
        .iter()
        .filter(|record| {
            matches!(
                &record.event,
                moros_core::events::Event::UserInput { .. }
                    | moros_core::events::Event::LlmResponse { .. }
                    | moros_core::events::Event::ToolResult { .. }
            )
        })
        .count()
}

async fn run_compact_operation(
    service: &Service,
    session: &mut Session,
    tx: mpsc::Sender<RuntimeEvent>,
    signal: CancellationToken,
) -> Result<(), String> {
    let events = service
        .read_conversation_events(session)
        .await
        .map_err(|error| error.to_string())?;
    let messages = compact_message_count(&events);
    let _ = tx.send(RuntimeEvent::CompactionStart {
        messages,
        tokens_before: 0,
    });
    match service.compact_session(session, Some(signal)).await {
        Ok(result) => {
            if result.compacted {
                let _ = tx.send(RuntimeEvent::CompactionEnd {
                    tokens_before: result.tokens_before,
                    tokens_after: result.tokens_after,
                    degraded: result.degraded,
                });
            } else {
                let _ = tx.send(RuntimeEvent::CompactionSkipped(
                    "Nothing to compact yet.".to_owned(),
                ));
            }
        }
        Err(error) => {
            let _ = tx.send(RuntimeEvent::CompactionFailed(error.to_string()));
        }
    }
    Ok(())
}

async fn run_compact(
    service: &Service,
    session: &mut Session,
    app: &mut App,
    shared: &Arc<Shared>,
    rx: &mpsc::Receiver<RuntimeEvent>,
    terminal: &mut TuiTerminal,
    cancel: CancellationToken,
) -> Result<(Vec<Action>, bool), String> {
    app.running = true;
    app.paused = false;
    app.status.set_turn(crate::app::copy::WAITING_FOR_MODEL);
    app.start_turn_without_history("/compact".to_owned());
    app.tokens_used = 0;
    app.transcript_width = terminal.cols_rows().0;
    app.page_height = terminal.cols_rows().1;
    let session_id = session.meta().id.clone();
    let sender = app
        .events_sender
        .clone()
        .ok_or_else(|| "Event channel is not configured".to_owned())?;
    let mut deferred = Vec::new();
    let aborted_flag = Arc::new(Mutex::new(false));
    let result = drive_live_events(
        service,
        app,
        shared,
        &session_id,
        &cancel,
        &aborted_flag,
        rx,
        terminal,
        &mut deferred,
        run_compact_operation(service, session, sender, cancel.clone()),
        true,
    )
    .await?;
    app.running = false;
    app.cancel = None;
    drain_live_events(app, rx, true);
    let failed = result.is_err();
    let aborted = cancel.is_cancelled();
    apply_runtime_event(
        app,
        RuntimeEvent::RunEnd {
            aborted: false,
            error: result.err(),
        },
    );
    refresh_metrics(service, session, app).await;
    if let Some(message) = crate::app::notify::run_end_message(aborted, failed) {
        crate::app::notify::notify(app, message);
    }
    Ok((deferred, aborted))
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
        Action::Quit => {
            app.exit_requested = true;
            LiveFlow::Quit
        }
        Action::Abort => {
            resolve_approval(shared, ApprovalDecision::Deny);
            *aborted_flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cancel.cancel();
            app.status.set_turn(crate::app::copy::STOPPING);
            LiveFlow::Continue
        }
        Action::AbortAndSend => {
            resolve_approval(shared, ApprovalDecision::Deny);
            app.send_queued_after_abort = true;
            *aborted_flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cancel.cancel();
            app.status.set_turn(crate::app::copy::STOPPING);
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
                if app.running {
                    app.status
                        .set_turn_tone(crate::app::copy::PAUSED, Some(StatusTone::Notice));
                } else {
                    app.status
                        .set(crate::app::copy::PAUSED, Some(StatusTone::Notice));
                }
            }
            LiveFlow::Continue
        }
        Action::SetApproval(mode) => {
            service.set_session_approval_by_id(session_id, app.meta.mode, mode);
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
            if let Some(action) = attach_clipboard(app, service).await {
                deferred.push(action);
            }
            LiveFlow::Continue
        }
        Action::AttachImage { source, at } => {
            attach_image(app, service, &source, at).await;
            LiveFlow::Continue
        }
        Action::OpenLink(target) => {
            if let Err(error) = crate::app::link::open_link(&target) {
                app.toast.error(format!("Couldn't open link: {error}"));
            }
            LiveFlow::Continue
        }
        Action::OpenLatestPlan => {
            if let Some(plan) = app.latest_plan.clone() {
                app.page = Some(PageState::Plan(PlanReview { plan }));
                app.page_scroll = 0;
            }
            LiveFlow::Continue
        }
        Action::OpenLatestSpec => {
            if let Some(spec) = app.latest_spec.clone() {
                app.page = Some(PageState::Spec(SpecReview { spec }));
                app.page_scroll = 0;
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

fn find_catalog_model<'a>(
    catalog: &'a ModelCatalog,
    provider: &str,
    model: &str,
) -> Option<&'a ModelCatalogModel> {
    catalog
        .providers
        .iter()
        .find(|entry| entry.name == provider)
        .and_then(|entry| entry.models.iter().find(|candidate| candidate.id == model))
}

#[cfg(test)]
fn catalog_model_accepts_images(catalog: &ModelCatalog, provider: &str, model: &str) -> bool {
    find_catalog_model(catalog, provider, model)
        .is_some_and(|candidate| candidate.input.contains(&ModelInputType::Image))
}

fn apply_model_choice(
    app: &mut App,
    catalog: Option<&ModelCatalog>,
    choice: Option<&SelectedModel>,
) {
    let Some(choice) = choice else {
        app.model_label.clear();
        app.info.model = crate::app::copy::NO_MODEL_CONFIGURED.to_owned();
        app.info.context_window = None;
        app.model_accepts_images = false;
        return;
    };
    app.model_label = format!("{}/{}", choice.provider, choice.model);
    let entry =
        catalog.and_then(|catalog| find_catalog_model(catalog, &choice.provider, &choice.model));
    app.info.model = entry
        .and_then(|candidate| candidate.name.clone())
        .unwrap_or_else(|| choice.model.clone());
    app.info.context_window = entry.and_then(|candidate| candidate.context_window);
    app.model_accepts_images =
        entry.is_some_and(|candidate| candidate.input.contains(&ModelInputType::Image));
}

async fn refresh_session_selection(service: &Service, app: &mut App, session: &Session) {
    let catalog = service
        .list_models(Some(app.project_root.as_path()))
        .await
        .ok();
    let selected = match service.get_selected_model(session).await {
        Ok(Some(choice)) => Some(choice),
        Ok(None) | Err(_) => catalog
            .as_ref()
            .and_then(|catalog| catalog.selected.clone()),
    };
    apply_model_choice(app, catalog.as_ref(), selected.as_ref());
    if let Some(effort) = service.get_selected_effort(session) {
        app.effort = effort_label(effort).to_owned();
        app.info.effort = app.effort.clone();
    } else if let Ok(summary) = service
        .get_config_summary(Some(app.project_root.as_path()))
        .await
    {
        app.effort = effort_label(summary.reasoning_effort).to_owned();
        app.info.effort = app.effort.clone();
    }
}

async fn refresh_metrics(service: &Service, session: &Session, app: &mut App) {
    match service.get_session_metrics(session).await {
        Ok(metrics) => {
            app.info.context_used = metrics.context_used;
            app.info.cache_hit_rate = metrics.cache_hit_rate;
        }
        Err(error) => {
            let message = format!("Could not refresh session metrics: {error}");
            app.push_runtime_warning(&message);
        }
    }
}

/// 启动期装载模型目录、当前选择与配置摘要；失败或空 provider 时保留界面但标记配置不可用。
async fn refresh_catalog(service: &Service, session: &Session, app: &mut App) {
    let (catalog, selected, summary) = match (
        service.list_models(Some(app.project_root.as_path())).await,
        service.get_selected_model(session).await,
        service
            .get_config_summary(Some(app.project_root.as_path()))
            .await,
    ) {
        (Ok(catalog), Ok(selected), Ok(summary)) => (catalog, selected, summary),
        (catalog, selected, summary) => {
            let reason = catalog
                .err()
                .or_else(|| selected.err())
                .or_else(|| summary.err())
                .map(|error| error.to_string())
                .unwrap_or_default();
            app.record_config_problem(reason);
            return;
        }
    };
    app.notify_mode = summary.ui.notify;
    for skip in &summary.skipped {
        app.launch_warnings
            .push(crate::app::copy::skipped_invalid_config(
                &skip.path,
                &skip.reason,
            ));
    }
    app.effort = effort_label(summary.reasoning_effort).to_owned();
    app.info.effort = app.effort.clone();
    let selected = selected.or(catalog.selected.clone());
    apply_model_choice(app, Some(&catalog), selected.as_ref());
    if catalog.providers.is_empty() {
        app.record_config_problem(crate::app::copy::NO_PROVIDER_CONFIGURED);
        return;
    }
    app.config_ready = true;
    app.configuration_error = None;
}

async fn refresh_models(service: &Service, app: &mut App, session: &Session) {
    match service.list_models(Some(app.project_root.as_path())).await {
        Ok(catalog) => {
            let selected = service
                .get_selected_model(session)
                .await
                .ok()
                .flatten()
                .or(catalog.selected.clone());
            apply_model_choice(app, Some(&catalog), selected.as_ref());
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
            let selected_index = items.iter().position(|item| item.current).unwrap_or(0);
            app.menu = Some(crate::app::menus::Menu::Model {
                state: crate::app::menus::MenuListState {
                    selected: selected_index,
                    scroll: 0,
                    hover: None,
                    pressed: None,
                },
                items,
            });
        }
        Err(error) => app.toast.error(format!("Error: {error}")),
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
            hover: None,
            pressed: None,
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
    refresh_session_selection(service, app, session).await;
    app.plan_mode = service.is_session_plan(session);
    app.info.plan_mode = app.plan_mode;
    app.spec_active = None;
    app.info.spec = None;
    if let Some(spec) = service.get_active_spec(session) {
        app.spec_active = Some(SpecActive {
            slug: spec.slug.clone(),
            stage: map_spec_stage(spec.stage),
        });
        app.info.spec = app.spec_active.clone();
    }
    let selected_approval = service.get_selected_approval(session);
    let approval = selected_approval.unwrap_or(ApprovalMode::Ask);
    if selected_approval.is_none() {
        service.set_session_approval(session, ApprovalMode::Ask);
    }
    app.approval_mode = approval;
    app.info.approval = Some(approval);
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
        ReasoningEffort::Xhigh => "xhigh",
        ReasoningEffort::Max => "max",
    }
}

fn parse_effort(level: &str) -> ReasoningEffort {
    match level {
        "off" => ReasoningEffort::Off,
        "minimal" => ReasoningEffort::Minimal,
        "low" => ReasoningEffort::Low,
        "medium" => ReasoningEffort::Medium,
        "high" => ReasoningEffort::High,
        "xhigh" => ReasoningEffort::Xhigh,
        "max" => ReasoningEffort::Max,
        _ => ReasoningEffort::Medium,
    }
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
Usage: moros-tui [options]

Moros Harness interactive terminal interface.

Options:
  --session <id|prefix>  Resume a session by full ID or unique prefix
  --resume [id|prefix]   With a value: alias of --session; without: resume the most recent
  --last                 Resume the most recent session in the current project
  -h, --help             Show this help
  -v, --version          Show the version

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
  Double-click     Select a word or URL
  Triple-click     Select a paragraph, table cell, or whole table on a border
";

#[derive(Debug, Clone, PartialEq, Eq)]
enum TuiSessionSelection {
    New,
    Session(String),
    Last,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TuiInvocation {
    Help,
    Version,
    Run(TuiSessionSelection),
}

fn parse_tui_arguments(args: &[String]) -> Result<TuiInvocation, String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(TuiInvocation::Help);
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-v") {
        return Ok(TuiInvocation::Version);
    }
    const COMBINED: &str = "Options --session/--resume/--last cannot be combined or repeated";
    const EXEC_ONLY: &str = "Options --format/--approval can only be used with exec";
    let mut session_id: Option<String> = None;
    let mut last_session = false;
    let mut session_option_specified = false;
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        index += 1;
        match argument {
            "--last" => {
                if session_option_specified {
                    return Err(COMBINED.to_owned());
                }
                session_option_specified = true;
                last_session = true;
            }
            "--session" | "--resume" => {
                let value = args.get(index);
                let has_value =
                    value.is_some_and(|value| !value.starts_with("--") && !value.is_empty());
                if argument == "--resume" && !has_value {
                    if session_option_specified {
                        return Err(COMBINED.to_owned());
                    }
                    session_option_specified = true;
                    last_session = true;
                    continue;
                }
                if !has_value {
                    return Err(format!("Missing value for {argument}"));
                }
                index += 1;
                if session_option_specified {
                    return Err(COMBINED.to_owned());
                }
                session_option_specified = true;
                session_id = value.cloned();
            }
            "--format" | "--approval" => return Err(EXEC_ONLY.to_owned()),
            "--" => return Err("-- can only be used with exec".to_owned()),
            arg if arg.starts_with('-') => return Err(format!("Unknown option: {arg}")),
            arg => return Err(format!("Unexpected argument: {arg}")),
        }
    }
    let selection = match (session_id, last_session) {
        (Some(session_id), _) => TuiSessionSelection::Session(session_id),
        (None, true) => TuiSessionSelection::Last,
        (None, false) => TuiSessionSelection::New,
    };
    Ok(TuiInvocation::Run(selection))
}

async fn resolve_startup_selection(
    service: &Service,
    cwd: &Path,
    selection: &TuiSessionSelection,
) -> Result<Option<String>, String> {
    match selection {
        TuiSessionSelection::New => Ok(None),
        TuiSessionSelection::Session(session_id) => Ok(Some(session_id.clone())),
        TuiSessionSelection::Last => service
            .latest_session_id(cwd)
            .await
            .map(Some)
            .ok_or_else(|| "No session to resume in this project".to_owned()),
    }
}

fn validate_terminal_environment(
    stdin_tty: bool,
    stdout_tty: bool,
    term: Option<&str>,
) -> Result<(), String> {
    if !stdin_tty || !stdout_tty {
        return Err("Moros Harness TUI requires an interactive terminal (TTY).".to_owned());
    }
    if term == Some("dumb") {
        return Err("Moros Harness TUI does not support TERM=dumb.".to_owned());
    }
    Ok(())
}

fn tui_warning_is_filtered(message: &str) -> bool {
    message.starts_with("Session title generation")
        || message.starts_with("Skipped empty instruction file")
}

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

async fn attach_image(app: &mut App, service: &Service, source: &str, at: usize) {
    if app.image_loading {
        app.toast.notice(crate::app::copy::IMAGE_STILL_READING);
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
            if let Err(error) = app.insert_image_marker_at(&name, image, at) {
                app.toast.warning(error);
            }
        }
        Err(error) => app
            .toast
            .error(crate::app::copy::image_error(&error.to_string())),
    }
}

fn insert_clipboard_text(app: &mut App, text: &str) -> Option<Action> {
    app.insert_paste_text(text);
    app.note_input_edited();
    if app.status.text == crate::app::copy::READING_CLIPBOARD {
        app.status.clear();
    }
    match crate::app::input::refresh_menu_after_input(app) {
        Action::None => None,
        action => Some(action),
    }
}

async fn attach_clipboard(app: &mut App, service: &Service) -> Option<Action> {
    let epoch = app.attachment_epoch;
    let at = app.input.cursor;
    app.status.set(crate::app::copy::READING_CLIPBOARD, None);
    let text = read_clipboard_text().await.unwrap_or_default();
    if epoch != app.attachment_epoch {
        if app.status.text == crate::app::copy::READING_CLIPBOARD {
            app.status.clear();
        }
        return None;
    }
    if crate::app::paste::is_image_url(&text) {
        attach_image(app, service, text.trim(), at).await;
        return None;
    }
    if !text.is_empty() {
        return insert_clipboard_text(app, &text);
    }
    if app.image_loading {
        if app.status.text == crate::app::copy::READING_CLIPBOARD {
            app.status.clear();
        }
        app.toast.notice(crate::app::copy::IMAGE_STILL_READING);
        return None;
    }
    app.image_loading = true;
    app.status
        .set(crate::app::copy::READING_CLIPBOARD_IMAGE, None);
    let bytes = read_clipboard_image().await;
    if epoch != app.attachment_epoch {
        app.image_loading = false;
        if app.status.text == crate::app::copy::READING_CLIPBOARD_IMAGE {
            app.status.clear();
        }
        return None;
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
            if let Err(error) = app.insert_image_marker_at("clipboard.png", image, at) {
                app.toast.warning(error);
            }
        }
        Err(error) => app.toast.error(crate::app::copy::image_error(&error)),
    }
    None
}

async fn run_menu_action(service: &Service, session: &mut Session, app: &mut App, action: Action) {
    match action {
        Action::RefreshModels => refresh_models(service, app, session).await,
        Action::OpenEffortMenu => open_effort_menu(app).await,
        Action::RefreshSessions => refresh_sessions(service, app).await,
        _ => {}
    }
}

enum PluginOutcome {
    Lines(Vec<String>),
    Switched,
}

const STALE_EMPTY_SESSION_GRACE_MS: u64 = 10 * 60 * 1000;

fn current_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_iso8601_millis(value: &str) -> Option<u64> {
    let bytes = value.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = bytes.get(range)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    let year = digits(0..4)?;
    let month = digits(5..7)?;
    let day = digits(8..10)?;
    let hour = digits(11..13)?;
    let minute = digits(14..16)?;
    let second = digits(17..19)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let millis = if bytes.len() == 20 {
        if bytes[19] != b'Z' {
            return None;
        }
        0
    } else {
        if bytes[19] != b'.' || bytes[bytes.len() - 1] != b'Z' {
            return None;
        }
        let fraction = &bytes[20..bytes.len() - 1];
        if fraction.is_empty() || fraction.len() > 9 || !fraction.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let mut millis = 0i64;
        for index in 0..3 {
            let digit = fraction
                .get(index)
                .map(|byte| i64::from(byte - b'0'))
                .unwrap_or(0);
            millis = millis * 10 + digit;
        }
        millis
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day > days_in_month {
        return None;
    }
    let adjusted_year = year - i64::from(month <= 2);
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let total = days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1_000 + millis;
    u64::try_from(total).ok()
}

fn is_stale_empty_candidate(meta: &SessionMeta, current_id: &str, now_ms: u64) -> bool {
    if meta.id == current_id {
        return false;
    }
    let cutoff = now_ms.saturating_sub(STALE_EMPTY_SESSION_GRACE_MS);
    !parse_iso8601_millis(&meta.created_at).is_some_and(|created| created > cutoff)
}

async fn discard_stale_empty_sessions(
    service: &Service,
    current_id: &str,
    metas: &[SessionMeta],
    now_ms: u64,
) {
    for meta in metas {
        if !is_stale_empty_candidate(meta, current_id, now_ms) {
            continue;
        }
        let _ = service.discard_empty_session(&meta.id).await;
    }
}

async fn prepare_startup_sessions(service: &Service, app: &App) {
    let metas = service
        .list_sessions(Some(app.project_root.as_path()))
        .await;
    discard_stale_empty_sessions(service, &app.session_id, &metas, current_time_millis()).await;
}

async fn refresh_skills_for_tui(service: &Service, app: &mut App) {
    match service.list_skills(Some(&app.project_root), None).await {
        Ok(skills) => {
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
        Err(error) => {
            let message = format!("Could not refresh skills: {error}");
            app.push_runtime_warning(&message);
        }
    }
}

async fn discard_session_if_empty(service: &Service, app: &mut App, id: &str) {
    if !app.created_session_ids.contains(id) {
        return;
    }
    if service.discard_empty_session(id).await.unwrap_or(false) {
        app.created_session_ids.remove(id);
    }
}

async fn discard_created_sessions(service: &Service, app: &mut App) -> Vec<String> {
    let ids: Vec<String> = app.created_session_ids.iter().cloned().collect();
    let mut warnings = Vec::new();
    for id in ids {
        match service.discard_empty_session(&id).await {
            Ok(true) => {
                app.created_session_ids.remove(&id);
            }
            Ok(false) => {}
            Err(error) => warnings.push(format!("Could not discard empty session: {error}")),
        }
    }
    warnings
}

async fn dispose_tui_session(service: &Service, app: &mut App) -> bool {
    let current_id = app.session_id.clone();
    let tracked = app.created_session_ids.contains(&current_id);
    let cleanup_warnings = discard_created_sessions(service, app).await;
    let current_discarded = tracked && !app.created_session_ids.contains(&current_id);
    service.release_session_lease(&current_id).await;
    service.dispose().await;
    for warning in cleanup_warnings {
        eprintln!("Warning: {warning}");
    }
    current_discarded
}

async fn create_and_switch_session(
    service: &Service,
    session: &mut Session,
    app: &mut App,
) -> Result<(), String> {
    if app.running || app.review_running {
        return Err("Wait for the current turn to finish".to_owned());
    }
    let previous_id = app.session_id.clone();
    let created = service
        .create_session(
            &app.project_root,
            CreateSessionOptions {
                mode: Some(Mode::Creator),
                ..Default::default()
            },
        )
        .await
        .map_err(|error| error.to_string())?;
    service
        .acquire_session_lease(&created, false)
        .await
        .map_err(|error| error.to_string())?;
    service.release_session_lease(&previous_id).await;
    discard_session_if_empty(service, app, &previous_id).await;
    let new_id = created.meta().id.clone();
    *session = created;
    app.session_id = new_id.clone();
    app.created_session_ids.insert(new_id);
    app.meta = session.meta().clone();
    app.project_root = PathBuf::from(&session.meta().project_root);
    app.turns.clear();
    app.has_input = false;
    app.current_todo = None;
    app.latest_plan = None;
    app.latest_spec = None;
    app.pending_plan = None;
    app.pending_spec = None;
    app.review_completed = false;
    app.spec_active = None;
    app.plan_mode = false;
    app.info.plan_mode = false;
    app.info.spec = None;
    app.approval_mode = ApprovalMode::Ask;
    app.info.approval = Some(ApprovalMode::Ask);
    service.set_session_approval(session, ApprovalMode::Ask);
    app.queued.clear();
    app.background_tasks.clear();
    app.send_queued_after_abort = false;
    app.page = None;
    app.page_scroll = 0;
    app.scroll_top = 0;
    app.follow = true;
    reset_conversation_attachments(app);
    app.status.clear();
    refresh_session_selection(service, app, session).await;
    refresh_metrics(service, session, app).await;
    Ok(())
}

async fn run_plugin_command(
    service: &Service,
    session: &mut Session,
    app: &mut App,
    name: &str,
    args: &str,
) -> Result<PluginOutcome, String> {
    match name {
        "new" => {
            create_and_switch_session(service, session, app).await?;
            Ok(PluginOutcome::Switched)
        }
        "diff" => {
            let Some(seq) = crate::app::plugin::parse_diff_seq(args) else {
                return Ok(PluginOutcome::Lines(vec![
                    crate::app::plugin::DIFF_USAGE.to_owned(),
                ]));
            };
            if seq < 0 {
                return Err(format!("No file change event at seq {seq}"));
            }
            let change = service
                .read_file_change(session, seq as u64)
                .await
                .map_err(|error| error.to_string())?;
            Ok(PluginOutcome::Lines(crate::app::plugin::unified_preview(
                &change.path,
                change.before.as_deref(),
                change.after.as_deref(),
            )))
        }
        _ => Err(format!("Unknown command: /{name}")),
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
        Action::PluginCommand { name, args } => {
            app.start_turn_without_history(format!("/{name}"));
            app.status
                .set(crate::app::copy::command_running(&name), None);
            match run_plugin_command(service, session, app, &name, &args).await {
                Ok(PluginOutcome::Lines(lines)) => {
                    if let Some(turn) = app.active_turn_mut() {
                        for line in lines {
                            turn.response.push(TranscriptLine::Plain(line));
                        }
                        turn.outcome = crate::app::transcript::TurnOutcome::Done;
                    }
                    app.status.clear();
                    crate::app::notify::notify(app, &crate::app::notify::command_finished(&name));
                }
                Ok(PluginOutcome::Switched) => {
                    resubscribe = true;
                    crate::app::notify::notify(app, &crate::app::notify::command_finished(&name));
                }
                Err(error) => {
                    if let Some(turn) = app.active_turn_mut() {
                        turn.response.push(TranscriptLine::Note {
                            text: format!("Error: {error}"),
                            kind: crate::app::transcript::NoteKind::Error,
                        });
                        turn.outcome = crate::app::transcript::TurnOutcome::Error;
                    }
                    app.status.clear();
                    app.toast.error(crate::app::copy::ERROR);
                    crate::app::notify::notify(app, &crate::app::notify::command_failed(&name));
                }
            }
        }
        Action::Submit { prompt, images, .. } => {
            app.input.record_history(&prompt);
            app.pending_prompt = Some(prompt);
            app.pending_turn_images = images
                .into_iter()
                .map(|item| (*item.image).clone())
                .collect();
        }
        Action::DrainQueue => {
            let _ = app.start_next_queued();
        }
        Action::ReadClipboard => {
            if let Some(action) = attach_clipboard(app, service).await {
                run_menu_action(service, session, app, action).await;
            }
        }
        Action::AttachImage { source, at } => attach_image(app, service, &source, at).await,
        Action::ResolveApproval(decision) => resolve_approval(shared, decision),
        Action::ResolveQuestion(outcome) => {
            let state = app.pending_question.take();
            resolve_question(shared, state.as_ref(), outcome);
        }
        Action::RefreshModels => refresh_models(service, app, session).await,
        Action::OpenEffortMenu => open_effort_menu(app).await,
        Action::RefreshSessions => refresh_sessions(service, app).await,
        Action::RefreshFiles => {
            app.workspace_files = crate::app::menus::collect_workspace_files(&app.project_root);
        }
        Action::SelectModel { provider, model } => {
            match service.select_model(session, &provider, &model).await {
                Ok(()) => {
                    let catalog = service
                        .list_models(Some(app.project_root.as_path()))
                        .await
                        .ok();
                    let choice = SelectedModel {
                        provider: provider.clone(),
                        model: model.clone(),
                    };
                    apply_model_choice(app, catalog.as_ref(), Some(&choice));
                    app.toast
                        .notice(crate::app::copy::model_switched(&app.model_label));
                    if let Err(error) = service.set_default_model(&provider, &model).await {
                        app.toast
                            .error(format!("Could not save the model default: {error}"));
                    }
                }
                Err(error) => {
                    app.command_note(
                        "/model",
                        format!("Error: model switch failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    );
                    app.toast.error("Error: model switch failed");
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
                                let choice = SelectedModel {
                                    provider: provider.clone(),
                                    model: model.clone(),
                                };
                                apply_model_choice(app, Some(&catalog), Some(&choice));
                                app.toast
                                    .notice(crate::app::copy::model_switched(&app.model_label));
                                if let Err(error) =
                                    service.set_default_model(&provider, &model).await
                                {
                                    app.toast.error(format!(
                                        "Could not save the model default: {error}"
                                    ));
                                }
                            }
                            Err(error) => {
                                app.command_note(
                                    "/model",
                                    format!("Error: model switch failed · {error}"),
                                    crate::app::transcript::NoteKind::Error,
                                );
                                app.toast.error("Error: model switch failed");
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
            let effort = parse_effort(&level);
            service.select_effort(session, effort);
            app.effort = level.clone();
            app.info.effort = level.clone();
            app.toast.notice(crate::app::copy::effort_set(&level));
            if let Err(error) = service.set_default_effort(effort).await {
                app.toast.error(format!(
                    "Could not save the reasoning effort default: {error}"
                ));
            }
        }
        Action::EffortCommand(target) => {
            let target = target.trim().to_owned();
            if target.is_empty() {
                open_effort_menu(app).await;
            } else if crate::app::copy::THINKING_LEVELS.contains(&target.as_str()) {
                let effort = parse_effort(&target);
                service.select_effort(session, effort);
                app.effort = target.clone();
                app.info.effort = target.clone();
                app.toast.notice(crate::app::copy::effort_set(&target));
                if let Err(error) = service.set_default_effort(effort).await {
                    app.toast.error(format!(
                        "Could not save the reasoning effort default: {error}"
                    ));
                }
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
        }
        Action::Pause => {
            if app.paused {
                let _ = service.resume_session(&app.session_id);
                app.paused = false;
                app.status.clear();
            } else {
                let _ = service.pause_session(&app.session_id);
                app.paused = true;
                if app.running {
                    app.status
                        .set_turn_tone(crate::app::copy::PAUSED, Some(StatusTone::Notice));
                } else {
                    app.status
                        .set(crate::app::copy::PAUSED, Some(StatusTone::Notice));
                }
            }
        }
        Action::Abort | Action::AbortAndSend => {
            resolve_approval(shared, ApprovalDecision::Deny);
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
                app.toast.notice("Rolled back the previous step");
            }
            Err(error) => app.toast.error(format!("Error: {error}")),
        },
        Action::Compact => {
            app.pending_compact = true;
        }
        Action::Review(args) => {
            if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/review"));
            } else if app.review_running {
                app.toast.notice(crate::app::copy::REVIEW_ALREADY_RUNNING);
            } else {
                app.review_running = true;
                app.review_started_at = Some(std::time::Instant::now());
                app.status.set_turn(crate::app::copy::REVIEWING);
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
                    match service.review_session(&root, &args, options).await {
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
                app.status.set_turn_tone(
                    crate::app::copy::CANCELLING_REVIEW,
                    Some(StatusTone::Notice),
                );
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
                app.toast.notice("Restored checkpoint");
            }
            Err(error) => app.toast.error(format!("Error: {error}")),
        },
        Action::Export(target) => {
            if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/export"));
            } else if app.review_running {
                app.toast.notice(crate::app::copy::review_blocks("/export"));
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
                        app.toast.error("Export failed");
                    }
                }
            }
        }
        Action::PlanCommand(task) => {
            let task = task.trim().to_owned();
            if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/plan"));
            } else {
                let enabled = !task.is_empty() || !app.plan_mode;
                let switched = if app.plan_mode != enabled {
                    match service.set_session_plan(session, enabled) {
                        Ok(()) => {
                            app.plan_mode = enabled;
                            app.info.plan_mode = enabled;
                            true
                        }
                        Err(error) => {
                            app.toast.error(crate::app::copy::failure(
                                "plan mode switch",
                                &error.to_string(),
                            ));
                            false
                        }
                    }
                } else {
                    true
                };
                if switched {
                    if task.is_empty() {
                        app.status.clear();
                    } else {
                        app.pending_prompt = Some(task);
                    }
                }
            }
        }
        Action::SpecCommand(arg) => {
            let arg = arg.trim().to_owned();
            if arg.is_empty() {
                match app.spec_active.as_ref() {
                    Some(active) => app.toast.notice(crate::app::copy::spec_in_progress(
                        &active.slug,
                        active.stage.slug(),
                    )),
                    None => app.toast.notice(crate::app::copy::SPEC_USAGE),
                }
            } else if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/spec"));
            } else if arg == "leave" || arg == "off" {
                leave_spec_quietly(service, session, app);
            } else if let Some(rest) = arg.strip_prefix("resume") {
                let slug = rest.trim();
                if slug.is_empty() {
                    app.toast.notice(crate::app::copy::SPEC_USAGE);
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
                        Err(error) => app
                            .toast
                            .error(crate::app::copy::failure("spec", &error.to_string())),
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
                    Err(error) => app
                        .toast
                        .error(crate::app::copy::failure("spec", &error.to_string())),
                }
            }
        }
        Action::PlanToggle(enabled) => {
            if app.plan_mode != enabled {
                match service.set_session_plan(session, enabled) {
                    Ok(()) => {
                        app.plan_mode = enabled;
                        app.info.plan_mode = enabled;
                    }
                    Err(error) => app.toast.error(crate::app::copy::failure(
                        "plan mode switch",
                        &error.to_string(),
                    )),
                }
            }
            if app.plan_mode == enabled {
                app.status.clear();
            }
        }
        Action::PlanApprove => match service.approve_plan(session).await {
            Ok(result) => {
                app.plan_mode = false;
                app.info.plan_mode = false;
                let _ = result.path;
                app.queue_approval_prompt(result.prompt);
            }
            Err(error) => {
                app.toast.error(crate::app::copy::failure(
                    "plan mode switch",
                    &error.to_string(),
                ));
                let _ = app.start_next_queued();
            }
        },
        Action::PlanRevise(prefix) => {
            app.page = None;
            if !app.plan_mode {
                match service.set_session_plan(session, true) {
                    Ok(()) => {
                        app.plan_mode = true;
                        app.info.plan_mode = true;
                    }
                    Err(error) => app.toast.error(crate::app::copy::failure(
                        "plan mode switch",
                        &error.to_string(),
                    )),
                }
            }
            if app.plan_mode {
                app.prefill_input_if_empty(prefix);
                app.status.clear();
            }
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
            Err(error) => app
                .toast
                .error(crate::app::copy::failure("spec", &error.to_string())),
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
            Err(error) => app
                .toast
                .error(crate::app::copy::failure("spec", &error.to_string())),
        },
        Action::SpecLeave => leave_spec_quietly(service, session, app),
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
                app.queue_approval_prompt(prompt);
            }
            Err(error) => {
                app.toast.error(crate::app::copy::failure(
                    "spec approval",
                    &error.to_string(),
                ));
                let _ = app.start_next_queued();
            }
        },
        Action::SpecRevise(prefix) => {
            app.page = None;
            app.prefill_input_if_empty(prefix);
            app.status.clear();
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
                        app.toast.warning("Skills skipped · workspace not trusted");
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
                            refresh_skills_for_tui(service, app).await;
                            app.toast.notice(if remember {
                                "Workspace trusted"
                            } else {
                                "Workspace trusted for this session"
                            });
                        }
                        Err(error) => {
                            app.trust = None;
                            app.toast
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
                    app.toast.error(format!("Error: {error}"));
                    (Vec::new(), Vec::new())
                }
            };
            app.page = Some(PageState::Skills { user, project });
            app.page_scroll = 0;
        }
        Action::McpsPage => {
            let statuses = service.mcp_status(&app.project_root, None);
            crate::app::mcp::open_page(app, statuses);
        }
        Action::McpHealthCheck => {
            app.status.set(crate::app::copy::CHECKING_MCP, None);
            crate::app::mcp::set_page_status(
                app,
                Some(crate::app::copy::CHECKING_MCP.to_owned()),
                None,
            );
            let service = Arc::clone(service);
            let project_root = app.project_root.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                let result = service.health_check_mcp(&project_root, None).await;
                let _ = tx.send(RuntimeEvent::McpHealthCheckDone { result: Ok(result) });
            });
        }
        Action::McpReconnect(name) => {
            if !name.is_empty() {
                let message = crate::app::copy::reconnecting(&name);
                app.status.set(message.clone(), None);
                crate::app::mcp::set_page_status(app, Some(message), None);
                let service = Arc::clone(service);
                let project_root = app.project_root.clone();
                let tx = tx.clone();
                tokio::spawn(async move {
                    let result = service
                        .reconnect_mcp(&project_root, &name, None)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = tx.send(RuntimeEvent::McpReconnectDone { name, result });
                });
            }
        }
        Action::NewSession => {
            if app.review_running {
                app.toast
                    .notice(crate::app::copy::review_blocks("/session new"));
                return Ok(false);
            }
            if app.running {
                app.toast
                    .notice(crate::app::copy::wait_for_turn("/session new"));
                return Ok(false);
            }
            match create_and_switch_session(service, session, app).await {
                Ok(()) => {
                    app.toast.notice("New session");
                    resubscribe = true;
                }
                Err(error) => app.toast.error(format!("Error: {error}")),
            }
        }
        Action::DeleteSession => {
            if app.review_running {
                app.toast
                    .notice(crate::app::copy::review_blocks("/session delete"));
                return Ok(false);
            }
            if app.running {
                app.toast
                    .notice(crate::app::copy::wait_for_turn("/session delete"));
                return Ok(false);
            }
            let old_id = app.session_id.clone();
            match service.delete_session(&old_id).await {
                Ok(()) => {
                    service.release_session_lease(&old_id).await;
                    app.created_session_ids.remove(&old_id);
                    let metas = service
                        .list_sessions(Some(app.project_root.as_path()))
                        .await;
                    let mut note = "Session deleted".to_owned();
                    let mut target_created = false;
                    let target = match metas.last() {
                        Some(next_meta) => match service.open_session(&next_meta.id).await {
                            Ok(target) => Ok(target),
                            Err(_error) => {
                                note = "Session deleted · new session started".to_owned();
                                target_created = true;
                                create_tui_session(service, &app.project_root).await
                            }
                        },
                        None => {
                            target_created = true;
                            create_tui_session(service, &app.project_root).await
                        }
                    };
                    match target {
                        Ok(new_session) => {
                            if let Err(error) =
                                service.acquire_session_lease(&new_session, false).await
                            {
                                app.toast.error(format!("Error: {error}"));
                            } else {
                                let new_id = new_session.meta().id.clone();
                                if target_created {
                                    app.created_session_ids.insert(new_id.clone());
                                }
                                *session = new_session;
                                app.session_id = new_id;
                                app.meta = session.meta().clone();
                                app.project_root = PathBuf::from(&session.meta().project_root);
                                app.turns.clear();
                                app.has_input = false;
                                app.current_todo = None;
                                app.latest_plan = None;
                                app.latest_spec = None;
                                app.pending_plan = None;
                                app.pending_spec = None;
                                app.review_completed = false;
                                app.spec_active = None;
                                app.info.spec = None;
                                app.queued.clear();
                                app.background_tasks.clear();
                                app.send_queued_after_abort = false;
                                app.page = None;
                                app.page_scroll = 0;
                                app.scroll_top = 0;
                                app.follow = true;
                                reset_conversation_attachments(app);
                                app.toast.notice(note);
                                load_current_history(service, app, session).await;
                                refresh_metrics(service, session, app).await;
                                resubscribe = true;
                            }
                        }
                        Err(error) => app.toast.error(format!("Error: {error}")),
                    }
                }
                Err(error) => app.toast.error(format!("Error: {error}")),
            }
        }
        Action::SwitchSession(target) => {
            if app.review_running {
                app.toast
                    .notice(crate::app::copy::review_blocks("/session"));
            } else if app.running {
                app.toast
                    .notice(crate::app::copy::wait_for_turn("/session"));
            } else {
                match service.open_session(&target).await {
                    Ok(new_session) => {
                        if let Err(error) = service.acquire_session_lease(&new_session, false).await
                        {
                            app.toast.error(format!("Error: {error}"));
                        } else {
                            let old_id = app.session_id.clone();
                            service.release_session_lease(&old_id).await;
                            discard_session_if_empty(service, app, &old_id).await;
                            *session = new_session;
                            app.session_id = session.meta().id.clone();
                            app.meta = session.meta().clone();
                            app.project_root = PathBuf::from(&session.meta().project_root);
                            app.page = None;
                            app.page_scroll = 0;
                            app.scroll_top = 0;
                            app.follow = true;
                            app.current_todo = None;
                            app.latest_plan = None;
                            app.latest_spec = None;
                            app.pending_plan = None;
                            app.pending_spec = None;
                            app.review_completed = false;
                            app.spec_active = None;
                            app.info.spec = None;
                            app.queued.clear();
                            app.background_tasks.clear();
                            app.send_queued_after_abort = false;
                            reset_conversation_attachments(app);
                            app.status.clear();
                            load_current_history(service, app, session).await;
                            refresh_metrics(service, session, app).await;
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
                app.toast
                    .notice(crate::app::copy::review_blocks("/session fork"));
            } else if app.running {
                app.toast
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
                                app.created_session_ids.insert(forked.meta().id.clone());
                                app.session_id = forked.meta().id.clone();
                                app.meta = forked.meta().clone();
                                app.project_root = PathBuf::from(&forked.meta().project_root);
                                *session = forked;
                                app.page = None;
                                app.page_scroll = 0;
                                app.scroll_top = 0;
                                app.follow = true;
                                app.current_todo = None;
                                app.latest_plan = None;
                                app.latest_spec = None;
                                app.pending_plan = None;
                                app.pending_spec = None;
                                app.review_completed = false;
                                app.spec_active = None;
                                app.info.spec = None;
                                app.queued.clear();
                                app.background_tasks.clear();
                                app.send_queued_after_abort = false;
                                reset_conversation_attachments(app);
                                app.status.clear();
                                load_current_history(service, app, session).await;
                                refresh_metrics(service, session, app).await;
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
        Action::OpenLink(target) => match crate::app::link::open_link(&target) {
            Ok(()) => {}
            Err(error) => app.toast.error(format!("Couldn't open link: {error}")),
        },
        Action::OpenLatestPlan => {
            if let Some(plan) = app.latest_plan.clone() {
                app.page = Some(PageState::Plan(PlanReview { plan }));
                app.page_scroll = 0;
            }
        }
        Action::OpenLatestSpec => {
            if let Some(spec) = app.latest_spec.clone() {
                app.page = Some(PageState::Spec(SpecReview { spec }));
                app.page_scroll = 0;
            }
        }
    }
    let _ = tx;
    Ok(resubscribe)
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let invocation = match parse_tui_arguments(&args) {
        Ok(invocation) => invocation,
        Err(error) => {
            eprintln!("Error: {error}");
            return std::process::ExitCode::from(1);
        }
    };
    match invocation {
        TuiInvocation::Help => {
            print!("{HELP}");
            std::process::ExitCode::SUCCESS
        }
        TuiInvocation::Version => {
            println!("{VERSION}");
            std::process::ExitCode::SUCCESS
        }
        TuiInvocation::Run(selection) => match run(selection).await {
            Ok(session_id) => {
                if let Some(session_id) = session_id {
                    println!("Resume this session with:\n  moros --session {session_id}");
                }
                std::process::ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("Error: {error}");
                std::process::ExitCode::from(1)
            }
        },
    }
}

async fn create_tui_session(service: &Service, cwd: &Path) -> Result<Session, String> {
    service
        .create_session(
            cwd,
            CreateSessionOptions {
                mode: Some(Mode::Creator),
                ..Default::default()
            },
        )
        .await
        .map_err(|error| error.to_string())
}

/// 打开首选会话并获取独占租约；恢复失败或租约被占用时降级为新会话并累积启动告警。
async fn start_session_for_tui(
    service: &Service,
    cwd: &Path,
    preferred: Option<String>,
) -> Result<(Session, Vec<String>, bool), String> {
    let mut warnings = Vec::new();
    let mut created = false;
    let mut session = match preferred {
        Some(id) => match service.open_session(&id).await {
            Ok(session) => session,
            Err(error) => {
                warnings.push(format!(
                    "Could not open session {id} ({error}); started a new session instead."
                ));
                created = true;
                create_tui_session(service, cwd).await?
            }
        },
        None => {
            created = true;
            create_tui_session(service, cwd).await?
        }
    };
    if let Err(error) = service.acquire_session_lease(&session, false).await {
        warnings.push(format!(
            "Session {} is busy ({error}); started a new session instead.",
            session.meta().id
        ));
        created = true;
        session = create_tui_session(service, cwd).await?;
        service
            .acquire_session_lease(&session, false)
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok((session, warnings, created))
}

async fn run(selection: TuiSessionSelection) -> Result<Option<String>, String> {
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

    let warning_tx = tx.clone();
    let on_warning: moros_core::services::session::ServiceWarningCallback =
        Arc::new(move |message: &str| {
            if tui_warning_is_filtered(message) {
                return;
            }
            let _ = warning_tx.send(RuntimeEvent::ServiceWarning(message.to_owned()));
        });
    let service: Service = Arc::new(SessionService::with_options(
        SessionManager::new(home.join(".moros")),
        SessionServiceOptions {
            host_kind: Some("tui".to_owned()),
            home_dir: Some(home.clone()),
            request_approval: Some(request_approval),
            request_user_input: Some(request_user_input),
            on_warning: Some(on_warning),
            ..Default::default()
        },
    ));

    let preferred = match resolve_startup_selection(&service, &cwd, &selection).await {
        Ok(preferred) => preferred,
        Err(error) => {
            service.dispose().await;
            return Err(error);
        }
    };
    if let Err(error) = validate_terminal_environment(
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        std::env::var("TERM").ok().as_deref(),
    ) {
        service.dispose().await;
        return Err(error);
    }
    let (mut session, launch_warnings, created) =
        match start_session_for_tui(&service, &cwd, preferred).await {
            Ok(started) => started,
            Err(error) => {
                service.dispose().await;
                return Err(error);
            }
        };
    let initial_approval = service.get_selected_approval(&session);
    if initial_approval.is_none() {
        service.set_session_approval(&session, ApprovalMode::Ask);
    }
    let initial_approval = initial_approval.unwrap_or(ApprovalMode::Ask);

    let meta = session.meta().clone();
    let session_id = meta.id.clone();
    let project_root = PathBuf::from(&meta.project_root);
    let mut app = App::new(session_id.clone(), project_root, meta, home.join(".moros"));
    if created {
        app.created_session_ids.insert(session_id);
    }
    app.launch_warnings = launch_warnings;
    app.approval_mode = initial_approval;
    app.info.approval = Some(initial_approval);
    app.events_sender = Some(tx.clone());
    load_current_history(&service, &mut app, &session).await;
    app.workspace_files = crate::app::menus::collect_workspace_files(&app.project_root);

    // 工作区信任判断会读全局配置；失败不停机，先记下原因交给配置状态统一处理。
    let mut startup_error: Option<String> = None;
    match service.get_workspace_trust(&app.project_root, None).await {
        Ok(trust) => {
            if trust.required && trust.decision.is_none() {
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
        }
        Err(error) => startup_error = Some(error.to_string()),
    }
    refresh_catalog(&service, &session, &mut app).await;
    if let Some(reason) = startup_error {
        app.record_config_problem(reason);
    }
    prepare_startup_sessions(&service, &app).await;
    refresh_skills_for_tui(&service, &mut app).await;
    service.prepare_mcp(&app.project_root, None).await;
    refresh_metrics(&service, &session, &mut app).await;

    let _guard = match TerminalGuard::enter() {
        Ok(guard) => guard,
        Err(error) => {
            dispose_tui_session(&service, &mut app).await;
            return Err(error.to_string());
        }
    };
    let mut terminal = TuiTerminal::new();

    let mut event_subscription =
        service.subscribe_events(&session, make_event_listener(tx.clone()));
    let mcp_statuses = service.mcp_status(&app.project_root, None);
    crate::app::mcp::begin_mcp_startup(&mut app, &mcp_statuses);

    let loop_result: Result<(), String> = async {
        let mut dirty = true;
        #[cfg(windows)]
        let mut last_size = terminal.cols_rows();
        loop {
            if let Some(action) = app.pending_prompt.take() {
                let cancel = CancellationToken::new();
                app.cancel = Some(cancel.clone());
                let turn_images = std::mem::take(&mut app.pending_turn_images);
                let (deferred, aborted) = run_turn(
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
                        process_action(&service, &mut session, &mut app, &shared, &tx, action)
                            .await?;
                    if resubscribe {
                        event_subscription =
                            service.subscribe_events(&session, make_event_listener(tx.clone()));
                    }
                }
                drain_queue_after_turn(&mut app, aborted);
                dirty = true;
                continue;
            }
            if std::mem::take(&mut app.pending_compact) {
                let cancel = CancellationToken::new();
                app.cancel = Some(cancel.clone());
                let (deferred, aborted) = run_compact(
                    &service,
                    &mut session,
                    &mut app,
                    &shared,
                    &rx,
                    &mut terminal,
                    cancel,
                )
                .await?;
                for action in deferred {
                    let resubscribe =
                        process_action(&service, &mut session, &mut app, &shared, &tx, action)
                            .await?;
                    if resubscribe {
                        event_subscription =
                            service.subscribe_events(&session, make_event_listener(tx.clone()));
                    }
                }
                drain_queue_after_turn(&mut app, aborted);
                dirty = true;
                continue;
            }
            if app.exit_requested {
                break;
            }

            if drain_events(&mut app, &rx) {
                dirty = true;
            }
            if app.toast.expire() {
                dirty = true;
            }
            if let Some(tick_actions) = crate::app::dispatch::tick(&mut app) {
                dirty = true;
                for action in tick_actions {
                    if matches!(action, Action::Quit) {
                        app.exit_requested = true;
                        break;
                    }
                    let resubscribe =
                        process_action(&service, &mut session, &mut app, &shared, &tx, action)
                            .await?;
                    if resubscribe {
                        event_subscription =
                            service.subscribe_events(&session, make_event_listener(tx.clone()));
                    }
                }
            }
            if app.pending_copy_text.is_some()
                && let Some(copy_text) = app.pending_copy_text.take()
            {
                begin_copy(&mut app, copy_text);
                dirty = true;
            }

            if matches!(
                app.page.as_ref().map(PageState::kind),
                Some(crate::app::state::PageKind::Mcps)
            ) {
                let statuses = service.mcp_status(&app.project_root, None);
                if crate::app::mcp::refresh_servers(&mut app, statuses) {
                    dirty = true;
                }
            }
            let mcp_startup_due = app
                .mcp_startup
                .as_ref()
                .is_some_and(|startup| startup.last_poll.elapsed() >= Duration::from_millis(100));
            if mcp_startup_due {
                let statuses = service.mcp_status(&app.project_root, None);
                if crate::app::mcp::tick_mcp_startup(&mut app, &statuses) {
                    dirty = true;
                }
            }
            if advance_animation_if_due(&mut app, &mut terminal.last_spin) {
                dirty = true;
            }
            if app.exit_requested {
                break;
            }

            if dirty {
                draw(&mut terminal, &mut app).map_err(|error| error.to_string())?;
                dirty = false;
            }

            let needs_tick = app.review_running
                || app.running
                || app.mcp_startup.is_some()
                || !app.background_tasks.is_empty()
                || app.toast.has_transient()
                || app.banner.has_active()
                || app.exit_armed_until.is_some()
                || app.delete_armed_until.is_some()
                || app.input.esc_clear_armed
                || app.drag_scroll.is_some()
                || app.dragging_scrollbar
                || app.pending_link_open.is_some();
            let timeout = if needs_tick { 33 } else { 200 };
            let actions = {
                #[cfg(windows)]
                {
                    match crate::term::win_input::poll_chunk(
                        Duration::from_millis(timeout),
                        &mut last_size,
                    ) {
                        crate::term::win_input::VtPoll::Bytes(text) => {
                            crate::app::dispatch::handle_raw_chunk(&mut app, &text)
                        }
                        crate::term::win_input::VtPoll::Resized => {
                            dirty = true;
                            continue;
                        }
                        crate::term::win_input::VtPoll::TimedOut => continue,
                    }
                }
                #[cfg(not(windows))]
                {
                    if !event::poll(Duration::from_millis(timeout))
                        .map_err(|error| error.to_string())?
                    {
                        continue;
                    }
                    let mut batch = Vec::new();
                    batch.push(event::read().map_err(|error| error.to_string())?);
                    while event::poll(Duration::ZERO).map_err(|error| error.to_string())? {
                        batch.push(event::read().map_err(|error| error.to_string())?);
                    }
                    crate::app::dispatch::handle_crossterm_events(&mut app, &batch)
                }
            };
            dirty = true;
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
            if let Some(copy_text) = app.pending_copy_text.take() {
                begin_copy(&mut app, copy_text);
                dirty = true;
            }
        }
        Ok(())
    }
    .await;
    drop(event_subscription);
    drop(_guard);
    let current_discarded = dispose_tui_session(&service, &mut app).await;
    loop_result?;
    if current_discarded {
        Ok(None)
    } else {
        Ok(Some(app.session_id.clone()))
    }
}

#[cfg(test)]
mod tests {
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
        let events: Vec<moros_core::events::EventRecord> = serde_json::from_value(
            serde_json::json!([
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
            ]),
        )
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
        let model = |id: &str, input: Vec<ModelInputType>| {
            moros_core::services::session::ModelCatalogModel {
                id: id.to_owned(),
                name: None,
                max_tokens: 4096,
                context_window: None,
                reasoning: false,
                reasoning_efforts: None,
                input,
                capabilities: None,
            }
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
            if let Some(answer) =
                crate::app::view_bridge::approval_action_at_column(100, &prompt, col)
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
}

#[cfg(test)]
mod startup_catalog_tests {
    use super::*;

    fn temp_service(tag: &str) -> (Service, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "moros-tui-startup-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let home = root.join("home");
        let cwd = root.join("project");
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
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
        (service, home, cwd)
    }

    async fn new_app_for(service: &Service, cwd: &Path, home: &Path) -> (Session, App) {
        let session = service
            .create_session(
                cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let meta = session.meta().clone();
        let app = App::new(
            meta.id.clone(),
            PathBuf::from(&meta.project_root),
            meta,
            home.join(".moros"),
        );
        (session, app)
    }

    #[tokio::test]
    async fn refresh_catalog_marks_empty_providers_unavailable_and_collects_skipped_warnings() {
        let (service, home, cwd) = temp_service("empty");
        std::fs::write(
            home.join(".moros").join("providers.json"),
            r#"{"providers":{"bad":{"api":"nope"}}}"#,
        )
        .unwrap();
        std::fs::write(home.join(".moros").join("config.toml"), "").unwrap();
        let (session, mut app) = new_app_for(&service, &cwd, &home).await;

        refresh_catalog(&service, &session, &mut app).await;

        assert!(!app.config_ready);
        assert_eq!(
            app.configuration_reason(),
            crate::app::copy::NO_PROVIDER_CONFIGURED
        );
        assert_eq!(app.launch_warnings.len(), 1);
        assert!(
            app.launch_warnings[0].starts_with("Skipped invalid config entry at providers.bad: ")
        );
    }

    #[tokio::test]
    async fn refresh_catalog_loads_model_effort_notify_and_provider_readiness() {
        let (service, home, cwd) = temp_service("ready");
        std::fs::write(
            home.join(".moros").join("providers.json"),
            r#"{"providers":{"local":{"api":"chat-completions","baseUrl":"http://localhost:11434/v1","apiKey":"","models":[{"id":"qwen2.5","name":"Qwen 2.5","maxTokens":8192,"contextWindow":128000,"reasoning":false,"input":["text"]}]}}}"#,
        )
        .unwrap();
        std::fs::write(
            home.join(".moros").join("config.toml"),
            "provider = \"local\"\nmodel = \"qwen2.5\"\nreasoning_effort = \"xhigh\"\n\n[ui]\nnotify = \"bell\"\n",
        )
        .unwrap();
        let (session, mut app) = new_app_for(&service, &cwd, &home).await;

        refresh_catalog(&service, &session, &mut app).await;

        assert!(app.config_ready);
        assert_eq!(app.configuration_error, None);
        assert_eq!(app.model_label, "local/qwen2.5");
        assert_eq!(app.info.model, "Qwen 2.5");
        assert_eq!(app.info.context_window, Some(128_000));
        assert!(!app.model_accepts_images);
        assert_eq!(app.effort, "xhigh");
        assert_eq!(app.info.effort, "xhigh");
        assert_eq!(app.notify_mode, moros_core::config::UiNotify::Bell);
    }

    #[tokio::test]
    async fn start_session_falls_back_to_new_session_when_preferred_session_missing() {
        let (service, _home, cwd) = temp_service("recovery");
        let (session, warnings, created) =
            start_session_for_tui(&service, &cwd, Some("missing-session".to_owned()))
                .await
                .unwrap();
        assert!(created);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Could not open session missing-session ("));
        assert!(warnings[0].ends_with("); started a new session instead."));
        assert_eq!(Path::new(&session.meta().project_root), cwd.as_path());
        assert!(service.has_session_lease(&session.meta().id));

        let id = session.meta().id.clone();
        service.release_session_lease(&id).await;
        let (reopened, warnings, created) = start_session_for_tui(&service, &cwd, Some(id.clone()))
            .await
            .unwrap();
        assert!(!created);
        assert!(warnings.is_empty());
        assert_eq!(reopened.meta().id, id);
    }

    #[test]
    fn effort_round_trips_xhigh() {
        assert_eq!(effort_label(ReasoningEffort::Xhigh), "xhigh");
        assert_eq!(parse_effort("xhigh"), ReasoningEffort::Xhigh);
        assert_eq!(effort_label(parse_effort("xhigh")), "xhigh");
    }

    #[test]
    fn parse_iso8601_millis_matches_known_utc_and_rejects_invalid() {
        assert_eq!(parse_iso8601_millis("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            parse_iso8601_millis("2023-11-14T22:13:20.123Z"),
            Some(1_700_000_000_123)
        );
        assert_eq!(
            parse_iso8601_millis("2026-01-01T00:00:00Z"),
            Some(1_767_225_600_000)
        );
        assert_eq!(parse_iso8601_millis("not-a-date"), None);
        assert_eq!(parse_iso8601_millis("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_iso8601_millis("2026-02-29T00:00:00Z"), None);
    }

    #[test]
    fn stale_empty_candidate_skips_current_and_recent_but_accepts_old_or_invalid() {
        let meta = base_meta("s", "2026-01-01T00:00:00Z");
        let other = base_meta("other", "2026-01-01T00:00:00Z");
        let created = 1_767_225_600_000u64;
        assert!(!is_stale_empty_candidate(&meta, "s", created + 60_000));
        assert!(!is_stale_empty_candidate(&other, "s", created + 5 * 60_000));
        assert!(is_stale_empty_candidate(
            &other,
            "s",
            created + 10 * 60_000 + 1
        ));
        let invalid = base_meta("invalid", "not-a-timestamp");
        assert!(is_stale_empty_candidate(&invalid, "s", created));
    }

    fn base_meta(id: &str, created_at: &str) -> SessionMeta {
        SessionMeta {
            id: id.to_owned(),
            title: String::new(),
            project_root: ".".to_owned(),
            workspace_root: None,
            roots: None,
            created_at: created_at.to_owned(),
            updated_at: created_at.to_owned(),
            mode: Mode::Creator,
            archived: false,
            forked_from: None,
        }
    }

    #[tokio::test]
    async fn discard_stale_empty_sessions_skips_recent_and_current_then_removes_old() {
        let (service, _home, cwd) = temp_service("stale-cleanup");
        let (current, _app) = new_app_for(&service, &cwd, &_home).await;
        let candidate = service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let candidate_id = candidate.meta().id.clone();
        let metas = service.list_sessions(Some(&cwd)).await;
        let created = parse_iso8601_millis(&candidate.meta().created_at).unwrap();

        discard_stale_empty_sessions(&service, &current.meta().id, &metas, created + 5 * 60_000)
            .await;
        assert!(service.open_session(&candidate_id).await.is_ok());

        discard_stale_empty_sessions(&service, &current.meta().id, &metas, created + 11 * 60_000)
            .await;
        assert!(service.open_session(&candidate_id).await.is_err());
        assert!(service.open_session(&current.meta().id).await.is_ok());
        service.dispose().await;
        let _ = std::fs::remove_dir_all(_home.join(".."));
    }

    #[tokio::test]
    async fn refresh_skills_failure_keeps_cache_and_records_runtime_warning() {
        let (service, home, cwd) = temp_service("skills-warning");
        let (_, mut app) = new_app_for(&service, &cwd, &home).await;
        app.skills = vec![SkillItem {
            name: "existing".to_owned(),
            description: "cached skill".to_owned(),
            scope: "user".to_owned(),
        }];
        std::fs::write(home.join(".moros").join("config.toml"), "broken = [").unwrap();

        refresh_skills_for_tui(&service, &mut app).await;

        assert_eq!(app.skills.len(), 1);
        assert_eq!(app.skills[0].name, "existing");
        let warning = app.runtime_warnings.last().unwrap();
        assert!(warning.starts_with("Warning: Could not refresh skills: "));
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Warning)
        );
        assert!(app.toast.has_transient());
        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn discard_session_if_empty_only_removes_tracked_created_sessions() {
        let (service, home, cwd) = temp_service("discard-if-empty");
        let (_, mut app) = new_app_for(&service, &cwd, &home).await;
        let untracked = service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let untracked_id = untracked.meta().id.clone();
        discard_session_if_empty(&service, &mut app, &untracked_id).await;
        assert!(service.open_session(&untracked_id).await.is_ok());

        let tracked = service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let tracked_id = tracked.meta().id.clone();
        app.created_session_ids.insert(tracked_id.clone());
        discard_session_if_empty(&service, &mut app, &tracked_id).await;
        assert!(service.open_session(&tracked_id).await.is_err());
        assert!(!app.created_session_ids.contains(&tracked_id));
        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn discard_created_sessions_removes_empty_keeps_active_and_warns_on_error() {
        let (service, home, cwd) = temp_service("discard-created");
        let (current, mut app) = new_app_for(&service, &cwd, &home).await;
        let current_id = current.meta().id.clone();
        let mut kept = service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let kept_id = kept.meta().id.clone();
        service.rename_session(&mut kept, "kept").await.unwrap();
        app.created_session_ids.insert(current_id.clone());
        app.created_session_ids.insert(kept_id.clone());
        app.created_session_ids.insert("missing-session".to_owned());

        let warnings = discard_created_sessions(&service, &mut app).await;

        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Could not discard empty session: "));
        assert!(!app.created_session_ids.contains(&current_id));
        assert!(app.created_session_ids.contains(&kept_id));
        assert!(app.created_session_ids.contains("missing-session"));
        assert!(service.open_session(&current_id).await.is_err());
        assert!(service.open_session(&kept_id).await.is_ok());
        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn delete_session_switches_to_latest_other_and_drops_created_marker() {
        let (service, home, cwd) = temp_service("delete-switch");
        let (old, mut app) = new_app_for(&service, &cwd, &home).await;
        service.acquire_session_lease(&old, false).await.unwrap();
        let old_id = old.meta().id.clone();
        let target = service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let target_id = target.meta().id.clone();
        let mut session = old;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        app.created_session_ids.insert(old_id.clone());

        let resubscribe = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::DeleteSession,
        )
        .await
        .unwrap();

        assert!(resubscribe);
        assert_eq!(app.session_id, target_id);
        assert!(service.open_session(&old_id).await.is_err());
        assert!(!app.created_session_ids.contains(&old_id));
        assert!(!app.created_session_ids.contains(&target_id));
        assert_eq!(app.toast.active_text(), Some("Session deleted"));
        service.release_session_lease(&app.session_id).await;
        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn switch_session_discards_only_tracked_empty_old_session() {
        let (service, home, cwd) = temp_service("switch-cleanup");
        let (old, mut app) = new_app_for(&service, &cwd, &home).await;
        service.acquire_session_lease(&old, false).await.unwrap();
        let old_id = old.meta().id.clone();
        let target = service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let target_id = target.meta().id.clone();
        let mut session = old;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();

        app.created_session_ids.insert(old_id.clone());
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SwitchSession(target_id.clone()),
        )
        .await
        .unwrap();
        assert_eq!(app.session_id, target_id);
        assert!(service.open_session(&old_id).await.is_err());
        assert!(!app.created_session_ids.contains(&old_id));

        let untouched = service
            .create_session(
                &cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let untouched_id = untouched.meta().id.clone();
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SwitchSession(untouched_id.clone()),
        )
        .await
        .unwrap();
        assert!(service.open_session(&target_id).await.is_ok());
        assert_eq!(app.session_id, untouched_id);
        service.release_session_lease(&app.session_id).await;
        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    fn write_ready_catalog(home: &Path, models: &str, effort: &str) {
        std::fs::write(
            home.join(".moros").join("providers.json"),
            format!(r#"{{"providers":{{"local":{{"api":"chat-completions","baseUrl":"http://localhost:11434/v1","apiKey":"","models":{models}}}}}}}"#),
        )
        .unwrap();
        std::fs::write(
            home.join(".moros").join("config.toml"),
            format!("provider = \"local\"\nmodel = \"qwen2.5\"\nreasoning_effort = \"{effort}\"\n"),
        )
        .unwrap();
    }

    fn llm_response(input: u64, cache_read: u64) -> moros_core::events::Event {
        moros_core::events::Event::LlmResponse {
            payload: moros_core::events::LlmResponsePayload {
                text: String::new(),
                reasoning: None,
                tool_calls: Vec::new(),
                consumed_task_ids: None,
                usage: moros_core::events::Usage {
                    input_tokens: input,
                    output_tokens: 10,
                    cache_read_tokens: Some(cache_read),
                    cache_write_tokens: None,
                },
                stop_reason: "stop".to_owned(),
            },
        }
    }

    #[tokio::test]
    async fn refresh_metrics_reads_aggregated_usage_and_preserves_context_window() {
        let (service, home, cwd) = temp_service("metrics");
        write_ready_catalog(
            &home,
            r#"[{"id":"qwen2.5","name":"Qwen 2.5","maxTokens":8192,"contextWindow":128000,"reasoning":false,"input":["text"]}]"#,
            "medium",
        );
        let (session, mut app) = new_app_for(&service, &cwd, &home).await;
        refresh_catalog(&service, &session, &mut app).await;
        session
            .events()
            .append(moros_core::session::NewEvent::new(llm_response(1000, 500)))
            .await
            .unwrap();
        session
            .events()
            .append(moros_core::session::NewEvent::new(llm_response(2000, 1500)))
            .await
            .unwrap();

        refresh_metrics(&service, &session, &mut app).await;

        assert_eq!(app.info.context_used, 2000);
        assert!((app.info.cache_hit_rate - 2000.0 / 3000.0).abs() < 1e-9);
        assert_eq!(app.info.context_window, Some(128_000));
        assert_eq!(app.info.model, "Qwen 2.5");
        assert!(app.runtime_warnings.is_empty());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn model_and_effort_selection_update_footer_and_global_defaults() {
        let (service, home, cwd) = temp_service("model-defaults");
        write_ready_catalog(
            &home,
            r#"[{"id":"qwen2.5","name":"Alpha","maxTokens":8192,"contextWindow":8000,"reasoning":false,"input":["text"]},{"id":"beta","name":"Beta","maxTokens":8192,"contextWindow":32000,"reasoning":true,"input":["text","image"]}]"#,
            "high",
        );
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        service
            .acquire_session_lease(&session, false)
            .await
            .unwrap();
        refresh_catalog(&service, &session, &mut app).await;
        assert_eq!(app.info.model, "Alpha");
        assert_eq!(app.info.context_window, Some(8000));

        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SelectModel {
                provider: "local".to_owned(),
                model: "beta".to_owned(),
            },
        )
        .await
        .unwrap();
        assert_eq!(app.model_label, "local/beta");
        assert_eq!(app.info.model, "Beta");
        assert_eq!(app.info.context_window, Some(32_000));
        assert!(app.model_accepts_images);
        assert_eq!(
            app.toast.active_text(),
            Some(crate::app::copy::model_switched("local/beta").as_str())
        );
        let summary = service
            .get_config_summary(Some(cwd.as_path()))
            .await
            .unwrap();
        assert_eq!(summary.provider.as_deref(), Some("local"));
        assert_eq!(summary.model.as_deref(), Some("beta"));

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SelectEffort("low".to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(app.effort, "low");
        assert_eq!(app.info.effort, "low");
        assert_eq!(
            app.toast.active_text(),
            Some(crate::app::copy::effort_set("low").as_str())
        );
        let summary = service
            .get_config_summary(Some(cwd.as_path()))
            .await
            .unwrap();
        assert_eq!(summary.reasoning_effort, ReasoningEffort::Low);

        session
            .events()
            .append(moros_core::session::NewEvent::new(llm_response(1000, 500)))
            .await
            .unwrap();
        refresh_metrics(&service, &session, &mut app).await;
        assert_eq!(app.info.context_used, 1000);
        assert_eq!(app.info.cache_hit_rate, 0.5);

        create_and_switch_session(&service, &mut session, &mut app)
            .await
            .unwrap();
        assert_eq!(app.info.model, "Beta");
        assert_eq!(app.info.context_window, Some(32_000));
        assert_eq!(app.effort, "low");
        assert_eq!(app.info.context_used, 0);
        assert_eq!(app.info.cache_hit_rate, 0.0);

        service.release_session_lease(&app.session_id).await;
        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    fn tui_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn parse_tui_arguments_handles_session_options_help_version_and_errors() {
        let parse = |items: &[&str]| parse_tui_arguments(&tui_args(items));
        const COMBINED: &str = "Options --session/--resume/--last cannot be combined or repeated";
        const EXEC_ONLY: &str = "Options --format/--approval can only be used with exec";

        assert_eq!(
            parse(&[]).unwrap(),
            TuiInvocation::Run(TuiSessionSelection::New)
        );
        assert_eq!(
            parse(&["--last"]).unwrap(),
            TuiInvocation::Run(TuiSessionSelection::Last)
        );
        assert_eq!(
            parse(&["--session", "abc"]).unwrap(),
            TuiInvocation::Run(TuiSessionSelection::Session("abc".to_owned()))
        );
        assert_eq!(
            parse(&["--resume", "abc"]).unwrap(),
            TuiInvocation::Run(TuiSessionSelection::Session("abc".to_owned()))
        );
        assert_eq!(
            parse(&["--resume"]).unwrap(),
            TuiInvocation::Run(TuiSessionSelection::Last)
        );
        assert_eq!(
            parse(&["--session", "-x"]).unwrap(),
            TuiInvocation::Run(TuiSessionSelection::Session("-x".to_owned()))
        );

        assert_eq!(parse(&["--help"]).unwrap(), TuiInvocation::Help);
        assert_eq!(parse(&["-h"]).unwrap(), TuiInvocation::Help);
        assert_eq!(parse(&["--version"]).unwrap(), TuiInvocation::Version);
        assert_eq!(parse(&["-v"]).unwrap(), TuiInvocation::Version);
        assert_eq!(
            parse(&["unexpected", "--version"]).unwrap(),
            TuiInvocation::Version
        );
        assert_eq!(
            parse(&["--version", "--help"]).unwrap(),
            TuiInvocation::Help
        );
        assert_eq!(
            parse(&["--session", "abc", "--help"]).unwrap(),
            TuiInvocation::Help
        );

        for args in [
            vec!["--session"],
            vec!["--session", "--last"],
            vec!["--session", ""],
            vec!["--session", "--resume"],
        ] {
            assert_eq!(
                parse(&args).unwrap_err(),
                "Missing value for --session",
                "{args:?}"
            );
        }
        for args in [
            vec!["--session", "a", "--session", "b"],
            vec!["--last", "--last"],
            vec!["--resume", "--last"],
            vec!["--resume", "--session", "a"],
            vec!["--session", "a", "--resume"],
            vec!["--resume", "a", "--resume"],
        ] {
            assert_eq!(parse(&args).unwrap_err(), COMBINED, "{args:?}");
        }
        assert_eq!(
            parse(&["--resume", "--session"]).unwrap_err(),
            "Missing value for --session"
        );
        for args in [vec!["--format", "json"], vec!["--approval", "auto"]] {
            assert_eq!(parse(&args).unwrap_err(), EXEC_ONLY, "{args:?}");
        }
        assert_eq!(parse(&["--"]).unwrap_err(), "-- can only be used with exec");
        assert_eq!(
            parse(&["--unknown"]).unwrap_err(),
            "Unknown option: --unknown"
        );
        assert_eq!(
            parse(&["prompt"]).unwrap_err(),
            "Unexpected argument: prompt"
        );
    }

    #[test]
    fn terminal_environment_and_warning_filter_match_terminal_contract() {
        const TTY_ERROR: &str = "Moros Harness TUI requires an interactive terminal (TTY).";
        const DUMB_ERROR: &str = "Moros Harness TUI does not support TERM=dumb.";

        assert_eq!(
            validate_terminal_environment(false, true, Some("xterm")).unwrap_err(),
            TTY_ERROR
        );
        assert_eq!(
            validate_terminal_environment(true, false, None).unwrap_err(),
            TTY_ERROR
        );
        assert_eq!(
            validate_terminal_environment(false, false, Some("dumb")).unwrap_err(),
            TTY_ERROR
        );
        assert_eq!(
            validate_terminal_environment(true, true, Some("dumb")).unwrap_err(),
            DUMB_ERROR
        );
        assert!(validate_terminal_environment(true, true, Some("xterm-256color")).is_ok());
        assert!(validate_terminal_environment(true, true, None).is_ok());

        assert!(tui_warning_is_filtered(
            "Session title generation failed: boom"
        ));
        assert!(tui_warning_is_filtered(
            "Skipped empty instruction file /tmp/AGENTS.md"
        ));
        assert!(tui_warning_is_filtered("Session title generation"));
        assert!(!tui_warning_is_filtered(
            "skipped empty instruction file /tmp/AGENTS.md"
        ));
        assert!(!tui_warning_is_filtered(
            "Could not refresh session metrics"
        ));
    }

    #[tokio::test]
    async fn startup_selection_defaults_to_new_and_resumes_explicit_or_latest() {
        let (service, home, cwd) = temp_service("startup-selection");
        assert_eq!(
            resolve_startup_selection(&service, &cwd, &TuiSessionSelection::Last)
                .await
                .unwrap_err(),
            "No session to resume in this project"
        );
        let (existing, _) = new_app_for(&service, &cwd, &home).await;
        let existing_id = existing.meta().id.clone();

        assert_eq!(
            resolve_startup_selection(&service, &cwd, &TuiSessionSelection::New)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            resolve_startup_selection(
                &service,
                &cwd,
                &TuiSessionSelection::Session("custom-id".to_owned())
            )
            .await
            .unwrap(),
            Some("custom-id".to_owned())
        );

        let latest = service.latest_session_id(&cwd).await;
        assert_eq!(latest.as_deref(), Some(existing_id.as_str()));
        let resolved_last = resolve_startup_selection(&service, &cwd, &TuiSessionSelection::Last)
            .await
            .unwrap();
        assert_eq!(resolved_last, latest);
        let (reopened, warnings, created) = start_session_for_tui(&service, &cwd, resolved_last)
            .await
            .unwrap();
        assert!(!created);
        assert!(warnings.is_empty());
        assert_eq!(reopened.meta().id, existing_id);
        service.release_session_lease(&existing_id).await;

        let (fresh, warnings, created) = start_session_for_tui(&service, &cwd, None).await.unwrap();
        assert!(created);
        assert!(warnings.is_empty());
        assert_ne!(fresh.meta().id, existing_id);
        service.release_session_lease(&fresh.meta().id).await;

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn dispose_tui_session_reports_whether_current_session_was_discarded() {
        let (service, home, cwd) = temp_service("dispose-tracked");
        let (session, mut app) = new_app_for(&service, &cwd, &home).await;
        let id = session.meta().id.clone();
        app.created_session_ids.insert(id.clone());
        assert!(dispose_tui_session(&service, &mut app).await);
        assert!(!app.created_session_ids.contains(&id));
        let _ = std::fs::remove_dir_all(home.join(".."));

        let (service, home, cwd) = temp_service("dispose-resumed");
        let (session, mut app) = new_app_for(&service, &cwd, &home).await;
        let id = session.meta().id.clone();
        assert!(!dispose_tui_session(&service, &mut app).await);
        assert!(!app.created_session_ids.contains(&id));
        let _ = std::fs::remove_dir_all(home.join(".."));

        let (service, home, cwd) = temp_service("dispose-nonempty");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let id = session.meta().id.clone();
        service.rename_session(&mut session, "kept").await.unwrap();
        app.created_session_ids.insert(id.clone());
        assert!(!dispose_tui_session(&service, &mut app).await);
        assert!(app.created_session_ids.contains(&id));
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn plan_revise_enables_plan_mode_prefills_empty_draft_and_clears_status() {
        let (service, home, cwd) = temp_service("plan-revise");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        app.plan_mode = false;
        app.info.plan_mode = false;
        app.toast.notice("Plan ready · stale");

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanRevise("Revise the plan: ".to_owned()),
        )
        .await
        .unwrap();

        assert!(app.plan_mode);
        assert!(app.info.plan_mode);
        assert_eq!(app.input.text, "Revise the plan: ");
        assert_eq!(app.input.cursor, "Revise the plan: ".chars().count());
        assert!(app.status.text.is_empty());

        app.toast.notice("Plan ready · stale again");
        app.set_input("keep my notes", 4);
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanRevise("Revise the plan: ".to_owned()),
        )
        .await
        .unwrap();

        assert!(app.plan_mode);
        assert!(app.info.plan_mode);
        assert_eq!(app.input.text, "keep my notes");
        assert_eq!(app.input.cursor, 4);
        assert!(app.status.text.is_empty());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn plan_revise_mode_switch_failure_keeps_draft_unprefilled_and_reports_error() {
        let (service, home, cwd) = temp_service("plan-revise-fail");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        service.start_spec(&session, "spec goal").await.unwrap();
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        app.plan_mode = false;
        app.info.plan_mode = false;
        app.toast.notice("Plan ready · stale");

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanRevise("Revise the plan: ".to_owned()),
        )
        .await
        .unwrap();

        assert!(!app.plan_mode);
        assert!(!app.info.plan_mode);
        assert_eq!(app.input.text, "");
        assert_eq!(app.input.cursor, 0);
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Error)
        );
        let text = app.toast.active_text().expect("plan switch error toast");
        assert!(text.starts_with("Error: plan mode switch failed · "));
        assert!(text.contains("Leave the spec before entering plan mode"));
        assert!(app.toast.transient_until().is_some());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn spec_revise_prefills_only_empty_draft_and_clears_status() {
        let (service, home, cwd) = temp_service("spec-revise");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        app.toast.notice("Spec document ready · stale");

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecRevise("Revise the spec: ".to_owned()),
        )
        .await
        .unwrap();

        assert_eq!(app.input.text, "Revise the spec: ");
        assert_eq!(app.input.cursor, "Revise the spec: ".chars().count());
        assert!(app.status.text.is_empty());

        app.toast.notice("Spec document ready · stale again");
        app.set_input("keep spec notes", 5);
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecRevise("Revise the spec: ".to_owned()),
        )
        .await
        .unwrap();

        assert_eq!(app.input.text, "keep spec notes");
        assert_eq!(app.input.cursor, 5);
        assert!(app.status.text.is_empty());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn plan_leave_only_switches_when_planning_and_clears_status_silently() {
        let (service, home, cwd) = temp_service("plan-leave");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();

        app.plan_mode = false;
        app.info.plan_mode = false;
        app.toast.notice("Plan ready · stale");
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanToggle(false),
        )
        .await
        .unwrap();
        assert!(!app.plan_mode);
        assert!(!app.info.plan_mode);
        assert!(!service.is_session_plan(&session));
        assert!(app.status.text.is_empty());

        service.set_session_plan(&session, true).unwrap();
        app.plan_mode = true;
        app.info.plan_mode = true;
        app.toast.notice("Plan ready · stale again");
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanToggle(false),
        )
        .await
        .unwrap();
        assert!(!app.plan_mode);
        assert!(!app.info.plan_mode);
        assert!(!service.is_session_plan(&session));
        assert!(app.status.text.is_empty());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn spec_leave_page_and_command_clear_active_spec_and_status_silently() {
        let (service, home, cwd) = temp_service("spec-leave");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        service.start_spec(&session, "spec goal").await.unwrap();
        app.spec_active = Some(crate::app::state::SpecActive {
            slug: "spec-goal".to_owned(),
            stage: crate::app::transcript::SpecStage::Requirements,
        });
        app.info.spec = app.spec_active.clone();
        app.toast.notice("Spec document ready · stale");
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecLeave,
        )
        .await
        .unwrap();
        assert!(app.spec_active.is_none());
        assert!(app.info.spec.is_none());
        assert!(service.get_active_spec(&session).is_none());
        assert!(app.status.text.is_empty());

        app.toast.notice("Spec document ready · stale again");
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecLeave,
        )
        .await
        .unwrap();
        assert!(app.status.text.is_empty());

        app.toast.notice("Spec document ready · stale command");
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecCommand("leave".to_owned()),
        )
        .await
        .unwrap();
        assert!(app.status.text.is_empty());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn plan_command_switches_idempotently_and_keeps_only_command_history() {
        let (service, home, cwd) = temp_service("plan-command");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        app.plan_mode = false;
        app.info.plan_mode = false;
        app.input.record_history("/plan fix tests");

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanCommand(" fix tests ".to_owned()),
        )
        .await
        .unwrap();

        assert!(app.plan_mode);
        assert!(app.info.plan_mode);
        assert!(service.is_session_plan(&session));
        assert_eq!(app.pending_prompt.as_deref(), Some("fix tests"));
        assert_eq!(
            app.input.history.last().map(String::as_str),
            Some("/plan fix tests")
        );
        assert!(!app.input.history.iter().any(|entry| entry == "fix tests"));
        let launched = app.pending_prompt.clone().unwrap();
        app.start_turn_without_history(launched);
        assert_eq!(app.input.history.len(), 1);
        assert_eq!(
            app.input.history.last().map(String::as_str),
            Some("/plan fix tests")
        );

        app.pending_prompt = None;
        app.toast.notice("Plan ready · stale");
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanCommand(String::new()),
        )
        .await
        .unwrap();
        assert!(!app.plan_mode);
        assert!(!app.info.plan_mode);
        assert!(!service.is_session_plan(&session));
        assert!(app.pending_prompt.is_none());
        assert!(app.status.text.is_empty());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn plan_command_switch_failure_keeps_mode_and_reports_error_tone() {
        let (service, home, cwd) = temp_service("plan-command-fail");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        service.start_spec(&session, "spec goal").await.unwrap();
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        app.plan_mode = false;
        app.info.plan_mode = false;
        app.input.record_history("/plan fix tests");
        app.toast.notice("Old status");

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanCommand("fix tests".to_owned()),
        )
        .await
        .unwrap();

        assert!(!app.plan_mode);
        assert!(!app.info.plan_mode);
        assert!(app.pending_prompt.is_none());
        assert!(
            app.toast
                .active_text()
                .is_some_and(|text| text.starts_with("Error: plan mode switch failed · "))
        );
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Error)
        );
        assert!(app.toast.transient_until().is_some());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn spec_command_and_approve_failures_use_error_tone_and_old_labels() {
        let (service, home, cwd) = temp_service("spec-command-fail");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecCommand("resume missing".to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Error)
        );
        assert!(
            app.toast
                .active_text()
                .is_some_and(|text| text.starts_with("Error: spec failed · "))
        );
        assert!(app.toast.transient_until().is_some());
        assert!(app.spec_active.is_none());
        assert!(app.pending_prompt.is_none());

        service.set_session_plan(&session, true).unwrap();
        app.plan_mode = true;
        app.info.plan_mode = true;
        app.status.clear();
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecCommand("new goal".to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Error)
        );
        let text = app.toast.active_text().expect("spec error toast");
        assert!(text.starts_with("Error: spec failed · "));
        assert!(text.contains("Exit plan mode"));
        assert!(app.toast.transient_until().is_some());
        assert!(app.spec_active.is_none());
        assert!(app.pending_prompt.is_none());

        app.status.clear();
        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::SpecApprove,
        )
        .await
        .unwrap();
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Error)
        );
        assert!(
            app.toast
                .active_text()
                .is_some_and(|text| text.starts_with("Error: spec approval failed · "))
        );
        assert!(app.toast.transient_until().is_some());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[tokio::test]
    async fn plan_approve_failure_uses_error_tone_and_old_label() {
        let (service, home, cwd) = temp_service("plan-approve-fail");
        let (mut session, mut app) = new_app_for(&service, &cwd, &home).await;
        let shared = Arc::new(Shared::default());
        let (tx, _rx) = mpsc::channel();
        app.plan_mode = true;
        app.info.plan_mode = true;
        app.pending_prompt = None;

        let _ = process_action(
            &service,
            &mut session,
            &mut app,
            &shared,
            &tx,
            Action::PlanApprove,
        )
        .await
        .unwrap();

        assert!(app.plan_mode);
        assert!(app.info.plan_mode);
        assert!(app.pending_prompt.is_none());
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Error)
        );
        assert!(
            app.toast
                .active_text()
                .is_some_and(|text| text.starts_with("Error: plan mode switch failed · "))
        );
        assert!(app.toast.transient_until().is_some());

        service.dispose().await;
        let _ = std::fs::remove_dir_all(home.join(".."));
    }

    #[test]
    fn animation_tick_advances_spinner_and_sweep() {
        assert_eq!(
            crate::term::theme::SPINNER_FRAMES,
            ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
        );
        let mut app = App::new(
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
        );
        let mut last = Instant::now() - Duration::from_millis(150);
        // 空闲时不推进
        assert!(!advance_animation_if_due(&mut app, &mut last));
        assert_eq!(app.spinner_frame, 0);
        assert_eq!(app.sweep_phase, 0.0);

        app.running = true;
        for expected in 1..=12 {
            last = Instant::now() - Duration::from_millis(120);
            assert!(advance_animation_if_due(&mut app, &mut last));
            assert_eq!(app.spinner_frame, expected % 10);
            let expected_sweep = (expected as f64 * 0.08) % 1.0;
            assert!((app.sweep_phase - expected_sweep).abs() < 1e-9);
        }
    }
}
