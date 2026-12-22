use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moros_core::config::{
    ApprovalPolicy, ConfigLoaderOptions, DiscoverModelsError, DiscoverModelsRequest,
    ModelCapability, ModelInputType, ModelReasoningEffort, ProviderApi, ProviderDraft,
    ProviderResolveError, ReasoningEffort, SecretError, SecretSource, SettingEdit, SettingsError,
    SettingsPatch, TestModelRequest, UiSettingsPatch, UiTheme, load_config, parse_provider_draft,
    parse_settings_patch, read_settings,
};
use moros_core::events::{
    AbortReason, ApprovalDeniedPayload, ApprovalGrantedPayload, ApprovalRequestedPayload,
    ApprovalReviewedPayload, BackgroundTaskFinishedPayload, BackgroundTaskStartedPayload,
    BackgroundTaskStatus, BreakpointPausedPayload, BreakpointReason, CompactionDonePayload,
    CompactionStartPayload, ErrorPayload, Event, EventRecord, FileChangeOp, FileChangedPayload,
    ImageMediaType, LimitBlockedPayload, LimitRule, LlmRequestPayload, LlmResponsePayload,
    MessageFeedbackPayload, Mode, ModeSwitchedPayload, ModelChangedPayload, PlanApprovedPayload,
    QuestionAnsweredPayload, QuestionOutcome, Rating, ReasoningEffort as EventReasoningEffort,
    ReviewDecision, Risk, RollbackDonePayload, RollbackScope, RunAbortedPayload,
    SessionArchivedPayload, SessionRenamedPayload, SubagentFinishedPayload, SubagentStartedPayload,
    SubagentStatus, ToolCallPayload, ToolResultPayload, Usage, UserInputImage, UserInputPayload,
};
use moros_core::harness::{ApprovalMode, HookEventName, HookInput, HookTriggerInput, RollbackPlan};
use moros_core::instructions::{InstructionsError, MAX_INSTRUCTION_BYTES};
use moros_core::mcp::{McpConnectionStatus, McpServerDraft, McpServerType};
use moros_core::plans::plan_implementation_prompt;
use moros_core::services::session::{
    ArchivedSessionsPage, ArchivedSessionsPageOptions, AttachmentContent, AuditRecord,
    FileChangeContent, SelectedModel, ServiceWarningCallback, SessionListPage,
    SessionListPageOptions, SessionMetrics, SessionService, SessionServiceError,
    SessionServiceOptions, SkillsDirectories, WorkspaceTrustStatus,
};
use moros_core::session::{
    AttachmentStore, AttachmentStoreError, CreateSessionOptions, EventPageOptions,
    EventReadOptions, FileSnapshotStore, ForkResult, ImageFileError, ImageUrlError, LEASE_FILENAME,
    NewEvent, RandomBytes, STREAM_FILENAME, Session, SessionExportFormat, SessionExportResult,
    SessionManager, SessionManagerError, SessionManagerOptions, SessionMeta, SnapshotFile,
    SnapshotPhase, SnapshotRecord, normalize_project_root, prepare_image_buffer,
    read_session_state,
};
use moros_core::skills::{SkillDocument, SkillDraft, SkillScope, SkillSummary};
use moros_core::specs::{SpecProgress, SpecStage, spec_implementation_prompt, spec_stage_prompt};
use moros_core::support::version::VERSION;
use moros_core::tools::environment::TOOL_NAMES;
use moros_core::tools::{
    BackgroundTaskManager, BackgroundTaskOptions, SubagentRunInput, SubagentRunResult,
    SubagentTaskManager, SubagentTaskManagerOptions, ToolContext,
};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;

type SharedApprovedScopes = Arc<Mutex<HashSet<String>>>;
type WeakApprovedScopes = Weak<Mutex<HashSet<String>>>;

fn fixed_time() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)
}

fn fixed_random_source() -> RandomBytes {
    Arc::new(|length| vec![7u8; length])
}

fn ticking_manager(root: &Path) -> SessionManager {
    let tick = Arc::new(AtomicUsize::new(0));
    let tick_for_clock = tick.clone();
    let random = fixed_random_source();
    SessionManager::with_options(
        root,
        SessionManagerOptions::new()
            .with_now(move || {
                fixed_time()
                    + Duration::from_secs(tick_for_clock.fetch_add(1, Ordering::Relaxed) as u64)
            })
            .with_random_bytes(move |length| random.as_ref()(length)),
    )
}

fn ticking_service(root: &Path) -> SessionService {
    SessionService::with_manager(ticking_manager(root))
}

fn ticking_service_with_options(root: &Path, options: SessionServiceOptions) -> SessionService {
    SessionService::with_options(ticking_manager(root), options)
}

const MODEL_PROVIDERS_JSON: &str = r#"{
  "providers": {
    "fake": {
      "api": "chat-completions",
      "baseUrl": "https://fake.test/v1",
      "apiKey": "secret-key",
      "models": [
        { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"], "contextWindow": 8000 },
        {
          "id": "fake-model-2",
          "name": "Fake Two",
          "maxTokens": 2000,
          "reasoning": true,
          "reasoningEfforts": ["minimal", "high"],
          "input": ["text", "image"],
          "capabilities": ["structured-output"],
          "contextWindow": 16000
        }
      ]
    }
  }
}"#;

fn write_model_fixture(home: &Path, trusted_projects: &[&Path]) {
    let moros = home.join(".moros");
    fs::create_dir_all(&moros).unwrap();
    fs::write(moros.join("providers.json"), MODEL_PROVIDERS_JSON).unwrap();
    let mut config =
        "provider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\n".to_owned();
    if !trusted_projects.is_empty() {
        config.push_str("\n[trusts]\n");
        for project in trusted_projects {
            let normalized = moros_core::session::normalize_project_root(project);
            let key = serde_json::to_string(&normalized.to_string_lossy()).unwrap();
            config.push_str(&format!("{key} = true\n"));
        }
    }
    fs::write(moros.join("config.toml"), config).unwrap();
}

fn model_service(data_root: &Path, home: &Path) -> SessionService {
    ticking_service_with_options(
        data_root,
        SessionServiceOptions {
            home_dir: Some(home.to_path_buf()),
            ..Default::default()
        },
    )
}

fn seed_approved_scopes(
    service: &SessionService,
    session_id: &str,
    scope: &str,
) -> (SharedApprovedScopes, WeakApprovedScopes) {
    let scopes = service.approved_scopes_for(session_id);
    scopes.lock().unwrap().insert(scope.to_owned());
    let weak = Arc::downgrade(&scopes);
    (scopes, weak)
}

fn assert_approved_scopes_forgotten(
    service: &SessionService,
    session_id: &str,
    scopes: SharedApprovedScopes,
    weak: WeakApprovedScopes,
) {
    drop(scopes);
    assert!(
        weak.upgrade().is_none(),
        "approved scope entry should be removed from the service map"
    );
    let fresh = service.approved_scopes_for(session_id);
    assert!(fresh.lock().unwrap().is_empty());
}

fn background_shell_options() -> BackgroundTaskOptions {
    let platform = if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    BackgroundTaskOptions {
        shell_path: Some(if cfg!(windows) {
            "cmd.exe".to_owned()
        } else {
            "/bin/sh".to_owned()
        }),
        platform: Some(platform.to_owned()),
        env: None,
    }
}

fn long_background_command() -> String {
    if cfg!(windows) {
        "ping -n 30 127.0.0.1 > nul".to_owned()
    } else {
        "sleep 30".to_owned()
    }
}

fn hanging_subagent_manager() -> Arc<SubagentTaskManager> {
    Arc::new(SubagentTaskManager::new(SubagentTaskManagerOptions::new(
        |input: SubagentRunInput| async move {
            input.signal.cancelled().await;
            Ok(SubagentRunResult {
                content: "stopped".to_owned(),
                is_error: true,
                changed_paths: Vec::new(),
                paused: false,
                images: Vec::new(),
                steps: 0,
                total_tokens: 0,
                duration_ms: 0,
                ok: false,
            })
        },
    )))
}

async fn start_settled_subagent(
    manager: &SubagentTaskManager,
    session_id: &str,
    project_root: &Path,
) -> String {
    let context = ToolContext::new(session_id, project_root);
    let id = manager.start("settled work", &context).await.unwrap();
    manager.stop(session_id, &id).await.unwrap();
    assert!(!manager.has_running(session_id));
    assert_eq!(manager.list(session_id).len(), 1);
    id
}

async fn start_settled_background(
    manager: &BackgroundTaskManager,
    session_id: &str,
    project_root: &Path,
) -> String {
    let context = ToolContext::new(session_id, project_root);
    let id = manager
        .start(
            &long_background_command(),
            &context,
            &background_shell_options(),
            None,
        )
        .await
        .unwrap();
    manager.stop(session_id, &id).await.unwrap();
    assert!(!manager.has_running(session_id));
    assert_eq!(manager.list(session_id).len(), 1);
    id
}

fn create_options(id: &str, title: &str) -> CreateSessionOptions {
    CreateSessionOptions {
        id: Some(id.to_owned()),
        title: Some(title.to_owned()),
        ..Default::default()
    }
}

fn user_input(text: &str) -> NewEvent {
    NewEvent::new(Event::UserInput {
        payload: UserInputPayload {
            text: text.to_owned(),
            images: None,
            replaces_input_seq: None,
        },
    })
}

fn llm_request(
    provider: Option<&str>,
    model: &str,
    effort: Option<EventReasoningEffort>,
) -> NewEvent {
    NewEvent::new(Event::LlmRequest {
        payload: LlmRequestPayload {
            endpoint: "chat-completions".to_owned(),
            model: model.to_owned(),
            provider: provider.map(str::to_owned),
            reasoning_effort: effort,
            message_count: 1,
        },
    })
}

fn plan_submission(plan: &str, tool_call_id: &str) -> NewEvent {
    NewEvent::new(Event::ToolCall {
        payload: ToolCallPayload {
            tool: "plan".to_owned(),
            args: serde_json::json!({ "plan": plan }),
            tool_call_id: tool_call_id.to_owned(),
        },
    })
    .with_corr(tool_call_id)
}

fn spec_submission(stage: &str, content: &str, tool_call_id: &str) -> NewEvent {
    NewEvent::new(Event::ToolCall {
        payload: ToolCallPayload {
            tool: "spec".to_owned(),
            args: serde_json::json!({ "stage": stage, "content": content }),
            tool_call_id: tool_call_id.to_owned(),
        },
    })
    .with_corr(tool_call_id)
}

fn replacing_input(text: &str, target: u64) -> NewEvent {
    NewEvent::new(Event::UserInput {
        payload: UserInputPayload {
            text: text.to_owned(),
            images: None,
            replaces_input_seq: Some(target),
        },
    })
}

fn image(attachment_id: &str) -> UserInputImage {
    UserInputImage {
        attachment_id: attachment_id.to_owned(),
        media_type: ImageMediaType::Png,
        width: 2,
        height: 2,
        bytes: 4,
        source_url: None,
    }
}

fn images(ids: &[&str]) -> Vec<UserInputImage> {
    ids.iter().map(|id| image(id)).collect()
}

fn user_input_with_images(text: &str, ids: &[&str]) -> NewEvent {
    NewEvent::new(Event::UserInput {
        payload: UserInputPayload {
            text: text.to_owned(),
            images: Some(images(ids)),
            replaces_input_seq: None,
        },
    })
}

fn tool_result_with_images(text: &str, ids: &[&str]) -> NewEvent {
    NewEvent::new(Event::ToolResult {
        payload: ToolResultPayload {
            tool: "vision".to_owned(),
            result: text.to_owned(),
            is_error: false,
            tool_call_id: "call-1".to_owned(),
            elapsed_ms: None,
            spill_path: None,
            truncated: None,
            images: Some(images(ids)),
        },
    })
}

fn event_seqs(records: &[EventRecord]) -> Vec<u64> {
    records.iter().map(|record| record.seq).collect()
}

trait PageItems {
    fn items(&self) -> &[SessionMeta];
}

impl PageItems for SessionListPage {
    fn items(&self) -> &[SessionMeta] {
        &self.items
    }
}

impl PageItems for ArchivedSessionsPage {
    fn items(&self) -> &[SessionMeta] {
        &self.items
    }
}

fn page_ids<T: PageItems>(page: &T) -> Vec<&str> {
    page.items().iter().map(|meta| meta.id.as_str()).collect()
}

#[tokio::test]
async fn create_open_resolve_and_open_for_mutation_follow_contract() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");

    let created = service
        .create_session(&project_root, create_options("base-session", "Base"))
        .await
        .unwrap();
    assert_eq!(created.meta().id, "base-session");

    assert_eq!(
        service.resolve_session_id("base").await.unwrap(),
        "base-session"
    );
    assert_eq!(
        service.resolve_session_id("base-session").await.unwrap(),
        "base-session"
    );

    let opened = service.open_session("base").await.unwrap();
    assert_eq!(opened.meta().id, "base-session");
    assert_eq!(
        opened
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        1
    );

    let mutation = service
        .open_session_for_mutation("base-session")
        .await
        .unwrap();
    assert_eq!(mutation.meta().id, "base-session");
    let error = service.open_session_for_mutation("base").await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));

    let error = service.open_session("missing").await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
    let error = service.resolve_session_id("../bad").await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::InvalidSessionId)
    ));

    service
        .create_session(&project_root, create_options("alpha-one", "One"))
        .await
        .unwrap();
    service
        .create_session(&project_root, create_options("alpha-two", "Two"))
        .await
        .unwrap();
    let error = service.resolve_session_id("alpha-").await.unwrap_err();
    match error {
        SessionServiceError::Session(SessionManagerError::AmbiguousSessionPrefix { spec, ids }) => {
            assert_eq!(spec, "alpha-");
            assert_eq!(ids, vec!["alpha-one".to_owned(), "alpha-two".to_owned()]);
        }
        other => panic!("expected ambiguous prefix error, got {other:?}"),
    }
    let error = service.open_session("alpha-").await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::AmbiguousSessionPrefix { .. })
    ));

    let plain = SessionService::new(temp.path().join("plain-data"));
    let plain_root = temp.path().join("plain-project");
    plain
        .create_session(
            &plain_root,
            CreateSessionOptions {
                title: Some("Plain".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(plain.list_sessions(Some(&plain_root)).await.len(), 1);
}

#[tokio::test]
async fn list_sessions_and_latest_session_id_order_by_activity() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let other_root = temp.path().join("other");

    let first = service
        .create_session(&project_root, create_options("first", "First"))
        .await
        .unwrap();
    service
        .create_session(&project_root, create_options("second", "Second"))
        .await
        .unwrap();
    service
        .create_session(&other_root, create_options("other", "Other"))
        .await
        .unwrap();
    first.append(user_input("bump")).await.unwrap();

    let project_ids = service
        .list_sessions(Some(&project_root))
        .await
        .into_iter()
        .map(|meta| meta.id)
        .collect::<Vec<_>>();
    assert_eq!(project_ids, ["second", "first"]);
    assert_eq!(
        service.latest_session_id(&project_root).await.as_deref(),
        Some("first")
    );
    assert_eq!(
        service.latest_session_id(&other_root).await.as_deref(),
        Some("other")
    );
    assert_eq!(
        service.latest_session_id(&temp.path().join("empty")).await,
        None
    );

    let all_ids = service
        .list_sessions(None)
        .await
        .into_iter()
        .map(|meta| meta.id)
        .collect::<Vec<_>>();
    assert_eq!(all_ids, ["second", "other", "first"]);
}

#[tokio::test]
async fn list_sessions_page_filters_archives_searches_clamps_and_paginates() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");

    let a = service
        .create_session(&project_root, create_options("a", "Alpha Task"))
        .await
        .unwrap();
    let mut b = service
        .create_session(&project_root, create_options("b", "Beta alpha"))
        .await
        .unwrap();
    let c = service
        .create_session(&project_root, create_options("c", "Gamma"))
        .await
        .unwrap();
    service.manager().archive(&mut b, true).await.unwrap();

    assert!(a.meta().updated_at < c.meta().updated_at);
    assert!(c.meta().updated_at < b.meta().updated_at);

    let active = service
        .list_sessions_page(&project_root, SessionListPageOptions::default())
        .await;
    assert_eq!(page_ids(&active), ["c", "a"]);
    assert_eq!(active.next_cursor, None);

    let with_archived = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                include_archived: true,
                ..Default::default()
            },
        )
        .await;
    assert_eq!(page_ids(&with_archived), ["b", "c", "a"]);
    assert_eq!(with_archived.next_cursor, None);

    let first_page = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                limit: Some(0),
                include_archived: true,
                ..Default::default()
            },
        )
        .await;
    assert_eq!(page_ids(&first_page), ["b"]);
    assert_eq!(first_page.next_cursor, Some(1));

    let second_page = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                cursor: Some(1),
                limit: Some(1),
                include_archived: true,
                ..Default::default()
            },
        )
        .await;
    assert_eq!(page_ids(&second_page), ["c"]);
    assert_eq!(second_page.next_cursor, Some(2));

    let last_page = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                cursor: Some(2),
                limit: Some(1),
                include_archived: true,
                ..Default::default()
            },
        )
        .await;
    assert_eq!(page_ids(&last_page), ["a"]);
    assert_eq!(last_page.next_cursor, None);

    let beyond = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                cursor: Some(99),
                include_archived: true,
                ..Default::default()
            },
        )
        .await;
    assert!(beyond.items.is_empty());
    assert_eq!(beyond.next_cursor, None);

    let searched = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                query: Some("  ALPHA ".to_owned()),
                include_archived: true,
                limit: Some(500),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(page_ids(&searched), ["b", "a"]);
    assert_eq!(searched.next_cursor, None);

    let active_searched = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                query: Some("alpha".to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(page_ids(&active_searched), ["a"]);

    let no_match = service
        .list_sessions_page(
            &project_root,
            SessionListPageOptions {
                query: Some("missing".to_owned()),
                include_archived: true,
                ..Default::default()
            },
        )
        .await;
    assert!(no_match.items.is_empty());
    assert_eq!(no_match.next_cursor, None);
}

#[tokio::test]
async fn list_archived_sessions_page_filters_sorts_projects_and_paginates() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_one = temp.path().join("p1");
    let project_two = temp.path().join("p2");
    let project_three = temp.path().join("p3");

    let mut a = service
        .create_session(&project_one, create_options("a", "Archived Alpha"))
        .await
        .unwrap();
    service
        .create_session(&project_one, create_options("b", "Beta"))
        .await
        .unwrap();
    service
        .create_session(&project_one, create_options("c", "Active"))
        .await
        .unwrap();
    let mut d = service
        .create_session(&project_two, create_options("d", "Other Alpha"))
        .await
        .unwrap();
    let mut e = service
        .create_session(&project_two, create_options("e", "Gamma"))
        .await
        .unwrap();
    service
        .create_session(&project_three, create_options("f", "Active Other"))
        .await
        .unwrap();

    service.manager().archive(&mut a, true).await.unwrap();
    service.manager().archive(&mut d, true).await.unwrap();
    service.manager().archive(&mut e, true).await.unwrap();

    let page = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions::default())
        .await;
    assert_eq!(page_ids(&page), ["e", "d", "a"]);
    assert_eq!(page.next_cursor, None);
    assert_eq!(
        page.projects,
        vec![a.meta().project_root.clone(), d.meta().project_root.clone(),]
    );

    let searched = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            query: Some(" alpha ".to_owned()),
            ..Default::default()
        })
        .await;
    assert_eq!(page_ids(&searched), ["d", "a"]);
    assert_eq!(searched.projects, page.projects);

    let scoped = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            project_root: Some(project_two.join("sub").join("..")),
            ..Default::default()
        })
        .await;
    assert_eq!(page_ids(&scoped), ["e", "d"]);
    assert_eq!(scoped.projects, page.projects);

    let scoped_one = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            project_root: Some(project_one.clone()),
            ..Default::default()
        })
        .await;
    assert_eq!(page_ids(&scoped_one), ["a"]);

    let empty_project = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            project_root: Some(project_three),
            ..Default::default()
        })
        .await;
    assert!(empty_project.items.is_empty());
    assert_eq!(empty_project.projects, page.projects);

    let first = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            limit: Some(1),
            ..Default::default()
        })
        .await;
    assert_eq!(page_ids(&first), ["e"]);
    assert_eq!(first.next_cursor, Some(1));

    let second = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            cursor: Some(1),
            limit: Some(1),
            ..Default::default()
        })
        .await;
    assert_eq!(page_ids(&second), ["d"]);
    assert_eq!(second.next_cursor, Some(2));

    let third = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            cursor: Some(2),
            limit: Some(0),
            ..Default::default()
        })
        .await;
    assert_eq!(page_ids(&third), ["a"]);
    assert_eq!(third.next_cursor, None);

    let beyond = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions {
            cursor: Some(99),
            ..Default::default()
        })
        .await;
    assert!(beyond.items.is_empty());
    assert_eq!(beyond.next_cursor, None);
}

#[tokio::test]
async fn event_subscription_delivers_appended_events_in_order_and_unsubscribes() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(&project_root, create_options("subscriber", "Subscriber"))
        .await
        .unwrap();

    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let subscription = service.subscribe_events(&session, move |record| {
        sink.lock().unwrap().push(record.seq);
    });
    session.append(user_input("one")).await.unwrap();
    session.append(user_input("two")).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [2, 3]);

    subscription.unsubscribe();
    subscription.unsubscribe();
    session.append(user_input("three")).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [2, 3]);

    let second_seen = Arc::new(Mutex::new(Vec::new()));
    let second_sink = Arc::clone(&second_seen);
    let second_subscription = service.subscribe_events(&session, move |record| {
        second_sink.lock().unwrap().push(record.seq);
    });
    session.append(user_input("four")).await.unwrap();
    drop(second_subscription);
    session.append(user_input("five")).await.unwrap();
    assert_eq!(*second_seen.lock().unwrap(), [5]);
}

#[tokio::test]
async fn read_events_and_page_filter_by_seq_and_clamp_limit() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(&project_root, create_options("reader", "Reader"))
        .await
        .unwrap();
    for text in ["one", "two", "three", "four"] {
        session.append(user_input(text)).await.unwrap();
    }

    let all = service
        .read_events(&session, EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(event_seqs(&all), [1, 2, 3, 4, 5]);

    let filtered = service
        .read_events(
            &session,
            EventReadOptions {
                from_seq: Some(2),
                to_seq: Some(4),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&filtered), [2, 3, 4]);

    let from_only = service
        .read_events(
            &session,
            EventReadOptions {
                from_seq: Some(5),
                to_seq: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&from_only), [5]);

    let reversed = service
        .read_events(
            &session,
            EventReadOptions {
                from_seq: Some(4),
                to_seq: Some(2),
            },
        )
        .await
        .unwrap();
    assert!(reversed.is_empty());

    let default_page = service
        .read_events_page(&session, EventPageOptions::default())
        .await
        .unwrap();
    assert_eq!(event_seqs(&default_page), [1, 2, 3, 4, 5]);

    let before = service
        .read_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(4),
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&before), [2, 3]);

    let clamp_zero = service
        .read_events_page(
            &session,
            EventPageOptions {
                before_seq: None,
                limit: Some(0),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&clamp_zero), [5]);

    let beyond = service
        .read_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(99),
                limit: Some(500),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&beyond), [1, 2, 3, 4, 5]);

    let at_one = service
        .read_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(1),
                limit: None,
            },
        )
        .await
        .unwrap();
    assert!(at_one.is_empty());
}

#[tokio::test]
async fn read_conversation_events_and_page_fold_input_replacements() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("conversation", "Conversation"),
        )
        .await
        .unwrap();

    session.append(user_input("prefix")).await.unwrap();
    let original = session.append(user_input("original")).await.unwrap();
    let suffix = session
        .append(user_input("superseded follow-up"))
        .await
        .unwrap();
    let first_edit = session
        .append(replacing_input("first edit", original.seq))
        .await
        .unwrap();
    session.append(user_input("new follow-up")).await.unwrap();
    let second_edit = session
        .append(replacing_input("", first_edit.seq))
        .await
        .unwrap();
    assert_eq!(
        (original.seq, suffix.seq, first_edit.seq, second_edit.seq),
        (3, 4, 5, 7)
    );

    let raw = service
        .read_events(&session, EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(event_seqs(&raw), [1, 2, 3, 4, 5, 6, 7]);

    let folded = service.read_conversation_events(&session).await.unwrap();
    assert_eq!(event_seqs(&folded), [1, 2, 7]);
    let last = folded.last().unwrap();
    match &last.event {
        Event::UserInput { payload } => {
            assert_eq!(payload.text, "");
            assert_eq!(payload.replaces_input_seq, Some(first_edit.seq));
        }
        other => panic!("expected replaced user input, got {other:?}"),
    }

    let default_page = service
        .read_conversation_events_page(&session, EventPageOptions::default())
        .await
        .unwrap();
    assert_eq!(event_seqs(&default_page.events), [1, 2, 7]);
    assert_eq!(default_page.revision_seq, 7);
    assert_eq!(default_page.last_seq, 7);

    let last_two = service
        .read_conversation_events_page(
            &session,
            EventPageOptions {
                before_seq: None,
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&last_two.events), [2, 7]);
    assert_eq!(last_two.revision_seq, 7);
    assert_eq!(last_two.last_seq, 7);

    let before_latest = service
        .read_conversation_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(7),
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&before_latest.events), [1, 2]);
    assert_eq!(before_latest.revision_seq, 7);
    assert_eq!(before_latest.last_seq, 7);

    let before_two = service
        .read_conversation_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(2),
                limit: Some(5),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&before_two.events), [1]);

    let old_branch_cursor = service
        .read_conversation_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(suffix.seq),
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&old_branch_cursor.events), [1, 2]);
    assert_eq!(old_branch_cursor.revision_seq, 7);
    assert_eq!(old_branch_cursor.last_seq, 7);

    let before_one = service
        .read_conversation_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(1),
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert!(before_one.events.is_empty());
    assert_eq!(before_one.revision_seq, 7);
    assert_eq!(before_one.last_seq, 7);

    let clamp_zero = service
        .read_conversation_events_page(
            &session,
            EventPageOptions {
                before_seq: None,
                limit: Some(0),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&clamp_zero.events), [7]);

    let clamp_high = service
        .read_conversation_events_page(
            &session,
            EventPageOptions {
                before_seq: Some(99),
                limit: Some(999),
            },
        )
        .await
        .unwrap();
    assert_eq!(event_seqs(&clamp_high.events), [1, 2, 7]);
}

#[tokio::test]
async fn event_read_errors_map_to_event_store_variant() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(&project_root, create_options("broken", "Broken"))
        .await
        .unwrap();
    session.append(user_input("one")).await.unwrap();
    session.append(user_input("two")).await.unwrap();
    session.events().close().await;

    let stream_path = session.directory().join(STREAM_FILENAME);
    let content = fs::read_to_string(&stream_path).unwrap();
    let lines = content.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    fs::write(
        &stream_path,
        format!("{}\nnot-json\n{}\n{}\n", lines[0], lines[1], lines[2]),
    )
    .unwrap();

    let stub = service.open_session_for_mutation("broken").await.unwrap();
    let error = service
        .read_events(&stub, EventReadOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::EventStore(_)));
    assert!(error.source().is_some());

    let error = service
        .read_conversation_events_page(&stub, EventPageOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::EventStore(_)));
}

