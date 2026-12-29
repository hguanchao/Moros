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
    assert!(app.launch_warnings[0].starts_with("Skipped invalid config entry at providers.bad: "));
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

    discard_stale_empty_sessions(&service, &current.meta().id, &metas, created + 5 * 60_000).await;
    assert!(service.open_session(&candidate_id).await.is_ok());

    discard_stale_empty_sessions(&service, &current.meta().id, &metas, created + 11 * 60_000).await;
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
