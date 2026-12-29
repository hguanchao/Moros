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

mod actions;
mod startup;
mod support;
use actions::*;
use startup::*;
use support::*;

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "startup_catalog_tests.rs"]
mod startup_catalog_tests;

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