#[tokio::test]
async fn session_lease_acquire_release_respects_busy_force_and_ownership() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let first = ticking_service_with_options(
        &data_root,
        SessionServiceOptions {
            host_kind: Some("first".to_owned()),
            ..Default::default()
        },
    );
    let second = ticking_service_with_options(
        &data_root,
        SessionServiceOptions {
            host_kind: Some("second".to_owned()),
            ..Default::default()
        },
    );

    let session = first
        .create_session(&project_root, create_options("leased", "Leased"))
        .await
        .unwrap();
    let other_handle = second.open_session_for_mutation("leased").await.unwrap();
    let lock_path = session.directory().join(LEASE_FILENAME);
    assert!(!lock_path.exists());

    first.acquire_session_lease(&session, false).await.unwrap();
    assert!(first.has_session_lease("leased"));
    assert!(!second.has_session_lease("leased"));
    assert!(lock_path.exists());
    first.acquire_session_lease(&session, false).await.unwrap();

    let error = second
        .acquire_session_lease(&other_handle, false)
        .await
        .unwrap_err();
    let SessionServiceError::SessionLease(lease_error) = &error else {
        panic!("expected SessionLease error, got {error}");
    };
    assert!(lease_error.is_busy());
    let owner = lease_error.busy_owner().expect("busy owner");
    assert_eq!(owner.host.as_deref(), Some("first"));
    assert_eq!(
        error.to_string(),
        format!(
            "Session leased is in use by first (pid {})",
            std::process::id()
        )
    );
    assert!(!second.has_session_lease("leased"));

    second
        .acquire_session_lease(&other_handle, true)
        .await
        .unwrap();
    assert!(second.has_session_lease("leased"));
    assert!(first.has_session_lease("leased"));

    first.release_session_lease("leased").await;
    assert!(!first.has_session_lease("leased"));
    assert!(lock_path.exists());

    second.release_session_lease("leased").await;
    assert!(!second.has_session_lease("leased"));
    assert!(!lock_path.exists());
    second.release_session_lease("leased").await;
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn refresh_session_under_lease_requires_lease_and_reloads_disk_changes() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let service = ticking_service(&data_root);
    let mut session = service
        .create_session(&project_root, create_options("refreshable", "Original"))
        .await
        .unwrap();

    let error = service
        .refresh_session_under_lease(&mut session)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::LeaseRequired));
    assert_eq!(error.to_string(), "Session lease is required");

    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let writer = ticking_service(&data_root);
    let mut writer_session = writer
        .open_session_for_mutation("refreshable")
        .await
        .unwrap();
    writer.manager().refresh(&mut writer_session).await.unwrap();
    writer
        .manager()
        .rename(&mut writer_session, "Renamed")
        .await
        .unwrap();
    assert_eq!(session.meta().title, "Original");
    assert_eq!(
        service
            .read_events(&session, EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        1
    );

    service
        .refresh_session_under_lease(&mut session)
        .await
        .unwrap();
    assert_eq!(session.meta().title, "Renamed");
    let events = service
        .read_events(&session, EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(event_seqs(&events), [1, 2]);
    service.release_session_lease("refreshable").await;
}

#[tokio::test]
async fn heartbeat_failure_warns_blocks_refresh_and_acquire_reopens() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let (warning_sender, mut warning_receiver) = tokio::sync::mpsc::unbounded_channel();
    let service = ticking_service_with_options(
        &data_root,
        SessionServiceOptions {
            host_kind: Some("test".to_owned()),
            on_warning: Some(Arc::new(move |message: &str| {
                let _ = warning_sender.send(message.to_owned());
            })),
            lease_heartbeat_ms: Some(10),
            ..Default::default()
        },
    );
    let mut session = service
        .create_session(&project_root, create_options("heartbeat", "Heartbeat"))
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let lock_path = session.directory().join(LEASE_FILENAME);
    fs::remove_file(&lock_path).unwrap();

    let warning = tokio::time::timeout(Duration::from_secs(2), warning_receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        warning,
        "Session lease heartbeat failed for heartbeat: Session lock is missing or owned by another process. Writes are blocked until the session is reopened."
    );
    assert!(service.has_session_lease("heartbeat"));

    let error = service
        .refresh_session_under_lease(&mut session)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::LeaseHeartbeatFailed));
    assert_eq!(
        error.to_string(),
        "Session lease heartbeat failed; reopen the session to continue"
    );

    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    assert!(service.has_session_lease("heartbeat"));
    assert!(lock_path.exists());
    service
        .refresh_session_under_lease(&mut session)
        .await
        .unwrap();

    service.release_session_lease("heartbeat").await;
    assert!(!service.has_session_lease("heartbeat"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn concurrent_release_and_acquire_do_not_self_conflict() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let service = ticking_service(&data_root);
    let session = service
        .create_session(
            &temp.path().join("project"),
            create_options("racing", "Racing"),
        )
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();

    let ((), acquired) = tokio::join!(
        service.release_session_lease("racing"),
        service.acquire_session_lease(&session, false)
    );
    acquired.unwrap();
    service.release_session_lease("racing").await;
    assert!(!service.has_session_lease("racing"));
    assert!(!session.directory().join(LEASE_FILENAME).exists());
}

#[tokio::test]
async fn with_session_lease_reuses_existing_lease_and_releases_temporary_lease() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let mut session = service
        .create_session(
            &temp.path().join("project"),
            create_options("scoped", "Scoped"),
        )
        .await
        .unwrap();
    let lock_path = session.directory().join(LEASE_FILENAME);

    let id = service
        .with_session_lease(&mut session, false, async |current| {
            assert!(service.has_session_lease("scoped"));
            current.append(user_input("inside")).await?;
            Ok(current.meta().id.clone())
        })
        .await
        .unwrap();
    assert_eq!(id, "scoped");
    assert!(!service.has_session_lease("scoped"));
    assert!(!lock_path.exists());
    assert_eq!(
        event_seqs(
            &service
                .read_events(&session, EventReadOptions::default())
                .await
                .unwrap()
        ),
        [1, 2]
    );

    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    service
        .with_session_lease(&mut session, false, async |current| {
            assert!(service.has_session_lease("scoped"));
            current.append(user_input("second")).await?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(service.has_session_lease("scoped"));
    assert!(lock_path.exists());
    assert_eq!(
        event_seqs(
            &service
                .read_events(&session, EventReadOptions::default())
                .await
                .unwrap()
        ),
        [1, 2, 3]
    );
    service.release_session_lease("scoped").await;
    assert!(!service.has_session_lease("scoped"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn release_session_lease_defers_until_last_use_and_overlapping_uses_keep_lease() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let mut first = service
        .create_session(
            &temp.path().join("project"),
            create_options("shared", "Shared"),
        )
        .await
        .unwrap();
    let mut second = service.open_session_for_mutation("shared").await.unwrap();
    let lock_path = first.directory().join(LEASE_FILENAME);
    let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
    let (finish_sender, finish_receiver) = tokio::sync::oneshot::channel::<()>();

    let first_operation =
        service.with_session_lease(&mut first, false, async move |current: &mut Session| {
            started_sender.send(()).unwrap();
            finish_receiver.await.unwrap();
            current.append(user_input("first")).await?;
            Ok(())
        });
    let controller = async {
        started_receiver.await.unwrap();
        service
            .with_session_lease(&mut second, false, async |current: &mut Session| {
                assert!(service.has_session_lease("shared"));
                assert_eq!(current.meta().id, "shared");
                Ok(())
            })
            .await
            .unwrap();
        assert!(service.has_session_lease("shared"));
        service.release_session_lease("shared").await;
        assert!(service.has_session_lease("shared"));
        assert!(lock_path.exists());
        finish_sender.send(()).unwrap();
    };

    let (first_result, ()) = tokio::join!(first_operation, controller);
    first_result.unwrap();
    assert!(!service.has_session_lease("shared"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn explicit_acquire_during_temporary_use_cancels_deferred_release() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let mut first = service
        .create_session(&temp.path().join("project"), create_options("kept", "Kept"))
        .await
        .unwrap();
    let other = service.open_session_for_mutation("kept").await.unwrap();
    let lock_path = first.directory().join(LEASE_FILENAME);
    let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
    let (finish_sender, finish_receiver) = tokio::sync::oneshot::channel::<()>();

    let temporary =
        service.with_session_lease(&mut first, false, async move |_current: &mut Session| {
            started_sender.send(()).unwrap();
            finish_receiver.await.unwrap();
            Ok(())
        });
    let controller = async {
        started_receiver.await.unwrap();
        service.acquire_session_lease(&other, false).await.unwrap();
        assert!(service.has_session_lease("kept"));
        finish_sender.send(()).unwrap();
    };

    let (temporary_result, ()) = tokio::join!(temporary, controller);
    temporary_result.unwrap();
    assert!(service.has_session_lease("kept"));
    assert!(lock_path.exists());
    service.release_session_lease("kept").await;
    assert!(!service.has_session_lease("kept"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn with_session_lease_rejects_failed_heartbeat_without_calling_operation() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let (warning_sender, mut warning_receiver) = tokio::sync::mpsc::unbounded_channel();
    let service = ticking_service_with_options(
        &data_root,
        SessionServiceOptions {
            host_kind: Some("test".to_owned()),
            on_warning: Some(Arc::new(move |message: &str| {
                let _ = warning_sender.send(message.to_owned());
            })),
            lease_heartbeat_ms: Some(10),
            ..Default::default()
        },
    );
    let mut session = service
        .create_session(
            &temp.path().join("project"),
            create_options("failed-op", "Failed"),
        )
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    fs::remove_file(session.directory().join(LEASE_FILENAME)).unwrap();
    tokio::time::timeout(Duration::from_secs(2), warning_receiver.recv())
        .await
        .unwrap()
        .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_operation = calls.clone();
    let error = service
        .with_session_lease(&mut session, false, async move |_current: &mut Session| {
            calls_for_operation.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::LeaseHeartbeatFailed));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(service.has_session_lease("failed-op"));
    service.release_session_lease("failed-op").await;
    assert!(!service.has_session_lease("failed-op"));
}

#[tokio::test]
async fn with_session_lease_cleans_up_temporary_lease_on_conflict_and_operation_error() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let service = ticking_service(&data_root);
    let other = ticking_service_with_options(
        &data_root,
        SessionServiceOptions {
            host_kind: Some("other".to_owned()),
            ..Default::default()
        },
    );
    let mut conflicted = service
        .create_session(&project_root, create_options("conflict-scoped", "Conflict"))
        .await
        .unwrap();
    let other_handle = other
        .open_session_for_mutation("conflict-scoped")
        .await
        .unwrap();
    other
        .acquire_session_lease(&other_handle, false)
        .await
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_operation = calls.clone();
    let error = service
        .with_session_lease(
            &mut conflicted,
            false,
            async move |_current: &mut Session| {
                calls_for_operation.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap_err();
    let SessionServiceError::SessionLease(lease_error) = &error else {
        panic!("expected SessionLease error, got {error}");
    };
    assert!(lease_error.is_busy());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!service.has_session_lease("conflict-scoped"));
    other.release_session_lease("conflict-scoped").await;

    let mut error_session = service
        .create_session(&project_root, create_options("scoped-error", "Error"))
        .await
        .unwrap();
    let lock_path = error_session.directory().join(LEASE_FILENAME);
    let error = service
        .with_session_lease(&mut error_session, false, async |_current: &mut Session| {
            Err::<(), SessionServiceError>(SessionServiceError::Session(
                SessionManagerError::InvalidSessionId,
            ))
        })
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::InvalidSessionId)
    ));
    assert!(!service.has_session_lease("scoped-error"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn dropped_with_session_lease_future_cleans_up_use_and_releases_lock() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let mut session = service
        .create_session(
            &temp.path().join("project"),
            create_options("scoped-cancel", "Cancelled"),
        )
        .await
        .unwrap();
    let lock_path = session.directory().join(LEASE_FILENAME);
    let (entered_sender, entered_receiver) = tokio::sync::oneshot::channel();
    let (_pending_sender, pending_receiver) = tokio::sync::oneshot::channel::<()>();
    {
        let lease_task =
            service.with_session_lease(&mut session, false, async move |_current: &mut Session| {
                let _ = entered_sender.send(());
                let _ = pending_receiver.await;
                Ok(())
            });
        tokio::pin!(lease_task);
        let cancel = async {
            entered_receiver.await.unwrap();
        };
        tokio::select! {
            result = &mut lease_task => panic!("unexpected completion: {:?}", result.is_ok()),
            _ = cancel => {}
        }
    }
    tokio::time::timeout(Duration::from_secs(2), async {
        while service.has_session_lease("scoped-cancel") || lock_path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!service.has_session_lease("scoped-cancel"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn fork_session_copies_prefix_events_and_attachments() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut source = service
        .create_session(&project_root, create_options("source", "Source"))
        .await
        .unwrap();
    let store = AttachmentStore::new();
    store
        .put(source.directory(), "earlier-image", [1, 2, 3])
        .await
        .unwrap();
    store
        .put(source.directory(), "tool-image", [4, 5])
        .await
        .unwrap();
    store
        .put(source.directory(), "later-image", [9])
        .await
        .unwrap();
    source
        .append(user_input_with_images("earlier image", &["earlier-image"]))
        .await
        .unwrap();
    source
        .append(tool_result_with_images(
            "tool image",
            &["tool-image", "earlier-image"],
        ))
        .await
        .unwrap();
    source
        .append(user_input_with_images("later image", &["later-image"]))
        .await
        .unwrap();

    let ForkResult {
        session: forked,
        copied,
    } = service.fork_session(&mut source, Some(3)).await.unwrap();
    assert_eq!(copied, 2);
    assert_eq!(forked.meta().title, "Fork of Source");
    assert_eq!(forked.meta().forked_from.as_deref(), Some("source"));
    let forked_events = forked.events().load().await.unwrap();
    assert_eq!(forked_events.len(), 3);
    match &forked_events[1].event {
        Event::UserInput { payload } => {
            assert_eq!(payload.text, "earlier image");
            assert_eq!(
                payload.images.as_ref().unwrap()[0].attachment_id,
                "earlier-image"
            );
        }
        other => panic!("expected user.input, got {other:?}"),
    }
    match &forked_events[2].event {
        Event::ToolResult { payload } => {
            assert_eq!(payload.result, "tool image");
            assert_eq!(payload.images.as_ref().unwrap().len(), 2);
        }
        other => panic!("expected tool.result, got {other:?}"),
    }
    assert_eq!(
        store
            .get(forked.directory(), "earlier-image")
            .await
            .unwrap(),
        vec![1, 2, 3]
    );
    assert_eq!(
        store.get(forked.directory(), "tool-image").await.unwrap(),
        vec![4, 5]
    );
    assert!(matches!(
        store.get(forked.directory(), "later-image").await,
        Err(AttachmentStoreError::Io(_))
    ));
    assert_eq!(source.events().load().await.unwrap().len(), 4);
    assert!(!service.has_session_lease("source"));
    assert!(!source.directory().join(LEASE_FILENAME).exists());

    let ForkResult {
        session: full,
        copied: full_copied,
    } = service.fork_session(&mut source, None).await.unwrap();
    assert_eq!(full_copied, 3);
    assert_eq!(full.events().load().await.unwrap().len(), 4);
    for attachment_id in ["earlier-image", "tool-image", "later-image"] {
        assert_eq!(
            store.get(full.directory(), attachment_id).await.unwrap(),
            store.get(source.directory(), attachment_id).await.unwrap()
        );
    }
    assert!(!service.has_session_lease("source"));
}

#[tokio::test]
async fn fork_session_reuses_existing_lease_without_releasing_it() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut source = service
        .create_session(&project_root, create_options("leased-source", "Leased"))
        .await
        .unwrap();
    source.append(user_input("keep lease")).await.unwrap();
    service.acquire_session_lease(&source, false).await.unwrap();
    let lock_path = source.directory().join(LEASE_FILENAME);
    assert!(service.has_session_lease("leased-source"));
    assert!(lock_path.exists());

    let ForkResult {
        session: forked,
        copied,
    } = service.fork_session(&mut source, None).await.unwrap();
    assert_eq!(copied, 1);
    assert_eq!(forked.meta().forked_from.as_deref(), Some("leased-source"));
    assert_eq!(forked.events().load().await.unwrap().len(), 2);
    assert!(service.has_session_lease("leased-source"));
    assert!(lock_path.exists());

    service.release_session_lease("leased-source").await;
    assert!(!service.has_session_lease("leased-source"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn fork_session_cleans_up_forked_session_when_attachment_copy_fails() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut source = service
        .create_session(&project_root, create_options("broken-source", "Broken"))
        .await
        .unwrap();
    let store = AttachmentStore::new();
    store
        .put(source.directory(), "a-good", [7, 7])
        .await
        .unwrap();
    source
        .append(user_input_with_images(
            "broken attachments",
            &["a-good", "z-missing"],
        ))
        .await
        .unwrap();

    let error = service.fork_session(&mut source, None).await.unwrap_err();
    let SessionServiceError::AttachmentStore(AttachmentStoreError::Io(io_error)) = &error else {
        panic!("expected attachment I/O error, got {error:?}");
    };
    assert_eq!(io_error.kind(), std::io::ErrorKind::NotFound);
    assert!(error.source().is_some());
    let sessions = service.list_sessions(Some(&project_root)).await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "broken-source");
    assert_eq!(source.events().load().await.unwrap().len(), 2);
    assert_eq!(
        store.get(source.directory(), "a-good").await.unwrap(),
        vec![7, 7]
    );
    assert!(!service.has_session_lease("broken-source"));
    assert!(!source.directory().join(LEASE_FILENAME).exists());
}

#[tokio::test]
async fn fork_session_temporary_lease_refreshes_stale_source_snapshot() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut source = service
        .create_session(&project_root, create_options("stale-source", "Stale"))
        .await
        .unwrap();
    assert_eq!(source.events().load().await.unwrap().len(), 1);
    let external = service
        .open_session_for_mutation("stale-source")
        .await
        .unwrap();
    external.append(user_input("external write")).await.unwrap();
    assert_eq!(source.events().load().await.unwrap().len(), 1);

    let ForkResult {
        session: forked,
        copied,
    } = service.fork_session(&mut source, None).await.unwrap();
    assert_eq!(copied, 1);
    assert_eq!(source.events().load().await.unwrap().len(), 2);
    let forked_events = forked.events().load().await.unwrap();
    assert_eq!(forked_events.len(), 2);
    match &forked_events[1].event {
        Event::UserInput { payload } => assert_eq!(payload.text, "external write"),
        other => panic!("expected user.input, got {other:?}"),
    }
    assert!(!service.has_session_lease("stale-source"));
}

#[tokio::test]
async fn fork_session_rejects_failed_heartbeat_before_creating_fork() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let (warning_sender, mut warning_receiver) = tokio::sync::mpsc::unbounded_channel();
    let service = ticking_service_with_options(
        &data_root,
        SessionServiceOptions {
            host_kind: Some("test".to_owned()),
            on_warning: Some(Arc::new(move |message: &str| {
                let _ = warning_sender.send(message.to_owned());
            })),
            lease_heartbeat_ms: Some(10),
            ..Default::default()
        },
    );
    let mut source = service
        .create_session(&project_root, create_options("failed-fork", "Failed"))
        .await
        .unwrap();
    source.append(user_input("before failure")).await.unwrap();
    service.acquire_session_lease(&source, false).await.unwrap();
    fs::remove_file(source.directory().join(LEASE_FILENAME)).unwrap();
    tokio::time::timeout(Duration::from_secs(2), warning_receiver.recv())
        .await
        .unwrap()
        .unwrap();

    let error = service.fork_session(&mut source, None).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::LeaseHeartbeatFailed));
    let sessions = service.list_sessions(Some(&project_root)).await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "failed-fork");
    assert!(service.has_session_lease("failed-fork"));
    service.release_session_lease("failed-fork").await;
    assert!(!service.has_session_lease("failed-fork"));
}

#[tokio::test]
async fn rename_session_updates_events_state_and_caller_handle() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("rename-session", "Original"))
        .await
        .unwrap();

    service
        .rename_session(&mut session, "  Renamed Session  ")
        .await
        .unwrap();
    assert_eq!(session.meta().title, "Renamed Session");
    let events = session.events().load().await.unwrap();
    assert_eq!(events.len(), 2);
    match &events[1].event {
        Event::SessionRenamed { payload } => assert_eq!(payload.title, "Renamed Session"),
        other => panic!("expected session.renamed, got {other:?}"),
    }
    assert_eq!(session.meta().updated_at, events[1].ts);
    let state = read_session_state(session.directory()).await;
    assert_eq!(state.title.as_deref(), Some("Renamed Session"));
    let listed = service.list_sessions(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Renamed Session");
    assert!(!service.has_session_lease("rename-session"));
    assert!(!session.directory().join(LEASE_FILENAME).exists());

    let error = service
        .rename_session(&mut session, "   ")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::EmptySessionTitle)
    ));
    assert_eq!(session.meta().title, "Renamed Session");
    assert_eq!(session.events().load().await.unwrap().len(), 2);
    assert!(!service.has_session_lease("rename-session"));
    assert!(!session.directory().join(LEASE_FILENAME).exists());
}

#[tokio::test]
async fn archive_session_updates_archived_state_and_listing() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("archive-session", "Archive Me"),
        )
        .await
        .unwrap();

    service.archive_session(&mut session, true).await.unwrap();
    assert!(session.meta().archived);
    let events = session.events().load().await.unwrap();
    assert_eq!(events.len(), 2);
    match &events[1].event {
        Event::SessionArchived { payload } => assert!(payload.archived),
        other => panic!("expected session.archived, got {other:?}"),
    }
    assert_eq!(session.meta().updated_at, events[1].ts);
    let state = read_session_state(session.directory()).await;
    assert_eq!(state.archived, Some(true));
    assert!(
        service
            .list_sessions_page(&project_root, SessionListPageOptions::default())
            .await
            .items
            .is_empty()
    );
    let archived = service
        .list_archived_sessions_page(ArchivedSessionsPageOptions::default())
        .await;
    assert_eq!(archived.items.len(), 1);
    assert_eq!(archived.items[0].id, "archive-session");
    assert!(archived.items[0].archived);
    assert!(!service.has_session_lease("archive-session"));
    assert!(!session.directory().join(LEASE_FILENAME).exists());

    service.archive_session(&mut session, false).await.unwrap();
    assert!(!session.meta().archived);
    let events = session.events().load().await.unwrap();
    assert_eq!(events.len(), 3);
    match &events[2].event {
        Event::SessionArchived { payload } => assert!(!payload.archived),
        other => panic!("expected session.archived, got {other:?}"),
    }
    let state = read_session_state(session.directory()).await;
    assert_eq!(state.archived, Some(false));
    let active = service
        .list_sessions_page(&project_root, SessionListPageOptions::default())
        .await;
    assert_eq!(active.items.len(), 1);
    assert_eq!(active.items[0].id, "archive-session");
    assert!(
        service
            .list_archived_sessions_page(ArchivedSessionsPageOptions::default())
            .await
            .items
            .is_empty()
    );
    assert!(!service.has_session_lease("archive-session"));
    assert!(!session.directory().join(LEASE_FILENAME).exists());
}

#[tokio::test]
async fn management_mutation_reuses_existing_lease_and_refreshes_stale_snapshot() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("managed-session", "Before External"),
        )
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let external = service
        .open_session_for_mutation("managed-session")
        .await
        .unwrap();
    external.append(user_input("external write")).await.unwrap();
    assert_eq!(session.events().load().await.unwrap().len(), 1);

    service
        .rename_session(&mut session, "After External")
        .await
        .unwrap();
    let events = session.events().load().await.unwrap();
    assert_eq!(events.len(), 3);
    match &events[1].event {
        Event::UserInput { payload } => assert_eq!(payload.text, "external write"),
        other => panic!("expected user.input, got {other:?}"),
    }
    match &events[2].event {
        Event::SessionRenamed { payload } => assert_eq!(payload.title, "After External"),
        other => panic!("expected session.renamed, got {other:?}"),
    }
    assert_eq!(session.meta().title, "After External");
    assert!(service.has_session_lease("managed-session"));
    let lock_path = session.directory().join(LEASE_FILENAME);
    assert!(lock_path.exists());

    service.release_session_lease("managed-session").await;
    assert!(!service.has_session_lease("managed-session"));
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn restore_archived_session_restores_session_and_rejects_active_session() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("restore-session", "Restore Me"),
        )
        .await
        .unwrap();
    service.archive_session(&mut session, true).await.unwrap();
    assert!(session.meta().archived);

    let restored = service
        .restore_archived_session("restore-se")
        .await
        .unwrap();
    assert_eq!(restored.meta().id, "restore-session");
    assert_eq!(restored.meta().title, "Restore Me");
    assert!(!restored.meta().archived);
    let events = restored.events().load().await.unwrap();
    assert_eq!(events.len(), 3);
    match &events[2].event {
        Event::SessionArchived { payload } => assert!(!payload.archived),
        other => panic!("expected session.archived, got {other:?}"),
    }
    assert_eq!(restored.meta().updated_at, events[2].ts);
    let state = read_session_state(restored.directory()).await;
    assert_eq!(state.archived, Some(false));
    let active = service
        .list_sessions_page(&project_root, SessionListPageOptions::default())
        .await;
    assert_eq!(active.items.len(), 1);
    assert_eq!(active.items[0].id, "restore-session");
    assert!(
        service
            .list_archived_sessions_page(ArchivedSessionsPageOptions::default())
            .await
            .items
            .is_empty()
    );
    assert!(!service.has_session_lease("restore-session"));
    assert!(!restored.directory().join(LEASE_FILENAME).exists());

    let error = service
        .restore_archived_session("restore-session")
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionNotArchived));
    assert_eq!(error.to_string(), "Session is not archived");
    assert!(error.source().is_none());
    let current = service
        .open_session_for_mutation("restore-session")
        .await
        .unwrap();
    assert_eq!(current.events().load().await.unwrap().len(), 3);
    assert!(!service.has_session_lease("restore-session"));
    assert!(!restored.directory().join(LEASE_FILENAME).exists());
}

#[tokio::test]
async fn delete_archived_session_rejects_active_session_without_deleting() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("active-session", "Not Archived"),
        )
        .await
        .unwrap();

    let error = service
        .delete_archived_session("active-session")
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionNotArchived));
    assert!(session.directory().exists());
    let listed = service.list_sessions(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "active-session");
    assert!(!service.has_session_lease("active-session"));
    assert!(!session.directory().join(LEASE_FILENAME).exists());
}

#[tokio::test]
async fn delete_archived_session_deletes_session_and_releases_lease() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("deleted-session", "To Delete"),
        )
        .await
        .unwrap();
    service.archive_session(&mut session, true).await.unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    assert!(service.has_session_lease("deleted-session"));

    let deleted = service.delete_archived_session("deleted-se").await.unwrap();
    assert_eq!(deleted.meta().id, "deleted-session");
    assert_eq!(deleted.meta().title, "To Delete");
    assert!(deleted.meta().archived);
    let directory = session.directory().to_path_buf();
    assert!(!directory.exists());
    assert!(!directory.join(LEASE_FILENAME).exists());
    assert!(service.list_sessions(Some(&project_root)).await.is_empty());
    assert!(!service.has_session_lease("deleted-session"));

    let error = service
        .delete_archived_session("deleted-session")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
    assert!(!service.has_session_lease("deleted-session"));
}

#[tokio::test]
async fn delete_session_deletes_session_and_rejects_prefix_id() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("full-id-session", "Delete Me"),
        )
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let directory = session.directory().to_path_buf();
    assert!(directory.join(LEASE_FILENAME).exists());

    let prefix_error = service.delete_session("full-id").await.unwrap_err();
    assert!(matches!(
        prefix_error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
    assert!(directory.exists());
    assert_eq!(service.list_sessions(Some(&project_root)).await.len(), 1);
    assert!(service.has_session_lease("full-id-session"));

    service.delete_session("full-id-session").await.unwrap();
    assert!(!directory.exists());
    assert!(!directory.join(LEASE_FILENAME).exists());
    assert!(service.list_sessions(Some(&project_root)).await.is_empty());
    assert!(!service.has_session_lease("full-id-session"));

    let missing_error = service.delete_session("full-id-session").await.unwrap_err();
    assert!(matches!(
        missing_error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
    assert!(!service.has_session_lease("full-id-session"));
}

#[tokio::test]
async fn delete_sessions_reports_partial_failures_and_continues() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let first = service
        .create_session(&project_root, create_options("batch-a", "Batch A"))
        .await
        .unwrap();
    let second = service
        .create_session(&project_root, create_options("batch-b", "Batch B"))
        .await
        .unwrap();
    let first_directory = first.directory().to_path_buf();
    let second_directory = second.directory().to_path_buf();
    let session_ids = vec![
        "batch-a".to_owned(),
        "missing-batch".to_owned(),
        "batch-b".to_owned(),
    ];

    let result = service.delete_sessions(&session_ids, false).await;
    assert_eq!(
        result.deleted,
        vec!["batch-a".to_owned(), "batch-b".to_owned()]
    );
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.failed[0].id, "missing-batch");
    assert_eq!(
        result.failed[0].error,
        "Session missing-batch does not exist"
    );
    assert!(!first_directory.exists());
    assert!(!second_directory.exists());
    assert!(service.list_sessions(Some(&project_root)).await.is_empty());
    assert!(!service.has_session_lease("batch-a"));
    assert!(!service.has_session_lease("batch-b"));
}

#[tokio::test]
async fn delete_sessions_force_takes_over_foreign_lease() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let service = ticking_service(&data_root);
    let other = ticking_service(&data_root);
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("forced-session", "Forced Delete"),
        )
        .await
        .unwrap();
    let directory = session.directory().to_path_buf();
    let foreign = other
        .open_session_for_mutation("forced-session")
        .await
        .unwrap();
    other.acquire_session_lease(&foreign, false).await.unwrap();
    assert!(other.has_session_lease("forced-session"));
    assert!(directory.join(LEASE_FILENAME).exists());

    let blocked = service
        .delete_sessions(&["forced-session".to_owned()], false)
        .await;
    assert!(blocked.deleted.is_empty());
    assert_eq!(blocked.failed.len(), 1);
    assert_eq!(blocked.failed[0].id, "forced-session");
    assert!(!blocked.failed[0].error.is_empty());
    assert!(directory.exists());
    assert!(!service.has_session_lease("forced-session"));
    assert!(other.has_session_lease("forced-session"));

    let forced = service
        .delete_sessions(&["forced-session".to_owned()], true)
        .await;
    assert_eq!(forced.deleted, vec!["forced-session".to_owned()]);
    assert!(forced.failed.is_empty());
    assert!(!directory.exists());
    assert!(!service.has_session_lease("forced-session"));

    other.release_session_lease("forced-session").await;
    assert!(!other.has_session_lease("forced-session"));
}

#[tokio::test]
async fn discard_empty_session_deletes_session_with_only_created_and_mode_switched() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("empty-session", "Empty Session"),
        )
        .await
        .unwrap();
    session
        .append(NewEvent::new(Event::ModeSwitched {
            payload: ModeSwitchedPayload {
                from: Mode::Standard,
                to: Mode::Creator,
            },
        }))
        .await
        .unwrap();
    session.events().close().await;
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    assert!(service.has_session_lease("empty-session"));
    let directory = session.directory().to_path_buf();
    assert!(directory.join(LEASE_FILENAME).exists());

    assert!(
        service
            .discard_empty_session("empty-session")
            .await
            .unwrap()
    );
    assert!(!directory.exists());
    assert!(!directory.join(LEASE_FILENAME).exists());
    assert!(service.list_sessions(Some(&project_root)).await.is_empty());
    assert!(!service.has_session_lease("empty-session"));

    let error = service
        .discard_empty_session("empty-session")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
}

#[tokio::test]
async fn discard_empty_session_rejects_prefix_and_keeps_session() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("prefix-empty-session", "Prefix Empty"),
        )
        .await
        .unwrap();
    session.events().close().await;
    let directory = session.directory().to_path_buf();

    let error = service
        .discard_empty_session("prefix-empty")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
    assert!(directory.exists());
    let listed = service.list_sessions(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "prefix-empty-session");
    assert!(!service.has_session_lease("prefix-empty-session"));

    assert!(
        service
            .discard_empty_session("prefix-empty-session")
            .await
            .unwrap()
    );
    assert!(!directory.exists());
    assert!(!service.has_session_lease("prefix-empty-session"));
}

#[tokio::test]
async fn discard_empty_session_keeps_sessions_with_activity_or_explicit_actions() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let active = service
        .create_session(&project_root, create_options("active-session", "Active"))
        .await
        .unwrap();
    active.append(user_input("hello")).await.unwrap();
    service.acquire_session_lease(&active, false).await.unwrap();
    assert!(
        !service
            .discard_empty_session("active-session")
            .await
            .unwrap()
    );
    assert!(active.directory().exists());
    assert!(service.has_session_lease("active-session"));
    let listed = service.list_sessions(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "active-session");
    service.release_session_lease("active-session").await;

    let mut renamed = service
        .create_session(&project_root, create_options("renamed-session", "Before"))
        .await
        .unwrap();
    service
        .rename_session(&mut renamed, "Explicit Name")
        .await
        .unwrap();
    assert!(
        !service
            .discard_empty_session("renamed-session")
            .await
            .unwrap()
    );
    assert!(renamed.directory().exists());
    assert!(!service.has_session_lease("renamed-session"));
    let listed = service.list_sessions(Some(&project_root)).await;
    assert!(
        listed
            .iter()
            .any(|meta| meta.id == "renamed-session" && meta.title == "Explicit Name")
    );

    let mut archived = service
        .create_session(
            &project_root,
            create_options("archived-session", "Archived"),
        )
        .await
        .unwrap();
    service.archive_session(&mut archived, true).await.unwrap();
    assert!(
        !service
            .discard_empty_session("archived-session")
            .await
            .unwrap()
    );
    assert!(archived.directory().exists());
    assert!(!service.has_session_lease("archived-session"));
    let state = read_session_state(archived.directory()).await;
    assert_eq!(state.archived, Some(true));
}

#[tokio::test]
async fn discard_empty_session_reports_corrupt_stream_and_preserves_directory() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("corrupt-empty", "Corrupt Empty"),
        )
        .await
        .unwrap();
    session.events().close().await;
    let stream_path = session.directory().join(STREAM_FILENAME);
    let content = fs::read_to_string(&stream_path).unwrap();
    fs::write(&stream_path, format!("{content}not-json\n")).unwrap();

    let error = service
        .discard_empty_session("corrupt-empty")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Session(SessionManagerError::EventStore(_))
    ));
    assert!(error.source().is_some());
    assert!(session.directory().exists());
    assert!(!service.has_session_lease("corrupt-empty"));
}

#[tokio::test]
async fn lease_session_registry_tracks_acquire_idempotency_and_deferred_release() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("handle-session", "Handle Session"),
        )
        .await
        .unwrap();
    assert!(
        service
            .get_session_lease_session("handle-session")
            .is_none()
    );

    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let leased = service
        .get_session_lease_session("handle-session")
        .expect("lease session handle");
    assert_eq!(leased.meta().id, "handle-session");
    assert_eq!(leased.directory(), session.directory());
    leased
        .append(user_input("from lease handle"))
        .await
        .unwrap();
    assert_eq!(session.events().load().await.unwrap().len(), 2);
    leased.events().close().await;

    let other = service
        .open_session_for_mutation("handle-session")
        .await
        .unwrap();
    service.acquire_session_lease(&other, false).await.unwrap();
    assert!(
        service
            .get_session_lease_session("handle-session")
            .is_some()
    );

    let lock_path = session.directory().join(LEASE_FILENAME);
    service
        .with_session_lease(&mut session, false, async |_current| {
            service.release_session_lease("handle-session").await;
            assert!(service.has_session_lease("handle-session"));
            assert!(
                service
                    .get_session_lease_session("handle-session")
                    .is_some()
            );
            Ok(())
        })
        .await
        .unwrap();
    assert!(!service.has_session_lease("handle-session"));
    assert!(
        service
            .get_session_lease_session("handle-session")
            .is_none()
    );
    assert!(!lock_path.exists());
}

#[tokio::test]
async fn refresh_and_temporary_lease_sync_registry_metadata() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");

    let mut temporary = service
        .create_session(
            &project_root,
            create_options("temp-registry", "Temp Registry"),
        )
        .await
        .unwrap();
    let mut external = service
        .open_session_for_mutation("temp-registry")
        .await
        .unwrap();
    service
        .manager()
        .archive(&mut external, true)
        .await
        .unwrap();
    service
        .with_session_lease(&mut temporary, false, async |current| {
            assert!(current.meta().archived);
            let registry = service
                .get_session_lease_session("temp-registry")
                .expect("temporary lease registry handle");
            assert!(registry.meta().archived);
            Ok(())
        })
        .await
        .unwrap();
    assert!(service.get_session_lease_session("temp-registry").is_none());

    let mut leased = service
        .create_session(
            &project_root,
            create_options("refresh-registry", "Refresh Registry"),
        )
        .await
        .unwrap();
    service.acquire_session_lease(&leased, false).await.unwrap();
    assert!(
        !service
            .get_session_lease_session("refresh-registry")
            .unwrap()
            .meta()
            .archived
    );
    let mut external = service
        .open_session_for_mutation("refresh-registry")
        .await
        .unwrap();
    service
        .manager()
        .archive(&mut external, true)
        .await
        .unwrap();
    service
        .refresh_session_under_lease(&mut leased)
        .await
        .unwrap();
    assert!(leased.meta().archived);
    assert!(
        service
            .get_session_lease_session("refresh-registry")
            .unwrap()
            .meta()
            .archived
    );
    service.release_session_lease("refresh-registry").await;
    assert!(
        service
            .get_session_lease_session("refresh-registry")
            .is_none()
    );
}

#[tokio::test]
async fn management_by_id_reuses_leased_handle_and_restore_updates_registry() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("registry-restore", "Registry Restore"),
        )
        .await
        .unwrap();
    service.archive_session(&mut session, true).await.unwrap();
    assert!(session.meta().archived);
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    assert!(
        service
            .get_session_lease_session("registry-restore")
            .unwrap()
            .meta()
            .archived
    );

    let restored = service
        .restore_archived_session("registry-restore")
        .await
        .unwrap();
    assert!(!restored.meta().archived);
    let registry_after = service
        .get_session_lease_session("registry-restore")
        .unwrap();
    assert!(!registry_after.meta().archived);
    assert!(service.has_session_lease("registry-restore"));
    let events = registry_after.events().load().await.unwrap();
    assert!(matches!(
        events.last().map(|record| &record.event),
        Some(Event::SessionArchived { payload }) if !payload.archived
    ));
    assert_eq!(session.events().load().await.unwrap().len(), events.len());
    assert!(session.meta().archived);

    service.release_session_lease("registry-restore").await;
    assert!(
        service
            .get_session_lease_session("registry-restore")
            .is_none()
    );
}

#[tokio::test]
async fn delete_session_closes_leased_handle_events_and_clears_registry() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(
            &project_root,
            create_options("delete-leased", "Delete Leased"),
        )
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let leased = service
        .get_session_lease_session("delete-leased")
        .expect("leased handle before delete");
    leased.append(user_input("still writing")).await.unwrap();
    let directory = session.directory().to_path_buf();

    service.delete_session("delete-leased").await.unwrap();
    assert!(!directory.exists());
    assert!(!directory.join(LEASE_FILENAME).exists());
    assert!(!service.has_session_lease("delete-leased"));
    assert!(service.get_session_lease_session("delete-leased").is_none());
}

#[tokio::test]
async fn dispose_flushes_closes_leased_handles_and_releases_all_leases() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session_a = service
        .create_session(&project_root, create_options("dispose-a", "Dispose A"))
        .await
        .unwrap();
    let session_b = service
        .create_session(&project_root, create_options("dispose-b", "Dispose B"))
        .await
        .unwrap();
    service
        .acquire_session_lease(&session_a, false)
        .await
        .unwrap();
    service
        .acquire_session_lease(&session_b, false)
        .await
        .unwrap();
    let leased_a = service.get_session_lease_session("dispose-a").unwrap();
    leased_a.append(user_input("before dispose")).await.unwrap();
    let leased_b = service.get_session_lease_session("dispose-b").unwrap();
    leased_b
        .append(user_input("also before dispose"))
        .await
        .unwrap();
    let lock_a = session_a.directory().join(LEASE_FILENAME);
    let lock_b = session_b.directory().join(LEASE_FILENAME);
    assert!(lock_a.exists());
    assert!(lock_b.exists());

    service.dispose().await;
    assert!(!service.has_session_lease("dispose-a"));
    assert!(!service.has_session_lease("dispose-b"));
    assert!(service.get_session_lease_session("dispose-a").is_none());
    assert!(service.get_session_lease_session("dispose-b").is_none());
    assert!(!lock_a.exists());
    assert!(!lock_b.exists());
    assert!(session_a.directory().exists());
    assert!(session_b.directory().exists());

    let reopened_a = service.open_session("dispose-a").await.unwrap();
    let events_a = reopened_a.events().load().await.unwrap();
    assert_eq!(events_a.len(), 2);
    assert!(
        matches!(&events_a[1].event, Event::UserInput { payload } if payload.text == "before dispose")
    );
    let reopened_b = service.open_session("dispose-b").await.unwrap();
    let events_b = reopened_b.events().load().await.unwrap();
    assert_eq!(events_b.len(), 2);
    assert!(
        matches!(&events_b[1].event, Event::UserInput { payload } if payload.text == "also before dispose")
    );

    service.dispose().await;
    assert!(!service.has_session_lease("dispose-a"));
}

#[tokio::test]
async fn dispose_waits_for_active_use_and_concurrent_calls_wait() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let service = Arc::new(ticking_service(&data_root));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("dispose-wait", "Dispose Wait"),
        )
        .await
        .unwrap();
    let mut rejected = service
        .create_session(
            &project_root,
            create_options("dispose-reject", "Dispose Reject"),
        )
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let lock_path = session.directory().join(LEASE_FILENAME);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let op_service = Arc::clone(&service);
    let op_handle = tokio::spawn(async move {
        op_service
            .with_session_lease(&mut session, false, async |current| {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                current.append(user_input("during dispose")).await?;
                Ok(())
            })
            .await
            .unwrap();
    });
    entered_rx.await.unwrap();

    let dispose_service = Arc::clone(&service);
    let dispose_handle = tokio::spawn(async move { dispose_service.dispose().await });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match service
                .with_session_lease(&mut rejected, false, async |_| Ok(()))
                .await
            {
                Err(SessionServiceError::Disposed) => break,
                Ok(()) => tokio::task::yield_now().await,
                Err(error) => panic!("unexpected error: {error}"),
            }
        }
    })
    .await
    .unwrap();
    assert!(!dispose_handle.is_finished());
    assert!(service.has_session_lease("dispose-wait"));
    assert!(service.get_session_lease_session("dispose-wait").is_some());
    assert!(lock_path.exists());

    let second_service = Arc::clone(&service);
    let second_dispose = tokio::spawn(async move { second_service.dispose().await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!dispose_handle.is_finished());
    assert!(!second_dispose.is_finished());

    release_tx.send(()).unwrap();
    op_handle.await.unwrap();
    dispose_handle.await.unwrap();
    second_dispose.await.unwrap();
    assert!(!service.has_session_lease("dispose-wait"));
    assert!(service.get_session_lease_session("dispose-wait").is_none());
    assert!(!lock_path.exists());
    assert!(!service.has_session_lease("dispose-reject"));
}

#[tokio::test]
async fn dispose_rejects_new_leases_and_write_operations_but_allows_reads() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("after-dispose", "After Dispose"),
        )
        .await
        .unwrap();
    service.dispose().await;

    let error = service
        .acquire_session_lease(&session, false)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Disposed));
    assert_eq!(error.to_string(), "Core is disposed");
    assert!(error.source().is_none());

    let called = Arc::new(AtomicUsize::new(0));
    let called_for_op = Arc::clone(&called);
    let error = service
        .with_session_lease(&mut session, false, async move |_| {
            called_for_op.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Disposed));
    assert_eq!(called.load(Ordering::SeqCst), 0);

    assert!(matches!(
        service
            .rename_session(&mut session, "Nope")
            .await
            .unwrap_err(),
        SessionServiceError::Disposed
    ));
    assert!(matches!(
        service
            .archive_session(&mut session, true)
            .await
            .unwrap_err(),
        SessionServiceError::Disposed
    ));
    assert!(matches!(
        service.fork_session(&mut session, None).await.unwrap_err(),
        SessionServiceError::Disposed
    ));
    assert!(matches!(
        service.delete_session("after-dispose").await.unwrap_err(),
        SessionServiceError::Disposed
    ));
    assert!(matches!(
        service
            .discard_empty_session("after-dispose")
            .await
            .unwrap_err(),
        SessionServiceError::Disposed
    ));
    assert!(session.directory().exists());
    let state = read_session_state(session.directory()).await;
    assert_eq!(state.title, None);
    assert_eq!(state.archived, None);

    let listed = service.list_sessions(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "After Dispose");
    let reopened = service.open_session("after-dispose").await.unwrap();
    let events = reopened.events().load().await.unwrap();
    assert_eq!(events.len(), 1);
    assert!(matches!(&events[0].event, Event::SessionCreated { .. }));
    service.dispose().await;
}

#[tokio::test]
async fn dispose_completes_when_active_use_future_is_aborted() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let service = Arc::new(ticking_service(&data_root));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(
            &project_root,
            create_options("dispose-abort", "Dispose Abort"),
        )
        .await
        .unwrap();
    let mut rejected = service
        .create_session(
            &project_root,
            create_options("dispose-abort-reject", "Dispose Abort Reject"),
        )
        .await
        .unwrap();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let lock_path = session.directory().join(LEASE_FILENAME);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let op_service = Arc::clone(&service);
    let op_handle = tokio::spawn(async move {
        op_service
            .with_session_lease(&mut session, false, async |_| {
                entered_tx.send(()).unwrap();
                std::future::pending::<Result<(), SessionServiceError>>().await
            })
            .await
    });
    entered_rx.await.unwrap();

    let dispose_service = Arc::clone(&service);
    let dispose_handle = tokio::spawn(async move { dispose_service.dispose().await });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match service
                .with_session_lease(&mut rejected, false, async |_| Ok(()))
                .await
            {
                Err(SessionServiceError::Disposed) => break,
                Ok(()) => tokio::task::yield_now().await,
                Err(error) => panic!("unexpected error: {error}"),
            }
        }
    })
    .await
    .unwrap();
    assert!(!dispose_handle.is_finished());

    op_handle.abort();
    let join_result = op_handle.await;
    assert!(join_result.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(2), dispose_handle)
        .await
        .unwrap()
        .unwrap();
    assert!(!service.has_session_lease("dispose-abort"));
    assert!(service.get_session_lease_session("dispose-abort").is_none());
    assert!(!lock_path.exists());
}

