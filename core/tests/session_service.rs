use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moros_core::events::{
    Event, EventRecord, ImageMediaType, Mode, ModeSwitchedPayload, ToolCallPayload,
    ToolResultPayload, UserInputImage, UserInputPayload,
};
use moros_core::plans::plan_implementation_prompt;
use moros_core::services::session::{
    ArchivedSessionsPage, ArchivedSessionsPageOptions, SessionListPage, SessionListPageOptions,
    SessionService, SessionServiceError, SessionServiceOptions,
};
use moros_core::session::{
    AttachmentStore, AttachmentStoreError, CreateSessionOptions, EventPageOptions,
    EventReadOptions, ForkResult, LEASE_FILENAME, NewEvent, RandomBytes, STREAM_FILENAME, Session,
    SessionManager, SessionManagerError, SessionManagerOptions, SessionMeta, read_session_state,
};
use moros_core::specs::{SpecProgress, SpecStage, spec_implementation_prompt, spec_stage_prompt};
use moros_core::tools::{
    BackgroundTaskManager, BackgroundTaskOptions, SubagentRunInput, SubagentRunResult,
    SubagentTaskManager, SubagentTaskManagerOptions, ToolContext,
};
use tempfile::tempdir;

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
