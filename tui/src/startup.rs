use super::*;

pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) const HELP: &str = "\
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
pub(super) enum TuiSessionSelection {
    New,
    Session(String),
    Last,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TuiInvocation {
    Help,
    Version,
    Run(TuiSessionSelection),
}

pub(super) fn parse_tui_arguments(args: &[String]) -> Result<TuiInvocation, String> {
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

pub(super) async fn resolve_startup_selection(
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

pub(super) fn validate_terminal_environment(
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

pub(super) fn tui_warning_is_filtered(message: &str) -> bool {
    message.starts_with("Session title generation")
        || message.starts_with("Skipped empty instruction file")
}

pub(super) fn hidden_command(program: &str, args: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

pub(super) async fn read_clipboard_text() -> Result<String, String> {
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

pub(super) async fn read_clipboard_image() -> Result<Vec<u8>, String> {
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

pub(super) async fn attach_image(app: &mut App, service: &Service, source: &str, at: usize) {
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

pub(super) fn insert_clipboard_text(app: &mut App, text: &str) -> Option<Action> {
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

pub(super) async fn attach_clipboard(app: &mut App, service: &Service) -> Option<Action> {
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

pub(super) async fn run_menu_action(
    service: &Service,
    session: &mut Session,
    app: &mut App,
    action: Action,
) {
    match action {
        Action::RefreshModels => refresh_models(service, app, session).await,
        Action::OpenEffortMenu => open_effort_menu(app).await,
        Action::RefreshSessions => refresh_sessions(service, app).await,
        _ => {}
    }
}

pub(super) enum PluginOutcome {
    Lines(Vec<String>),
    Switched,
}

pub(super) const STALE_EMPTY_SESSION_GRACE_MS: u64 = 10 * 60 * 1000;

pub(super) fn current_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn parse_iso8601_millis(value: &str) -> Option<u64> {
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

pub(super) fn is_stale_empty_candidate(meta: &SessionMeta, current_id: &str, now_ms: u64) -> bool {
    if meta.id == current_id {
        return false;
    }
    let cutoff = now_ms.saturating_sub(STALE_EMPTY_SESSION_GRACE_MS);
    !parse_iso8601_millis(&meta.created_at).is_some_and(|created| created > cutoff)
}

pub(super) async fn discard_stale_empty_sessions(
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

pub(super) async fn prepare_startup_sessions(service: &Service, app: &App) {
    let metas = service
        .list_sessions(Some(app.project_root.as_path()))
        .await;
    discard_stale_empty_sessions(service, &app.session_id, &metas, current_time_millis()).await;
}

pub(super) async fn refresh_skills_for_tui(service: &Service, app: &mut App) {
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

pub(super) async fn discard_session_if_empty(service: &Service, app: &mut App, id: &str) {
    if !app.created_session_ids.contains(id) {
        return;
    }
    if service.discard_empty_session(id).await.unwrap_or(false) {
        app.created_session_ids.remove(id);
    }
}

pub(super) async fn discard_created_sessions(service: &Service, app: &mut App) -> Vec<String> {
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

pub(super) async fn dispose_tui_session(service: &Service, app: &mut App) -> bool {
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

pub(super) async fn create_and_switch_session(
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

pub(super) async fn run_plugin_command(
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