#[test]
fn approved_scopes_for_shares_one_lazy_set_per_session() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let first = service.approved_scopes_for("scope-session-a");
    let second = service.approved_scopes_for("scope-session-a");
    let other = service.approved_scopes_for("scope-session-b");
    assert!(Arc::ptr_eq(&first, &second));
    assert!(!Arc::ptr_eq(&first, &other));
    assert!(first.lock().unwrap().is_empty());
    assert!(other.lock().unwrap().is_empty());

    first.lock().unwrap().insert("bash:git status".to_owned());
    assert!(second.lock().unwrap().contains("bash:git status"));
    assert!(other.lock().unwrap().is_empty());
}

#[tokio::test]
async fn delete_session_and_batch_delete_forget_approved_scopes() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    for (id, title) in [
        ("forget-one", "Forget One"),
        ("forget-two", "Forget Two"),
        ("forget-three", "Forget Three"),
    ] {
        service
            .create_session(&project_root, create_options(id, title))
            .await
            .unwrap();
    }
    let (one_scopes, one_weak) = seed_approved_scopes(&service, "forget-one", "bash:git status");
    let (two_scopes, two_weak) = seed_approved_scopes(&service, "forget-two", "read");
    let (three_scopes, three_weak) = seed_approved_scopes(&service, "forget-three", "edit");
    let (missing_scopes, missing_weak) =
        seed_approved_scopes(&service, "keep-missing", "bash:cargo test");

    service.delete_session("forget-one").await.unwrap();
    assert_approved_scopes_forgotten(&service, "forget-one", one_scopes, one_weak);

    let result = service
        .delete_sessions(
            &[
                "forget-two".to_owned(),
                "keep-missing".to_owned(),
                "forget-three".to_owned(),
            ],
            false,
        )
        .await;
    assert_eq!(
        result.deleted,
        vec!["forget-two".to_owned(), "forget-three".to_owned()]
    );
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.failed[0].id, "keep-missing");
    assert!(!result.failed[0].error.is_empty());
    assert!(
        service
            .approved_scopes_for("keep-missing")
            .lock()
            .unwrap()
            .contains("bash:cargo test")
    );
    assert!(missing_weak.upgrade().is_some());
    drop(missing_scopes);
    assert_approved_scopes_forgotten(&service, "forget-two", two_scopes, two_weak);
    assert_approved_scopes_forgotten(&service, "forget-three", three_scopes, three_weak);
}

#[tokio::test]
async fn archive_delete_and_empty_discard_forget_scopes_only_when_removed() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");

    let mut archived = service
        .create_session(
            &project_root,
            create_options("scopes-archived", "Scopes Archived"),
        )
        .await
        .unwrap();
    let (archived_scopes, archived_weak) =
        seed_approved_scopes(&service, "scopes-archived", "bash:cargo build");
    service.archive_session(&mut archived, true).await.unwrap();
    assert!(archived_scopes.lock().unwrap().contains("bash:cargo build"));
    assert!(archived_weak.upgrade().is_some());
    service
        .delete_archived_session("scopes-archived")
        .await
        .unwrap();
    assert_approved_scopes_forgotten(&service, "scopes-archived", archived_scopes, archived_weak);

    let active = service
        .create_session(
            &project_root,
            create_options("scopes-active", "Scopes Active"),
        )
        .await
        .unwrap();
    let (active_scopes, active_weak) = seed_approved_scopes(&service, "scopes-active", "read");
    let error = service
        .delete_archived_session("scopes-active")
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionNotArchived));
    assert!(active_scopes.lock().unwrap().contains("read"));
    assert!(active_weak.upgrade().is_some());
    assert!(active.directory().exists());

    service
        .create_session(
            &project_root,
            create_options("scopes-empty", "Scopes Empty"),
        )
        .await
        .unwrap();
    let (empty_scopes, empty_weak) = seed_approved_scopes(&service, "scopes-empty", "edit");
    assert!(service.discard_empty_session("scopes-empty").await.unwrap());
    assert_approved_scopes_forgotten(&service, "scopes-empty", empty_scopes, empty_weak);

    let busy = service
        .create_session(&project_root, create_options("scopes-busy", "Scopes Busy"))
        .await
        .unwrap();
    let (busy_scopes, busy_weak) = seed_approved_scopes(&service, "scopes-busy", "bash:ls");
    busy.append(user_input("real activity")).await.unwrap();
    assert!(!service.discard_empty_session("scopes-busy").await.unwrap());
    assert!(busy_scopes.lock().unwrap().contains("bash:ls"));
    assert!(busy_weak.upgrade().is_some());
    assert!(
        service
            .approved_scopes_for("scopes-busy")
            .lock()
            .unwrap()
            .contains("bash:ls")
    );
}

#[tokio::test]
async fn dispose_clears_approved_scopes_while_held_handles_keep_their_set() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let (scopes, weak) = seed_approved_scopes(&service, "dispose-scope", "bash:ls");

    service.dispose().await;
    assert!(scopes.lock().unwrap().contains("bash:ls"));
    let fresh = service.approved_scopes_for("dispose-scope");
    assert!(fresh.lock().unwrap().is_empty());
    assert!(!Arc::ptr_eq(&scopes, &fresh));
    drop(scopes);
    assert!(weak.upgrade().is_none());
}

#[tokio::test]
async fn management_operations_reject_session_with_running_tasks() {
    let temp = tempdir().unwrap();
    let background_tasks = Arc::new(BackgroundTaskManager::default());
    let subagent_tasks = hanging_subagent_manager();
    let options = SessionServiceOptions {
        background_tasks: Some(Arc::clone(&background_tasks)),
        subagent_tasks: Some(Arc::clone(&subagent_tasks)),
        ..Default::default()
    };
    let service = ticking_service_with_options(&temp.path().join("data"), options);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let mut session = service
        .create_session(&project_root, create_options("busy-tasks", "Busy Tasks"))
        .await
        .unwrap();
    let context = ToolContext::new("busy-tasks", &project_root);
    let background_id = background_tasks
        .start(
            &long_background_command(),
            &context,
            &background_shell_options(),
            None,
        )
        .await
        .unwrap();
    assert!(background_tasks.has_running("busy-tasks"));

    let errors = [
        service
            .rename_session(&mut session, "Renamed")
            .await
            .unwrap_err(),
        service
            .archive_session(&mut session, true)
            .await
            .unwrap_err(),
        service.delete_session("busy-tasks").await.unwrap_err(),
        service
            .discard_empty_session("busy-tasks")
            .await
            .unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(error, SessionServiceError::SessionHasRunningTasks));
        assert_eq!(error.to_string(), "Session has running background tasks");
        assert!(error.source().is_none());
    }
    assert_eq!(session.meta().title, "Busy Tasks");
    assert!(!session.meta().archived);
    assert!(session.directory().exists());
    let batch = service
        .delete_sessions(&["busy-tasks".to_owned()], false)
        .await;
    assert!(batch.deleted.is_empty());
    assert_eq!(batch.failed.len(), 1);
    assert_eq!(batch.failed[0].id, "busy-tasks");
    assert_eq!(
        batch.failed[0].error,
        "Session has running background tasks"
    );

    background_tasks
        .stop("busy-tasks", &background_id)
        .await
        .unwrap();
    assert!(!background_tasks.has_running("busy-tasks"));
    let subagent_id = subagent_tasks.start("work", &context).await.unwrap();
    assert!(subagent_tasks.has_running("busy-tasks"));
    let error = service
        .rename_session(&mut session, "Still Busy")
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionHasRunningTasks));
    let error = service.delete_session("busy-tasks").await.unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionHasRunningTasks));
    assert!(session.directory().exists());

    subagent_tasks
        .stop("busy-tasks", &subagent_id)
        .await
        .unwrap();
    assert!(!subagent_tasks.has_running("busy-tasks"));
    service
        .rename_session(&mut session, "Renamed")
        .await
        .unwrap();
    assert_eq!(session.meta().title, "Renamed");
    service.dispose().await;
}

#[tokio::test]
async fn delete_discard_paths_forget_tasks_and_dispose_closes_managers() {
    let temp = tempdir().unwrap();
    let background_tasks = Arc::new(BackgroundTaskManager::default());
    let subagent_tasks = hanging_subagent_manager();
    let options = SessionServiceOptions {
        background_tasks: Some(Arc::clone(&background_tasks)),
        subagent_tasks: Some(Arc::clone(&subagent_tasks)),
        ..Default::default()
    };
    let service = ticking_service_with_options(&temp.path().join("data"), options);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();

    service
        .create_session(
            &project_root,
            create_options("tasks-delete", "Tasks Delete"),
        )
        .await
        .unwrap();
    start_settled_background(&background_tasks, "tasks-delete", &project_root).await;
    start_settled_subagent(&subagent_tasks, "tasks-delete", &project_root).await;
    assert_eq!(background_tasks.list("tasks-delete").len(), 1);
    assert_eq!(subagent_tasks.list("tasks-delete").len(), 1);
    service.delete_session("tasks-delete").await.unwrap();
    assert!(background_tasks.list("tasks-delete").is_empty());
    assert!(subagent_tasks.list("tasks-delete").is_empty());

    let mut archived = service
        .create_session(
            &project_root,
            create_options("tasks-archived", "Tasks Archived"),
        )
        .await
        .unwrap();
    service.archive_session(&mut archived, true).await.unwrap();
    start_settled_subagent(&subagent_tasks, "tasks-archived", &project_root).await;
    service
        .delete_archived_session("tasks-archived")
        .await
        .unwrap();
    assert!(subagent_tasks.list("tasks-archived").is_empty());

    service
        .create_session(&project_root, create_options("tasks-batch", "Tasks Batch"))
        .await
        .unwrap();
    start_settled_subagent(&subagent_tasks, "tasks-batch", &project_root).await;
    let batch = service
        .delete_sessions(&["tasks-batch".to_owned()], false)
        .await;
    assert_eq!(batch.deleted, vec!["tasks-batch".to_owned()]);
    assert!(batch.failed.is_empty());
    assert!(subagent_tasks.list("tasks-batch").is_empty());

    service
        .create_session(&project_root, create_options("tasks-empty", "Tasks Empty"))
        .await
        .unwrap();
    start_settled_background(&background_tasks, "tasks-empty", &project_root).await;
    assert!(service.discard_empty_session("tasks-empty").await.unwrap());
    assert!(background_tasks.list("tasks-empty").is_empty());

    let busy = service
        .create_session(&project_root, create_options("tasks-busy", "Tasks Busy"))
        .await
        .unwrap();
    busy.append(user_input("keep")).await.unwrap();
    start_settled_subagent(&subagent_tasks, "tasks-busy", &project_root).await;
    assert!(!service.discard_empty_session("tasks-busy").await.unwrap());
    assert_eq!(subagent_tasks.list("tasks-busy").len(), 1);

    let context = ToolContext::new("tasks-dispose", &project_root);
    background_tasks
        .start(
            &long_background_command(),
            &context,
            &background_shell_options(),
            None,
        )
        .await
        .unwrap();
    subagent_tasks.start("hanging", &context).await.unwrap();
    assert!(background_tasks.has_running("tasks-dispose"));
    assert!(subagent_tasks.has_running("tasks-dispose"));
    service.dispose().await;
    assert!(background_tasks.list("tasks-dispose").is_empty());
    assert!(subagent_tasks.list("tasks-dispose").is_empty());
    assert!(subagent_tasks.list("tasks-busy").is_empty());

    let background_error = background_tasks
        .start(
            &long_background_command(),
            &context,
            &background_shell_options(),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(background_error, "Background task manager is disposed");
    let subagent_error = subagent_tasks
        .start("after dispose", &context)
        .await
        .unwrap_err();
    assert_eq!(subagent_error, "Subagent task manager is disposed");
}

#[tokio::test]
async fn with_session_run_rejects_overlapping_runs_and_management() {
    let temp = tempdir().unwrap();
    let service = Arc::new(ticking_service(&temp.path().join("data")));
    let project_root = temp.path().join("project");
    let mut running_session = service
        .create_session(&project_root, create_options("run-busy", "Run Busy"))
        .await
        .unwrap();
    let lock_path = running_session.directory().join(LEASE_FILENAME);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let run_service = Arc::clone(&service);
    let run_handle = tokio::spawn(async move {
        run_service
            .with_session_run(&mut running_session, async |current| {
                current.append(user_input("run in progress")).await?;
                let _ = entered_tx.send(());
                let _ = release_rx.await;
                Ok(())
            })
            .await?;
        Ok::<Session, SessionServiceError>(running_session)
    });
    entered_rx.await.unwrap();

    let mut other_handle = service.open_session("run-busy").await.unwrap();
    let called = Arc::new(AtomicUsize::new(0));
    let called_for_run = Arc::clone(&called);
    let error = service
        .with_session_run(&mut other_handle, async move |_| {
            called_for_run.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionBusy));
    assert_eq!(error.to_string(), "Session is busy");
    assert!(error.source().is_none());
    assert_eq!(called.load(Ordering::SeqCst), 0);

    let mut independent = service
        .create_session(
            &project_root,
            create_options("run-independent", "Independent"),
        )
        .await
        .unwrap();
    let value = service
        .with_session_run(&mut independent, async |current| {
            current.append(user_input("independent run")).await?;
            Ok(42)
        })
        .await
        .unwrap();
    assert_eq!(value, 42);
    assert_eq!(independent.events().load().await.unwrap().len(), 2);

    let errors = [
        service
            .rename_session(&mut other_handle, "Renamed")
            .await
            .unwrap_err(),
        service
            .archive_session(&mut other_handle, true)
            .await
            .unwrap_err(),
        service.delete_session("run-busy").await.unwrap_err(),
        service.discard_empty_session("run-busy").await.unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(error, SessionServiceError::SessionBusy));
        assert_eq!(error.to_string(), "Session is busy");
        assert!(error.source().is_none());
    }
    let batch = service
        .delete_sessions(&["run-busy".to_owned()], false)
        .await;
    assert!(batch.deleted.is_empty());
    assert_eq!(batch.failed.len(), 1);
    assert_eq!(batch.failed[0].id, "run-busy");
    assert_eq!(batch.failed[0].error, "Session is busy");
    assert_eq!(other_handle.meta().title, "Run Busy");
    assert!(!other_handle.meta().archived);
    assert!(other_handle.directory().exists());
    assert!(lock_path.exists());

    release_tx.send(()).unwrap();
    let running_session = run_handle.await.unwrap().unwrap();
    assert_eq!(running_session.events().load().await.unwrap().len(), 2);
    service
        .rename_session(&mut other_handle, "Renamed")
        .await
        .unwrap();
    assert_eq!(other_handle.meta().title, "Renamed");
    let value = service
        .with_session_run(&mut other_handle, async |current| {
            current.append(user_input("second run")).await?;
            Ok(9)
        })
        .await
        .unwrap();
    assert_eq!(value, 9);
    assert_eq!(other_handle.events().load().await.unwrap().len(), 4);
    service.dispose().await;
}

#[tokio::test]
async fn with_session_run_guard_releases_on_cancellation() {
    let temp = tempdir().unwrap();
    let service = Arc::new(ticking_service(&temp.path().join("data")));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("run-cancel", "Cancel"))
        .await
        .unwrap();
    let lock_path = session.directory().join(LEASE_FILENAME);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let run_service = Arc::clone(&service);
    let run_handle = tokio::spawn(async move {
        run_service
            .with_session_run(&mut session, async move |_| {
                entered_tx.send(()).unwrap();
                std::future::pending::<Result<(), SessionServiceError>>().await
            })
            .await
    });
    entered_rx.await.unwrap();

    run_handle.abort();
    assert!(run_handle.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(2), async {
        while service.has_session_lease("run-cancel") || lock_path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    let mut handle = service.open_session("run-cancel").await.unwrap();
    service
        .rename_session(&mut handle, "After Cancel")
        .await
        .unwrap();
    assert_eq!(handle.meta().title, "After Cancel");
    let failed: Result<(), SessionServiceError> = service
        .with_session_run(&mut handle, async |_| {
            Err(SessionServiceError::SessionHasRunningTasks)
        })
        .await;
    assert!(matches!(
        failed.unwrap_err(),
        SessionServiceError::SessionHasRunningTasks
    ));
    let value = service
        .with_session_run(&mut handle, async |_| Ok(5))
        .await
        .unwrap();
    assert_eq!(value, 5);
    service.dispose().await;
}

#[tokio::test]
async fn plan_state_tracks_last_seq_and_blocks_spec_conflict() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(&project_root, create_options("plan-state", "Plan"))
        .await
        .unwrap();
    assert!(!service.is_session_plan(&session));
    assert_eq!(service.plan_since_seq(&session), None);
    assert!(!service.leave_spec(&session));
    assert_eq!(service.get_active_spec(&session), None);

    let initial_seq = session.events().last_seq();
    service.set_session_plan(&session, true).unwrap();
    assert!(service.is_session_plan(&session));
    assert_eq!(service.plan_since_seq(&session), Some(initial_seq));

    session.append(user_input("hello")).await.unwrap();
    let after_input_seq = session.events().last_seq();
    assert_eq!(after_input_seq, initial_seq + 1);
    assert_eq!(service.plan_since_seq(&session), Some(initial_seq));

    service.set_session_plan(&session, true).unwrap();
    assert_eq!(service.plan_since_seq(&session), Some(after_input_seq));
    service.set_session_plan(&session, false).unwrap();
    assert!(!service.is_session_plan(&session));
    assert_eq!(service.plan_since_seq(&session), None);
    service.set_session_plan(&session, false).unwrap();

    service.start_spec(&session, "Login flow").await.unwrap();
    let error = service.set_session_plan(&session, true).unwrap_err();
    assert!(matches!(error, SessionServiceError::PlanSpec(_)));
    assert_eq!(
        error.to_string(),
        "Leave the spec before entering plan mode"
    );
    assert!(!service.is_session_plan(&session));
    assert_eq!(service.plan_since_seq(&session), None);
}

#[tokio::test]
async fn start_spec_allocates_directories_and_enforces_conflicts() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(&project_root, create_options("start-spec", "Start Spec"))
        .await
        .unwrap();
    let error = service.start_spec(&session, "  \t ").await.unwrap_err();
    assert_eq!(error.to_string(), "Spec goal is required");
    assert!(matches!(error, SessionServiceError::PlanSpec(_)));

    let first = service
        .start_spec(&session, "Fix login flow")
        .await
        .unwrap();
    assert_eq!(first.slug, "Fix-login-flow");
    assert!(
        Path::new(&session.meta().project_root)
            .join(".moros/specs/Fix-login-flow")
            .is_dir()
    );
    assert_eq!(
        service.get_active_spec(&session),
        Some(moros_core::services::session::ActiveSpec {
            slug: "Fix-login-flow".to_owned(),
            stage: SpecStage::Requirements,
        })
    );
    let error = service
        .start_spec(&session, "Another goal")
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "A spec is already in progress; leave it first"
    );
    assert!(service.leave_spec(&session));
    assert!(!service.leave_spec(&session));
    assert_eq!(service.get_active_spec(&session), None);

    let second = service
        .start_spec(&session, "Fix login flow")
        .await
        .unwrap();
    assert_eq!(second.slug, "Fix-login-flow-2");
    assert!(service.leave_spec(&session));

    service.set_session_plan(&session, true).unwrap();
    let error = service.start_spec(&session, "   ").await.unwrap_err();
    assert_eq!(error.to_string(), "Spec goal is required");
    let error = service
        .start_spec(&session, "Blocked by plan")
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Exit plan mode before starting a spec");
    service.set_session_plan(&session, false).unwrap();
    assert_eq!(service.get_active_spec(&session), None);
}

#[tokio::test]
async fn resume_spec_infers_progress_and_skips_overlay_for_implementation() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(&project_root, create_options("resume-spec", "Resume"))
        .await
        .unwrap();
    let error = service.resume_spec(&session, "  ").await.unwrap_err();
    assert_eq!(error.to_string(), "Spec name is required");
    let error = service.resume_spec(&session, "missing").await.unwrap_err();
    assert_eq!(error.to_string(), "Unknown spec: missing");

    let spec_dir = Path::new(&session.meta().project_root).join(".moros/specs/demo");
    fs::create_dir_all(&spec_dir).unwrap();
    let requirements = service.resume_spec(&session, " demo ").await.unwrap();
    assert_eq!(requirements.slug, "demo");
    assert_eq!(requirements.stage, SpecProgress::Requirements);
    assert_eq!(
        requirements.prompt,
        spec_stage_prompt("demo", SpecStage::Requirements)
    );
    assert_eq!(
        service.get_active_spec(&session),
        Some(moros_core::services::session::ActiveSpec {
            slug: "demo".to_owned(),
            stage: SpecStage::Requirements,
        })
    );
    let error = service.resume_spec(&session, "demo").await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "A spec is already in progress; leave it first"
    );
    assert!(service.leave_spec(&session));

    fs::write(spec_dir.join("requirements.md"), "# Requirements\n").unwrap();
    let design = service.resume_spec(&session, "demo").await.unwrap();
    assert_eq!(design.stage, SpecProgress::Design);
    assert_eq!(design.prompt, spec_stage_prompt("demo", SpecStage::Design));
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Design
    );
    assert!(service.leave_spec(&session));

    fs::write(spec_dir.join("design.md"), "# Design\n").unwrap();
    let tasks = service.resume_spec(&session, "demo").await.unwrap();
    assert_eq!(tasks.stage, SpecProgress::Tasks);
    assert_eq!(tasks.prompt, spec_stage_prompt("demo", SpecStage::Tasks));
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Tasks
    );
    assert!(service.leave_spec(&session));

    fs::write(spec_dir.join("tasks.md"), "# Tasks\n").unwrap();
    let implementation = service.resume_spec(&session, "demo").await.unwrap();
    assert_eq!(implementation.slug, "demo");
    assert_eq!(implementation.stage, SpecProgress::Implementation);
    assert_eq!(implementation.prompt, spec_implementation_prompt("demo"));
    assert_eq!(service.get_active_spec(&session), None);

    service.set_session_plan(&session, true).unwrap();
    let error = service.resume_spec(&session, "missing").await.unwrap_err();
    assert_eq!(error.to_string(), "Exit plan mode before resuming a spec");
    assert_eq!(service.get_active_spec(&session), None);
}

#[tokio::test]
async fn deleting_and_disposing_clear_plan_and_spec_overlays() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");

    let deleted = service
        .create_session(&project_root, create_options("overlay-delete", "Delete"))
        .await
        .unwrap();
    service.set_session_plan(&deleted, true).unwrap();
    service.delete_session("overlay-delete").await.unwrap();
    assert!(!service.is_session_plan(&deleted));
    assert_eq!(service.plan_since_seq(&deleted), None);

    let discarded = service
        .create_session(&project_root, create_options("overlay-discard", "Discard"))
        .await
        .unwrap();
    service.set_session_plan(&discarded, true).unwrap();
    assert!(
        service
            .discard_empty_session("overlay-discard")
            .await
            .unwrap()
    );
    assert!(!service.is_session_plan(&discarded));

    let kept = service
        .create_session(&project_root, create_options("overlay-kept", "Kept"))
        .await
        .unwrap();
    kept.append(user_input("keep me")).await.unwrap();
    service.set_session_plan(&kept, true).unwrap();
    assert!(!service.discard_empty_session("overlay-kept").await.unwrap());
    assert!(service.is_session_plan(&kept));

    let mut archived = service
        .create_session(
            &project_root,
            create_options("overlay-archived", "Archived"),
        )
        .await
        .unwrap();
    service
        .start_spec(&archived, "Archived spec")
        .await
        .unwrap();
    service.archive_session(&mut archived, true).await.unwrap();
    assert_eq!(
        service.get_active_spec(&archived).unwrap().slug,
        "Archived-spec"
    );
    service
        .delete_archived_session("overlay-archived")
        .await
        .unwrap();
    assert_eq!(service.get_active_spec(&archived), None);

    let disposed_plan = service
        .create_session(&project_root, create_options("overlay-plan", "Plan"))
        .await
        .unwrap();
    let disposed_spec = service
        .create_session(&project_root, create_options("overlay-spec", "Spec"))
        .await
        .unwrap();
    service.set_session_plan(&disposed_plan, true).unwrap();
    service
        .start_spec(&disposed_spec, "Dispose spec")
        .await
        .unwrap();
    service.dispose().await;
    assert!(!service.is_session_plan(&disposed_plan));
    assert_eq!(service.plan_since_seq(&disposed_plan), None);
    assert_eq!(service.get_active_spec(&disposed_spec), None);
    assert!(!service.leave_spec(&disposed_spec));
}

#[tokio::test]
async fn approve_plan_writes_submission_and_appends_approval_event() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("plan-approve", "Plan"))
        .await
        .unwrap();
    session
        .append(plan_submission("# Old Plan\n\nold", "call-old"))
        .await
        .unwrap();
    service.set_session_plan(&session, true).unwrap();
    assert_eq!(service.plan_since_seq(&session), Some(2));
    let submission = session
        .append(plan_submission("# New Plan\n\nnew", "call-new"))
        .await
        .unwrap();
    assert_eq!(submission.seq, 3);

    let approval = service.approve_plan(&mut session).await.unwrap();
    assert_eq!(approval.path, ".moros/plans/new-plan-3.md");
    assert_eq!(
        approval.prompt,
        plan_implementation_prompt(&approval.path, "# New Plan\n\nnew")
    );
    assert!(approval.prompt.contains(&approval.path));
    assert_eq!(
        fs::read_to_string(Path::new(&session.meta().project_root).join(&approval.path)).unwrap(),
        "# New Plan\n\nnew\n"
    );
    assert!(!service.is_session_plan(&session));
    assert_eq!(service.plan_since_seq(&session), None);

    let events = session.events().load().await.unwrap();
    assert_eq!(events.len(), 4);
    let approved = events.last().unwrap();
    assert_eq!(approved.seq, 4);
    assert_eq!(approved.corr.as_deref(), Some("call-new"));
    match &approved.event {
        Event::PlanApproved { payload } => {
            assert_eq!(payload.tool_call_id, "call-new");
            assert_eq!(payload.path, approval.path);
        }
        other => panic!("expected plan.approved, got {other:?}"),
    }

    let error = service.approve_plan(&mut session).await.unwrap_err();
    assert_eq!(error.to_string(), "No plan is in progress");
    service.dispose().await;
}

#[tokio::test]
async fn approve_plan_rejects_missing_or_unsubmitted_plan_without_side_effects() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("plan-empty", "Empty"))
        .await
        .unwrap();
    let error = service.approve_plan(&mut session).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::PlanSpec(_)));
    assert_eq!(error.to_string(), "No plan is in progress");

    session
        .append(plan_submission("# Old", "call-old"))
        .await
        .unwrap();
    service.set_session_plan(&session, true).unwrap();
    let since_seq = service.plan_since_seq(&session);
    let error = service.approve_plan(&mut session).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Nothing has been submitted for approval yet"
    );
    assert!(service.is_session_plan(&session));
    assert_eq!(service.plan_since_seq(&session), since_seq);
    assert!(
        !Path::new(&session.meta().project_root)
            .join(".moros/plans")
            .exists()
    );
    assert_eq!(session.events().load().await.unwrap().len(), 2);
    service.dispose().await;
}

#[tokio::test]
async fn approve_plan_rejects_busy_session_and_serializes_concurrent_approvals() {
    let temp = tempdir().unwrap();
    let service = Arc::new(ticking_service(&temp.path().join("data")));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("plan-busy", "Busy"))
        .await
        .unwrap();
    service.set_session_plan(&session, true).unwrap();
    session
        .append(plan_submission("# Busy Plan\n\nbusy", "call-busy"))
        .await
        .unwrap();

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut run_handle = service.open_session("plan-busy").await.unwrap();
    let run_service = Arc::clone(&service);
    let running = tokio::spawn(async move {
        run_service
            .with_session_run(&mut run_handle, async move |_| {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Ok(())
            })
            .await
    });
    entered_rx.await.unwrap();
    let error = service.approve_plan(&mut session).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionBusy));
    assert_eq!(error.to_string(), "Session is busy");
    assert!(service.is_session_plan(&session));
    assert_eq!(session.events().load().await.unwrap().len(), 2);
    release_tx.send(()).unwrap();
    running.await.unwrap().unwrap();
    let approval = service.approve_plan(&mut session).await.unwrap();
    assert_eq!(approval.path, ".moros/plans/busy-plan-2.md");
    assert!(!service.is_session_plan(&session));

    let race = service
        .create_session(&project_root, create_options("plan-race", "Race"))
        .await
        .unwrap();
    service.set_session_plan(&race, true).unwrap();
    race.append(plan_submission("# Race Plan\n\nrace", "call-race"))
        .await
        .unwrap();
    let mut first = service.open_session("plan-race").await.unwrap();
    let mut second = service.open_session("plan-race").await.unwrap();
    let (left, right) = tokio::join!(
        service.approve_plan(&mut first),
        service.approve_plan(&mut second)
    );
    let ok_count = [&left, &right]
        .iter()
        .filter(|result| result.is_ok())
        .count();
    assert_eq!(ok_count, 1);
    let error = [left, right].into_iter().find_map(Result::err).unwrap();
    assert_eq!(error.to_string(), "No plan is in progress");
    let events = first.events().load().await.unwrap();
    let approved_count = events
        .iter()
        .filter(|record| matches!(record.event, Event::PlanApproved { .. }))
        .count();
    assert_eq!(approved_count, 1);
    assert!(
        Path::new(&race.meta().project_root)
            .join(".moros/plans/race-plan-2.md")
            .is_file()
    );
    service.dispose().await;
}

#[tokio::test]
async fn approve_plan_keeps_plan_mode_when_write_fails_and_allows_retry() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("plan-retry", "Retry"))
        .await
        .unwrap();
    service.set_session_plan(&session, true).unwrap();
    session
        .append(plan_submission("# Retry Plan\n\nbody", "call-retry"))
        .await
        .unwrap();
    let project = Path::new(&session.meta().project_root).to_path_buf();
    fs::create_dir_all(project.join(".moros")).unwrap();
    let blocker = project.join(".moros/plans");
    fs::write(&blocker, "blocked").unwrap();

    let error = service.approve_plan(&mut session).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::PlanSpec(_)));
    assert!(!error.to_string().is_empty());
    assert!(service.is_session_plan(&session));
    assert_eq!(service.plan_since_seq(&session), Some(1));
    assert_eq!(session.events().load().await.unwrap().len(), 2);

    fs::remove_file(&blocker).unwrap();
    let approval = service.approve_plan(&mut session).await.unwrap();
    assert_eq!(approval.path, ".moros/plans/retry-plan-2.md");
    assert_eq!(
        fs::read_to_string(project.join(&approval.path)).unwrap(),
        "# Retry Plan\n\nbody\n"
    );
    assert!(!service.is_session_plan(&session));
    let events = session.events().load().await.unwrap();
    assert_eq!(events.len(), 3);
    assert!(matches!(
        events.last().unwrap().event,
        Event::PlanApproved { .. }
    ));
    service.dispose().await;
}

#[tokio::test]
async fn approve_spec_stage_writes_documents_and_advances_to_implementation() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("spec-approve", "Spec"))
        .await
        .unwrap();
    let error = service.approve_spec_stage(&mut session).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::PlanSpec(_)));
    assert_eq!(error.to_string(), "No spec is in progress");

    let started = service.start_spec(&session, "Checkout flow").await.unwrap();
    let slug = started.slug;
    let error = service.approve_spec_stage(&mut session).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Nothing has been submitted for the requirements stage yet"
    );
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Requirements
    );

    session
        .append(spec_submission(
            "design",
            "# Early Design",
            "call-early-design",
        ))
        .await
        .unwrap();
    let error = service.approve_spec_stage(&mut session).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Nothing has been submitted for the requirements stage yet"
    );
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Requirements
    );
    assert_eq!(session.events().load().await.unwrap().len(), 2);

    session
        .append(spec_submission(
            "requirements",
            "# Requirements\n\n- R1",
            "call-req",
        ))
        .await
        .unwrap();
    let events_before_approval = session.events().load().await.unwrap().len();
    assert_eq!(events_before_approval, 3);
    let approved = service.approve_spec_stage(&mut session).await.unwrap();
    assert_eq!(approved.slug, slug);
    assert_eq!(approved.next_stage, SpecProgress::Design);
    assert_eq!(approved.prompt, spec_stage_prompt(&slug, SpecStage::Design));
    let spec_dir = Path::new(&session.meta().project_root)
        .join(".moros/specs")
        .join(&slug);
    assert_eq!(
        fs::read_to_string(spec_dir.join("requirements.md")).unwrap(),
        "# Requirements\n\n- R1\n"
    );
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Design
    );
    assert_eq!(session.events().load().await.unwrap().len(), 3);

    session
        .append(spec_submission("design", "# Design\n\nD", "call-design"))
        .await
        .unwrap();
    let approved = service.approve_spec_stage(&mut session).await.unwrap();
    assert_eq!(approved.slug, slug);
    assert_eq!(approved.next_stage, SpecProgress::Tasks);
    assert_eq!(approved.prompt, spec_stage_prompt(&slug, SpecStage::Tasks));
    assert_eq!(
        fs::read_to_string(spec_dir.join("design.md")).unwrap(),
        "# Design\n\nD\n"
    );
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Tasks
    );

    session
        .append(spec_submission("tasks", "# Tasks\n\nT", "call-tasks"))
        .await
        .unwrap();
    let approved = service.approve_spec_stage(&mut session).await.unwrap();
    assert_eq!(approved.slug, slug);
    assert_eq!(approved.next_stage, SpecProgress::Implementation);
    assert_eq!(approved.prompt, spec_implementation_prompt(&slug));
    assert_eq!(
        fs::read_to_string(spec_dir.join("tasks.md")).unwrap(),
        "# Tasks\n\nT\n"
    );
    assert_eq!(service.get_active_spec(&session), None);
    assert_eq!(session.events().load().await.unwrap().len(), 5);

    let error = service.approve_spec_stage(&mut session).await.unwrap_err();
    assert_eq!(error.to_string(), "No spec is in progress");
    service.dispose().await;
}

#[tokio::test]
async fn approve_spec_stage_rejects_busy_and_serializes_concurrent_approvals() {
    let temp = tempdir().unwrap();
    let service = Arc::new(ticking_service(&temp.path().join("data")));
    let project_root = temp.path().join("project");
    let session = service
        .create_session(&project_root, create_options("spec-busy", "Spec Busy"))
        .await
        .unwrap();
    let started = service.start_spec(&session, "Busy Spec").await.unwrap();
    let slug = started.slug;
    session
        .append(spec_submission(
            "requirements",
            "# Requirements\n\nbusy",
            "call-req",
        ))
        .await
        .unwrap();

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut run_handle = service.open_session("spec-busy").await.unwrap();
    let run_service = Arc::clone(&service);
    let running = tokio::spawn(async move {
        run_service
            .with_session_run(&mut run_handle, async move |_| {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Ok(())
            })
            .await
    });
    entered_rx.await.unwrap();
    let mut approver = service.open_session("spec-busy").await.unwrap();
    let error = service.approve_spec_stage(&mut approver).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionBusy));
    assert_eq!(error.to_string(), "Session is busy");
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Requirements
    );
    let spec_dir = Path::new(&session.meta().project_root)
        .join(".moros/specs")
        .join(&slug);
    assert!(!spec_dir.join("requirements.md").exists());
    release_tx.send(()).unwrap();
    running.await.unwrap().unwrap();

    let mut first = service.open_session("spec-busy").await.unwrap();
    let mut second = service.open_session("spec-busy").await.unwrap();
    let (left, right) = tokio::join!(
        service.approve_spec_stage(&mut first),
        service.approve_spec_stage(&mut second)
    );
    let successes: Vec<_> = [&left, &right]
        .into_iter()
        .filter_map(|r| r.as_ref().ok())
        .collect();
    assert_eq!(successes.len(), 1);
    assert_eq!(successes[0].next_stage, SpecProgress::Design);
    let error = [left, right].into_iter().find_map(Result::err).unwrap();
    assert_eq!(
        error.to_string(),
        "Nothing has been submitted for the design stage yet"
    );
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Design
    );
    assert_eq!(
        fs::read_to_string(spec_dir.join("requirements.md")).unwrap(),
        "# Requirements\n\nbusy\n"
    );
    assert_eq!(session.events().load().await.unwrap().len(), 2);
    service.dispose().await;
}

