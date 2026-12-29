use super::*;

pub(super) fn advance_animation_if_due(app: &mut App, last_spin: &mut Instant) -> bool {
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

pub(super) fn draw(terminal: &mut TuiTerminal, app: &mut App) -> io::Result<()> {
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
pub(super) fn terminal_action(app: &mut App, event: Event) -> Action {
    crate::app::dispatch::handle_crossterm_event(app, event)
        .into_iter()
        .find(|a| !matches!(a, Action::None))
        .unwrap_or(Action::None)
}

#[cfg(test)]
pub(super) fn handle_mouse(app: &mut App, mouse: crossterm::event::MouseEvent) -> Action {
    terminal_action(app, Event::Mouse(mouse))
}
pub(super) fn osc52_sequence(text: &str) -> String {
    use base64::Engine;
    format!(
        "\x1b]52;c;{}\x07",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    )
}

pub(super) fn write_osc52(text: &str) -> bool {
    use std::io::Write;
    let sequence = osc52_sequence(text);
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(sequence.as_bytes())
        .and_then(|_| stdout.flush())
        .is_ok()
}

#[cfg(not(windows))]
pub(super) fn run_clipboard_writer(program: &str, args: &[&str], text: &str) -> bool {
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
pub(super) fn write_system_clipboard(text: &str) -> bool {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(text))
        .is_ok()
}

#[cfg(not(windows))]
pub(super) fn write_system_clipboard(text: &str) -> bool {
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
pub(super) fn begin_copy(app: &mut App, text: String) {
    if text.trim().is_empty() {
        return;
    }
    let system_clipboard = write_system_clipboard(&text);
    let osc52_written = !system_clipboard && write_osc52(&text);
    crate::app::runtime::apply_copy_outcome(app, system_clipboard, osc52_written);
}

pub(super) fn reset_conversation_attachments(app: &mut App) {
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

pub(super) fn drain_live_events(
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

pub(super) fn drain_events(app: &mut App, rx: &mpsc::Receiver<RuntimeEvent>) -> bool {
    drain_live_events(app, rx, false)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn drive_live_events<F>(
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
pub(super) fn drain_queue_after_turn(app: &mut App, aborted: bool) {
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
pub(super) fn leave_spec_quietly(service: &Service, session: &Session, app: &mut App) {
    let _ = service.leave_spec(session);
    app.spec_active = None;
    app.info.spec = None;
    app.status.clear();
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_turn(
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

pub(super) fn compact_message_count(events: &[moros_core::events::EventRecord]) -> usize {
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

pub(super) async fn run_compact_operation(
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

pub(super) async fn run_compact(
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

pub(super) enum LiveFlow {
    Continue,
    Quit,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_live_action(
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

pub(super) fn make_event_listener(
    tx: mpsc::Sender<RuntimeEvent>,
) -> impl Fn(&moros_core::events::EventRecord) + Send + Sync + 'static {
    move |record| {
        let _ = tx.send(RuntimeEvent::Core(record.clone()));
    }
}

pub(super) fn find_catalog_model<'a>(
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
pub(super) fn catalog_model_accepts_images(
    catalog: &ModelCatalog,
    provider: &str,
    model: &str,
) -> bool {
    find_catalog_model(catalog, provider, model)
        .is_some_and(|candidate| candidate.input.contains(&ModelInputType::Image))
}

pub(super) fn apply_model_choice(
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

pub(super) async fn refresh_session_selection(service: &Service, app: &mut App, session: &Session) {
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

pub(super) async fn refresh_metrics(service: &Service, session: &Session, app: &mut App) {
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
pub(super) async fn refresh_catalog(service: &Service, session: &Session, app: &mut App) {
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

pub(super) async fn refresh_models(service: &Service, app: &mut App, session: &Session) {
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

pub(super) async fn refresh_sessions(service: &Service, app: &mut App) {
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

pub(super) async fn open_effort_menu(app: &mut App) {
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

pub(super) async fn load_current_history(service: &Service, app: &mut App, session: &Session) {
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

pub(super) fn map_spec_stage(stage: moros_core::specs::SpecStage) -> SpecStage {
    match stage {
        moros_core::specs::SpecStage::Requirements => SpecStage::Requirements,
        moros_core::specs::SpecStage::Design => SpecStage::Design,
        moros_core::specs::SpecStage::Tasks => SpecStage::Tasks,
    }
}

pub(super) fn effort_label(effort: ReasoningEffort) -> &'static str {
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

pub(super) fn parse_effort(level: &str) -> ReasoningEffort {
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