#[tokio::test]
async fn approve_spec_stage_keeps_stage_when_write_fails_and_allows_retry() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let mut session = service
        .create_session(&project_root, create_options("spec-retry", "Spec Retry"))
        .await
        .unwrap();
    let started = service.start_spec(&session, "Retry Spec").await.unwrap();
    let slug = started.slug;
    session
        .append(spec_submission(
            "requirements",
            "# Requirements\n\nbody",
            "call-req",
        ))
        .await
        .unwrap();
    let spec_dir = Path::new(&session.meta().project_root)
        .join(".moros/specs")
        .join(&slug);
    let blocker = spec_dir.join("requirements.md");
    fs::create_dir(&blocker).unwrap();

    let error = service.approve_spec_stage(&mut session).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::PlanSpec(_)));
    assert!(!error.to_string().is_empty());
    assert_eq!(
        service.get_active_spec(&session),
        Some(moros_core::services::session::ActiveSpec {
            slug: slug.clone(),
            stage: SpecStage::Requirements,
        })
    );
    assert!(blocker.is_dir());
    assert_eq!(session.events().load().await.unwrap().len(), 2);

    fs::remove_dir(&blocker).unwrap();
    let approved = service.approve_spec_stage(&mut session).await.unwrap();
    assert_eq!(approved.slug, slug);
    assert_eq!(approved.next_stage, SpecProgress::Design);
    assert_eq!(
        fs::read_to_string(&blocker).unwrap(),
        "# Requirements\n\nbody\n"
    );
    assert_eq!(
        service.get_active_spec(&session).unwrap().stage,
        SpecStage::Design
    );
    assert_eq!(session.events().load().await.unwrap().len(), 2);
    service.dispose().await;
}

#[tokio::test]
async fn session_effort_and_approval_overrides_are_independent() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");
    let first = service
        .create_session(&project_root, create_options("override-first", "First"))
        .await
        .unwrap();
    let second = service
        .create_session(&project_root, create_options("override-second", "Second"))
        .await
        .unwrap();
    assert_eq!(service.get_selected_effort(&first), None);
    assert_eq!(service.get_selected_approval(&first), None);
    assert_eq!(service.get_selected_effort(&second), None);
    assert_eq!(service.get_selected_approval(&second), None);

    service.select_effort(&first, ReasoningEffort::High);
    assert_eq!(
        service.get_selected_effort(&first),
        Some(ReasoningEffort::High)
    );
    assert_eq!(service.get_selected_effort(&second), None);
    assert_eq!(service.get_selected_approval(&first), None);
    service.set_session_approval(&first, ApprovalMode::Auto);
    assert_eq!(
        service.get_selected_effort(&first),
        Some(ReasoningEffort::High)
    );
    assert_eq!(
        service.get_selected_approval(&first),
        Some(ApprovalMode::Auto)
    );

    service.select_effort(&first, ReasoningEffort::Xhigh);
    service.set_session_approval(&first, ApprovalMode::Yolo);
    assert_eq!(
        service.get_selected_effort(&first),
        Some(ReasoningEffort::Xhigh)
    );
    assert_eq!(
        service.get_selected_approval(&first),
        Some(ApprovalMode::Yolo)
    );
    service.select_effort(&second, ReasoningEffort::Off);
    service.set_session_approval(&second, ApprovalMode::Ask);
    assert_eq!(
        service.get_selected_effort(&second),
        Some(ReasoningEffort::Off)
    );
    assert_eq!(
        service.get_selected_approval(&second),
        Some(ApprovalMode::Ask)
    );
    assert_eq!(
        service.get_selected_effort(&first),
        Some(ReasoningEffort::Xhigh)
    );
    assert_eq!(
        service.get_selected_approval(&first),
        Some(ApprovalMode::Yolo)
    );
    service.dispose().await;
}

#[tokio::test]
async fn deleting_archiving_and_disposing_clear_session_overrides() {
    let temp = tempdir().unwrap();
    let service = ticking_service(&temp.path().join("data"));
    let project_root = temp.path().join("project");

    let deleted = service
        .create_session(&project_root, create_options("override-delete", "Delete"))
        .await
        .unwrap();
    service.select_effort(&deleted, ReasoningEffort::Max);
    service.set_session_approval(&deleted, ApprovalMode::Yolo);
    service.delete_session("override-delete").await.unwrap();
    assert_eq!(service.get_selected_effort(&deleted), None);
    assert_eq!(service.get_selected_approval(&deleted), None);
    let recreated = service
        .create_session(
            &project_root,
            create_options("override-delete", "Recreated"),
        )
        .await
        .unwrap();
    assert_eq!(service.get_selected_effort(&recreated), None);
    assert_eq!(service.get_selected_approval(&recreated), None);

    let mut archived = service
        .create_session(&project_root, create_options("override-archive", "Archive"))
        .await
        .unwrap();
    service.select_effort(&archived, ReasoningEffort::Low);
    service.set_session_approval(&archived, ApprovalMode::Auto);
    service.archive_session(&mut archived, true).await.unwrap();
    assert_eq!(
        service.get_selected_effort(&archived),
        Some(ReasoningEffort::Low)
    );
    assert_eq!(
        service.get_selected_approval(&archived),
        Some(ApprovalMode::Auto)
    );
    service
        .delete_archived_session("override-archive")
        .await
        .unwrap();
    assert_eq!(service.get_selected_effort(&archived), None);
    assert_eq!(service.get_selected_approval(&archived), None);

    let discarded = service
        .create_session(&project_root, create_options("override-discard", "Discard"))
        .await
        .unwrap();
    service.select_effort(&discarded, ReasoningEffort::Minimal);
    service.set_session_approval(&discarded, ApprovalMode::Ask);
    assert!(
        service
            .discard_empty_session("override-discard")
            .await
            .unwrap()
    );
    assert_eq!(service.get_selected_effort(&discarded), None);
    assert_eq!(service.get_selected_approval(&discarded), None);

    let kept = service
        .create_session(&project_root, create_options("override-kept", "Kept"))
        .await
        .unwrap();
    kept.append(user_input("keep overrides")).await.unwrap();
    service.select_effort(&kept, ReasoningEffort::Medium);
    service.set_session_approval(&kept, ApprovalMode::Auto);
    assert!(
        !service
            .discard_empty_session("override-kept")
            .await
            .unwrap()
    );
    assert_eq!(
        service.get_selected_effort(&kept),
        Some(ReasoningEffort::Medium)
    );
    assert_eq!(
        service.get_selected_approval(&kept),
        Some(ApprovalMode::Auto)
    );

    let disposed = service
        .create_session(&project_root, create_options("override-dispose", "Dispose"))
        .await
        .unwrap();
    service.select_effort(&disposed, ReasoningEffort::Xhigh);
    service.set_session_approval(&disposed, ApprovalMode::Yolo);
    service.dispose().await;
    assert_eq!(service.get_selected_effort(&disposed), None);
    assert_eq!(service.get_selected_approval(&disposed), None);
}

#[tokio::test]
async fn list_models_maps_redacted_catalog_and_project_override() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let trusted_project = temp.path().join("trusted-project");
    let gated_project = temp.path().join("gated-project");
    fs::create_dir_all(trusted_project.join(".moros")).unwrap();
    fs::write(
        trusted_project.join(".moros/project.toml"),
        "model = \"fake-model-2\"\n",
    )
    .unwrap();
    fs::create_dir_all(gated_project.join(".moros")).unwrap();
    fs::write(
        gated_project.join(".moros/project.toml"),
        "model = \"fake-model-2\"\n",
    )
    .unwrap();
    fs::write(gated_project.join("AGENTS.md"), "project rules\n").unwrap();
    write_model_fixture(&home, &[trusted_project.as_path()]);
    let service = model_service(&temp.path().join("data"), &home);

    let global = service.list_models(None).await.unwrap();
    assert_eq!(global.providers.len(), 1);
    let provider = &global.providers[0];
    assert_eq!(provider.name, "fake");
    assert_eq!(provider.models.len(), 2);
    let first = &provider.models[0];
    assert_eq!(first.id, "fake-model");
    assert_eq!(first.name, None);
    assert_eq!(first.max_tokens, 1000);
    assert_eq!(first.context_window, Some(8000));
    assert!(first.reasoning);
    assert_eq!(first.reasoning_efforts, None);
    assert_eq!(first.input, vec![ModelInputType::Text]);
    assert_eq!(first.capabilities, None);
    let second = &provider.models[1];
    assert_eq!(second.id, "fake-model-2");
    assert_eq!(second.name.as_deref(), Some("Fake Two"));
    assert_eq!(second.max_tokens, 2000);
    assert_eq!(second.context_window, Some(16000));
    assert_eq!(
        second.reasoning_efforts,
        Some(vec![
            ModelReasoningEffort::Minimal,
            ModelReasoningEffort::High
        ])
    );
    assert_eq!(
        second.input,
        vec![ModelInputType::Text, ModelInputType::Image]
    );
    assert_eq!(
        second.capabilities,
        Some(vec![ModelCapability::StructuredOutput])
    );
    assert_eq!(
        global.selected,
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    let json = serde_json::to_value(&global).unwrap();
    assert!(json.get("providers").is_some());
    assert!(json["providers"][0]["models"][0].get("name").is_none());
    assert_eq!(json["providers"][0]["models"][0]["maxTokens"], 1000);
    let serialized = json.to_string();
    assert!(!serialized.contains("apiKey"));
    assert!(!serialized.contains("baseUrl"));
    assert!(!serialized.contains("secret-key"));
    assert!(!serialized.contains("cost"));

    let project_catalog = service.list_models(Some(&trusted_project)).await.unwrap();
    assert_eq!(
        project_catalog.selected,
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model-2".to_owned(),
        })
    );
    let gated_catalog = service.list_models(Some(&gated_project)).await.unwrap();
    assert_eq!(
        gated_catalog.selected,
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    service.dispose().await;
}

#[tokio::test]
async fn select_model_validates_registry_and_get_selected_model_falls_back() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let session = service
        .create_session(&project_root, create_options("model-select", "Select"))
        .await
        .unwrap();

    let default_model = Some(SelectedModel {
        provider: "fake".to_owned(),
        model: "fake-model".to_owned(),
    });
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        default_model
    );
    service.select_effort(&session, ReasoningEffort::High);
    let provider_error = service
        .select_model(&session, "missing", "fake-model")
        .await
        .unwrap_err();
    assert!(matches!(
        provider_error,
        SessionServiceError::ModelSelection(_)
    ));
    assert_eq!(provider_error.to_string(), "Unknown provider: missing");
    let model_error = service
        .select_model(&session, "fake", "missing")
        .await
        .unwrap_err();
    assert!(matches!(
        model_error,
        SessionServiceError::ModelSelection(_)
    ));
    assert_eq!(model_error.to_string(), "Unknown model: fake/missing");
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        default_model
    );
    assert_eq!(
        service.get_selected_effort(&session),
        Some(ReasoningEffort::High)
    );

    service
        .select_model(&session, "fake", "fake-model-2")
        .await
        .unwrap();
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model-2".to_owned(),
        })
    );
    assert_eq!(
        service.get_selected_effort(&session),
        Some(ReasoningEffort::High)
    );

    let without_second = r#"{
      "providers": {
        "fake": {
          "api": "chat-completions",
          "baseUrl": "https://fake.test/v1",
          "apiKey": "secret-key",
          "models": [
            { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"], "contextWindow": 8000 }
          ]
        }
      }
    }"#;
    fs::write(home.join(".moros/providers.json"), without_second).unwrap();
    service.invalidate_config_cache();
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        default_model
    );
    assert_eq!(service.get_selected_effort(&session), None);

    service.dispose().await;
}

#[tokio::test]
async fn get_selected_model_handles_missing_default_and_config_errors() {
    let temp = tempdir().unwrap();
    let empty_home = temp.path().join("empty-home");
    fs::create_dir_all(&empty_home).unwrap();
    let empty_service = model_service(&temp.path().join("empty-data"), &empty_home);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let empty_session = empty_service
        .create_session(&project_root, create_options("model-empty", "Empty"))
        .await
        .unwrap();
    assert_eq!(
        empty_service
            .get_selected_model(&empty_session)
            .await
            .unwrap(),
        None
    );
    empty_service.dispose().await;

    let unregistered_home = temp.path().join("unregistered-home");
    fs::create_dir_all(unregistered_home.join(".moros")).unwrap();
    fs::write(
        unregistered_home.join(".moros/providers.json"),
        MODEL_PROVIDERS_JSON,
    )
    .unwrap();
    fs::write(
        unregistered_home.join(".moros/config.toml"),
        "provider = \"fake\"\nmodel = \"ghost\"\n",
    )
    .unwrap();
    let unregistered_service =
        model_service(&temp.path().join("unregistered-data"), &unregistered_home);
    let unregistered_session = unregistered_service
        .create_session(&project_root, create_options("model-ghost", "Ghost"))
        .await
        .unwrap();
    assert_eq!(
        unregistered_service
            .get_selected_model(&unregistered_session)
            .await
            .unwrap(),
        None
    );
    unregistered_service.dispose().await;

    let broken_home = temp.path().join("broken-home");
    fs::create_dir_all(broken_home.join(".moros")).unwrap();
    fs::write(broken_home.join(".moros/providers.json"), "{").unwrap();
    let broken_service = model_service(&temp.path().join("broken-data"), &broken_home);
    let error = broken_service.list_models(None).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::Config(_)));
    assert!(error.to_string().contains("Cannot load configuration file"));
    broken_service.dispose().await;
}

#[tokio::test]
async fn deleting_archiving_and_disposing_clear_model_overrides() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let default_model = SelectedModel {
        provider: "fake".to_owned(),
        model: "fake-model".to_owned(),
    };
    let overridden_model = SelectedModel {
        provider: "fake".to_owned(),
        model: "fake-model-2".to_owned(),
    };

    let deleted = service
        .create_session(&project_root, create_options("model-delete", "Delete"))
        .await
        .unwrap();
    service
        .select_model(&deleted, "fake", "fake-model-2")
        .await
        .unwrap();
    service.delete_session("model-delete").await.unwrap();
    assert_eq!(
        service.get_selected_model(&deleted).await.unwrap(),
        Some(default_model.clone())
    );
    let recreated = service
        .create_session(&project_root, create_options("model-delete", "Recreated"))
        .await
        .unwrap();
    assert_eq!(
        service.get_selected_model(&recreated).await.unwrap(),
        Some(default_model.clone())
    );

    let mut archived = service
        .create_session(&project_root, create_options("model-archive", "Archive"))
        .await
        .unwrap();
    service
        .select_model(&archived, "fake", "fake-model-2")
        .await
        .unwrap();
    service.archive_session(&mut archived, true).await.unwrap();
    assert_eq!(
        service.get_selected_model(&archived).await.unwrap(),
        Some(overridden_model.clone())
    );
    service
        .delete_archived_session("model-archive")
        .await
        .unwrap();
    assert_eq!(
        service.get_selected_model(&archived).await.unwrap(),
        Some(default_model.clone())
    );

    let discarded = service
        .create_session(&project_root, create_options("model-discard", "Discard"))
        .await
        .unwrap();
    service
        .select_model(&discarded, "fake", "fake-model-2")
        .await
        .unwrap();
    assert!(
        service
            .discard_empty_session("model-discard")
            .await
            .unwrap()
    );
    assert_eq!(
        service.get_selected_model(&discarded).await.unwrap(),
        Some(default_model.clone())
    );

    let kept = service
        .create_session(&project_root, create_options("model-kept", "Kept"))
        .await
        .unwrap();
    kept.append(user_input("keep model")).await.unwrap();
    service
        .select_model(&kept, "fake", "fake-model-2")
        .await
        .unwrap();
    assert!(!service.discard_empty_session("model-kept").await.unwrap());
    assert_eq!(
        service.get_selected_model(&kept).await.unwrap(),
        Some(overridden_model)
    );

    let disposed = service
        .create_session(&project_root, create_options("model-dispose", "Dispose"))
        .await
        .unwrap();
    service
        .select_model(&disposed, "fake", "fake-model-2")
        .await
        .unwrap();
    service.dispose().await;
    assert_eq!(
        service.get_selected_model(&disposed).await.unwrap(),
        Some(default_model)
    );
}

#[tokio::test]
async fn open_session_restores_model_and_effort_from_latest_llm_request() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data_root = temp.path().join("data");
    write_model_fixture(&home, &[]);
    let service = model_service(&data_root, &home);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let session = service
        .create_session(&project_root, create_options("restore-latest", "Restore"))
        .await
        .unwrap();
    session.append(user_input("first")).await.unwrap();
    session
        .append(llm_request(
            Some("fake"),
            "fake-model-2",
            Some(EventReasoningEffort::High),
        ))
        .await
        .unwrap();
    session.append(user_input("second")).await.unwrap();
    session
        .append(llm_request(
            Some("fake"),
            "fake-model",
            Some(EventReasoningEffort::Low),
        ))
        .await
        .unwrap();
    session.append(user_input("tail")).await.unwrap();
    session.events().close().await;
    service.dispose().await;

    let reopened_service = model_service(&data_root, &home);
    let reopened = reopened_service
        .open_session("restore-latest")
        .await
        .unwrap();
    assert_eq!(
        reopened_service
            .get_selected_model(&reopened)
            .await
            .unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    assert_eq!(
        reopened_service.get_selected_effort(&reopened),
        Some(ReasoningEffort::Low)
    );
    reopened_service.dispose().await;

    let lightweight_service = model_service(&data_root, &home);
    let lightweight = lightweight_service
        .open_session_for_mutation("restore-latest")
        .await
        .unwrap();
    assert_eq!(
        lightweight_service
            .get_selected_model(&lightweight)
            .await
            .unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    assert_eq!(lightweight_service.get_selected_effort(&lightweight), None);
    lightweight_service.dispose().await;
}

#[tokio::test]
async fn open_session_stops_at_legacy_llm_request_without_provider() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data_root = temp.path().join("data");
    write_model_fixture(&home, &[]);
    let service = model_service(&data_root, &home);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let session = service
        .create_session(&project_root, create_options("restore-legacy", "Legacy"))
        .await
        .unwrap();
    session
        .append(llm_request(
            Some("fake"),
            "fake-model-2",
            Some(EventReasoningEffort::High),
        ))
        .await
        .unwrap();
    session
        .append(llm_request(
            None,
            "fake-model-2",
            Some(EventReasoningEffort::Medium),
        ))
        .await
        .unwrap();
    session.events().close().await;
    service.dispose().await;

    let reopened_service = model_service(&data_root, &home);
    let reopened = reopened_service
        .open_session("restore-legacy")
        .await
        .unwrap();
    assert_eq!(
        reopened_service
            .get_selected_model(&reopened)
            .await
            .unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    assert_eq!(reopened_service.get_selected_effort(&reopened), None);
    reopened_service.dispose().await;
}

#[tokio::test]
async fn open_session_skips_unregistered_request_model_and_propagates_config_error() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data_root = temp.path().join("data");
    write_model_fixture(&home, &[]);
    let service = model_service(&data_root, &home);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let unregistered = service
        .create_session(&project_root, create_options("restore-ghost", "Ghost"))
        .await
        .unwrap();
    unregistered
        .append(llm_request(
            Some("fake"),
            "ghost-model",
            Some(EventReasoningEffort::High),
        ))
        .await
        .unwrap();
    unregistered.events().close().await;
    let broken = service
        .create_session(&project_root, create_options("restore-broken", "Broken"))
        .await
        .unwrap();
    broken
        .append(llm_request(
            Some("fake"),
            "fake-model-2",
            Some(EventReasoningEffort::High),
        ))
        .await
        .unwrap();
    broken.events().close().await;
    service.dispose().await;

    let reopened_service = model_service(&data_root, &home);
    let reopened = reopened_service
        .open_session("restore-ghost")
        .await
        .unwrap();
    assert_eq!(
        reopened_service
            .get_selected_model(&reopened)
            .await
            .unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    assert_eq!(reopened_service.get_selected_effort(&reopened), None);
    reopened_service.dispose().await;

    fs::write(home.join(".moros/providers.json"), "{").unwrap();
    let broken_service = model_service(&data_root, &home);
    let error = broken_service
        .open_session("restore-broken")
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Config(_)));
    assert!(error.to_string().contains("Cannot load configuration file"));
    broken_service.dispose().await;
}

#[tokio::test]
async fn open_session_restores_only_missing_override_and_keeps_existing() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data_root = temp.path().join("data");
    write_model_fixture(&home, &[]);
    let service = model_service(&data_root, &home);
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();

    let effort_preset = service
        .create_session(
            &project_root,
            create_options("restore-preset-effort", "Preset Effort"),
        )
        .await
        .unwrap();
    effort_preset
        .append(llm_request(
            Some("fake"),
            "fake-model-2",
            Some(EventReasoningEffort::High),
        ))
        .await
        .unwrap();
    effort_preset.events().close().await;
    service.select_effort(&effort_preset, ReasoningEffort::Off);
    let reopened_effort = service.open_session("restore-preset-effort").await.unwrap();
    assert_eq!(
        service.get_selected_model(&reopened_effort).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model-2".to_owned(),
        })
    );
    assert_eq!(
        service.get_selected_effort(&reopened_effort),
        Some(ReasoningEffort::Off)
    );

    let model_preset = service
        .create_session(
            &project_root,
            create_options("restore-preset-model", "Preset Model"),
        )
        .await
        .unwrap();
    model_preset
        .append(llm_request(
            Some("fake"),
            "fake-model-2",
            Some(EventReasoningEffort::Low),
        ))
        .await
        .unwrap();
    model_preset.events().close().await;
    service
        .select_model(&model_preset, "fake", "fake-model")
        .await
        .unwrap();
    let reopened_model = service.open_session("restore-preset-model").await.unwrap();
    assert_eq!(
        service.get_selected_model(&reopened_model).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    assert_eq!(
        service.get_selected_effort(&reopened_model),
        Some(ReasoningEffort::Low)
    );

    let complete = service
        .create_session(
            &project_root,
            create_options("restore-complete", "Complete"),
        )
        .await
        .unwrap();
    complete
        .append(llm_request(
            Some("fake"),
            "fake-model-2",
            Some(EventReasoningEffort::High),
        ))
        .await
        .unwrap();
    complete.events().close().await;
    service
        .select_model(&complete, "fake", "fake-model")
        .await
        .unwrap();
    service.select_effort(&complete, ReasoningEffort::Off);
    fs::write(home.join(".moros/providers.json"), "{").unwrap();
    service.invalidate_config_cache();
    let reopened_complete = service.open_session("restore-complete").await.unwrap();
    assert_eq!(
        service.get_selected_effort(&reopened_complete),
        Some(ReasoningEffort::Off)
    );
    let lightweight = service
        .open_session_for_mutation("restore-complete")
        .await
        .unwrap();
    assert_eq!(lightweight.meta().id, "restore-complete");
    service.dispose().await;
}

#[tokio::test]
async fn set_default_model_validates_registry_and_updates_global_config() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_model_fixture(&home, &[]);
    let config_path = home.join(".moros/config.toml");
    let before = "# keep\nprovider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\n\n[ui]\ntheme = \"dark\"\n";
    fs::write(&config_path, before).unwrap();
    let service = model_service(&temp.path().join("data"), &home);

    let session = service
        .create_session(&project, create_options("default-model", "Default Model"))
        .await
        .unwrap();
    let override_session = service
        .create_session(&project, create_options("override-model", "Override Model"))
        .await
        .unwrap();
    service
        .select_model(&override_session, "fake", "fake-model")
        .await
        .unwrap();
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );

    let unknown_provider = service
        .set_default_model("missing", "fake-model")
        .await
        .unwrap_err();
    assert!(matches!(
        unknown_provider,
        SessionServiceError::ModelSelection(_)
    ));
    assert_eq!(unknown_provider.to_string(), "Unknown provider: missing");
    let unknown_model = service
        .set_default_model("fake", "missing")
        .await
        .unwrap_err();
    assert!(matches!(
        unknown_model,
        SessionServiceError::ModelSelection(_)
    ));
    assert_eq!(unknown_model.to_string(), "Unknown model: fake/missing");
    assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );

    service
        .set_default_model("fake", "fake-model-2")
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        "# keep\nprovider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"yolo\"\n\n[ui]\ntheme = \"dark\"\n"
    );
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model-2".to_owned(),
        })
    );
    assert_eq!(
        service.get_selected_model(&override_session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    let loaded = load_config(&ConfigLoaderOptions {
        home_dir: home.clone(),
        project_root: None,
    })
    .await
    .unwrap();
    assert_eq!(loaded.config.provider.as_deref(), Some("fake"));
    assert_eq!(loaded.config.model.as_deref(), Some("fake-model-2"));
    assert_eq!(loaded.config.approval, ApprovalPolicy::Yolo);
    assert_eq!(loaded.config.ui.theme, UiTheme::Dark);
    service.dispose().await;
}

#[tokio::test]
async fn set_default_effort_writes_canonical_key_and_preserves_other_settings() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_model_fixture(&home, &[]);
    let config_path = home.join(".moros/config.toml");
    fs::write(
        &config_path,
        "# keep\nprovider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\nreasoningEffort = \"low\"\n\n[ui]\ntheme = \"dark\"\n",
    )
    .unwrap();
    let service = model_service(&temp.path().join("data"), &home);
    let session = service
        .create_session(&project, create_options("default-effort", "Default Effort"))
        .await
        .unwrap();
    service.select_effort(&session, ReasoningEffort::Off);

    service
        .set_default_effort(ReasoningEffort::High)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        "# keep\nprovider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\nreasoning_effort = \"high\"\n\n[ui]\ntheme = \"dark\"\n"
    );
    let loaded = load_config(&ConfigLoaderOptions {
        home_dir: home.clone(),
        project_root: None,
    })
    .await
    .unwrap();
    assert_eq!(loaded.config.reasoning_effort, ReasoningEffort::High);
    assert_eq!(loaded.config.approval, ApprovalPolicy::Yolo);
    assert_eq!(loaded.config.ui.theme, UiTheme::Dark);
    assert_eq!(
        service.get_selected_effort(&session),
        Some(ReasoningEffort::Off)
    );

    for effort in [
        ReasoningEffort::Off,
        ReasoningEffort::Minimal,
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
        ReasoningEffort::Xhigh,
        ReasoningEffort::Max,
    ] {
        service.set_default_effort(effort).await.unwrap();
        let loaded = load_config(&ConfigLoaderOptions {
            home_dir: home.clone(),
            project_root: None,
        })
        .await
        .unwrap();
        assert_eq!(loaded.config.reasoning_effort, effort);
    }
    let text = fs::read_to_string(&config_path).unwrap();
    assert_eq!(text.matches("reasoning_effort").count(), 1);
    assert!(!text.contains("reasoningEffort"));
    assert_eq!(
        service.get_selected_effort(&session),
        Some(ReasoningEffort::Off)
    );
    service.dispose().await;
}

#[tokio::test]
async fn concurrent_default_model_and_effort_writes_serialize() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_model_fixture(&home, &[]);
    let config_path = home.join(".moros/config.toml");
    let service = model_service(&temp.path().join("data"), &home);
    let session = service
        .create_session(&project, create_options("concurrent-defaults", "Defaults"))
        .await
        .unwrap();
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );

    let (model_result, effort_result) = tokio::join!(
        service.set_default_model("fake", "fake-model-2"),
        service.set_default_effort(ReasoningEffort::High)
    );
    model_result.unwrap();
    effort_result.unwrap();

    let text = fs::read_to_string(&config_path).unwrap();
    assert!(text.contains("provider = \"fake\""));
    assert!(text.contains("model = \"fake-model-2\""));
    assert!(text.contains("reasoning_effort = \"high\""));
    assert!(text.contains("approval = \"yolo\""));
    let loaded = load_config(&ConfigLoaderOptions {
        home_dir: home.clone(),
        project_root: None,
    })
    .await
    .unwrap();
    assert_eq!(loaded.config.provider.as_deref(), Some("fake"));
    assert_eq!(loaded.config.model.as_deref(), Some("fake-model-2"));
    assert_eq!(loaded.config.reasoning_effort, ReasoningEffort::High);
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model-2".to_owned(),
        })
    );
    service.dispose().await;
}

#[tokio::test]
async fn default_config_writer_errors_propagate_without_clearing_cache() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_model_fixture(&home, &[]);
    let config_path = home.join(".moros/config.toml");
    let service = model_service(&temp.path().join("data"), &home);
    let session = service
        .create_session(&project, create_options("writer-error", "Writer Error"))
        .await
        .unwrap();
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );

    let conflicting = "reasoning_effort = \"low\"\nreasoningEffort = \"high\"\n";
    fs::write(&config_path, conflicting).unwrap();
    let error = service
        .set_default_effort(ReasoningEffort::Max)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::ConfigWrite(_)));
    assert!(error.to_string().contains("Conflicting config keys"));
    assert!(error.to_string().contains("reasoningEffort"));
    assert_eq!(fs::read_to_string(&config_path).unwrap(), conflicting);
    assert_eq!(
        service.get_selected_model(&session).await.unwrap(),
        Some(SelectedModel {
            provider: "fake".to_owned(),
            model: "fake-model".to_owned(),
        })
    );
    service.dispose().await;
}

#[tokio::test]
async fn get_config_summary_maps_safe_fields_and_mcp_servers() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let moros = home.join(".moros");
    fs::create_dir_all(&moros).unwrap();
    fs::write(
        moros.join("providers.json"),
        r#"{
  "providers": {
    "fake": {
      "api": "chat-completions",
      "baseUrl": "https://fake.test/v1",
      "apiKey": "secret-key",
      "models": [
        { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"] }
      ]
    },
    "broken": {
      "api": "chat-completions",
      "baseUrl": "ftp://broken.test/v1",
      "models": []
    }
  }
}"#,
    )
    .unwrap();
    fs::write(
        moros.join("config.toml"),
        r#"provider = "fake"
model = "fake-model"
reasoning_effort = "high"
approval = "auto"
shell_path = "/bin/zsh"
http_proxy = "http://127.0.0.1:7890"
unknown_top = 1

[limits]
max_turns = 12
spill_threshold = 1024
stream_idle_timeout_sec = 5
review_timeout_sec = 100
max_parallel_tool_calls = 2

[memory]
enabled = false
mode = "explicit_only"
window_messages = 12
max_inject_chars = 2048

[retry]
max_retries = 5
max_delay_ms = 1500

[compaction]
compact_at = 0.7
keep_recent = 0.3
summary_timeout_sec = 15

[ui]
theme = "dark"
language = "zh-CN"
notify = "desktop"
font_size = 16
work_step_detail = "detailed"

[mcp_servers.one]
command = "node"
args = ["server.mjs"]

[mcp_servers.two]
url = "https://mcp.test/mcp"
disabled = true
"#,
    )
    .unwrap();
    let service = model_service(&temp.path().join("data"), &home);

    let summary = service.get_config_summary(None).await.unwrap();
    assert_eq!(summary.provider.as_deref(), Some("fake"));
    assert_eq!(summary.model.as_deref(), Some("fake-model"));
    assert_eq!(summary.approval, ApprovalPolicy::Auto);
    assert_eq!(summary.reasoning_effort, ReasoningEffort::High);
    assert_eq!(summary.shell_path.as_deref(), Some("/bin/zsh"));
    assert_eq!(summary.http_proxy.as_deref(), Some("http://127.0.0.1:7890"));
    assert_eq!(summary.providers, ["fake"]);
    assert_eq!(summary.mcp_servers.len(), 2);
    assert_eq!(summary.mcp_servers[0].name, "one");
    assert_eq!(summary.mcp_servers[0].server_type, McpServerType::Stdio);
    assert!(summary.mcp_servers[0].enabled);
    assert_eq!(summary.mcp_servers[1].name, "two");
    assert_eq!(summary.mcp_servers[1].server_type, McpServerType::Http);
    assert!(!summary.mcp_servers[1].enabled);
    let skipped_paths: Vec<_> = summary
        .skipped
        .iter()
        .map(|skip| skip.path.as_str())
        .collect();
    assert_eq!(skipped_paths, ["providers.broken", "unknown_top"]);
    assert!(!summary.skipped[0].reason.is_empty());
    assert_eq!(summary.skipped[1].reason, "Unknown config key (stripped)");

    let json = serde_json::to_value(&summary).unwrap();
    assert_eq!(json["approval"], "auto");
    assert_eq!(json["reasoningEffort"], "high");
    assert_eq!(json["shellPath"], "/bin/zsh");
    assert_eq!(json["httpProxy"], "http://127.0.0.1:7890");
    assert_eq!(json["providers"], serde_json::json!(["fake"]));
    assert_eq!(
        json["mcpServers"],
        serde_json::json!([
            { "name": "one", "type": "stdio", "enabled": true },
            { "name": "two", "type": "http", "enabled": false }
        ])
    );
    assert_eq!(json["limits"]["maxTurns"], 12);
    assert_eq!(json["limits"]["spillThreshold"], 1024);
    assert_eq!(json["limits"]["streamIdleTimeoutSec"], 5.0);
    assert_eq!(json["limits"]["reviewTimeoutSec"], 100);
    assert_eq!(json["limits"]["maxParallelToolCalls"], 2);
    assert_eq!(json["memory"]["enabled"], false);
    assert_eq!(json["memory"]["mode"], "explicit_only");
    assert_eq!(json["memory"]["windowMessages"], 12);
    assert_eq!(json["memory"]["maxInjectChars"], 2048);
    assert_eq!(json["retry"]["maxRetries"], 5);
    assert_eq!(json["retry"]["maxDelayMs"], 1500);
    assert_eq!(json["compaction"]["compactAt"], 0.7);
    assert_eq!(json["compaction"]["keepRecent"], 0.3);
    assert_eq!(json["compaction"]["summaryTimeoutSec"], 15.0);
    assert_eq!(json["ui"]["theme"], "dark");
    assert_eq!(json["ui"]["language"], "zh-CN");
    assert_eq!(json["ui"]["notify"], "desktop");
    assert_eq!(json["ui"]["fontSize"], 16);
    assert_eq!(json["ui"]["workStepDetail"], "detailed");
    assert!(json.get("clientIdentity").is_none());
    assert!(json.get("proxyMode").is_none());
    let text = json.to_string();
    assert!(!text.contains("secret-key"));
    assert!(!text.contains("fake.test"));
    assert!(!text.contains("broken.test"));
    assert!(!text.contains("apiKey"));
    assert!(!text.contains("\"baseUrl\""));
    assert!(!text.contains("server.mjs"));
    assert!(!text.contains("mcp.test"));
    service.dispose().await;
}

#[tokio::test]
async fn get_config_summary_respects_workspace_trust_and_cache() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(project.join(".moros")).unwrap();
    fs::write(project.join("AGENTS.md"), "project rules\n").unwrap();
    fs::write(
        project.join(".moros/project.toml"),
        "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"auto\"\nreasoning_effort = \"high\"\nunknown_project = true\n\n[mcp_servers.project]\ncommand = \"node\"\n",
    )
    .unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let untrusted = service.get_config_summary(Some(&project)).await.unwrap();
    assert_eq!(untrusted.provider.as_deref(), Some("fake"));
    assert_eq!(untrusted.model.as_deref(), Some("fake-model"));
    assert_eq!(untrusted.approval, ApprovalPolicy::Yolo);
    assert_eq!(untrusted.reasoning_effort, ReasoningEffort::Off);
    assert!(untrusted.skipped.is_empty());

    let normalized = moros_core::session::normalize_project_root(&project);
    let key = serde_json::to_string(&normalized.to_string_lossy()).unwrap();
    fs::write(
        home.join(".moros/config.toml"),
        format!(
            "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"yolo\"\n\n[trusts]\n{key} = true\n"
        ),
    )
    .unwrap();
    let cached = service.get_config_summary(Some(&project)).await.unwrap();
    assert_eq!(cached.model.as_deref(), Some("fake-model"));
    assert!(cached.skipped.is_empty());

    service.invalidate_config_cache();
    let trusted = service.get_config_summary(Some(&project)).await.unwrap();
    assert_eq!(trusted.provider.as_deref(), Some("fake"));
    assert_eq!(trusted.model.as_deref(), Some("fake-model-2"));
    assert_eq!(trusted.approval, ApprovalPolicy::Auto);
    assert_eq!(trusted.reasoning_effort, ReasoningEffort::High);
    let skipped_paths: Vec<_> = trusted
        .skipped
        .iter()
        .map(|skip| skip.path.as_str())
        .collect();
    assert_eq!(skipped_paths, ["unknown_project", "mcp_servers"]);
    assert!(trusted.mcp_servers.is_empty());

    let global = service.get_config_summary(None).await.unwrap();
    assert_eq!(global.model.as_deref(), Some("fake-model-2"));
    assert_eq!(global.approval, ApprovalPolicy::Yolo);
    assert_eq!(global.reasoning_effort, ReasoningEffort::Off);
    assert!(global.skipped.is_empty());

    fs::write(home.join(".moros/providers.json"), "{").unwrap();
    service.invalidate_config_cache();
    let error = service
        .get_config_summary(Some(&project))
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Config(_)));
    service.dispose().await;
}

#[tokio::test]
async fn get_settings_reads_masked_snapshot_and_bypasses_config_cache() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let cached = service.get_config_summary(None).await.unwrap();
    assert_eq!(cached.approval, ApprovalPolicy::Yolo);
    let snapshot = service.get_settings().await.unwrap();
    assert_eq!(snapshot.config.provider.as_deref(), Some("fake"));
    assert_eq!(snapshot.config.model.as_deref(), Some("fake-model"));
    assert_eq!(snapshot.config.approval, ApprovalPolicy::Yolo);
    assert_eq!(snapshot.providers.len(), 1);
    let provider = &snapshot.providers[0];
    assert_eq!(provider.name, "fake");
    assert_eq!(provider.api_key.source, SecretSource::Literal);
    assert_eq!(provider.api_key.display, "***");
    assert_eq!(
        snapshot.config_path,
        home.join(".moros").join("config.toml").to_string_lossy()
    );
    assert_eq!(
        snapshot.providers_path,
        home.join(".moros").join("providers.json").to_string_lossy()
    );
    let json = serde_json::to_string(&snapshot).unwrap();
    assert!(!json.contains("secret-key"));

    fs::write(
        home.join(".moros/config.toml"),
        "provider = \"fake\"\nmodel = \"fake-model\"\napproval = \"auto\"\n\n[ui]\ntheme = \"dark\"\n",
    )
    .unwrap();
    let fresh = service.get_settings().await.unwrap();
    assert_eq!(fresh.config.approval, ApprovalPolicy::Auto);
    assert_eq!(fresh.config.ui.theme, UiTheme::Dark);
    let still_cached = service.get_config_summary(None).await.unwrap();
    assert_eq!(still_cached.approval, ApprovalPolicy::Yolo);
    assert_eq!(still_cached.ui.theme, UiTheme::Auto);
    service.invalidate_config_cache();
    let reloaded = service.get_config_summary(None).await.unwrap();
    assert_eq!(reloaded.approval, ApprovalPolicy::Auto);
    assert_eq!(reloaded.ui.theme, UiTheme::Dark);

    fs::write(home.join(".moros/providers.json"), "{").unwrap();
    let error = service.get_settings().await.unwrap_err();
    assert!(matches!(error, SessionServiceError::Settings(_)));
    service.dispose().await;
}

#[tokio::test]
async fn update_settings_writes_patch_invalidates_cache_and_returns_snapshot() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);
    assert_eq!(
        service.get_config_summary(None).await.unwrap().approval,
        ApprovalPolicy::Yolo
    );

    let patch = parse_settings_patch(&serde_json::json!({
        "approval": "auto",
        "reasoningEffort": "high",
        "shellPath": null,
        "ui": { "theme": "dark", "fontSize": 16 },
        "limits": { "maxTurns": 8 },
        "memory": { "enabled": false }
    }))
    .unwrap();
    let snapshot = service.update_settings(&patch).await.unwrap();
    assert_eq!(snapshot.config.provider.as_deref(), Some("fake"));
    assert_eq!(snapshot.config.model.as_deref(), Some("fake-model"));
    assert_eq!(snapshot.config.approval, ApprovalPolicy::Auto);
    assert_eq!(snapshot.config.reasoning_effort, ReasoningEffort::High);
    assert_eq!(snapshot.config.shell_path, None);
    assert_eq!(snapshot.config.ui.theme, UiTheme::Dark);
    assert_eq!(snapshot.config.ui.font_size, 16);
    assert_eq!(snapshot.config.limits.max_turns, 8);
    assert!(!snapshot.config.memory.enabled);
    assert_eq!(snapshot.providers.len(), 1);

    let summary = service.get_config_summary(None).await.unwrap();
    assert_eq!(summary.approval, ApprovalPolicy::Auto);
    assert_eq!(summary.reasoning_effort, ReasoningEffort::High);
    assert_eq!(summary.shell_path, None);
    assert_eq!(summary.ui.theme, UiTheme::Dark);
    assert_eq!(summary.limits.max_turns, 8);
    assert!(!summary.memory.enabled);

    let config_path = home.join(".moros/config.toml");
    let before_invalid = fs::read_to_string(&config_path).unwrap();
    assert!(before_invalid.contains("provider = \"fake\""));
    assert!(before_invalid.contains("model = \"fake-model\""));
    assert!(before_invalid.contains("approval = \"auto\""));
    assert!(before_invalid.contains("reasoning_effort = \"high\""));
    assert!(before_invalid.contains("theme = \"dark\""));
    assert!(before_invalid.contains("font_size = 16"));
    assert!(before_invalid.contains("max_turns = 8"));
    assert!(!before_invalid.contains("shell_path"));

    let invalid = SettingsPatch {
        approval: Some(SettingEdit::Set("yolo".to_string())),
        ui: Some(UiSettingsPatch {
            font_size: Some(SettingEdit::Set(99)),
            ..UiSettingsPatch::default()
        }),
        ..SettingsPatch::default()
    };
    let error = service.update_settings(&invalid).await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Settings(SettingsError::Validation(_))
    ));
    assert!(error.to_string().contains("ui.fontSize"));
    assert_eq!(fs::read_to_string(&config_path).unwrap(), before_invalid);

    fs::write(
        &config_path,
        "provider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\n",
    )
    .unwrap();
    let still_cached = service.get_config_summary(None).await.unwrap();
    assert_eq!(still_cached.approval, ApprovalPolicy::Auto);
    assert_eq!(still_cached.ui.theme, UiTheme::Dark);
    service.dispose().await;
}

#[tokio::test]
async fn concurrent_settings_updates_and_default_model_writes_serialize() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let patch_approval = parse_settings_patch(&serde_json::json!({ "approval": "auto" })).unwrap();
    let patch_theme =
        parse_settings_patch(&serde_json::json!({ "ui": { "theme": "dark" } })).unwrap();
    let patch_effort =
        parse_settings_patch(&serde_json::json!({ "reasoningEffort": "high" })).unwrap();
    let (approval, theme, effort) = tokio::join!(
        service.update_settings(&patch_approval),
        service.update_settings(&patch_theme),
        service.update_settings(&patch_effort)
    );
    approval.unwrap();
    theme.unwrap();
    effort.unwrap();
    let after_updates = read_settings(&home).await.unwrap();
    assert_eq!(after_updates.config.approval, ApprovalPolicy::Auto);
    assert_eq!(after_updates.config.ui.theme, UiTheme::Dark);
    assert_eq!(after_updates.config.reasoning_effort, ReasoningEffort::High);

    let patch_light =
        parse_settings_patch(&serde_json::json!({ "ui": { "theme": "light" } })).unwrap();
    let (model_result, settings_result) = tokio::join!(
        service.set_default_model("fake", "fake-model-2"),
        service.update_settings(&patch_light)
    );
    model_result.unwrap();
    settings_result.unwrap();
    let final_snapshot = read_settings(&home).await.unwrap();
    assert_eq!(final_snapshot.config.provider.as_deref(), Some("fake"));
    assert_eq!(final_snapshot.config.model.as_deref(), Some("fake-model-2"));
    assert_eq!(final_snapshot.config.ui.theme, UiTheme::Light);
    assert_eq!(final_snapshot.config.approval, ApprovalPolicy::Auto);
    assert_eq!(
        final_snapshot.config.reasoning_effort,
        ReasoningEffort::High
    );
    let summary = service.get_config_summary(None).await.unwrap();
    assert_eq!(summary.model.as_deref(), Some("fake-model-2"));
    assert_eq!(summary.ui.theme, UiTheme::Light);
    service.dispose().await;
}

fn extra_provider_draft() -> ProviderDraft {
    parse_provider_draft(&serde_json::json!({
        "api": "chat-completions",
        "baseUrl": "https://extra.example/v1",
        "apiKey": "${EXTRA_KEY}",
        "headers": { "X-Fixture": "value" },
        "models": [{ "id": "extra-model", "maxTokens": 8192, "reasoning": false, "input": ["text"] }]
    }))
    .unwrap()
}

#[tokio::test]
async fn provider_management_reveals_crud_and_invalidates_cache() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let cached = service.get_config_summary(None).await.unwrap();
    assert_eq!(cached.providers, ["fake"]);
    assert_eq!(cached.provider.as_deref(), Some("fake"));
    assert_eq!(cached.model.as_deref(), Some("fake-model"));

    assert_eq!(
        service.reveal_provider_secret("fake").await.unwrap(),
        "secret-key"
    );
    let error = service.reveal_provider_secret("missing").await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Settings(SettingsError::Message(_))
    ));
    assert_eq!(error.to_string(), "Unknown provider: missing");

    let draft = extra_provider_draft();
    let snapshot = service.upsert_provider("extra", &draft).await.unwrap();
    let names: Vec<&str> = snapshot
        .providers
        .iter()
        .map(|provider| provider.name.as_str())
        .collect();
    assert_eq!(names, ["extra", "fake"]);
    let extra = snapshot
        .providers
        .iter()
        .find(|provider| provider.name == "extra")
        .unwrap();
    assert_eq!(extra.api_key.source, SecretSource::Env);
    assert_eq!(extra.api_key.display, "${EXTRA_KEY}");
    assert_eq!(extra.models.len(), 1);
    assert_eq!(extra.models[0].id, "extra-model");
    assert_eq!(
        service.reveal_provider_secret("extra").await.unwrap(),
        "${EXTRA_KEY}"
    );
    let summary = service.get_config_summary(None).await.unwrap();
    assert_eq!(summary.providers, ["extra", "fake"]);

    let snapshot = service.rename_provider("fake", "renamed").await.unwrap();
    let names: Vec<&str> = snapshot
        .providers
        .iter()
        .map(|provider| provider.name.as_str())
        .collect();
    assert_eq!(names, ["extra", "renamed"]);
    let renamed = snapshot
        .providers
        .iter()
        .find(|provider| provider.name == "renamed")
        .unwrap();
    assert_eq!(renamed.api_key.source, SecretSource::Literal);
    assert_eq!(renamed.api_key.display, "***");
    assert_eq!(
        service.reveal_provider_secret("renamed").await.unwrap(),
        "secret-key"
    );
    assert_eq!(snapshot.config.provider.as_deref(), Some("renamed"));
    assert_eq!(snapshot.config.model.as_deref(), Some("fake-model"));
    let summary = service.get_config_summary(None).await.unwrap();
    assert_eq!(summary.providers, ["extra", "renamed"]);
    assert_eq!(summary.provider.as_deref(), Some("renamed"));

    let error = service
        .rename_provider("renamed", "extra")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Settings(SettingsError::Message(_))
    ));
    assert_eq!(error.to_string(), "Provider extra already exists");
    let error = service.upsert_provider("  ", &draft).await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Settings(SettingsError::Message(_))
    ));
    assert_eq!(error.to_string(), "Provider name must not be empty");

    let snapshot = service.delete_provider("renamed").await.unwrap();
    assert_eq!(snapshot.providers.len(), 1);
    assert_eq!(snapshot.providers[0].name, "extra");
    assert_eq!(snapshot.config.provider, None);
    assert_eq!(snapshot.config.model, None);
    let summary = service.get_config_summary(None).await.unwrap();
    assert_eq!(summary.providers, ["extra"]);
    assert_eq!(summary.provider, None);
    assert_eq!(summary.model, None);
    let error = service.delete_provider("renamed").await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Settings(SettingsError::Message(_))
    ));
    assert_eq!(error.to_string(), "Unknown provider: renamed");
    service.dispose().await;
}

#[tokio::test]
async fn provider_mutations_serialize_with_settings_and_keep_cache_on_failure() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let draft = extra_provider_draft();
    let patch = parse_settings_patch(&serde_json::json!({ "ui": { "theme": "dark" } })).unwrap();
    let (upserted, renamed, settings) = tokio::join!(
        service.upsert_provider("extra", &draft),
        service.rename_provider("fake", "renamed"),
        service.update_settings(&patch)
    );
    upserted.unwrap();
    renamed.unwrap();
    settings.unwrap();
    let final_snapshot = read_settings(&home).await.unwrap();
    let names: Vec<&str> = final_snapshot
        .providers
        .iter()
        .map(|provider| provider.name.as_str())
        .collect();
    assert_eq!(names, ["extra", "renamed"]);
    assert_eq!(final_snapshot.config.provider.as_deref(), Some("renamed"));
    assert_eq!(final_snapshot.config.model.as_deref(), Some("fake-model"));
    assert_eq!(final_snapshot.config.ui.theme, UiTheme::Dark);
    let summary = service.get_config_summary(None).await.unwrap();
    assert_eq!(summary.providers, ["extra", "renamed"]);
    assert_eq!(summary.ui.theme, UiTheme::Dark);

    let providers_path = home.join(".moros").join("providers.json");
    let before_invalid = fs::read_to_string(&providers_path).unwrap();
    let invalid = ProviderDraft {
        api: Some(ProviderApi::ChatCompletions),
        base_url: Some("ftp://bad".to_string()),
        ..ProviderDraft::default()
    };
    let error = service.upsert_provider("bad", &invalid).await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Settings(SettingsError::Validation(_))
    ));
    assert_eq!(fs::read_to_string(&providers_path).unwrap(), before_invalid);

    let config_path = home.join(".moros").join("config.toml");
    fs::write(
        &config_path,
        "provider = \"extra\"\nmodel = \"extra-model\"\napproval = \"yolo\"\n",
    )
    .unwrap();
    let still_cached = service.get_config_summary(None).await.unwrap();
    assert_eq!(still_cached.provider.as_deref(), Some("renamed"));
    assert_eq!(still_cached.ui.theme, UiTheme::Dark);
    service.dispose().await;
}

fn serve_http_once(
    status: u16,
    content_type: &str,
    body: &str,
) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_string();
    let content_type = content_type.to_string();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut raw = Vec::new();
        let mut buffer = [0_u8; 1024];
        let header_end = loop {
            let read = stream.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                break raw.len();
            }
            raw.extend_from_slice(&buffer[..read]);
            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let headers = String::from_utf8_lossy(&raw[..header_end]).to_string();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while raw.len() < header_end + content_length {
            let read = stream.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&buffer[..read]);
        }
        let request = String::from_utf8_lossy(&raw).to_string();
        let reason = if status == 200 { "OK" } else { "Error" };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).unwrap();
        stream.flush().unwrap();
        request
    });
    (format!("http://{address}/v1"), handle)
}

fn serve_models_once(body: &str) -> (String, std::thread::JoinHandle<String>) {
    serve_http_once(200, "application/json", body)
}

fn request_body(request: &str) -> serde_json::Value {
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap()
}

#[tokio::test]
async fn discover_models_uses_direct_key_saved_secret_and_validates_missing_key() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let body = serde_json::json!({
        "data": [{
            "id": "model-a",
            "name": "Model A",
            "context_window": 64000,
            "reasoning": true
        }]
    })
    .to_string();
    let (base_url, handle) = serve_models_once(&body);
    let request = DiscoverModelsRequest {
        api: ProviderApi::ChatCompletions,
        base_url: base_url.clone(),
        api_key: Some("  sk-direct  ".to_string()),
        provider_name: None,
        timeout_ms: Some(2000),
    };
    let models = service.discover_models(&request).await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "model-a");
    assert_eq!(models[0].name.as_deref(), Some("Model A"));
    assert_eq!(models[0].context_window, Some(64_000));
    assert_eq!(models[0].reasoning, Some(true));
    let captured = handle.join().unwrap();
    assert!(captured.starts_with("GET /v1/models "));
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-direct")
    );

    let (base_url, handle) = serve_models_once(r#"{"data":[{"id":"saved-model"}]}"#);
    let request = DiscoverModelsRequest {
        api: ProviderApi::ChatCompletions,
        base_url,
        api_key: None,
        provider_name: Some("fake".to_string()),
        timeout_ms: Some(2000),
    };
    let models = service.discover_models(&request).await.unwrap();
    assert_eq!(models[0].id, "saved-model");
    let captured = handle.join().unwrap();
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer secret-key")
    );

    let missing = DiscoverModelsRequest {
        api: ProviderApi::ChatCompletions,
        base_url: "http://127.0.0.1:1/v1".to_string(),
        api_key: Some("   ".to_string()),
        provider_name: None,
        timeout_ms: Some(2000),
    };
    let error = service.discover_models(&missing).await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::ModelDiscovery(DiscoverModelsError::MissingApiKey)
    ));
    assert_eq!(error.to_string(), "请先填写 API Key");
    let unknown = DiscoverModelsRequest {
        provider_name: Some("missing".to_string()),
        api_key: None,
        ..missing
    };
    let error = service.discover_models(&unknown).await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Settings(SettingsError::Message(_))
    ));
    assert_eq!(error.to_string(), "Unknown provider: missing");
    service.dispose().await;
}

#[tokio::test]
async fn lookup_model_metadata_uses_home_catalog_cache_and_bundled_snapshot() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    fs::write(
        home.join("model-catalog.json"),
        serde_json::json!({
            "fetchedAt": now,
            "catalog": {
                "service-cache-only": { "name": "From Cache", "contextWindow": 4096 }
            }
        })
        .to_string(),
    )
    .unwrap();
    let cached = service
        .lookup_model_metadata("service-cache-only")
        .await
        .unwrap();
    assert_eq!(cached.name.as_deref(), Some("From Cache"));
    assert_eq!(cached.context_window, Some(4096));
    let prefixed = service
        .lookup_model_metadata("auto/service-cache-only")
        .await
        .unwrap();
    assert_eq!(prefixed.name.as_deref(), Some("From Cache"));
    assert!(
        service
            .lookup_model_metadata("unknown-service-model")
            .await
            .is_none()
    );
    let bundled = service.lookup_model_metadata("glm-4.7").await.unwrap();
    assert_eq!(bundled.name.as_deref(), Some("GLM-4.7"));
    assert_eq!(bundled.context_window, Some(202_752));
    assert_eq!(bundled.max_tokens, Some(16_384));
    service.dispose().await;
}

#[tokio::test]
async fn test_model_streams_minimal_probe_and_returns_truncated_preview() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let long_reply = format!("  {}  ", "x".repeat(230));
    let sse = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({
            "choices": [{
                "delta": { "content": long_reply },
                "finish_reason": "stop"
            }]
        })
    );
    let (base_url, handle) = serve_http_once(200, "text/event-stream", &sse);
    let input: TestModelRequest = serde_json::from_value(serde_json::json!({
        "api": "chat-completions",
        "baseUrl": base_url,
        "modelId": "test-model",
        "apiKey": "  sk-direct  ",
        "timeoutMs": 2000
    }))
    .unwrap();
    let result = service.test_model(&input).await;
    assert!(result.ok);
    assert_eq!(result.text, Some("x".repeat(200)));
    assert!(result.error.is_none());
    assert!(result.duration_ms < 60_000);
    let serialized = serde_json::to_value(&result).unwrap();
    assert_eq!(serialized["ok"], true);
    assert_eq!(serialized["text"], "x".repeat(200));
    assert!(serialized["durationMs"].is_u64());
    assert!(serialized.get("error").is_none());

    let captured = handle.join().unwrap();
    assert!(captured.starts_with("POST /v1/chat/completions "));
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-direct")
    );
    let body = request_body(&captured);
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["max_tokens"], 16);
    assert_eq!(body["max_completion_tokens"], 16);
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(body["stream"], true);
    assert_eq!(
        body["messages"],
        serde_json::json!([{ "role": "user", "content": "Reply with OK." }])
    );
    service.dispose().await;
}

#[tokio::test]
async fn test_model_uses_saved_secret_headers_identity_and_fresh_config() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);
    let cached = service.get_config_summary(None).await.unwrap();
    assert_eq!(cached.provider.as_deref(), Some("fake"));

    fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
  "providers": {
    "fake": {
      "api": "chat-completions",
      "baseUrl": "https://fake.test/v1",
      "apiKey": "!echo command-key",
      "headers": { "X-Fixture": "probe-header" },
      "models": [{ "id": "fake-model", "maxTokens": 1000, "reasoning": false, "contextWindow": 8000 }]
    }
  }
}"#,
    )
    .unwrap();
    fs::write(
        home.join(".moros").join("config.toml"),
        "provider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\nclient_identity = \"codex\"\n",
    )
    .unwrap();

    let (base_url, handle) = serve_http_once(
        200,
        "text/event-stream",
        "data: {\"choices\":[{\"delta\":{\"content\":\" OK \"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    );
    let input = TestModelRequest {
        api: ProviderApi::ChatCompletions,
        base_url,
        model_id: "test-model".to_string(),
        api_key: None,
        provider_name: Some("fake".to_string()),
        timeout_ms: Some(2000),
        http_proxy: None,
    };
    let result = service.test_model(&input).await;
    assert!(result.ok);
    assert_eq!(result.text.as_deref(), Some("OK"));
    assert!(result.error.is_none());
    let captured = handle.join().unwrap();
    let lower = captured.to_ascii_lowercase();
    assert!(lower.contains("authorization: bearer command-key"));
    assert!(lower.contains("x-fixture: probe-header"));
    assert!(lower.contains("user-agent: codex_cli_rs/"));
    service.dispose().await;
}

#[tokio::test]
async fn test_model_returns_failure_result_without_throwing_for_invalid_setup_and_http_errors() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let missing = TestModelRequest {
        api: ProviderApi::ChatCompletions,
        base_url: "http://127.0.0.1:1/v1".to_string(),
        model_id: "test-model".to_string(),
        api_key: Some("   ".to_string()),
        provider_name: None,
        timeout_ms: Some(200),
        http_proxy: None,
    };
    let result = service.test_model(&missing).await;
    assert!(!result.ok);
    assert_eq!(result.error.as_deref(), Some("请先填写 API Key"));
    assert!(result.text.is_none());
    let serialized = serde_json::to_value(&result).unwrap();
    assert_eq!(serialized["ok"], false);
    assert_eq!(serialized["error"], "请先填写 API Key");
    assert!(serialized.get("text").is_none());

    let unknown = TestModelRequest {
        provider_name: Some("missing".to_string()),
        ..missing
    };
    let result = service.test_model(&unknown).await;
    assert!(!result.ok);
    assert_eq!(result.error.as_deref(), Some("Unknown provider: missing"));
    assert!(result.text.is_none());

    let (base_url, handle) = serve_http_once(
        500,
        "application/json",
        r#"{"error":{"message":"probe failed"}}"#,
    );
    let failing = TestModelRequest {
        api: ProviderApi::ChatCompletions,
        base_url,
        model_id: "test-model".to_string(),
        api_key: Some("sk-test".to_string()),
        provider_name: None,
        timeout_ms: Some(2000),
        http_proxy: None,
    };
    let result = service.test_model(&failing).await;
    assert!(!result.ok);
    assert_eq!(result.error.as_deref(), Some("probe failed"));
    assert!(result.text.is_none());
    handle.join().unwrap();

    fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
  "providers": {
    "broken": {
      "api": "chat-completions",
      "baseUrl": "https://broken.test/v1",
      "apiKey": "secret-key",
      "headers": { "X-Bad": "${MOROS_TEST_MODEL_UNSET_HEADER_7F3A9C}" },
      "models": [{ "id": "broken-model", "maxTokens": 1000, "reasoning": false }]
    }
  }
}"#,
    )
    .unwrap();
    let broken = TestModelRequest {
        provider_name: Some("broken".to_string()),
        api_key: Some("sk-test".to_string()),
        ..failing
    };
    let result = service.test_model(&broken).await;
    assert!(!result.ok);
    assert!(result.text.is_none());
    assert!(
        result
            .error
            .as_deref()
            .is_some_and(|error| error.contains("MOROS_TEST_MODEL_UNSET_HEADER_7F3A9C"))
    );
    service.dispose().await;
}

#[tokio::test]
async fn load_config_returns_redacted_providers_and_full_config() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_model_fixture(&home, &[]);
    fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
  "providers": {
    "fake": {
      "api": "chat-completions",
      "baseUrl": "https://fake.test/v1",
      "apiKey": "sk-plain-secret",
      "headers": {
        "Authorization": "Bearer secret-header",
        "Cookie": "session=1",
        "X-Trace": "keep-me"
      },
      "models": [{
        "id": "fake-model",
        "maxTokens": 1000,
        "reasoning": true,
        "contextWindow": 8000
      }]
    }
  }
}"#,
    )
    .unwrap();
    let service = model_service(&temp.path().join("data"), &home);

    let loaded = service.load_config(None).await.unwrap();
    assert_eq!(loaded.config.provider.as_deref(), Some("fake"));
    assert_eq!(loaded.config.model.as_deref(), Some("fake-model"));
    assert_eq!(loaded.config.approval, ApprovalPolicy::Yolo);
    assert!(loaded.skipped.is_empty());
    let provider = &loaded.providers.providers["fake"];
    assert_eq!(provider.api_key, "***");
    let headers = provider.headers.as_ref().unwrap();
    assert_eq!(
        headers.get("Authorization").map(String::as_str),
        Some("***")
    );
    assert_eq!(headers.get("Cookie").map(String::as_str), Some("***"));
    assert_eq!(headers.get("X-Trace").map(String::as_str), Some("keep-me"));
    assert_eq!(provider.models[0].id, "fake-model");
    assert_eq!(provider.models[0].max_tokens, 1000);
    assert_eq!(provider.models[0].context_window, Some(8000));

    let serialized = serde_json::to_value(&loaded).unwrap();
    assert_eq!(
        serialized["providers"]["providers"]["fake"]["apiKey"],
        "***"
    );
    assert_eq!(
        serialized["providers"]["providers"]["fake"]["headers"]["Authorization"],
        "***"
    );
    assert_eq!(serialized["config"]["provider"], "fake");
    let text = serialized.to_string();
    assert!(!text.contains("sk-plain-secret"));
    assert!(!text.contains("Bearer secret-header"));

    let again = service.load_config(None).await.unwrap();
    assert_eq!(again.providers.providers["fake"].api_key, "***");
    service.dispose().await;
}

#[tokio::test]
async fn load_config_respects_workspace_trust_cache_and_invalidation() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(project.join(".moros")).unwrap();
    fs::write(project.join("AGENTS.md"), "project rules\n").unwrap();
    fs::write(
        project.join(".moros/project.toml"),
        "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"auto\"\nreasoning_effort = \"high\"\nunknown_project = true\n\n[mcp_servers.project]\ncommand = \"node\"\n",
    )
    .unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let untrusted = service.load_config(Some(&project)).await.unwrap();
    assert_eq!(untrusted.config.provider.as_deref(), Some("fake"));
    assert_eq!(untrusted.config.model.as_deref(), Some("fake-model"));
    assert_eq!(untrusted.config.approval, ApprovalPolicy::Yolo);
    assert_eq!(untrusted.config.reasoning_effort, ReasoningEffort::Off);
    assert!(untrusted.skipped.is_empty());
    assert_eq!(untrusted.providers.providers["fake"].api_key, "***");

    let normalized = moros_core::session::normalize_project_root(&project);
    let key = serde_json::to_string(&normalized.to_string_lossy()).unwrap();
    fs::write(
        home.join(".moros/config.toml"),
        format!(
            "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"yolo\"\n\n[trusts]\n{key} = true\n"
        ),
    )
    .unwrap();
    let cached = service.load_config(Some(&project)).await.unwrap();
    assert_eq!(cached.config.model.as_deref(), Some("fake-model"));
    assert!(cached.skipped.is_empty());

    service.invalidate_config_cache();
    let trusted = service.load_config(Some(&project)).await.unwrap();
    assert_eq!(trusted.config.provider.as_deref(), Some("fake"));
    assert_eq!(trusted.config.model.as_deref(), Some("fake-model-2"));
    assert_eq!(trusted.config.approval, ApprovalPolicy::Auto);
    assert_eq!(trusted.config.reasoning_effort, ReasoningEffort::High);
    let skipped_paths: Vec<_> = trusted
        .skipped
        .iter()
        .map(|skip| skip.path.as_str())
        .collect();
    assert_eq!(skipped_paths, ["unknown_project", "mcp_servers"]);
    assert_eq!(trusted.providers.providers["fake"].api_key, "***");

    let global = service.load_config(None).await.unwrap();
    assert_eq!(global.config.model.as_deref(), Some("fake-model-2"));
    assert_eq!(global.config.approval, ApprovalPolicy::Yolo);
    assert_eq!(global.config.reasoning_effort, ReasoningEffort::Off);
    assert!(global.skipped.is_empty());

    let draft_value = serde_json::json!({ "models": [] });
    let draft = parse_provider_draft(&draft_value).unwrap();
    service.upsert_provider("fake", &draft).await.unwrap();
    let cleared = service.load_config(Some(&project)).await.unwrap();
    assert!(cleared.providers.providers["fake"].models.is_empty());
    assert_eq!(cleared.providers.providers["fake"].api_key, "***");

    fs::write(home.join(".moros/providers.json"), "{").unwrap();
    service.invalidate_config_cache();
    let error = service.load_config(None).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::Config(_)));
    service.dispose().await;
}

#[tokio::test]
async fn user_instructions_roundtrip_conflict_and_error_mapping() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let service = model_service(&temp.path().join("data"), &home);
    let path = home.join(".moros").join("AGENTS.md");

    let initial = service.get_user_instructions().await.unwrap();
    assert_eq!(initial.content, "");
    assert_eq!(initial.revision, None);
    assert!(!initial.oversized);
    assert_eq!(initial.max_bytes, MAX_INSTRUCTION_BYTES);
    assert!(!path.exists());

    let saved = service
        .save_user_instructions("Use concise answers.\n", None)
        .await
        .unwrap();
    assert_eq!(saved.content, "Use concise answers.\n");
    assert_eq!(saved.revision.as_deref().unwrap().len(), 64);
    assert!(!saved.oversized);
    assert_eq!(fs::read_to_string(&path).unwrap(), "Use concise answers.\n");
    assert_eq!(service.get_user_instructions().await.unwrap(), saved);

    let value = serde_json::to_value(&saved).unwrap();
    assert_eq!(value["content"], "Use concise answers.\n");
    assert_eq!(value["maxBytes"], MAX_INSTRUCTION_BYTES);
    assert!(value["oversized"].is_boolean());

    fs::write(&path, "external edit").unwrap();
    let error = service
        .save_user_instructions("my draft", saved.revision.as_deref())
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Instructions(InstructionsError::Conflict)
    ));
    assert_eq!(
        error.to_string(),
        "个性化指令文件已在其他位置修改，请重新加载后再保存"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "external edit");

    let current = service.get_user_instructions().await.unwrap();
    assert_eq!(current.content, "external edit");
    let too_large = "x".repeat(MAX_INSTRUCTION_BYTES + 1);
    let error = service
        .save_user_instructions(&too_large, current.revision.as_deref())
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Instructions(InstructionsError::Message(message))
            if message.contains("32 KiB")
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "external edit");

    fs::write(&path, [0xff]).unwrap();
    let error = service.get_user_instructions().await.unwrap_err();
    assert!(matches!(
        error,
        SessionServiceError::Instructions(InstructionsError::Message(message))
            if message.contains("UTF-8")
    ));
    service.dispose().await;
}

#[tokio::test]
async fn user_instructions_serialize_concurrent_saves_with_same_revision() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let service = model_service(&temp.path().join("data"), &home);

    let initial = service.get_user_instructions().await.unwrap();
    assert_eq!(initial.revision, None);
    let (first, second) = tokio::join!(
        service.save_user_instructions("first", None),
        service.save_user_instructions("second", None),
    );
    let winner = match (first, second) {
        (Ok(saved), Err(error)) | (Err(error), Ok(saved)) => {
            assert!(matches!(
                error,
                SessionServiceError::Instructions(InstructionsError::Conflict)
            ));
            saved
        }
        (Ok(left), Ok(right)) => panic!("both saves succeeded: {left:?} / {right:?}"),
        (Err(left), Err(right)) => panic!("both saves failed: {left} / {right}"),
    };
    assert_eq!(
        fs::read_to_string(home.join(".moros").join("AGENTS.md")).unwrap(),
        winner.content
    );
    assert_eq!(service.get_user_instructions().await.unwrap(), winner);
    service.dispose().await;
}

#[tokio::test]
async fn checkpoints_list_restore_and_report_snapshot_errors() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&workspace).unwrap();
    fs::write(project.join("keep.txt"), "untouched").unwrap();
    fs::write(workspace.join("a.txt"), "after").unwrap();
    let service = model_service(&data, &home);
    let mut session = service
        .create_session(
            &project,
            CreateSessionOptions {
                workspace_root: Some(workspace.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(service.latest_checkpoint(&session).await.unwrap(), None);
    assert!(service.list_checkpoints(&session).await.unwrap().is_empty());
    assert_eq!(
        service.rollback_step(&mut session, false).await.unwrap(),
        RollbackPlan::default()
    );
    assert_eq!(session.events().load().await.unwrap().len(), 1);

    let store = FileSnapshotStore::new(data.join("snapshots"));
    let before_hash = store.put(b"before").await.unwrap();
    let after_hash = store.put(b"after").await.unwrap();
    let session_id = session.meta().id.clone();
    store
        .append_record(
            &session_id,
            SnapshotRecord {
                id: "cp-1".to_owned(),
                phase: SnapshotPhase::Before,
                seq: 1,
                files: vec![SnapshotFile {
                    path: "a.txt".to_owned(),
                    op: FileChangeOp::Modify,
                    before: Some(before_hash.clone()),
                    after: None,
                }],
                ts: None,
            },
        )
        .await
        .unwrap();
    store
        .append_record(
            &session_id,
            SnapshotRecord {
                id: "cp-1".to_owned(),
                phase: SnapshotPhase::After,
                seq: 2,
                files: vec![SnapshotFile {
                    path: "a.txt".to_owned(),
                    op: FileChangeOp::Modify,
                    before: Some(before_hash),
                    after: Some(after_hash),
                }],
                ts: None,
            },
        )
        .await
        .unwrap();

    let latest = service.latest_checkpoint(&session).await.unwrap().unwrap();
    assert_eq!(latest.id, "cp-1");
    assert_eq!(latest.seq, 2);
    assert!(latest.ts.is_some());
    assert_eq!(latest.phase, None);
    assert_eq!(latest.files.len(), 1);
    let latest_json = serde_json::to_value(&latest).unwrap();
    assert!(latest_json.get("phase").is_none());
    assert!(latest_json["ts"].is_string());
    assert_eq!(latest_json["files"][0]["path"], "a.txt");

    let listed = service.list_checkpoints(&session).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].phase, Some(SnapshotPhase::After));
    let listed_json = serde_json::to_value(&listed).unwrap();
    assert_eq!(listed_json[0]["phase"], "after");

    let error = service
        .restore_checkpoint(&mut session, "missing", false)
        .await
        .unwrap_err();
    assert!(matches!(
        &error,
        SessionServiceError::Snapshot(message) if message == "Checkpoint missing does not exist"
    ));
    assert_eq!(error.to_string(), "Checkpoint missing does not exist");

    let event_count = session.events().load().await.unwrap().len();
    let dry_run = service
        .restore_checkpoint(&mut session, "cp-1", true)
        .await
        .unwrap();
    assert_eq!((dry_run.restored, dry_run.removed), (1, 0));
    assert_eq!(
        fs::read_to_string(workspace.join("a.txt")).unwrap(),
        "after"
    );
    assert_eq!(session.events().load().await.unwrap().len(), event_count);
    assert_eq!(service.list_checkpoints(&session).await.unwrap().len(), 1);

    let restored = service
        .restore_checkpoint(&mut session, "cp-1", false)
        .await
        .unwrap();
    assert_eq!((restored.restored, restored.removed), (1, 0));
    assert_eq!(
        fs::read_to_string(workspace.join("a.txt")).unwrap(),
        "before"
    );
    assert_eq!(
        fs::read_to_string(project.join("keep.txt")).unwrap(),
        "untouched"
    );
    let events = session.events().load().await.unwrap();
    assert!(matches!(
        events.last().unwrap().event,
        Event::RollbackDone { .. }
    ));

    let listed_after = service.list_checkpoints(&session).await.unwrap();
    assert_eq!(listed_after.len(), 2);
    assert_eq!(listed_after[1].phase, Some(SnapshotPhase::Rollback));
    assert_ne!(listed_after[1].id, "cp-1");
    let latest_after = service.latest_checkpoint(&session).await.unwrap().unwrap();
    assert_eq!(latest_after.id, listed_after[1].id);
    assert_eq!(latest_after.phase, None);

    let error = service
        .restore_checkpoint(&mut session, "cp-1", false)
        .await
        .unwrap_err();
    assert!(matches!(
        &error,
        SessionServiceError::Snapshot(message) if message.contains("Rollback conflicts: a.txt")
    ));
    assert_eq!(
        fs::read_to_string(workspace.join("a.txt")).unwrap(),
        "before"
    );
    service.dispose().await;
}

#[tokio::test]
async fn rollback_step_and_task_follow_workspace_root_and_dry_run() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    let workspace = temp.path().join("workspace");
    let task_workspace = temp.path().join("task-workspace");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&task_workspace).unwrap();
    fs::write(project.join("keep.txt"), "untouched").unwrap();
    fs::write(workspace.join("a.txt"), "after").unwrap();
    fs::write(task_workspace.join("a.txt"), "after").unwrap();
    fs::write(task_workspace.join("b.txt"), "new-b").unwrap();
    let service = model_service(&data, &home);
    let store = FileSnapshotStore::new(data.join("snapshots"));
    let before_a = store.put(b"before").await.unwrap();
    let after_a = store.put(b"after").await.unwrap();
    let after_b = store.put(b"new-b").await.unwrap();

    let mut step_session = service
        .create_session(
            &project,
            CreateSessionOptions {
                workspace_root: Some(workspace.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let step_id = step_session.meta().id.clone();
    store
        .append_record(
            &step_id,
            SnapshotRecord {
                id: "step-1".to_owned(),
                phase: SnapshotPhase::Before,
                seq: 1,
                files: vec![SnapshotFile {
                    path: "a.txt".to_owned(),
                    op: FileChangeOp::Modify,
                    before: Some(before_a.clone()),
                    after: None,
                }],
                ts: None,
            },
        )
        .await
        .unwrap();
    store
        .append_record(
            &step_id,
            SnapshotRecord {
                id: "step-1".to_owned(),
                phase: SnapshotPhase::After,
                seq: 2,
                files: vec![SnapshotFile {
                    path: "a.txt".to_owned(),
                    op: FileChangeOp::Modify,
                    before: Some(before_a.clone()),
                    after: Some(after_a.clone()),
                }],
                ts: None,
            },
        )
        .await
        .unwrap();
    let event_count = step_session.events().load().await.unwrap().len();
    let expected_step = RollbackPlan {
        files: vec!["a.txt".to_owned()],
        restored: 1,
        removed: 0,
    };
    let dry_run = service
        .rollback_step(&mut step_session, true)
        .await
        .unwrap();
    assert_eq!(dry_run, expected_step);
    assert_eq!(
        fs::read_to_string(workspace.join("a.txt")).unwrap(),
        "after"
    );
    assert_eq!(
        step_session.events().load().await.unwrap().len(),
        event_count
    );
    assert_eq!(
        service.list_checkpoints(&step_session).await.unwrap().len(),
        1
    );

    let plan = service
        .rollback_step(&mut step_session, false)
        .await
        .unwrap();
    assert_eq!(plan, expected_step);
    assert_eq!(
        fs::read_to_string(workspace.join("a.txt")).unwrap(),
        "before"
    );
    assert_eq!(
        fs::read_to_string(project.join("keep.txt")).unwrap(),
        "untouched"
    );
    let events = step_session.events().load().await.unwrap();
    assert!(matches!(
        events.last().unwrap().event,
        Event::RollbackDone { .. }
    ));
    let step_checkpoints = service.list_checkpoints(&step_session).await.unwrap();
    assert_eq!(step_checkpoints.len(), 2);
    assert_eq!(step_checkpoints[1].phase, Some(SnapshotPhase::Rollback));

    let mut task_session = service
        .create_session(
            &project,
            CreateSessionOptions {
                workspace_root: Some(task_workspace.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let task_id = task_session.meta().id.clone();
    store
        .append_record(
            &task_id,
            SnapshotRecord {
                id: "task-1".to_owned(),
                phase: SnapshotPhase::Before,
                seq: 1,
                files: vec![
                    SnapshotFile {
                        path: "a.txt".to_owned(),
                        op: FileChangeOp::Modify,
                        before: Some(before_a.clone()),
                        after: None,
                    },
                    SnapshotFile {
                        path: "b.txt".to_owned(),
                        op: FileChangeOp::Create,
                        before: None,
                        after: None,
                    },
                ],
                ts: None,
            },
        )
        .await
        .unwrap();
    store
        .append_record(
            &task_id,
            SnapshotRecord {
                id: "task-1".to_owned(),
                phase: SnapshotPhase::After,
                seq: 2,
                files: vec![
                    SnapshotFile {
                        path: "a.txt".to_owned(),
                        op: FileChangeOp::Modify,
                        before: Some(before_a),
                        after: Some(after_a),
                    },
                    SnapshotFile {
                        path: "b.txt".to_owned(),
                        op: FileChangeOp::Create,
                        before: None,
                        after: Some(after_b),
                    },
                ],
                ts: None,
            },
        )
        .await
        .unwrap();
    let task_plan = service
        .rollback_task(&mut task_session, false)
        .await
        .unwrap();
    assert_eq!(
        task_plan,
        RollbackPlan {
            files: vec!["a.txt".to_owned(), "b.txt".to_owned()],
            restored: 1,
            removed: 1,
        }
    );
    assert_eq!(
        fs::read_to_string(task_workspace.join("a.txt")).unwrap(),
        "before"
    );
    assert!(!task_workspace.join("b.txt").exists());
    assert_eq!(
        fs::read_to_string(project.join("keep.txt")).unwrap(),
        "untouched"
    );
    let task_checkpoints = service.list_checkpoints(&task_session).await.unwrap();
    assert_eq!(task_checkpoints.len(), 2);
    assert_eq!(task_checkpoints[1].phase, Some(SnapshotPhase::Rollback));
    let task_latest = service
        .latest_checkpoint(&task_session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task_latest.id, task_checkpoints[1].id);

    fs::write(task_workspace.join("a.txt"), "external").unwrap();
    let error = service
        .rollback_step(&mut task_session, false)
        .await
        .unwrap_err();
    assert!(matches!(
        &error,
        SessionServiceError::Snapshot(message) if message == "Rollback conflicts: a.txt"
    ));
    assert_eq!(
        fs::read_to_string(task_workspace.join("a.txt")).unwrap(),
        "external"
    );
    service.dispose().await;
}

#[tokio::test]
async fn read_file_change_and_diff_change_use_snapshots_and_report_errors() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let service = ticking_service(&data);
    let session = service
        .create_session(&project, CreateSessionOptions::default())
        .await
        .unwrap();
    let store = FileSnapshotStore::new(data.join("snapshots"));
    let before = store.put(b"a\nb\n").await.unwrap();
    let after = store.put(b"a\nc\nd\n").await.unwrap();
    let deleted = store.put(b"old\nline\n").await.unwrap();
    let binary = store.put(&[0u8, 1, 2, 255]).await.unwrap();

    let modify = session
        .append(NewEvent::new(Event::FileChanged {
            payload: FileChangedPayload {
                path: "src/main.rs".to_owned(),
                op: FileChangeOp::Modify,
                before: Some(before),
                after: Some(after),
                snapshot_id: "snap-1".to_owned(),
            },
        }))
        .await
        .unwrap();
    let content = service
        .read_file_change(&session, modify.seq)
        .await
        .unwrap();
    assert_eq!(
        content,
        FileChangeContent {
            seq: modify.seq,
            path: "src/main.rs".to_owned(),
            op: FileChangeOp::Modify,
            before: Some(b"a\nb\n".to_vec()),
            after: Some(b"a\nc\nd\n".to_vec()),
        }
    );
    let content_json = serde_json::to_value(&content).unwrap();
    assert_eq!(content_json["seq"].as_u64(), Some(modify.seq));
    assert_eq!(content_json["path"], "src/main.rs");
    assert_eq!(content_json["op"], "modify");
    assert_eq!(content_json["before"], serde_json::json!([97, 10, 98, 10]));
    assert_eq!(
        content_json["after"],
        serde_json::json!([97, 10, 99, 10, 100, 10])
    );

    let diff = service.diff_change(&session, modify.seq).await.unwrap();
    assert_eq!(diff.seq, modify.seq);
    assert_eq!(diff.path, "src/main.rs");
    assert_eq!(diff.op, FileChangeOp::Modify);
    assert_eq!(diff.diff.added, 2);
    assert_eq!(diff.diff.removed, 1);
    assert_eq!(diff.diff.before_bytes, 4);
    assert_eq!(diff.diff.after_bytes, 6);
    assert!(!diff.diff.binary);
    assert!(!diff.diff.degraded);
    assert_eq!(diff.diff.hunks.len(), 1);
    assert_eq!(diff.diff.hunks[0].old_start, 1);
    assert_eq!(diff.diff.hunks[0].old_count, 2);
    assert_eq!(diff.diff.hunks[0].new_start, 1);
    assert_eq!(diff.diff.hunks[0].new_count, 3);
    assert_eq!(diff.diff.hunks[0].lines.len(), 4);
    let diff_json = serde_json::to_value(&diff).unwrap();
    assert_eq!(diff_json["seq"].as_u64(), Some(modify.seq));
    assert_eq!(diff_json["path"], "src/main.rs");
    assert_eq!(diff_json["op"], "modify");
    assert_eq!(diff_json["added"], 2);
    assert_eq!(diff_json["removed"], 1);
    assert_eq!(diff_json["binary"], false);
    assert_eq!(diff_json["degraded"], false);
    assert_eq!(diff_json["beforeBytes"], 4);
    assert_eq!(diff_json["afterBytes"], 6);
    assert_eq!(diff_json["hunks"][0]["lines"].as_array().unwrap().len(), 4);

    let delete = session
        .append(NewEvent::new(Event::FileChanged {
            payload: FileChangedPayload {
                path: "removed.txt".to_owned(),
                op: FileChangeOp::Delete,
                before: Some(deleted),
                after: None,
                snapshot_id: "snap-2".to_owned(),
            },
        }))
        .await
        .unwrap();
    let delete_content = service
        .read_file_change(&session, delete.seq)
        .await
        .unwrap();
    assert_eq!(delete_content.before, Some(b"old\nline\n".to_vec()));
    assert_eq!(delete_content.after, None);
    assert!(serde_json::to_value(&delete_content).unwrap()["after"].is_null());
    let delete_diff = service.diff_change(&session, delete.seq).await.unwrap();
    assert_eq!(delete_diff.diff.added, 0);
    assert_eq!(delete_diff.diff.removed, 2);
    assert_eq!(delete_diff.diff.before_bytes, 9);
    assert_eq!(delete_diff.diff.after_bytes, 0);

    let create = session
        .append(NewEvent::new(Event::FileChanged {
            payload: FileChangedPayload {
                path: "assets/logo.bin".to_owned(),
                op: FileChangeOp::Create,
                before: None,
                after: Some(binary),
                snapshot_id: "snap-3".to_owned(),
            },
        }))
        .await
        .unwrap();
    let binary_content = service
        .read_file_change(&session, create.seq)
        .await
        .unwrap();
    assert_eq!(binary_content.before, None);
    assert_eq!(binary_content.after, Some(vec![0, 1, 2, 255]));
    assert!(serde_json::to_value(&binary_content).unwrap()["before"].is_null());
    let binary_diff = service.diff_change(&session, create.seq).await.unwrap();
    assert!(binary_diff.diff.binary);
    assert!(binary_diff.diff.hunks.is_empty());
    assert_eq!(binary_diff.diff.added, 0);
    assert_eq!(binary_diff.diff.removed, 0);
    assert_eq!(binary_diff.diff.after_bytes, 4);

    let mode = session
        .append(NewEvent::new(Event::ModeSwitched {
            payload: ModeSwitchedPayload {
                from: Mode::Standard,
                to: Mode::Creator,
            },
        }))
        .await
        .unwrap();
    let error = service
        .read_file_change(&session, mode.seq)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("No file change event at seq {}", mode.seq)
    );
    assert!(matches!(
        error,
        SessionServiceError::FileChange(message) if message == format!("No file change event at seq {}", mode.seq)
    ));
    let missing_seq = service.diff_change(&session, 999_999).await.unwrap_err();
    assert_eq!(
        missing_seq.to_string(),
        "No file change event at seq 999999"
    );

    let broken = session
        .append(NewEvent::new(Event::FileChanged {
            payload: FileChangedPayload {
                path: "broken.txt".to_owned(),
                op: FileChangeOp::Create,
                before: None,
                after: Some("0".repeat(64)),
                snapshot_id: "snap-4".to_owned(),
            },
        }))
        .await
        .unwrap();
    assert!(matches!(
        service.read_file_change(&session, broken.seq).await,
        Err(SessionServiceError::Snapshot(_))
    ));
    assert!(matches!(
        service.diff_change(&session, broken.seq).await,
        Err(SessionServiceError::Snapshot(_))
    ));
    service.dispose().await;
}

#[tokio::test]
async fn change_stats_aggregates_net_changes_and_skips_missing_snapshots() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let service = ticking_service(&data);
    let session = service
        .create_session(&project, CreateSessionOptions::default())
        .await
        .unwrap();
    let empty = service.change_stats(&session).await.unwrap();
    assert_eq!((empty.files, empty.added, empty.removed), (0, 0, 0));
    assert_eq!(
        serde_json::to_value(empty).unwrap(),
        serde_json::json!({ "files": 0, "added": 0, "removed": 0 })
    );

    let store = FileSnapshotStore::new(data.join("snapshots"));
    let a0 = store.put(b"x\n").await.unwrap();
    let a1 = store.put(b"x\ny\n").await.unwrap();
    let a2 = store.put(b"x\ny\nz\n").await.unwrap();
    let same = store.put(b"same\n").await.unwrap();
    let changed = store.put(b"changed\n").await.unwrap();
    let new_file = store.put(b"line1\nline2\n").await.unwrap();
    let old_file = store.put(b"p\nq\n").await.unwrap();
    let good = store.put(b"ok\n").await.unwrap();

    let append_change =
        |path: &'static str, op: FileChangeOp, before: Option<String>, after: Option<String>| {
            let session = &session;
            async move {
                session
                    .append(NewEvent::new(Event::FileChanged {
                        payload: FileChangedPayload {
                            path: path.to_owned(),
                            op,
                            before,
                            after,
                            snapshot_id: path.to_owned(),
                        },
                    }))
                    .await
                    .unwrap()
            }
        };
    append_change("a.txt", FileChangeOp::Modify, Some(a0), Some(a1.clone())).await;
    append_change("a.txt", FileChangeOp::Modify, Some(a1), Some(a2)).await;
    append_change(
        "revert.txt",
        FileChangeOp::Modify,
        Some(same.clone()),
        Some(changed.clone()),
    )
    .await;
    append_change(
        "revert.txt",
        FileChangeOp::Modify,
        Some(changed),
        Some(same),
    )
    .await;
    append_change("temp.txt", FileChangeOp::Create, None, None).await;
    append_change("old.txt", FileChangeOp::Delete, Some(old_file), None).await;
    append_change(
        "broken.txt",
        FileChangeOp::Create,
        Some("0".repeat(64)),
        Some(good),
    )
    .await;
    session
        .append(NewEvent::new(Event::ModeSwitched {
            payload: ModeSwitchedPayload {
                from: Mode::Standard,
                to: Mode::Creator,
            },
        }))
        .await
        .unwrap();
    let new_event = append_change("new.txt", FileChangeOp::Create, None, Some(new_file)).await;

    let summary = service.change_stats(&session).await.unwrap();
    assert_eq!((summary.files, summary.added, summary.removed), (3, 4, 2));
    assert_eq!(
        serde_json::to_value(summary).unwrap(),
        serde_json::json!({ "files": 3, "added": 4, "removed": 2 })
    );

    let session_id = session.meta().id.clone();
    session.events().close().await;
    service.dispose().await;
    let reopened_service = ticking_service(&data);
    let reopened = reopened_service.open_session(&session_id).await.unwrap();
    assert_eq!(
        reopened_service.change_stats(&reopened).await.unwrap(),
        summary
    );
    assert_eq!(
        reopened_service
            .read_file_change(&reopened, new_event.seq)
            .await
            .unwrap()
            .after,
        Some(b"line1\nline2\n".to_vec())
    );
    reopened_service.dispose().await;
}

fn write_service_hooks_json(root: &Path, raw: &str) {
    let dir = root.join(".moros");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("hooks.json"), raw).unwrap();
}

fn hook_stdin_command(scripts: &Path) -> String {
    fs::create_dir_all(scripts).unwrap();
    #[cfg(windows)]
    {
        let path = scripts.join("echo_stdin.cmd");
        fs::write(
            &path,
            "@echo off\r\nset \"HOOK_LINE=\"\r\nset /p HOOK_LINE=\r\necho INPUT:%HOOK_LINE%\r\necho ENV:%MOROS_HOOK_ENV%\r\nexit /b 0\r\n",
        )
        .unwrap();
        format!("\"{}\"", path.display())
    }
    #[cfg(unix)]
    {
        let path = scripts.join("echo_stdin.sh");
        fs::write(
            &path,
            "IFS= read -r line\nprintf 'INPUT:%s\\nENV:%s\\n' \"$line\" \"$MOROS_HOOK_ENV\"\n",
        )
        .unwrap();
        let escaped = path.to_string_lossy().replace('\'', "'\\''");
        format!("sh '{escaped}'")
    }
}

fn hook_trigger(session_id: &str, project_root: &Path) -> HookTriggerInput {
    HookTriggerInput {
        session_id: session_id.to_owned(),
        project_root: project_root.to_path_buf(),
        cwd: None,
        timestamp: None,
        prompt: None,
        tool: None,
        tool_input: None,
        tool_result: None,
        is_error: None,
        reason: None,
        final_text: None,
    }
}

fn hook_service(
    data_root: &Path,
    home: &Path,
    env: Option<HashMap<String, String>>,
    warnings: &Arc<Mutex<Vec<String>>>,
) -> SessionService {
    let sink = Arc::clone(warnings);
    let on_warning: ServiceWarningCallback = Arc::new(move |message| {
        sink.lock().unwrap().push(message.to_owned());
    });
    ticking_service_with_options(
        data_root,
        SessionServiceOptions {
            home_dir: Some(home.to_path_buf()),
            env,
            on_warning: Some(on_warning),
            ..Default::default()
        },
    )
}

#[tokio::test]
async fn run_hooks_wires_trust_env_defaults_warning_and_cancellation() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    let scripts = temp.path().join("scripts");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let env = HashMap::from([("MOROS_HOOK_ENV".to_owned(), "from-options".to_owned())]);

    let stdin_command = hook_stdin_command(&scripts);
    write_service_hooks_json(
        &home,
        &serde_json::json!({
            "hooks": {
                "SessionStart": [{"command": "echo user-context"}],
                "UserPromptSubmit": [{"command": stdin_command}],
            }
        })
        .to_string(),
    );

    let service = hook_service(&data, &home, Some(env.clone()), &warnings);
    let session = service
        .create_session(&project, CreateSessionOptions::default())
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    let project_root = PathBuf::from(&session.meta().project_root);
    fs::write(project_root.join("AGENTS.md"), "project rules\n").unwrap();
    write_service_hooks_json(
        &project_root,
        &serde_json::json!({
            "hooks": {"SessionStart": [{"command": "echo project-context"}]}
        })
        .to_string(),
    );

    let untrusted = service
        .run_hooks(
            HookEventName::SessionStart,
            hook_trigger(&session_id, &project_root),
            None,
        )
        .await;
    assert!(!untrusted.denied);
    assert_eq!(untrusted.additional_context, "user-context");
    assert!(warnings.lock().unwrap().is_empty());
    service.dispose().await;

    write_model_fixture(&home, &[&project_root]);
    let service = hook_service(&data, &home, Some(env), &warnings);
    let session = service.open_session(&session_id).await.unwrap();
    let trusted = service
        .run_hooks(
            HookEventName::SessionStart,
            hook_trigger(&session.meta().id, &project_root),
            None,
        )
        .await;
    assert!(!trusted.denied);
    assert_eq!(
        trusted.additional_context,
        "user-context\n\nproject-context"
    );

    let mut trigger = hook_trigger(&session.meta().id, &project_root);
    trigger.prompt = Some("hello hooks".to_owned());
    let prompted = service
        .run_hooks(HookEventName::UserPromptSubmit, trigger.clone(), None)
        .await;
    assert!(!prompted.denied);
    let mut lines = prompted.additional_context.lines();
    let echoed = lines.next().unwrap().strip_prefix("INPUT:").unwrap();
    assert_eq!(lines.next(), Some("ENV:from-options"));
    assert!(lines.next().is_none());
    let parsed: HookInput = serde_json::from_str(echoed).unwrap();
    assert_eq!(parsed.event, HookEventName::UserPromptSubmit);
    assert_eq!(parsed.session_id, session.meta().id);
    assert_eq!(parsed.project_root, project_root);
    assert_eq!(parsed.cwd, project_root);
    assert_eq!(parsed.prompt.as_deref(), Some("hello hooks"));
    assert_eq!(parsed.timestamp.len(), 24);
    assert!(parsed.timestamp.ends_with('Z'));
    assert_eq!(parsed.timestamp.chars().nth(4), Some('-'));
    assert_eq!(parsed.timestamp.chars().nth(10), Some('T'));

    let before = warnings.lock().unwrap().len();
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let outcome = service
        .run_hooks(HookEventName::UserPromptSubmit, trigger, Some(cancelled))
        .await;
    assert!(outcome.decisions.is_empty());
    assert!(outcome.additional_context.is_empty());
    assert!(!outcome.denied);
    {
        let warnings = warnings.lock().unwrap();
        assert!(
            warnings[before..]
                .iter()
                .any(|message| message == "UserPromptSubmit hook failed: hook was cancelled")
        );
    }
    service.dispose().await;
}

#[tokio::test]
async fn run_hooks_warns_on_invalid_config_and_fails_open() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    write_service_hooks_json(&home, "{bad");

    let service = hook_service(&data, &home, None, &warnings);
    let session = service
        .create_session(&project, CreateSessionOptions::default())
        .await
        .unwrap();
    let outcome = service
        .run_hooks(
            HookEventName::SessionStart,
            hook_trigger(&session.meta().id, Path::new(&session.meta().project_root)),
            None,
        )
        .await;
    assert!(outcome.decisions.is_empty());
    assert!(outcome.additional_context.is_empty());
    assert!(!outcome.denied);
    assert!(outcome.reason.is_none());
    {
        let warnings = warnings.lock().unwrap();
        assert!(
            warnings
                .iter()
                .any(|message| message.starts_with("Invalid hooks config")
                    && message.contains("hooks.json")),
            "warnings={warnings:?}"
        );
    }
    service.dispose().await;
}

fn attachment_png_header(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0_u8; 24];
    bytes[..8].copy_from_slice(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    bytes[8..12].copy_from_slice(&13_u32.to_be_bytes());
    bytes[12..16].copy_from_slice(b"IHDR");
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    bytes
}

#[tokio::test]
async fn prepare_image_entry_points_share_validation_and_error_contract() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(project.join("images")).unwrap();
    let bytes = attachment_png_header(3, 2);
    fs::write(project.join("images").join("pixel.png"), &bytes).unwrap();
    let service = ticking_service(&data);

    let from_file = service
        .prepare_image(&project, Path::new("images/pixel.png"))
        .await
        .unwrap();
    let expected = prepare_image_buffer(&bytes).unwrap();
    assert_eq!(from_file, expected);
    assert_eq!(from_file.media_type, ImageMediaType::Png);
    assert_eq!((from_file.width, from_file.height), (3, 2));
    assert_eq!(from_file.source_url, None);

    let from_bytes = service.prepare_image_bytes(&bytes).unwrap();
    assert_eq!(from_bytes, from_file);

    for invalid in [b"not an image".as_slice(), &[0xff, 0xd8, 0xff]] {
        let error = service.prepare_image_bytes(invalid).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
        );
        assert!(matches!(
            error,
            SessionServiceError::ImageFile(ImageFileError::UnsupportedOrCorrupt)
        ));
    }

    let too_wide = attachment_png_header(2001, 2);
    let error = service.prepare_image_bytes(&too_wide).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Image is 2001x2; the maximum is 2000x2000. Resize it before attaching."
    );
    assert!(matches!(
        error,
        SessionServiceError::ImageFile(ImageFileError::DimensionsTooLarge {
            width: 2001,
            height: 2
        })
    ));

    let missing = service
        .prepare_image(&project, Path::new("images/missing.png"))
        .await
        .unwrap_err();
    let missing_path = match &missing {
        SessionServiceError::ImageFile(ImageFileError::FileNotFound(path)) => path.clone(),
        other => panic!("unexpected missing image error: {other:?}"),
    };
    assert!(missing_path.ends_with("missing.png"), "{missing_path}");
    assert!(missing.to_string().starts_with("Image file not found: "));

    let unsupported = service
        .prepare_image_url("file:///etc/passwd")
        .await
        .unwrap_err();
    assert_eq!(
        unsupported.to_string(),
        "Unsupported image URL protocol: file"
    );
    assert!(matches!(
        unsupported,
        SessionServiceError::ImageUrl(ImageUrlError::UnsupportedProtocol(protocol)) if protocol == "file"
    ));

    let blocked = service
        .prepare_image_url("http://127.0.0.1/a.png")
        .await
        .unwrap_err();
    assert_eq!(
        blocked.to_string(),
        "Image URL host resolves to a private or reserved address: 127.0.0.1"
    );
    assert!(matches!(
        blocked,
        SessionServiceError::ImageUrl(ImageUrlError::BlockedAddress { host }) if host == "127.0.0.1"
    ));
    service.dispose().await;
}

#[tokio::test]
async fn read_attachment_uses_first_event_metadata_and_reports_missing_files() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let service = ticking_service(&data);
    let session = service
        .create_session(&project, create_options("attachments", "Attachments"))
        .await
        .unwrap();
    let target_meta = UserInputImage {
        attachment_id: "target".to_owned(),
        media_type: ImageMediaType::Jpeg,
        width: 640,
        height: 480,
        bytes: 6,
        source_url: Some("https://example.com/cat.jpg".to_owned()),
    };
    session
        .append(user_input_with_images("other", &["other-image"]))
        .await
        .unwrap();
    session
        .append(NewEvent::new(Event::ToolResult {
            payload: ToolResultPayload {
                tool: "vision".to_owned(),
                result: "image".to_owned(),
                is_error: false,
                tool_call_id: "call-1".to_owned(),
                elapsed_ms: None,
                spill_path: None,
                truncated: None,
                images: Some(vec![target_meta.clone()]),
            },
        }))
        .await
        .unwrap();
    session
        .append(user_input_with_images("duplicate", &["target"]))
        .await
        .unwrap();
    session
        .append(user_input_with_images("ghost", &["ghost"]))
        .await
        .unwrap();
    session
        .append(user_input_with_images("invalid", &["../escape"]))
        .await
        .unwrap();
    AttachmentStore::new()
        .put(session.directory(), "target", b"abcdef")
        .await
        .unwrap();

    let content: AttachmentContent = service.read_attachment(&session, "target").await.unwrap();
    assert_eq!(content.attachment_id, "target");
    assert_eq!(content.media_type, ImageMediaType::Jpeg);
    assert_eq!((content.width, content.height), (640, 480));
    assert_eq!(content.data, "YWJjZGVm");
    let json = serde_json::to_value(&content).unwrap();
    assert_eq!(json["attachmentId"], "target");
    assert_eq!(json["mediaType"], "image/jpeg");
    assert_eq!(json["width"], 640);
    assert_eq!(json["height"], 480);
    assert_eq!(json["data"], "YWJjZGVm");
    assert!(json.get("sourceUrl").is_none());

    let unknown = service
        .read_attachment(&session, "missing")
        .await
        .unwrap_err();
    assert_eq!(unknown.to_string(), "Unknown attachment: missing");
    assert!(
        matches!(unknown, SessionServiceError::Attachment(message) if message == "Unknown attachment: missing")
    );

    let ghost = service
        .read_attachment(&session, "ghost")
        .await
        .unwrap_err();
    assert!(matches!(
        ghost,
        SessionServiceError::AttachmentStore(AttachmentStoreError::Io(ref error))
            if error.kind() == std::io::ErrorKind::NotFound
    ));

    let invalid = service
        .read_attachment(&session, "../escape")
        .await
        .unwrap_err();
    assert_eq!(invalid.to_string(), "Invalid attachment id");
    assert!(matches!(
        invalid,
        SessionServiceError::AttachmentStore(AttachmentStoreError::InvalidAttachmentId)
    ));
    service.dispose().await;
}

#[tokio::test]
async fn workspace_trust_status_lists_resources_in_root_order() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    let extra = temp.path().join("extra");
    let empty = temp.path().join("empty");
    fs::create_dir_all(project.join(".moros/skills/beta")).unwrap();
    fs::create_dir_all(project.join(".moros/skills/alpha")).unwrap();
    fs::create_dir_all(project.join(".moros/skills/not-a-skill")).unwrap();
    fs::write(project.join(".moros/project.toml"), "").unwrap();
    fs::write(project.join("AGENTS.md"), "rules\n").unwrap();
    for name in ["beta", "alpha"] {
        fs::write(
            project.join(".moros/skills").join(name).join("SKILL.md"),
            format!("---\nname: {name}\n---\nbody\n"),
        )
        .unwrap();
    }
    fs::create_dir_all(extra.join(".moros/skills/gamma")).unwrap();
    fs::write(extra.join("AGENTS.md"), "extra rules\n").unwrap();
    fs::write(
        extra.join(".moros/skills/gamma/SKILL.md"),
        "---\nname: gamma\n---\n",
    )
    .unwrap();
    fs::create_dir_all(&empty).unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&temp.path().join("data"), &home);

    let roots = vec![project.clone(), extra.clone(), project.clone()];
    let status: WorkspaceTrustStatus = service
        .get_workspace_trust(&project, Some(&roots))
        .await
        .unwrap();
    assert!(status.required);
    assert_eq!(status.decision, None);
    assert_eq!(
        status.files,
        vec![
            project.join(".moros/project.toml"),
            project.join("AGENTS.md"),
            project.join(".moros/skills/alpha/SKILL.md"),
            project.join(".moros/skills/beta/SKILL.md"),
            extra.join("AGENTS.md"),
            extra.join(".moros/skills/gamma/SKILL.md"),
        ]
    );
    assert_eq!(
        status.skill_directories,
        vec![project.join(".moros/skills"), extra.join(".moros/skills")]
    );
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["required"], true);
    assert!(json["decision"].is_null());
    assert_eq!(
        json["skillDirectories"][0],
        serde_json::to_value(&status.skill_directories[0]).unwrap()
    );

    let safe = service.get_workspace_trust(&empty, None).await.unwrap();
    assert!(!safe.required);
    assert_eq!(safe.decision, Some(true));
    assert!(safe.files.is_empty());
    assert!(safe.skill_directories.is_empty());
    service.dispose().await;
}

#[tokio::test]
async fn workspace_trust_decisions_gate_config_and_persist_across_services() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    let extra = temp.path().join("extra");
    for root in [&project, &extra] {
        fs::create_dir_all(root.join(".moros")).unwrap();
        fs::write(
            root.join(".moros/project.toml"),
            "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"auto\"\nreasoning_effort = \"high\"\n",
        )
        .unwrap();
        fs::write(root.join("AGENTS.md"), "project rules\n").unwrap();
    }
    write_model_fixture(&home, &[]);
    let service = model_service(&data, &home);
    let roots = vec![project.clone(), extra.clone()];

    assert_eq!(
        service
            .get_config_summary(Some(&project))
            .await
            .unwrap()
            .model
            .as_deref(),
        Some("fake-model")
    );
    let untrusted = service.get_workspace_trust(&project, None).await.unwrap();
    assert!(untrusted.required);
    assert_eq!(untrusted.decision, None);

    service
        .accept_workspace_trust(&project, false, Some(&roots))
        .await
        .unwrap();
    let trusted = service.get_config_summary(Some(&project)).await.unwrap();
    assert_eq!(trusted.model.as_deref(), Some("fake-model-2"));
    assert_eq!(trusted.approval, ApprovalPolicy::Auto);
    assert_eq!(trusted.reasoning_effort, ReasoningEffort::High);
    assert_eq!(
        service
            .get_workspace_trust(&project, None)
            .await
            .unwrap()
            .decision,
        Some(true)
    );
    assert_eq!(
        service
            .get_workspace_trust(&extra, None)
            .await
            .unwrap()
            .decision,
        Some(true)
    );
    let config_path = home.join(".moros/config.toml");
    let config_text = fs::read_to_string(&config_path).unwrap();
    assert!(!config_text.contains("[trusts]"), "仅本次运行不应写盘");

    let fresh = model_service(&temp.path().join("data-2"), &home);
    assert_eq!(
        fresh
            .get_workspace_trust(&project, None)
            .await
            .unwrap()
            .decision,
        None
    );
    assert_eq!(
        fresh
            .get_config_summary(Some(&project))
            .await
            .unwrap()
            .model
            .as_deref(),
        Some("fake-model")
    );

    fresh
        .deny_workspace_trust(&project, Some(&roots))
        .await
        .unwrap();
    assert_eq!(
        fresh
            .get_workspace_trust(&project, None)
            .await
            .unwrap()
            .decision,
        Some(false)
    );
    assert_eq!(
        fresh
            .get_workspace_trust(&extra, None)
            .await
            .unwrap()
            .decision,
        Some(false)
    );
    assert_eq!(
        fresh
            .get_config_summary(Some(&project))
            .await
            .unwrap()
            .model
            .as_deref(),
        Some("fake-model")
    );
    let denied_text = fs::read_to_string(&config_path).unwrap();
    assert_eq!(denied_text.matches("[trusts]").count(), 1);
    assert_eq!(denied_text.matches("= false").count(), 2);

    fresh
        .accept_workspace_trust(&project, true, Some(&roots))
        .await
        .unwrap();
    assert_eq!(
        fresh
            .get_workspace_trust(&project, None)
            .await
            .unwrap()
            .decision,
        Some(true)
    );
    assert_eq!(
        fresh
            .get_workspace_trust(&extra, None)
            .await
            .unwrap()
            .decision,
        Some(true)
    );
    assert_eq!(
        fresh
            .get_config_summary(Some(&project))
            .await
            .unwrap()
            .model
            .as_deref(),
        Some("fake-model-2")
    );
    let accepted_text = fs::read_to_string(&config_path).unwrap();
    assert_eq!(accepted_text.matches("[trusts]").count(), 1);
    assert_eq!(accepted_text.matches("= true").count(), 2);
    assert_eq!(accepted_text.matches("= false").count(), 0);

    let persisted = model_service(&temp.path().join("data-3"), &home);
    assert_eq!(
        persisted
            .get_workspace_trust(&project, None)
            .await
            .unwrap()
            .decision,
        Some(true)
    );
    assert_eq!(
        persisted
            .get_config_summary(Some(&project))
            .await
            .unwrap()
            .model
            .as_deref(),
        Some("fake-model-2")
    );
    service.dispose().await;
    fresh.dispose().await;
    persisted.dispose().await;
}

#[tokio::test]
async fn skills_facade_lists_directories_and_gates_project_skills_by_trust() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    let extra = temp.path().join("extra");
    fs::create_dir_all(project.join(".moros/skills/project-skill")).unwrap();
    fs::create_dir_all(extra.join(".moros/skills/extra-skill")).unwrap();
    fs::write(
        project.join(".moros/skills/project-skill/SKILL.md"),
        "---\nname: project-skill\ndescription: project desc\n---\nproject body\n",
    )
    .unwrap();
    fs::write(
        extra.join(".moros/skills/extra-skill/SKILL.md"),
        "---\nname: extra-skill\ndescription: extra desc\n---\nextra body\n",
    )
    .unwrap();
    fs::create_dir_all(home.join(".agents/skills/agent-skill")).unwrap();
    fs::write(
        home.join(".agents/skills/agent-skill/SKILL.md"),
        "---\nname: agent-skill\ndescription: agent desc\n---\nagent body\n",
    )
    .unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&data, &home);
    service
        .create_skill(
            "user-skill",
            &SkillDraft {
                description: " user desc ".to_owned(),
                body: "user body\n".to_owned(),
            },
        )
        .await
        .unwrap();

    let dirs: SkillsDirectories = service.skills_directories(Some(&project));
    assert_eq!(dirs.user, home.join(".moros").join("skills"));
    assert_eq!(
        dirs.all_user,
        vec![
            home.join(".moros").join("skills"),
            home.join(".agents").join("skills"),
            home.join(".codex").join("skills"),
            home.join(".claude").join("skills"),
        ]
    );
    assert_eq!(dirs.project, Some(project.join(".moros").join("skills")));
    let dirs_json = serde_json::to_value(&dirs).unwrap();
    assert_eq!(
        dirs_json["allUser"][0],
        serde_json::to_value(&dirs.all_user[0]).unwrap()
    );
    let no_project = service.skills_directories(None);
    assert_eq!(no_project.project, None);
    assert!(
        serde_json::to_value(&no_project)
            .unwrap()
            .get("project")
            .is_none()
    );

    let user_only: Vec<SkillSummary> = service.list_skills(None, None).await.unwrap();
    let names: Vec<_> = user_only.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, ["agent-skill", "user-skill"]);
    assert!(
        user_only
            .iter()
            .all(|skill| skill.scope == SkillScope::User)
    );

    let untrusted_project = service
        .list_skills(Some(&project), Some(&[project.clone(), extra.clone()]))
        .await
        .unwrap();
    assert_eq!(
        untrusted_project
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["agent-skill", "user-skill"]
    );

    let roots = vec![project.clone(), extra.clone(), project.clone()];
    service
        .accept_workspace_trust(&project, false, Some(&roots))
        .await
        .unwrap();
    let trusted: Vec<SkillSummary> = service
        .list_skills(Some(&project), Some(&roots))
        .await
        .unwrap();
    assert_eq!(
        trusted
            .iter()
            .map(|skill| (skill.name.as_str(), skill.scope))
            .collect::<Vec<_>>(),
        [
            ("agent-skill", SkillScope::User),
            ("extra-skill", SkillScope::Project),
            ("project-skill", SkillScope::Project),
            ("user-skill", SkillScope::User),
        ]
    );

    let fresh = model_service(&temp.path().join("data-2"), &home);
    let fresh_names: Vec<_> = fresh
        .list_skills(Some(&project), Some(&[project.clone(), extra.clone()]))
        .await
        .unwrap()
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    assert_eq!(fresh_names, ["agent-skill", "user-skill"]);
    service.dispose().await;
    fresh.dispose().await;
}

#[tokio::test]
async fn skills_facade_runs_user_crud_and_folder_import_round_trip() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    write_model_fixture(&home, &[]);
    let service = model_service(&data, &home);
    let draft = SkillDraft {
        description: "  第一版说明  ".to_owned(),
        body: "初始正文\n".to_owned(),
    };

    let created: SkillSummary = service.create_skill("demo", &draft).await.unwrap();
    assert_eq!(created.name, "demo");
    assert_eq!(created.description, "第一版说明");
    assert_eq!(created.scope, SkillScope::User);
    assert_eq!(
        created.path,
        home.join(".moros")
            .join("skills")
            .join("demo")
            .join("SKILL.md")
    );
    let document: SkillDocument = service.get_skill_document(&created.path).await.unwrap();
    assert_eq!(document.name, "demo");
    assert_eq!(document.description, "第一版说明");
    assert_eq!(document.body, "初始正文\n");

    let updated = service
        .update_skill(
            &created.path,
            &SkillDraft {
                description: "  新版说明  ".to_owned(),
                body: "更新正文\n".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.description, "新版说明");
    let document = service.get_skill_document(&created.path).await.unwrap();
    assert_eq!(document.description, "新版说明");
    assert_eq!(document.body, "更新正文\n");

    let duplicate = service.create_skill("demo", &draft).await.unwrap_err();
    assert_eq!(duplicate.to_string(), "技能 demo 已存在");
    assert!(
        matches!(duplicate, SessionServiceError::Skill(message) if message == "技能 demo 已存在")
    );
    let invalid = service.create_skill("Bad Name", &draft).await.unwrap_err();
    assert!(matches!(invalid, SessionServiceError::Skill(_)));
    assert!(invalid.to_string().contains("kebab-case"));

    let outside = temp.path().join("outside").join("SKILL.md");
    let outside_error = service.delete_skill(&outside).await.unwrap_err();
    assert_eq!(
        outside_error.to_string(),
        "只能操作用户技能目录 ~/.moros/skills 内的技能"
    );
    assert!(matches!(outside_error, SessionServiceError::Skill(_)));

    let source = temp.path().join("import-source");
    fs::create_dir_all(source.join("scripts")).unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: imported\ndescription: imported desc\n---\nImported body\n",
    )
    .unwrap();
    fs::write(source.join("scripts/run.txt"), "echo hi\n").unwrap();
    let imported = service.import_skill(&source).await.unwrap();
    assert_eq!(imported.name, "imported");
    assert_eq!(imported.description, "imported desc");
    assert_eq!(imported.scope, SkillScope::User);
    assert_eq!(
        imported.path,
        home.join(".moros")
            .join("skills")
            .join("imported")
            .join("SKILL.md")
    );
    assert_eq!(
        fs::read_to_string(
            home.join(".moros")
                .join("skills")
                .join("imported")
                .join("scripts")
                .join("run.txt")
        )
        .unwrap(),
        "echo hi\n"
    );
    let duplicate_import = service.import_skill(&source).await.unwrap_err();
    assert_eq!(duplicate_import.to_string(), "技能 imported 已存在");

    service.delete_skill(&created.path).await.unwrap();
    assert!(!home.join(".moros").join("skills").join("demo").exists());
    service.delete_skill(&created.path).await.unwrap();

    let missing = service
        .get_skill_document(&home.join("missing").join("SKILL.md"))
        .await
        .unwrap_err();
    assert!(matches!(missing, SessionServiceError::Skill(_)));
    service.dispose().await;
}

#[tokio::test]
async fn export_session_uses_primary_workspace_root_and_extension_formats() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    let workspace = temp.path().join("workspace");
    let extra = temp.path().join("extra");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&extra).unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&data, &home);
    let session = service
        .create_session(
            &project,
            CreateSessionOptions {
                workspace_root: Some(workspace.clone()),
                roots: Some(vec![workspace.clone(), extra.clone()]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = session.meta().id.clone();
    let event_count = session.events().snapshot().await.unwrap().len();

    let default_result: SessionExportResult =
        service.export_session(&session, None, false).await.unwrap();
    let expected_default = workspace.join(format!("moros-{id}.md"));
    assert_eq!(
        normalize_project_root(Path::new(&default_result.path)),
        normalize_project_root(&expected_default)
    );
    assert_eq!(default_result.format, SessionExportFormat::Markdown);
    assert!(default_result.created);
    let markdown = fs::read_to_string(&expected_default).unwrap();
    assert!(markdown.starts_with(&format!("# Moros Harness session {id}\n")));
    assert!(
        markdown
            .contains("> Exported from append-only stream.jsonl; replayable with Core.replay().")
    );
    assert_eq!(
        default_result.bytes as u64,
        fs::metadata(&expected_default).unwrap().len()
    );
    assert_eq!(
        session.events().snapshot().await.unwrap().len(),
        event_count
    );

    fs::write(&expected_default, "stale").unwrap();
    let overwritten = service.export_session(&session, None, false).await.unwrap();
    assert!(!overwritten.created);
    assert!(
        fs::read_to_string(&expected_default)
            .unwrap()
            .starts_with(&format!("# Moros Harness session {id}\n"))
    );
    assert_eq!(
        session.events().snapshot().await.unwrap().len(),
        event_count
    );

    let json_result = service
        .export_session(&session, Some("exports/chat.JSON"), false)
        .await
        .unwrap();
    assert_eq!(json_result.format, SessionExportFormat::Json);
    assert!(json_result.created);
    let expected_json = workspace.join("exports").join("chat.JSON");
    assert_eq!(
        normalize_project_root(Path::new(&json_result.path)),
        normalize_project_root(&expected_json)
    );
    let snapshot: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&expected_json).unwrap()).unwrap();
    assert_eq!(snapshot["schema"], "moros.session-export");
    assert_eq!(snapshot["version"], 1);
    assert_eq!(snapshot["session"]["id"], id);
    assert_eq!(snapshot["eventCount"], event_count);
    assert_eq!(snapshot["replayable"], true);
    let result_json = serde_json::to_value(&json_result).unwrap();
    assert_eq!(result_json["format"], "json");
    assert_eq!(result_json["created"], true);
    assert_eq!(result_json["bytes"], json_result.bytes);

    let html_result = service
        .export_session(&session, Some("chat.HTM"), false)
        .await
        .unwrap();
    assert_eq!(html_result.format, SessionExportFormat::Html);
    let html = fs::read_to_string(workspace.join("chat.HTM")).unwrap();
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("<style>"));
    assert!(!html.contains("src=\"http"));
    assert_eq!(
        session.events().snapshot().await.unwrap().len(),
        event_count
    );
    service.dispose().await;
}

#[tokio::test]
async fn export_session_enforces_sandbox_and_allows_explicit_outside_target() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&data, &home);
    let session = service
        .create_session(&project, CreateSessionOptions::default())
        .await
        .unwrap();
    let id = session.meta().id.clone();
    let event_count = session.events().snapshot().await.unwrap().len();

    let escaped = service
        .export_session(&session, Some("../escape.md"), false)
        .await
        .unwrap_err();
    assert_eq!(escaped.to_string(), "Path escapes the project root");
    assert!(matches!(&escaped, SessionServiceError::Export(_)));
    assert!(!temp.path().join("escape.md").exists());

    let protected = service
        .export_session(&session, Some(".moros/leak.md"), false)
        .await
        .unwrap_err();
    assert_eq!(
        protected.to_string(),
        "Access to protected project metadata is not allowed"
    );
    assert!(matches!(&protected, SessionServiceError::Export(_)));

    let relative_with_flag = service
        .export_session(&session, Some("../still-relative.md"), true)
        .await
        .unwrap_err();
    assert_eq!(
        relative_with_flag.to_string(),
        "Path escapes the project root"
    );

    let outside_target = temp.path().join("outside").join("conversation.json");
    let blocked_absolute = service
        .export_session(&session, outside_target.to_str(), false)
        .await
        .unwrap_err();
    assert!(matches!(&blocked_absolute, SessionServiceError::Export(_)));
    assert!(!outside_target.exists());

    let allowed_absolute = service
        .export_session(&session, outside_target.to_str(), true)
        .await
        .unwrap();
    assert_eq!(allowed_absolute.format, SessionExportFormat::Json);
    assert!(allowed_absolute.created);
    assert_eq!(
        normalize_project_root(Path::new(&allowed_absolute.path)),
        normalize_project_root(&outside_target)
    );
    let outside_snapshot: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&outside_target).unwrap()).unwrap();
    assert_eq!(outside_snapshot["session"]["id"], id);
    assert_eq!(outside_snapshot["eventCount"], event_count);

    let default_with_flag = service.export_session(&session, None, true).await.unwrap();
    let expected_default = project.join(format!("moros-{id}.md"));
    assert_eq!(
        normalize_project_root(Path::new(&default_with_flag.path)),
        normalize_project_root(&expected_default)
    );
    assert!(default_with_flag.created);
    assert!(expected_default.exists());
    assert_eq!(
        session.events().snapshot().await.unwrap().len(),
        event_count
    );
    service.dispose().await;
}

#[tokio::test]
async fn replay_reads_full_id_raw_events_without_side_effects() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&data, &home);
    let session = service
        .create_session(&project, CreateSessionOptions::default())
        .await
        .unwrap();
    let id = session.meta().id.clone();
    session
        .append(NewEvent::new(Event::ModeSwitched {
            payload: ModeSwitchedPayload {
                from: Mode::Standard,
                to: Mode::Creator,
            },
        }))
        .await
        .unwrap();
    let snapshot = session.events().snapshot().await.unwrap();

    let records = service.replay(&id).await.unwrap();
    assert_eq!(&records, snapshot.as_ref());
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].seq, 1);
    assert!(matches!(records[0].event, Event::SessionCreated { .. }));
    assert_eq!(records[1].seq, 2);
    assert!(matches!(
        &records[1].event,
        Event::ModeSwitched { payload } if payload.from == Mode::Standard && payload.to == Mode::Creator
    ));
    assert!(!session.directory().join(LEASE_FILENAME).exists());
    assert_eq!(
        session.events().snapshot().await.unwrap().len(),
        records.len()
    );

    let prefix = &id[..8];
    let prefix_error = service.replay(prefix).await.unwrap_err();
    assert!(matches!(
        prefix_error,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
    let missing = service.replay("missing-session").await.unwrap_err();
    assert!(matches!(
        missing,
        SessionServiceError::Session(SessionManagerError::SessionNotFound { .. })
    ));
    let invalid = service.replay("../escape").await.unwrap_err();
    assert!(matches!(
        invalid,
        SessionServiceError::Session(SessionManagerError::InvalidSessionId)
    ));
    service.dispose().await;
}

#[tokio::test]
async fn session_metrics_aggregate_usage_and_clamp_cache_hit_rate() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_model_fixture(&home, &[]);
    let service = model_service(&data, &home);
    let session = service
        .create_session(&project, CreateSessionOptions::default())
        .await
        .unwrap();

    let empty = service.get_session_metrics(&session).await.unwrap();
    assert_eq!(empty, SessionMetrics::default());
    let empty_json = serde_json::to_value(empty).unwrap();
    assert_eq!(
        empty_json,
        serde_json::json!({
            "contextUsed": 0,
            "cacheHitRate": 0.0,
            "inputTokens": 0,
            "outputTokens": 0,
            "cacheReadTokens": 0,
            "cacheWriteTokens": 0,
        })
    );

    let response = |input: u64, output: u64, read: Option<u64>, write: Option<u64>| -> NewEvent {
        NewEvent::new(Event::LlmResponse {
            payload: LlmResponsePayload {
                text: String::new(),
                reasoning: None,
                tool_calls: Vec::new(),
                consumed_task_ids: None,
                usage: Usage {
                    input_tokens: input,
                    output_tokens: output,
                    cache_read_tokens: read,
                    cache_write_tokens: write,
                },
                stop_reason: "end_turn".to_owned(),
            },
        })
    };
    session
        .append(response(100, 40, Some(30), Some(10)))
        .await
        .unwrap();
    session
        .append(response(250, 50, Some(150), None))
        .await
        .unwrap();

    let metrics = service.get_session_metrics(&session).await.unwrap();
    assert_eq!(metrics.context_used, 250);
    assert_eq!(metrics.input_tokens, 350);
    assert_eq!(metrics.output_tokens, 90);
    assert_eq!(metrics.cache_read_tokens, 180);
    assert_eq!(metrics.cache_write_tokens, 10);
    assert!((metrics.cache_hit_rate - 180.0 / 350.0).abs() < 1e-12);

    session
        .append(response(10, 5, Some(999), Some(0)))
        .await
        .unwrap();
    let event_count = session.events().snapshot().await.unwrap().len();
    let clamped = service.get_session_metrics(&session).await.unwrap();
    assert_eq!(clamped.context_used, 10);
    assert_eq!(clamped.input_tokens, 360);
    assert_eq!(clamped.output_tokens, 95);
    assert_eq!(clamped.cache_read_tokens, 1179);
    assert_eq!(clamped.cache_write_tokens, 10);
    assert_eq!(clamped.cache_hit_rate, 1.0);
    let clamped_json = serde_json::to_value(clamped).unwrap();
    assert_eq!(clamped_json["contextUsed"], 10);
    assert_eq!(clamped_json["cacheHitRate"], 1.0);
    assert_eq!(clamped_json["inputTokens"], 360);
    assert_eq!(clamped_json["cacheWriteTokens"], 10);
    assert!(clamped_json.get("context_used").is_none());
    assert_eq!(
        session.events().snapshot().await.unwrap().len(),
        event_count
    );
    service.dispose().await;
}

#[tokio::test]
async fn read_audit_creator_summarizes_all_events_and_omits_sensitive_payloads() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let service = ticking_service(&data);
    let session = service
        .create_session(
            &project,
            CreateSessionOptions {
                mode: Some(Mode::Creator),
                title: Some("Creator".to_owned()),
                id: Some("audit-creator".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut long_text = "a".repeat(199);
    long_text.push('😀');
    let events = vec![
        Event::ModeSwitched {
            payload: ModeSwitchedPayload {
                from: Mode::Standard,
                to: Mode::Creator,
            },
        },
        Event::MessageFeedback {
            payload: MessageFeedbackPayload {
                target_seq: 1,
                rating: Rating::Up,
            },
        },
        Event::ModelChanged {
            payload: ModelChangedPayload {
                from: "openai".to_owned(),
                to: "anthropic".to_owned(),
                from_model: "gpt".to_owned(),
                to_model: "claude".to_owned(),
                applies_next_turn: true,
            },
        },
        Event::SessionRenamed {
            payload: SessionRenamedPayload {
                title: "Renamed".to_owned(),
            },
        },
        Event::SessionArchived {
            payload: SessionArchivedPayload { archived: true },
        },
        Event::UserInput {
            payload: UserInputPayload {
                text: long_text,
                images: Some(vec![UserInputImage {
                    attachment_id: "att-1".to_owned(),
                    media_type: ImageMediaType::Png,
                    width: 10,
                    height: 20,
                    bytes: 30,
                    source_url: None,
                }]),
                replaces_input_seq: None,
            },
        },
        Event::LlmRequest {
            payload: LlmRequestPayload {
                endpoint: "messages".to_owned(),
                model: "claude".to_owned(),
                provider: None,
                reasoning_effort: None,
                message_count: 2,
            },
        },
        Event::LlmResponse {
            payload: LlmResponsePayload {
                text: "SECRET_TEXT".to_owned(),
                reasoning: Some("SECRET_REASONING".to_owned()),
                tool_calls: vec![
                    serde_json::json!({ "id": "a" }),
                    serde_json::json!({ "id": "b" }),
                ],
                consumed_task_ids: None,
                usage: Usage::default(),
                stop_reason: "tool_use".to_owned(),
            },
        },
        Event::ToolCall {
            payload: ToolCallPayload {
                tool: "bash".to_owned(),
                args: serde_json::json!({ "command": "echo hi" }),
                tool_call_id: "tc-1".to_owned(),
            },
        },
        Event::ToolResult {
            payload: ToolResultPayload {
                tool: "bash".to_owned(),
                result: "SECRET_OUTPUT".to_owned(),
                is_error: true,
                tool_call_id: String::new(),
                elapsed_ms: None,
                spill_path: Some("spill.json".to_owned()),
                truncated: Some(true),
                images: None,
            },
        },
        Event::ApprovalRequested {
            payload: ApprovalRequestedPayload {
                id: "appr-1".to_owned(),
                tool: "bash".to_owned(),
                args: serde_json::json!({ "command": "rm x" }),
                reason: "dangerous".to_owned(),
                risk: Some(Risk::High),
            },
        },
        Event::ApprovalGranted {
            payload: ApprovalGrantedPayload {
                id: None,
                tool: "write".to_owned(),
                automatic: Some(false),
                session_approved: Some(true),
                reviewed: Some(true),
                risk: Some(Risk::High),
                decision_ms: 12,
            },
        },
        Event::ApprovalDenied {
            payload: ApprovalDeniedPayload {
                id: "appr-2".to_owned(),
                tool: "bash".to_owned(),
                risk: Some(Risk::High),
                decision_ms: 34,
            },
        },
        Event::ApprovalReviewed {
            payload: ApprovalReviewedPayload {
                tool: "bash".to_owned(),
                risk: Risk::High,
                decision: ReviewDecision::Allow,
                reason: "ok".to_owned(),
                model: None,
                latency_ms: Some(5),
            },
        },
        Event::QuestionAnswered {
            payload: QuestionAnsweredPayload {
                id: "q-1".to_owned(),
                outcome: QuestionOutcome::Timeout,
                answers: Vec::new(),
                duration_ms: 9,
            },
        },
        Event::PlanApproved {
            payload: PlanApprovedPayload {
                tool_call_id: "tc-plan".to_owned(),
                path: ".moros/plans/x.md".to_owned(),
            },
        },
        Event::FileChanged {
            payload: FileChangedPayload {
                path: "src/a.rs".to_owned(),
                op: FileChangeOp::Modify,
                before: Some("old".to_owned()),
                after: Some("new".to_owned()),
                snapshot_id: "snap-1".to_owned(),
            },
        },
        Event::RollbackDone {
            payload: RollbackDonePayload {
                scope: RollbackScope::Step,
                files: vec!["src/a.rs".to_owned()],
            },
        },
        Event::BreakpointPaused {
            payload: BreakpointPausedPayload {
                reason: BreakpointReason::User,
            },
        },
        Event::RunAborted {
            payload: RunAbortedPayload {
                reason: Some(AbortReason::User),
            },
        },
        Event::CompactionStart {
            payload: CompactionStartPayload { message_count: 4 },
        },
        Event::CompactionDone {
            payload: CompactionDonePayload {
                from_seq: 1,
                to_seq: 4,
                summary_chars: 42,
                compacted_tokens: Some(99),
                summary: "SECRET_SUMMARY".to_owned(),
            },
        },
        Event::SubagentStarted {
            payload: SubagentStartedPayload {
                tool_call_id: "tc-sub".to_owned(),
                task: "do work".to_owned(),
                task_id: Some("tid".to_owned()),
            },
        },
        Event::SubagentFinished {
            payload: SubagentFinishedPayload {
                tool_call_id: "tc-sub".to_owned(),
                steps: 2,
                total_tokens: 100,
                duration_ms: 50,
                ok: true,
                paused: false,
                preview: "SECRET_PREVIEW".to_owned(),
                task_id: Some("tid".to_owned()),
                status: Some(SubagentStatus::Exited),
            },
        },
        Event::BackgroundTaskStarted {
            payload: BackgroundTaskStartedPayload {
                task_id: "task-1".to_owned(),
            },
        },
        Event::BackgroundTaskFinished {
            payload: BackgroundTaskFinishedPayload {
                task_id: "task-1".to_owned(),
                status: BackgroundTaskStatus::Exited,
                exit_code: 0,
            },
        },
        Event::LimitBlocked {
            payload: LimitBlockedPayload {
                rule: Some(LimitRule::RateLimit),
                kind: Some("rate".to_owned()),
                message: Some("slow".to_owned()),
                command: Some(String::new()),
            },
        },
        Event::Error {
            payload: ErrorPayload {
                kind: "upstream".to_owned(),
                message: "boom".to_owned(),
                recoverable: false,
                status: Some(429),
                error_type: Some("rate_limit".to_owned()),
            },
        },
    ];
    let expected_count = events.len() + 1;
    for event in events {
        session.append(NewEvent::new(event)).await.unwrap();
    }
    let event_count = session.events().snapshot().await.unwrap().len();
    let records = service.read_audit(&project, None).await.unwrap();
    assert_eq!(records.len(), expected_count);
    assert_eq!(event_count, expected_count);
    assert!(records.iter().all(|record| record.sid == "audit-creator"));
    assert!(
        records
            .iter()
            .enumerate()
            .all(|(index, record)| record.seq == (index + 1) as u64)
    );
    let by_type: HashMap<&str, &AuditRecord> = records
        .iter()
        .map(|record| (record.event_type.as_str(), record))
        .collect();
    assert_eq!(
        by_type["session.created"].summary,
        serde_json::json!({ "title": "Creator", "mode": "creator" })
    );
    assert_eq!(
        by_type["mode.switched"].summary,
        serde_json::json!({ "from": "standard", "to": "creator" })
    );
    assert_eq!(
        by_type["message.feedback"].summary,
        serde_json::json!({ "targetSeq": 1, "rating": "up" })
    );
    assert_eq!(
        by_type["model.changed"].summary,
        serde_json::json!({
            "from": "gpt",
            "to": "claude",
            "appliesNextTurn": true
        })
    );
    assert_eq!(
        by_type["session.renamed"].summary,
        serde_json::json!({ "title": "Renamed" })
    );
    assert_eq!(
        by_type["session.archived"].summary,
        serde_json::json!({ "archived": true })
    );
    assert_eq!(
        by_type["user.input"].summary,
        serde_json::json!({
            "text": format!("{}\u{FFFD}", "a".repeat(199)),
            "images": 1
        })
    );
    assert_eq!(
        by_type["llm.request"].summary,
        serde_json::json!({
            "endpoint": "messages",
            "model": "claude",
            "messageCount": 2
        })
    );
    assert_eq!(
        by_type["llm.response"].summary,
        serde_json::json!({ "stopReason": "tool_use", "toolCalls": 2 })
    );
    assert_eq!(
        by_type["tool.call"].summary,
        serde_json::json!({
            "tool": "bash",
            "args": { "command": "echo hi" },
            "toolCallId": "tc-1"
        })
    );
    assert_eq!(
        by_type["tool.result"].summary,
        serde_json::json!({ "tool": "bash", "isError": true })
    );
    assert_eq!(
        by_type["approval.requested"].summary,
        serde_json::json!({
            "id": "appr-1",
            "tool": "bash",
            "args": { "command": "rm x" },
            "reason": "dangerous"
        })
    );
    assert_eq!(
        by_type["approval.granted"].summary,
        serde_json::json!({
            "tool": "write",
            "decisionMs": 12,
            "sessionApproved": true
        })
    );
    assert_eq!(
        by_type["approval.denied"].summary,
        serde_json::json!({
            "id": "appr-2",
            "tool": "bash",
            "decisionMs": 34
        })
    );
    assert_eq!(
        by_type["approval.reviewed"].summary,
        serde_json::json!({
            "tool": "bash",
            "risk": "high",
            "decision": "allow",
            "reason": "ok"
        })
    );
    assert_eq!(
        by_type["question.answered"].summary,
        serde_json::json!({
            "id": "q-1",
            "outcome": "timeout",
            "durationMs": 9
        })
    );
    assert_eq!(
        by_type["plan.approved"].summary,
        serde_json::json!({
            "toolCallId": "tc-plan",
            "path": ".moros/plans/x.md"
        })
    );
    assert_eq!(
        by_type["file.changed"].summary,
        serde_json::json!({
            "path": "src/a.rs",
            "op": "modify",
            "snapshotId": "snap-1"
        })
    );
    assert_eq!(
        by_type["rollback.done"].summary,
        serde_json::json!({ "scope": "step", "files": ["src/a.rs"] })
    );
    assert_eq!(
        by_type["breakpoint.paused"].summary,
        serde_json::json!({ "reason": "user" })
    );
    assert_eq!(
        by_type["run.aborted"].summary,
        serde_json::json!({ "reason": "user" })
    );
    assert_eq!(
        by_type["compaction.start"].summary,
        serde_json::json!({ "messageCount": 4 })
    );
    assert_eq!(
        by_type["compaction.done"].summary,
        serde_json::json!({
            "fromSeq": 1,
            "toSeq": 4,
            "summaryChars": 42
        })
    );
    assert_eq!(
        by_type["subagent.started"].summary,
        serde_json::json!({ "toolCallId": "tc-sub", "task": "do work" })
    );
    assert_eq!(
        by_type["subagent.finished"].summary,
        serde_json::json!({
            "toolCallId": "tc-sub",
            "steps": 2,
            "totalTokens": 100,
            "durationMs": 50,
            "ok": true
        })
    );
    assert_eq!(
        by_type["background-task.started"].summary,
        serde_json::json!({ "taskId": "task-1" })
    );
    assert_eq!(
        by_type["background-task.finished"].summary,
        serde_json::json!({
            "taskId": "task-1",
            "status": "exited",
            "exitCode": 0
        })
    );
    assert_eq!(
        by_type["limit.blocked"].summary,
        serde_json::json!({
            "rule": "rate-limit",
            "kind": "rate",
            "message": "slow"
        })
    );
    assert_eq!(
        by_type["error"].summary,
        serde_json::json!({
            "kind": "upstream",
            "message": "boom",
            "recoverable": false
        })
    );
    for record in &records {
        let serialized = serde_json::to_string(record).unwrap();
        assert!(!serialized.contains("SECRET_"));
    }
    let first = serde_json::to_string(&records[0]).unwrap();
    assert!(first.starts_with(
        "{\"sid\":\"audit-creator\",\"seq\":1,\"type\":\"session.created\",\"summary\":{\"title\":\"Creator\",\"mode\":\"creator\"}}"
    ));
    assert_eq!(
        session.events().snapshot().await.unwrap().len(),
        event_count
    );
    assert!(!session.directory().join(LEASE_FILENAME).exists());
    service.dispose().await;
}

#[tokio::test]
async fn read_audit_standard_filters_and_greps_project_records() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    let other_project = temp.path().join("other-project");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&other_project).unwrap();
    let service = ticking_service(&data);
    let session = service
        .create_session(
            &project,
            CreateSessionOptions {
                mode: Some(Mode::Standard),
                title: Some("Standard".to_owned()),
                id: Some("audit-standard".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let other = service
        .create_session(
            &other_project,
            CreateSessionOptions {
                mode: Some(Mode::Creator),
                title: Some("Other".to_owned()),
                id: Some("audit-other".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    for event in [
        Event::UserInput {
            payload: UserInputPayload {
                text: "please run".to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        },
        Event::Error {
            payload: ErrorPayload {
                kind: "upstream".to_owned(),
                message: "boom".to_owned(),
                recoverable: true,
                status: None,
                error_type: None,
            },
        },
        Event::LimitBlocked {
            payload: LimitBlockedPayload {
                rule: Some(LimitRule::Denylist),
                kind: None,
                message: None,
                command: Some("rm -rf".to_owned()),
            },
        },
        Event::ApprovalDenied {
            payload: ApprovalDeniedPayload {
                id: "appr-1".to_owned(),
                tool: "bash".to_owned(),
                risk: None,
                decision_ms: 7,
            },
        },
    ] {
        session.append(NewEvent::new(event)).await.unwrap();
    }
    other
        .append(NewEvent::new(Event::Error {
            payload: ErrorPayload {
                kind: "upstream".to_owned(),
                message: "boom other".to_owned(),
                recoverable: false,
                status: None,
                error_type: None,
            },
        }))
        .await
        .unwrap();
    let all = service.read_audit(&project, None).await.unwrap();
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|record| record.sid == "audit-standard"));
    let types: Vec<&str> = all
        .iter()
        .map(|record| record.event_type.as_str())
        .collect();
    assert_eq!(types, vec!["error", "limit.blocked", "approval.denied"]);
    assert_eq!(
        all[0].summary,
        serde_json::json!({
            "kind": "upstream",
            "message": "boom",
            "recoverable": true
        })
    );
    assert_eq!(
        all[1].summary,
        serde_json::json!({ "rule": "denylist", "command": "rm -rf" })
    );
    assert_eq!(
        all[2].summary,
        serde_json::json!({
            "id": "appr-1",
            "tool": "bash",
            "decisionMs": 7
        })
    );
    let boom = service.read_audit(&project, Some("boom")).await.unwrap();
    assert_eq!(boom.len(), 1);
    assert_eq!(boom[0].event_type, "error");
    assert!(boom.iter().all(|record| record.sid == "audit-standard"));
    let denied = service
        .read_audit(&project, Some("approval\\.denied"))
        .await
        .unwrap();
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].event_type, "approval.denied");
    let command = service.read_audit(&project, Some("rm -rf")).await.unwrap();
    assert_eq!(command.len(), 1);
    assert_eq!(command[0].event_type, "limit.blocked");
    assert!(
        service
            .read_audit(&project, Some("please run"))
            .await
            .unwrap()
            .is_empty()
    );
    let invalid = service.read_audit(&project, Some("(")).await.unwrap_err();
    match invalid {
        SessionServiceError::Audit(message) => {
            assert!(message.contains("Invalid regular expression"));
        }
        other => panic!("unexpected error: {other}"),
    }
    assert_eq!(session.events().snapshot().await.unwrap().len(), 5);
    assert_eq!(other.events().snapshot().await.unwrap().len(), 2);
    assert!(!session.directory().join(LEASE_FILENAME).exists());
    service.dispose().await;
}

#[tokio::test]
async fn doctor_reports_credentials_mcp_and_environment_without_leaks() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let moros = home.join(".moros");
    let data = temp.path().join("data");
    let empty_bin = temp.path().join("empty-bin");
    fs::create_dir_all(&moros).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::write(
        moros.join("providers.json"),
        r#"{
  "providers": {
    "beta": {
      "api": "anthropic-messages",
      "baseUrl": "https://beta.test/v1",
      "apiKey": "${BETA_KEY}",
      "models": [
        { "id": "beta-1", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
      ]
    },
    "alpha": {
      "api": "chat-completions",
      "baseUrl": "https://alpha.test/v1",
      "apiKey": "${ALPHA_KEY}",
      "models": [
        { "id": "alpha-1", "maxTokens": 1000, "reasoning": false, "input": ["text"] },
        { "id": "alpha-2", "maxTokens": 2000, "reasoning": false, "input": ["text"] }
      ]
    },
    "empty": {
      "api": "responses",
      "baseUrl": "https://empty.test/v1",
      "apiKey": "${EMPTY_KEY}",
      "models": []
    },
    "fallback": {
      "api": "chat-completions",
      "baseUrl": "https://fallback.test/v1",
      "models": []
    },
    "gemini-empty": {
      "api": "google-generative-ai",
      "baseUrl": "https://gemini-empty.test/v1",
      "models": []
    },
    "header": {
      "api": "anthropic-messages",
      "baseUrl": "https://header.test/v1",
      "headers": { "X-API-Key": "${HEADER_KEY}" },
      "models": []
    },
    "header-missing": {
      "api": "anthropic-messages",
      "baseUrl": "https://header-missing.test/v1",
      "headers": { "Authorization": "${MISSING_KEY}" },
      "models": []
    },
    "header-secret": {
      "api": "anthropic-messages",
      "baseUrl": "https://header-secret.test/v1",
      "headers": { "X-Secret": "literal-secret-header" },
      "models": []
    },
    "literal": {
      "api": "responses",
      "baseUrl": "https://literal.test/v1",
      "apiKey": "!echo literal-command-marker",
      "models": []
    },
    "local": {
      "api": "responses",
      "baseUrl": "http://127.0.0.1:1234/v1",
      "models": []
    },
    "broken": {
      "api": "chat-completions",
      "baseUrl": "ftp://broken.test/v1",
      "models": []
    }
  }
}"#,
    )
    .unwrap();
    fs::write(
        moros.join("config.toml"),
        r#"provider = "alpha"
model = "alpha-1"
unknown_top = 1

[mcp_servers.one]
command = "definitely-missing-mcp-binary"
args = ["server.mjs"]

[mcp_servers.two]
url = "https://mcp.test/mcp"
disabled = true
"#,
    )
    .unwrap();
    let mut env = HashMap::new();
    env.insert("PATH".to_owned(), empty_bin.to_string_lossy().into_owned());
    env.insert("ALPHA_KEY".to_owned(), "alpha-secret-value".to_owned());
    env.insert("EMPTY_KEY".to_owned(), String::new());
    env.insert(
        "OPENAI_API_KEY".to_owned(),
        "openai-secret-value".to_owned(),
    );
    env.insert("GEMINI_API_KEY".to_owned(), String::new());
    env.insert(
        "GOOGLE_API_KEY".to_owned(),
        "google-secret-value".to_owned(),
    );
    env.insert("HEADER_KEY".to_owned(), "header-secret-value".to_owned());
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(env),
            ..Default::default()
        },
    );

    let report = service.doctor(None).await;
    assert_eq!(report.core_version, VERSION);
    assert!(report.config_loaded);
    let providers: Vec<(&str, bool, usize)> = report
        .providers
        .iter()
        .map(|provider| {
            (
                provider.name.as_str(),
                provider.available,
                provider.model_count,
            )
        })
        .collect();
    assert_eq!(
        providers,
        vec![
            ("alpha", true, 2),
            ("beta", false, 1),
            ("empty", false, 0),
            ("fallback", true, 0),
            ("gemini-empty", false, 0),
            ("header", true, 0),
            ("header-missing", false, 0),
            ("header-secret", true, 0),
            ("literal", true, 0),
            ("local", true, 0),
        ]
    );
    assert_eq!(report.mcp_servers.len(), 2);
    assert_eq!(report.mcp_servers[0].name, "one");
    assert_eq!(report.mcp_servers[0].server_type, McpServerType::Stdio);
    assert!(report.mcp_servers[0].enabled);
    assert_eq!(report.mcp_servers[1].name, "two");
    assert_eq!(report.mcp_servers[1].server_type, McpServerType::Http);
    assert!(!report.mcp_servers[1].enabled);
    assert_eq!(report.environment.len(), TOOL_NAMES.len());
    assert!(
        TOOL_NAMES
            .iter()
            .all(|name| report.environment.contains_key(*name))
    );
    assert!(
        report
            .environment
            .values()
            .all(|tool| !tool.found && tool.path.is_none() && tool.version.is_none())
    );
    assert_eq!(report.errors.len(), 2);
    assert!(report.errors[0].starts_with("Skipped invalid config entry at providers.broken: "));
    assert_eq!(
        report.errors[1],
        "Skipped invalid config entry at unknown_top: Unknown config key (stripped)"
    );

    let json = serde_json::to_value(&report).unwrap();
    let keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "coreVersion",
            "configLoaded",
            "providers",
            "mcpServers",
            "environment",
            "errors"
        ]
    );
    assert!(!json.as_object().unwrap().contains_key("nodeVersion"));
    assert_eq!(json["coreVersion"], VERSION);
    assert_eq!(json["configLoaded"], true);
    assert_eq!(
        json["providers"][0],
        serde_json::json!({ "name": "alpha", "available": true, "modelCount": 2 })
    );
    assert_eq!(
        json["mcpServers"],
        serde_json::json!([
            { "name": "one", "type": "stdio", "enabled": true },
            { "name": "two", "type": "http", "enabled": false }
        ])
    );
    assert_eq!(
        json["environment"]["git"],
        serde_json::json!({ "found": false })
    );
    let serialized = serde_json::to_string(&report).unwrap();
    for secret in [
        "alpha-secret-value",
        "openai-secret-value",
        "google-secret-value",
        "header-secret-value",
        "literal-secret-header",
        "literal-command-marker",
        "definitely-missing-mcp-binary",
    ] {
        assert!(!serialized.contains(secret));
    }
    service.dispose().await;
}

#[tokio::test]
async fn doctor_survives_config_errors_and_reports_selection_problems() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let moros = home.join(".moros");
    let data = temp.path().join("data");
    let empty_bin = temp.path().join("empty-bin");
    fs::create_dir_all(&moros).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    let mut env = HashMap::new();
    env.insert("PATH".to_owned(), empty_bin.to_string_lossy().into_owned());
    env.insert("GOOGLE_API_KEY".to_owned(), "google-fallback".to_owned());
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(env),
            ..Default::default()
        },
    );
    fs::write(moros.join("providers.json"), r#"{"providers":{}}"#).unwrap();
    fs::write(moros.join("config.toml"), "provider = [\n").unwrap();
    let broken = service.doctor(None).await;
    assert!(!broken.config_loaded);
    assert_eq!(broken.core_version, VERSION);
    assert_eq!(broken.errors.len(), 1);
    assert!(!broken.errors[0].is_empty());
    assert!(broken.providers.is_empty());
    assert!(broken.mcp_servers.is_empty());
    assert_eq!(broken.environment.len(), TOOL_NAMES.len());
    assert!(broken.environment.values().all(|tool| !tool.found));

    fs::write(
        moros.join("config.toml"),
        "provider = \"ghost\"\nmodel = \"anything\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let unknown_provider = service.doctor(None).await;
    assert!(unknown_provider.config_loaded);
    assert_eq!(
        unknown_provider.errors,
        vec!["Unknown provider configured: ghost"]
    );
    assert!(unknown_provider.providers.is_empty());

    fs::write(
        moros.join("providers.json"),
        r#"{
  "providers": {
    "known": {
      "api": "chat-completions",
      "baseUrl": "https://known.test/v1",
      "apiKey": "literal-key",
      "models": [
        { "id": "ok", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
      ]
    },
    "google": {
      "api": "google-generative-ai",
      "baseUrl": "https://google.test/v1",
      "models": []
    }
  }
}"#,
    )
    .unwrap();
    fs::write(
        moros.join("config.toml"),
        "provider = \"known\"\nmodel = \"nope\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let unknown_model = service.doctor(None).await;
    assert!(unknown_model.config_loaded);
    assert_eq!(
        unknown_model.errors,
        vec!["Unknown model configured: known/nope"]
    );
    assert_eq!(unknown_model.providers.len(), 2);
    let google = unknown_model
        .providers
        .iter()
        .find(|provider| provider.name == "google")
        .unwrap();
    assert!(google.available);
    assert_eq!(google.model_count, 0);
    let known = unknown_model
        .providers
        .iter()
        .find(|provider| provider.name == "known")
        .unwrap();
    assert!(known.available);
    assert_eq!(known.model_count, 1);

    fs::write(
        moros.join("config.toml"),
        "provider = \"known\"\nmodel = \"ok\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let valid = service.doctor(None).await;
    assert!(valid.config_loaded);
    assert!(valid.errors.is_empty());
    assert_eq!(valid.providers.len(), 2);
    assert!(valid.providers.iter().all(|provider| provider.available));

    let empty_path = PathBuf::new();
    let global = service.doctor(Some(&empty_path)).await;
    assert!(global.config_loaded);
    assert!(global.errors.is_empty());
    service.dispose().await;
}

#[tokio::test]
async fn resolve_provider_uses_project_config_and_injected_env() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let moros = home.join(".moros");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&moros).unwrap();
    fs::create_dir_all(project.join(".moros")).unwrap();
    fs::write(
        moros.join("providers.json"),
        r#"{
  "providers": {
    "gateway": {
      "api": "chat-completions",
      "baseUrl": "https://gateway.test/v1",
      "apiKey": "${GATEWAY_KEY}",
      "headers": { "X-Extra": "${EXTRA_HEADER}" },
      "timeoutMs": 45000,
      "models": [
        {
          "id": "fast",
          "maxTokens": 4096,
          "contextWindow": 32000,
          "reasoning": true,
          "input": ["text", "image"]
        },
        { "id": "slow", "maxTokens": 8192, "reasoning": true, "input": ["text"] }
      ]
    },
    "other": {
      "api": "anthropic-messages",
      "baseUrl": "https://other.test/v1",
      "apiKey": "literal-other",
      "models": [
        { "id": "claude", "maxTokens": 2048, "reasoning": false, "input": ["text"] }
      ]
    }
  }
}"#,
    )
    .unwrap();
    let normalized = normalize_project_root(&project);
    let trust_key = serde_json::to_string(&normalized.to_string_lossy()).unwrap();
    fs::write(
        moros.join("config.toml"),
        format!("provider = \"gateway\"\nmodel = \"fast\"\n\n[trusts]\n{trust_key} = true\n"),
    )
    .unwrap();
    fs::write(
        project.join(".moros").join("project.toml"),
        "model = \"slow\"\n",
    )
    .unwrap();
    let mut env = HashMap::new();
    env.insert("GATEWAY_KEY".to_owned(), "gw-secret-value".to_owned());
    env.insert("EXTRA_HEADER".to_owned(), "extra-header-secret".to_owned());
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(env),
            ..Default::default()
        },
    );

    let resolved = service
        .resolve_provider(Some(&project))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.name, "gateway");
    assert_eq!(resolved.api, ProviderApi::ChatCompletions);
    assert_eq!(resolved.base_url, "https://gateway.test/v1");
    assert_eq!(resolved.api_key, "gw-secret-value");
    assert_eq!(resolved.headers.len(), 1);
    assert_eq!(resolved.headers["X-Extra"], "extra-header-secret");
    assert_eq!(resolved.timeout_ms, 45000);
    assert_eq!(resolved.model_id, "slow");
    assert_eq!(resolved.max_tokens, 8192);
    assert_eq!(resolved.context_window, 0);
    assert!(resolved.reasoning);
    assert_eq!(resolved.input, vec![ModelInputType::Text]);

    let global = service.resolve_provider(None).await.unwrap().unwrap();
    assert_eq!(global.model_id, "fast");
    assert_eq!(global.max_tokens, 4096);
    assert_eq!(global.context_window, 32000);
    assert_eq!(
        global.input,
        vec![ModelInputType::Text, ModelInputType::Image]
    );
    assert_eq!(global.api_key, "gw-secret-value");
    assert_eq!(global.headers["X-Extra"], "extra-header-secret");
    service.dispose().await;
}

#[tokio::test]
async fn resolve_provider_maps_errors_and_gates_project_trust() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let moros = home.join(".moros");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&moros).unwrap();
    fs::create_dir_all(project.join(".moros")).unwrap();
    fs::write(
        moros.join("providers.json"),
        r#"{
  "providers": {
    "remote": {
      "api": "chat-completions",
      "baseUrl": "https://remote.test/v1",
      "models": [
        { "id": "m", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
      ]
    },
    "missing-env": {
      "api": "responses",
      "baseUrl": "https://missing.test/v1",
      "apiKey": "${MISSING_KEY}",
      "models": [
        { "id": "m", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
      ]
    },
    "header-fail": {
      "api": "anthropic-messages",
      "baseUrl": "https://header.test/v1",
      "apiKey": "literal",
      "headers": { "X-Api-Key": "${HEADER_MISSING}" },
      "models": [
        { "id": "m", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
      ]
    },
    "local": {
      "api": "responses",
      "baseUrl": "http://localhost:11434/v1",
      "models": [
        { "id": "l", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
      ]
    }
  }
}"#,
    )
    .unwrap();
    fs::write(moros.join("config.toml"), "").unwrap();
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );
    assert!(service.resolve_provider(None).await.unwrap().is_none());

    fs::write(moros.join("config.toml"), "provider = \"\"\nmodel = \"\"\n").unwrap();
    service.invalidate_config_cache();
    assert!(service.resolve_provider(None).await.unwrap().is_none());

    fs::write(
        moros.join("config.toml"),
        "provider = \"remote\"\nmodel = \"m\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let no_key = service.resolve_provider(None).await.unwrap_err();
    assert!(matches!(
        &no_key,
        SessionServiceError::ProviderResolve(ProviderResolveError::NoApiKey { provider })
            if provider == "remote"
    ));
    assert_eq!(
        no_key.to_string(),
        "Provider remote has no API key configured"
    );
    assert!(no_key.source().is_some());

    fs::write(
        moros.join("config.toml"),
        "provider = \"missing-env\"\nmodel = \"m\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let missing_env = service.resolve_provider(None).await.unwrap_err();
    assert!(matches!(
        missing_env,
        SessionServiceError::ProviderResolve(ProviderResolveError::Secret(
            SecretError::MissingEnv(ref name)
        )) if name == "MISSING_KEY"
    ));
    assert_eq!(
        missing_env.to_string(),
        "Secret environment variable MISSING_KEY is not set"
    );

    fs::write(
        moros.join("config.toml"),
        "provider = \"header-fail\"\nmodel = \"m\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let header_fail = service.resolve_provider(None).await.unwrap_err();
    assert!(matches!(
        header_fail,
        SessionServiceError::ProviderResolve(ProviderResolveError::Secret(
            SecretError::MissingEnv(ref name)
        )) if name == "HEADER_MISSING"
    ));

    fs::write(
        moros.join("config.toml"),
        "provider = \"ghost\"\nmodel = \"m\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let unknown_provider = service.resolve_provider(None).await.unwrap_err();
    assert!(matches!(
        unknown_provider,
        SessionServiceError::ProviderResolve(ProviderResolveError::UnknownProvider(ref name))
            if name == "ghost"
    ));
    assert_eq!(
        unknown_provider.to_string(),
        "Unknown provider configured: ghost"
    );

    fs::write(
        moros.join("config.toml"),
        "provider = \"remote\"\nmodel = \"nope\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let unknown_model = service.resolve_provider(None).await.unwrap_err();
    assert!(matches!(
        &unknown_model,
        SessionServiceError::ProviderResolve(ProviderResolveError::UnknownModel {
            provider,
            model
        }) if provider == "remote" && model == "nope"
    ));
    assert_eq!(
        unknown_model.to_string(),
        "Unknown model configured: remote/nope"
    );

    fs::write(
        moros.join("config.toml"),
        "provider = \"local\"\nmodel = \"l\"\n",
    )
    .unwrap();
    service.invalidate_config_cache();
    let local = service.resolve_provider(None).await.unwrap().unwrap();
    assert_eq!(local.name, "local");
    assert_eq!(local.api, ProviderApi::Responses);
    assert_eq!(local.base_url, "http://localhost:11434/v1");
    assert!(local.api_key.is_empty());
    assert!(local.headers.is_empty());
    assert_eq!(local.model_id, "l");

    fs::write(
        project.join(".moros").join("project.toml"),
        "provider = \"ghost\"\nmodel = \"x\"\n",
    )
    .unwrap();
    let untrusted = service
        .resolve_provider(Some(&project))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(untrusted.name, "local");
    assert_eq!(untrusted.model_id, "l");

    let normalized = normalize_project_root(&project);
    let trust_key = serde_json::to_string(&normalized.to_string_lossy()).unwrap();
    fs::write(
        moros.join("config.toml"),
        format!("provider = \"local\"\nmodel = \"l\"\n\n[trusts]\n{trust_key} = true\n"),
    )
    .unwrap();
    service.invalidate_config_cache();
    let trusted = service.resolve_provider(Some(&project)).await.unwrap_err();
    assert!(matches!(
        trusted,
        SessionServiceError::ProviderResolve(ProviderResolveError::UnknownProvider(ref name))
            if name == "ghost"
    ));
    assert_eq!(trusted.to_string(), "Unknown provider configured: ghost");
    service.dispose().await;
}

fn mcp_fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("mcp-stdio-server.mjs")
}

fn write_mcp_config(home: &Path, body: &str) {
    let moros = home.join(".moros");
    fs::create_dir_all(&moros).unwrap();
    fs::write(moros.join("config.toml"), body).unwrap();
}

fn stdio_server_config(extra_args: &[&str], disabled: bool) -> String {
    let fixture = mcp_fixture_path();
    let mut args = vec![serde_json::to_string(&fixture.to_string_lossy()).unwrap()];
    for arg in extra_args {
        args.push(serde_json::to_string(arg).unwrap());
    }
    let disabled_line = if disabled { "disabled = true\n" } else { "" };
    format!(
        "command = \"node\"\nargs = [{}]\n{disabled_line}",
        args.join(", ")
    )
}

#[tokio::test]
async fn prepare_mcp_starts_stdio_server_reports_status_and_dispose_closes() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!("[mcp_servers.fixture]\n{}", stdio_server_config(&[], false)),
    );
    let data = temp.path().join("data");
    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let warning_sink = Arc::clone(&warnings);
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            on_warning: Some(Arc::new(move |message: &str| {
                warning_sink.lock().unwrap().push(message.to_string());
            })),
            ..Default::default()
        },
    );
    assert!(service.mcp_status(&project, None).is_empty());

    service.prepare_mcp(&project, None).await;
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "fixture");
    assert_eq!(statuses[0].status, McpConnectionStatus::Connecting);
    assert_eq!(statuses[0].detail, "");

    service.await_mcp_startup(&project, None).await;
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].status, McpConnectionStatus::Connected);
    assert_eq!(statuses[0].detail, "6 tool(s)");
    assert!(warnings.lock().unwrap().is_empty());

    service.dispose().await;
    assert!(service.mcp_status(&project, None).is_empty());
}

#[tokio::test]
async fn mcp_status_reports_disabled_failed_startup_and_unsupported_sse() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let config = format!(
        "[mcp_servers.disabled]\n{}\n[mcp_servers.failing]\n{}\n[mcp_servers.legacy]\ntype = \"sse\"\nurl = \"http://127.0.0.1:9/sse\"\n",
        stdio_server_config(&[], true),
        stdio_server_config(&["--fail"], false),
    );
    write_mcp_config(&home, &config);
    let data = temp.path().join("data");
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );

    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 3);
    let disabled = statuses
        .iter()
        .find(|status| status.name == "disabled")
        .unwrap();
    assert_eq!(disabled.status, McpConnectionStatus::Disabled);
    assert_eq!(disabled.detail, "");

    let failing = statuses
        .iter()
        .find(|status| status.name == "failing")
        .unwrap();
    assert_eq!(failing.status, McpConnectionStatus::Unreachable);
    assert!(
        failing.detail.contains("fixture startup failure"),
        "{}",
        failing.detail
    );
    assert!(
        failing.detail.contains("(retrying: attempt 1/5)"),
        "{}",
        failing.detail
    );

    let legacy = statuses
        .iter()
        .find(|status| status.name == "legacy")
        .unwrap();
    assert_eq!(legacy.status, McpConnectionStatus::Unreachable);
    assert_eq!(
        legacy.detail,
        "SSE transport is not supported; use Streamable HTTP instead"
    );
    service.dispose().await;
}

#[tokio::test]
async fn prepare_mcp_without_config_is_noop_and_broken_config_warns() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let data = temp.path().join("data");
    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let warning_sink = Arc::clone(&warnings);
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            on_warning: Some(Arc::new(move |message: &str| {
                warning_sink.lock().unwrap().push(message.to_string());
            })),
            ..Default::default()
        },
    );

    write_mcp_config(&home, "approval = \"yolo\"\n");
    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;
    assert!(service.mcp_status(&project, None).is_empty());
    assert!(warnings.lock().unwrap().is_empty());

    write_mcp_config(&home, "provider = [\n");
    service.invalidate_config_cache();
    service.prepare_mcp(&project, None).await;
    assert!(service.mcp_status(&project, None).is_empty());
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Cannot load MCP configuration:"));
    }
    service.dispose().await;
}

#[tokio::test]
async fn reconnect_mcp_and_health_check_report_results_and_errors() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!("[mcp_servers.fixture]\n{}", stdio_server_config(&[], false)),
    );
    let data = temp.path().join("data");
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );

    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;
    assert_eq!(
        service.health_check_mcp(&project, None).await,
        vec!["fixture: ok"]
    );

    let message = service
        .reconnect_mcp(&project, "fixture", None)
        .await
        .unwrap();
    assert_eq!(message, "Reconnected fixture: 6 tool(s)");
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].status, McpConnectionStatus::Connected);
    assert_eq!(statuses[0].detail, "6 tool(s)");

    let error = service
        .reconnect_mcp(&project, "missing", None)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Mcp(_)));
    assert_eq!(error.to_string(), "Unknown MCP server: missing");

    service.dispose().await;
    assert!(service.health_check_mcp(&project, None).await.is_empty());
    let error = service
        .reconnect_mcp(&project, "fixture", None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Core is disposed");
}

#[tokio::test]
async fn mcp_reconnect_and_health_check_handle_missing_disabled_and_broken_config() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let data = temp.path().join("data");
    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let warning_sink = Arc::clone(&warnings);
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            on_warning: Some(Arc::new(move |message: &str| {
                warning_sink.lock().unwrap().push(message.to_string());
            })),
            ..Default::default()
        },
    );

    assert!(service.health_check_mcp(&project, None).await.is_empty());
    let error = service
        .reconnect_mcp(&project, "fixture", None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "No MCP servers are configured");

    write_mcp_config(
        &home,
        &format!("[mcp_servers.disabled]\n{}", stdio_server_config(&[], true)),
    );
    service.invalidate_config_cache();
    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;
    assert_eq!(
        service.health_check_mcp(&project, None).await,
        vec!["disabled: disabled"]
    );
    assert_eq!(
        service
            .reconnect_mcp(&project, "disabled", None)
            .await
            .unwrap(),
        "disabled is disabled in config.toml"
    );

    write_mcp_config(&home, "provider = [\n");
    service.invalidate_config_cache();
    let other_project = temp.path().join("other-project");
    fs::create_dir_all(&other_project).unwrap();
    let error = service
        .reconnect_mcp(&other_project, "disabled", None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "No MCP servers are configured");
    assert!(
        service
            .health_check_mcp(&other_project, None)
            .await
            .is_empty()
    );
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings
                .iter()
                .all(|warning| warning.starts_with("Cannot load MCP configuration:"))
        );
    }
    service.dispose().await;
}

fn stdio_mcp_draft() -> McpServerDraft {
    let fixture = mcp_fixture_path();
    McpServerDraft {
        server_type: Some(McpServerType::Stdio),
        command: Some("node".to_string()),
        args: Some(vec![fixture.to_string_lossy().into_owned()]),
        ..Default::default()
    }
}

#[tokio::test]
async fn upsert_mcp_server_writes_config_and_keeps_sibling_connected() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!("[mcp_servers.fixture]\n{}", stdio_server_config(&[], false)),
    );
    let service = ticking_service_with_options(
        &temp.path().join("data"),
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );
    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;

    let draft = stdio_mcp_draft();
    let config = service
        .upsert_mcp_server(&project, "second", &draft, None)
        .await
        .unwrap();
    assert_eq!(config.name, "second");
    assert_eq!(config.server_type, McpServerType::Stdio);
    assert_eq!(config.command.as_deref(), Some("node"));
    assert_eq!(
        config.args,
        vec![mcp_fixture_path().to_string_lossy().into_owned()]
    );

    let text = fs::read_to_string(home.join(".moros").join("config.toml")).unwrap();
    assert!(text.contains("[mcp_servers.fixture]"));
    assert!(text.contains("[mcp_servers.second]"));

    let statuses = service.mcp_status(&project, None);
    let names: Vec<&str> = statuses.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["fixture", "second"]);
    let fixture = statuses
        .iter()
        .find(|entry| entry.name == "fixture")
        .unwrap();
    assert_eq!(fixture.status, McpConnectionStatus::Connected);
    assert_eq!(fixture.detail, "6 tool(s)");

    service.await_mcp_startup(&project, None).await;
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 2);
    assert!(
        statuses
            .iter()
            .all(|entry| entry.status == McpConnectionStatus::Connected
                && entry.detail == "6 tool(s)")
    );
    service.dispose().await;
}

#[tokio::test]
async fn upsert_mcp_server_creates_manager_when_not_prepared() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!("[mcp_servers.fixture]\n{}", stdio_server_config(&[], false)),
    );
    let service = ticking_service_with_options(
        &temp.path().join("data"),
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );
    assert!(service.mcp_status(&project, None).is_empty());

    service
        .upsert_mcp_server(&project, "second", &stdio_mcp_draft(), None)
        .await
        .unwrap();
    let names: Vec<String> = service
        .mcp_status(&project, None)
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, ["fixture", "second"]);
    service.await_mcp_startup(&project, None).await;
    assert!(
        service
            .mcp_status(&project, None)
            .iter()
            .all(|entry| entry.status == McpConnectionStatus::Connected)
    );
    service.dispose().await;
}

#[tokio::test]
async fn remove_mcp_server_deletes_table_and_keeps_remaining_connection() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!("[mcp_servers.fixture]\n{}", stdio_server_config(&[], false)),
    );
    let service = ticking_service_with_options(
        &temp.path().join("data"),
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );
    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;
    service
        .upsert_mcp_server(&project, "second", &stdio_mcp_draft(), None)
        .await
        .unwrap();
    service.await_mcp_startup(&project, None).await;

    service
        .remove_mcp_server(&project, "second", None)
        .await
        .unwrap();
    let text = fs::read_to_string(home.join(".moros").join("config.toml")).unwrap();
    assert!(!text.contains("[mcp_servers.second]"));
    assert!(text.contains("[mcp_servers.fixture]"));
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "fixture");
    assert_eq!(statuses[0].status, McpConnectionStatus::Connected);
    assert_eq!(statuses[0].detail, "6 tool(s)");

    service
        .remove_mcp_server(&project, "missing", None)
        .await
        .unwrap();
    assert_eq!(service.mcp_status(&project, None).len(), 1);

    service
        .remove_mcp_server(&project, "fixture", None)
        .await
        .unwrap();
    assert!(service.mcp_status(&project, None).is_empty());
    let text = fs::read_to_string(home.join(".moros").join("config.toml")).unwrap();
    assert!(!text.contains("[mcp_servers.fixture]"));
    let error = service
        .reconnect_mcp(&project, "fixture", None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "No MCP servers are configured");
    service.dispose().await;
}

#[tokio::test]
async fn upsert_mcp_server_rejects_invalid_draft_without_side_effects() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!("[mcp_servers.fixture]\n{}", stdio_server_config(&[], false)),
    );
    let service = ticking_service_with_options(
        &temp.path().join("data"),
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );
    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;
    let config_path = home.join(".moros").join("config.toml");
    let before = fs::read_to_string(&config_path).unwrap();

    let both = McpServerDraft {
        server_type: Some(McpServerType::Stdio),
        command: Some("npx".to_string()),
        url: Some("https://example.com/mcp".to_string()),
        ..Default::default()
    };
    let error = service
        .upsert_mcp_server(&project, "bad", &both, None)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Mcp(_)));
    assert_eq!(error.to_string(), "cannot set both command and url");

    let error = service
        .upsert_mcp_server(&project, "bad name", &stdio_mcp_draft(), None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "server 名称只能包含字母、数字、- 和 _");

    assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "fixture");
    assert_eq!(statuses[0].status, McpConnectionStatus::Connected);
    service.dispose().await;
}

#[tokio::test]
async fn reload_mcp_rereads_manual_config_warns_on_broken_and_rejects_disposed() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!("[mcp_servers.fixture]\n{}", stdio_server_config(&[], false)),
    );
    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let warning_sink = Arc::clone(&warnings);
    let service = ticking_service_with_options(
        &temp.path().join("data"),
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            on_warning: Some(Arc::new(move |message: &str| {
                warning_sink.lock().unwrap().push(message.to_string());
            })),
            ..Default::default()
        },
    );
    service.prepare_mcp(&project, None).await;
    service.await_mcp_startup(&project, None).await;
    assert_eq!(service.mcp_status(&project, None)[0].name, "fixture");

    write_mcp_config(
        &home,
        &format!("[mcp_servers.manual]\n{}", stdio_server_config(&[], false)),
    );
    assert_eq!(service.mcp_status(&project, None)[0].name, "fixture");
    service.reload_mcp(&project, None).await.unwrap();
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "manual");
    service.await_mcp_startup(&project, None).await;
    assert_eq!(
        service.mcp_status(&project, None)[0].status,
        McpConnectionStatus::Connected
    );

    write_mcp_config(&home, "provider = [\n");
    service.reload_mcp(&project, None).await.unwrap();
    assert!(service.mcp_status(&project, None).is_empty());
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Cannot load MCP configuration:"));
    }

    let before_dispose = fs::read_to_string(home.join(".moros").join("config.toml")).unwrap();
    service.dispose().await;
    let error = service
        .upsert_mcp_server(&project, "after", &stdio_mcp_draft(), None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Core is disposed");
    let error = service
        .remove_mcp_server(&project, "manual", None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Core is disposed");
    let error = service.reload_mcp(&project, None).await.unwrap_err();
    assert_eq!(error.to_string(), "Core is disposed");
    assert_eq!(
        fs::read_to_string(home.join(".moros").join("config.toml")).unwrap(),
        before_dispose
    );
}

#[tokio::test]
async fn remove_mcp_server_without_prepared_manager_starts_remaining_servers() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_mcp_config(
        &home,
        &format!(
            "[mcp_servers.fixture]\n{}\n[mcp_servers.second]\n{}",
            stdio_server_config(&[], false),
            stdio_server_config(&[], false)
        ),
    );
    let service = ticking_service_with_options(
        &temp.path().join("data"),
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            env: Some(HashMap::new()),
            ..Default::default()
        },
    );
    assert!(service.mcp_status(&project, None).is_empty());

    service
        .remove_mcp_server(&project, "second", None)
        .await
        .unwrap();
    let statuses = service.mcp_status(&project, None);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "fixture");
    service.await_mcp_startup(&project, None).await;
    assert_eq!(
        service.mcp_status(&project, None)[0].status,
        McpConnectionStatus::Connected
    );

    service
        .remove_mcp_server(&project, "fixture", None)
        .await
        .unwrap();
    assert!(service.mcp_status(&project, None).is_empty());
    service.dispose().await;
}

fn compact_assistant_event(text: &str) -> NewEvent {
    NewEvent::new(Event::LlmResponse {
        payload: LlmResponsePayload {
            text: text.to_owned(),
            reasoning: None,
            tool_calls: Vec::new(),
            consumed_task_ids: None,
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                cache_read_tokens: None,
                cache_write_tokens: None,
            },
            stop_reason: "end_turn".to_owned(),
        },
    })
}

fn write_compact_fixture(
    home: &Path,
    base_url: &str,
    model: &str,
    top_extra: &str,
    sections: &str,
) {
    let moros = home.join(".moros");
    fs::create_dir_all(&moros).unwrap();
    let providers = serde_json::json!({
        "providers": {
            "fake": {
                "api": "chat-completions",
                "baseUrl": base_url,
                "apiKey": "local-key",
                "headers": { "X-Fixture": "compact" },
                "models": [
                    {
                        "id": "main-model",
                        "maxTokens": 1234,
                        "reasoning": true,
                        "input": ["text", "image"],
                        "contextWindow": 200
                    },
                    {
                        "id": "summary-model",
                        "maxTokens": 777,
                        "reasoning": true,
                        "input": ["text"],
                        "contextWindow": 4000
                    },
                    {
                        "id": "override-model",
                        "maxTokens": 333,
                        "reasoning": true,
                        "input": ["text"],
                        "contextWindow": 200
                    },
                    {
                        "id": "no-window",
                        "maxTokens": 100,
                        "reasoning": false,
                        "input": ["text"]
                    }
                ]
            }
        }
    });
    fs::write(
        moros.join("providers.json"),
        serde_json::to_string_pretty(&providers).unwrap(),
    )
    .unwrap();
    let config = format!(
        "provider = \"fake\"\nmodel = \"{model}\"\napproval = \"yolo\"\n{top_extra}\n[compaction]\ncompact_at = 0.0\nkeep_recent = 0.25\nsummary_timeout_sec = 0.0\n{sections}"
    );
    fs::write(moros.join("config.toml"), config).unwrap();
}

fn summary_sse(text: &str) -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({
            "choices": [{
                "delta": { "content": text },
                "finish_reason": "stop"
            }]
        })
    )
}

async fn seed_compact_session(service: &SessionService, project: &Path, id: &str) -> Session {
    let session = service
        .create_session(project, create_options(id, "Compact"))
        .await
        .unwrap();
    session.append(user_input(&"U".repeat(400))).await.unwrap();
    session
        .append(compact_assistant_event(&"A".repeat(400)))
        .await
        .unwrap();
    session
}

#[tokio::test]
async fn compact_session_uses_active_model_replays_images_and_persists_summary() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let sse = summary_sse("SUMMARY TEXT");
    let (base_url, handle) = serve_http_once(200, "text/event-stream", &sse);
    write_compact_fixture(&home, &base_url, "main-model", "", "");
    let service = model_service(&data, &home);
    let mut session = service
        .create_session(&project, create_options("compact-one", "Compact"))
        .await
        .unwrap();
    AttachmentStore::new()
        .put(session.directory(), "pic", b"hello")
        .await
        .unwrap();
    session
        .append(user_input_with_images(&"U".repeat(400), &["pic"]))
        .await
        .unwrap();
    session
        .append(compact_assistant_event(&"A".repeat(400)))
        .await
        .unwrap();

    let result = service
        .compact_session(&mut session, Some(CancellationToken::new()))
        .await
        .unwrap();
    assert_eq!(
        result,
        moros_core::services::session::CompactSessionResult {
            compacted: true,
            covered: 1,
            tokens_before: 264,
            tokens_after: 111,
            from_seq: 2,
            to_seq: 2,
            summary_chars: 12,
            degraded: false,
        }
    );
    let serialized = serde_json::to_value(&result).unwrap();
    assert_eq!(serialized["compacted"], true);
    assert_eq!(serialized["tokensBefore"], 264);
    assert_eq!(serialized["tokensAfter"], 111);
    assert_eq!(serialized["fromSeq"], 2);
    assert_eq!(serialized["toSeq"], 2);
    assert_eq!(serialized["summaryChars"], 12);
    assert_eq!(serialized["degraded"], false);

    let captured = handle.join().unwrap();
    assert!(captured.starts_with("POST /v1/chat/completions "));
    let lower = captured.to_ascii_lowercase();
    assert!(lower.contains("authorization: bearer local-key"));
    assert!(lower.contains("x-fixture: compact"));
    let body = request_body(&captured);
    assert_eq!(body["model"], "main-model");
    assert_eq!(body["max_tokens"], 1234);
    assert_eq!(body["stream"], true);
    assert!(body.get("tools").is_none());
    assert_eq!(body["messages"][0]["role"], "system");
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with("Summarize the conversation as durable project context.")
    );
    assert_eq!(body["messages"][1]["role"], "user");
    let history: serde_json::Value =
        serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(history[0]["role"], "user");
    assert_eq!(history[0]["content"][0]["type"], "text");
    assert_eq!(history[0]["content"][0]["text"], "U".repeat(400));
    assert_eq!(history[0]["content"][1]["type"], "image");
    assert_eq!(history[0]["content"][1]["mediaType"], "image/png");
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(history[0]["content"][1]["data"], "aGVsbG8=");

    let records = session.events().load().await.unwrap();
    assert_eq!(records.len(), 5);
    assert!(matches!(records[3].event, Event::CompactionStart { .. }));
    match &records[4].event {
        Event::CompactionDone { payload } => {
            assert_eq!(payload.from_seq, 2);
            assert_eq!(payload.to_seq, 2);
            assert_eq!(payload.summary_chars, 12);
            assert_eq!(payload.compacted_tokens, Some(164));
            assert_eq!(payload.summary, "SUMMARY TEXT");
        }
        other => panic!("expected compaction.done, got {other:?}"),
    }
    let conversation = service.read_conversation_events(&session).await.unwrap();
    assert!(matches!(
        conversation.last().map(|record| &record.event),
        Some(Event::CompactionDone { .. })
    ));
    service.dispose().await;
}

#[tokio::test]
async fn compact_session_uses_configured_compact_model() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let sse = summary_sse("COMPACT");
    let (base_url, handle) = serve_http_once(200, "text/event-stream", &sse);
    write_compact_fixture(
        &home,
        &base_url,
        "main-model",
        "compact_model = \"fake/summary-model\"",
        "",
    );
    let service = model_service(&data, &home);
    let mut session = seed_compact_session(&service, &project, "compact-model").await;

    let result = service.compact_session(&mut session, None).await.unwrap();
    assert_eq!(result.summary_chars, 7);
    assert!(result.compacted);
    let captured = handle.join().unwrap();
    let body = request_body(&captured);
    assert_eq!(body["model"], "summary-model");
    assert_eq!(body["max_tokens"], 777);
    service.dispose().await;
}

#[tokio::test]
async fn compact_session_warns_and_falls_back_when_compact_model_unavailable() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let sse = summary_sse("FALLBACK");
    let (base_url, handle) = serve_http_once(200, "text/event-stream", &sse);
    write_compact_fixture(
        &home,
        &base_url,
        "main-model",
        "compact_model = \"missing-model\"",
        "",
    );
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warnings_for_cb = Arc::clone(&warnings);
    let service = ticking_service_with_options(
        &data,
        SessionServiceOptions {
            home_dir: Some(home.clone()),
            on_warning: Some(Arc::new(move |message: &str| {
                warnings_for_cb.lock().unwrap().push(message.to_owned());
            })),
            ..Default::default()
        },
    );
    let mut session = seed_compact_session(&service, &project, "compact-fallback").await;
    let result = service.compact_session(&mut session, None).await.unwrap();
    assert_eq!(result.summary_chars, 8);
    let captured = handle.join().unwrap();
    let body = request_body(&captured);
    assert_eq!(body["model"], "main-model");
    assert_eq!(body["max_tokens"], 1234);
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(
            warnings.as_slice(),
            ["Compaction model is unavailable: Unknown model configured: fake/missing-model"]
        );
    }
    service.dispose().await;
}

#[tokio::test]
async fn compact_session_degrades_when_summary_fails() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_once(
        400,
        "application/json",
        "{\"error\":{\"message\":\"summary rejected\"}}",
    );
    write_compact_fixture(
        &home,
        &base_url,
        "main-model",
        "",
        "[retry]\nmax_retries = 0\nmax_delay_ms = 0\n",
    );
    let service = model_service(&data, &home);
    let mut session = seed_compact_session(&service, &project, "compact-degrade").await;

    let result = service.compact_session(&mut session, None).await.unwrap();
    assert!(result.compacted);
    assert!(result.degraded);
    assert_eq!(result.covered, 1);
    assert_eq!(
        result.summary_chars,
        "Earlier messages were dropped to fit the context window.".len() as u64
    );
    assert_eq!(result.tokens_after, 100);
    let _ = handle.join().unwrap();
    let records = session.events().load().await.unwrap();
    assert_eq!(records.len(), 6);
    match &records[4].event {
        Event::Error { payload } => {
            assert_eq!(payload.kind, "compaction");
            assert!(payload.recoverable);
            assert_eq!(payload.message, "summary rejected");
        }
        other => panic!("expected compaction error, got {other:?}"),
    }
    match &records[5].event {
        Event::CompactionDone { payload } => {
            assert_eq!(
                payload.summary,
                "Earlier messages were dropped to fit the context window."
            );
        }
        other => panic!("expected compaction.done, got {other:?}"),
    }
    service.dispose().await;
}

#[tokio::test]
async fn compact_session_cancel_keeps_history_and_releases_run_guard() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_compact_fixture(&home, "http://127.0.0.1:1/v1", "main-model", "", "");
    let service = model_service(&data, &home);
    let mut session = seed_compact_session(&service, &project, "compact-cancel").await;
    let token = CancellationToken::new();
    token.cancel();

    let error = service
        .compact_session(&mut session, Some(token))
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Runtime(_)));
    assert_eq!(error.to_string(), "Operation aborted");
    assert!(error.source().is_none());
    assert_eq!(session.events().load().await.unwrap().len(), 3);
    let value = service
        .with_session_run(&mut session, async |_| Ok(7))
        .await
        .unwrap();
    assert_eq!(value, 7);
    service.dispose().await;
}

#[tokio::test]
async fn compact_session_uses_session_model_and_effort_overrides() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let sse = summary_sse("OVERRIDE");
    let (base_url, handle) = serve_http_once(200, "text/event-stream", &sse);
    write_compact_fixture(&home, &base_url, "main-model", "", "");
    let service = model_service(&data, &home);
    let mut session = seed_compact_session(&service, &project, "compact-override").await;
    service
        .select_model(&session, "fake", "override-model")
        .await
        .unwrap();
    service.select_effort(&session, ReasoningEffort::High);
    let result = service.compact_session(&mut session, None).await.unwrap();
    assert_eq!(result.summary_chars, 8);
    let captured = handle.join().unwrap();
    let body = request_body(&captured);
    assert_eq!(body["model"], "override-model");
    assert_eq!(body["max_tokens"], 333);
    assert_eq!(body["reasoning_effort"], "high");
    service.dispose().await;
}

#[tokio::test]
async fn compact_session_validates_runtime_and_rejects_busy_session() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let moros = home.join(".moros");
    fs::create_dir_all(&moros).unwrap();
    fs::write(moros.join("providers.json"), "{\"providers\":{}}").unwrap();
    fs::write(moros.join("config.toml"), "approval = \"yolo\"\n").unwrap();
    let service = Arc::new(model_service(&data, &home));
    let mut session = service
        .create_session(&project, create_options("compact-validate", "Compact"))
        .await
        .unwrap();
    let error = service
        .compact_session(&mut session, None)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Runtime(_)));
    assert_eq!(
        error.to_string(),
        "No active provider and model are configured"
    );

    write_compact_fixture(&home, "http://127.0.0.1:1/v1", "no-window", "", "");
    service.invalidate_config_cache();
    let error = service
        .compact_session(&mut session, None)
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Runtime(_)));
    assert_eq!(
        error.to_string(),
        "Model fake/no-window must define a positive contextWindow"
    );

    write_compact_fixture(&home, "http://127.0.0.1:1/v1", "main-model", "", "");
    service.invalidate_config_cache();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let run_service = Arc::clone(&service);
    let run_handle = tokio::spawn(async move {
        run_service
            .with_session_run(&mut session, async move |_| {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
                Ok(())
            })
            .await
            .unwrap();
        session
    });
    entered_rx.await.unwrap();
    let mut other = service.open_session("compact-validate").await.unwrap();
    let error = service.compact_session(&mut other, None).await.unwrap_err();
    assert!(matches!(error, SessionServiceError::SessionBusy));
    assert_eq!(error.to_string(), "Session is busy");
    release_tx.send(()).unwrap();
    let session = run_handle.await.unwrap();
    assert_eq!(session.events().load().await.unwrap().len(), 1);
    service.dispose().await;
}
