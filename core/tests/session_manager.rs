use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moros_core::events::{
    Event, EventRecord, Mode, SessionArchivedPayload, SessionRenamedPayload, UserInputPayload,
};
use moros_core::session::{
    CreateSessionOptions, EventReadOptions, NewEvent, RandomBytes, SESSION_ID_LENGTH,
    STATE_FILENAME, STREAM_FILENAME, SessionManager, SessionManagerError, SessionManagerOptions,
    SessionMetaError, WorkspaceRootsError, create_session_id_at, is_valid_session_id,
    project_dir_name,
};
use tempfile::tempdir;

const FIXED_ISO: &str = "2023-11-14T22:13:20.123Z";

fn fixed_time() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)
}

fn fixed_random_source() -> RandomBytes {
    Arc::new(|length| vec![7u8; length])
}

fn fixed_manager(root: &Path, warnings: Option<Arc<Mutex<Vec<String>>>>) -> SessionManager {
    let random = fixed_random_source();
    let mut options = SessionManagerOptions::new()
        .with_now(fixed_time)
        .with_random_bytes(move |length| random.as_ref()(length));
    if let Some(warnings) = warnings {
        options = options.with_recovery_warning(move |message| {
            warnings.lock().unwrap().push(message.to_owned());
        });
    }
    SessionManager::with_options(root, options)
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

#[tokio::test]
async fn create_persists_created_event_and_meta() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let workspace_root = temp.path().join("workspace");
    let secondary = temp.path().join("secondary");
    let manager = fixed_manager(&data_root, None);

    let session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                mode: Some(Mode::Standard),
                title: Some("Task".to_owned()),
                workspace_root: Some(workspace_root.clone()),
                roots: Some(vec![
                    workspace_root.join("."),
                    secondary.clone(),
                    secondary.join("."),
                ]),
                forked_from: Some("parent-1".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let expected_id = create_session_id_at(fixed_time(), Some(&fixed_random_source())).unwrap();
    let expected_directory = data_root
        .join("sessions")
        .join(project_dir_name(&project_root))
        .join(&expected_id);
    let meta = session.meta();
    assert_eq!(meta.id, expected_id);
    assert_eq!(meta.title, "Task");
    assert_eq!(meta.project_root, project_root.to_string_lossy());
    assert_eq!(
        meta.workspace_root.as_deref(),
        Some(workspace_root.to_string_lossy().as_ref())
    );
    assert_eq!(
        meta.roots.as_deref(),
        Some(
            [
                workspace_root.to_string_lossy().into_owned(),
                secondary.to_string_lossy().into_owned(),
            ]
            .as_slice()
        )
    );
    assert_eq!(meta.created_at, FIXED_ISO);
    assert_eq!(meta.updated_at, FIXED_ISO);
    assert_eq!(meta.mode, Mode::Standard);
    assert!(!meta.archived);
    assert_eq!(meta.forked_from.as_deref(), Some("parent-1"));
    assert_eq!(session.directory(), expected_directory.as_path());
    assert!(expected_directory.is_dir());

    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].seq, 1);
    assert_eq!(records[0].ts, FIXED_ISO);
    let Event::SessionCreated { payload } = &records[0].event else {
        panic!("first event should be session.created");
    };
    assert_eq!(payload.title, "Task");
    assert_eq!(payload.project_root, project_root.to_string_lossy());
    assert_eq!(
        payload.workspace_root.as_deref(),
        Some(workspace_root.to_string_lossy().as_ref())
    );
    assert_eq!(payload.roots, meta.roots);
    assert_eq!(payload.mode, Mode::Standard);
    assert_eq!(payload.forked_from.as_deref(), Some("parent-1"));

    let appended = session.append(user_input("hello")).await.unwrap();
    assert_eq!(appended.seq, 2);
    assert_eq!(appended.ts, FIXED_ISO);
}

#[tokio::test]
async fn create_uses_defaults_and_open_derives_title_from_user_input() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let session = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();
    let id = session.meta().id.clone();
    assert_eq!(id.len(), SESSION_ID_LENGTH);
    assert!(is_valid_session_id(&id));
    assert_eq!(session.meta().title, "New session");
    assert_eq!(session.meta().mode, Mode::Creator);
    assert_eq!(session.meta().workspace_root, None);
    assert_eq!(session.meta().roots, None);
    assert_eq!(session.meta().forked_from, None);
    assert!(!session.meta().archived);

    session
        .append(user_input("Fix login bug\nmore"))
        .await
        .unwrap();
    let reopened = manager.open(&id).await.unwrap();
    assert_eq!(reopened.meta().id, id);
    assert_eq!(reopened.meta().title, "Fix login bug");
    assert_eq!(reopened.meta().updated_at, FIXED_ISO);
    assert_eq!(
        reopened
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn create_validates_ids_and_suffixes_auto_id_collision() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);
    let project_sessions = data_root
        .join("sessions")
        .join(project_dir_name(&project_root));

    let invalid = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("bad id".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(invalid, SessionManagerError::InvalidSessionId));
    assert!(!project_sessions.exists());

    let explicit = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("custom-session".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(explicit.meta().id, "custom-session");
    let duplicate = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("custom-session".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        duplicate,
        SessionManagerError::SessionExists { ref id } if id == "custom-session"
    ));
    assert_eq!(
        duplicate.to_string(),
        "Session custom-session already exists"
    );

    let first_auto = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();
    let second_auto = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();
    let prefix = format!("{}-", first_auto.meta().id);
    assert!(second_auto.meta().id.starts_with(&prefix));
    let suffix = &second_auto.meta().id[prefix.len()..];
    assert_eq!(suffix.len(), 4);
    assert!(
        suffix
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    );
    assert_ne!(first_auto.meta().id, second_auto.meta().id);
    assert!(project_sessions.join(&first_auto.meta().id).is_dir());
    assert!(project_sessions.join(&second_auto.meta().id).is_dir());
}

#[tokio::test]
async fn create_normalizes_roots_and_validates_root_errors() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let workspace_root = temp.path().join("workspace");
    let secondary = temp.path().join("secondary");
    let manager = fixed_manager(&data_root, None);

    let session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                workspace_root: Some(workspace_root.clone()),
                roots: Some(vec![
                    workspace_root.join("."),
                    secondary.clone(),
                    secondary.join("."),
                ]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let expected_roots = vec![
        workspace_root.to_string_lossy().into_owned(),
        secondary.to_string_lossy().into_owned(),
    ];
    assert_eq!(
        session.meta().roots.as_deref(),
        Some(expected_roots.as_slice())
    );
    assert_eq!(
        session.meta().workspace_root.as_deref(),
        Some(workspace_root.to_string_lossy().as_ref())
    );
    let reopened = manager.open(&session.meta().id).await.unwrap();
    assert_eq!(reopened.meta().roots, session.meta().roots);
    assert_eq!(
        reopened.meta().workspace_root,
        session.meta().workspace_root
    );

    let empty_project = temp.path().join("empty-project");
    let empty_error = manager
        .create(
            &empty_project,
            CreateSessionOptions {
                roots: Some(Vec::new()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        empty_error,
        SessionManagerError::InvalidWorkspaceRoots(WorkspaceRootsError::Empty)
    ));
    assert_eq!(
        empty_error.to_string(),
        "At least one workspace root is required"
    );
    assert!(
        !data_root
            .join("sessions")
            .join(project_dir_name(&empty_project))
            .exists()
    );

    let mismatch_project = temp.path().join("mismatch-project");
    let mismatch_error = manager
        .create(
            &mismatch_project,
            CreateSessionOptions {
                roots: Some(vec![secondary.clone(), mismatch_project.clone()]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        mismatch_error,
        SessionManagerError::InvalidWorkspaceRoots(WorkspaceRootsError::FirstRootNotPrimary)
    ));
    assert_eq!(
        mismatch_error.to_string(),
        "The first workspace root must be the primary workspace root"
    );
    assert!(
        !data_root
            .join("sessions")
            .join(project_dir_name(&mismatch_project))
            .exists()
    );

    let workspace_mismatch_project = temp.path().join("workspace-mismatch-project");
    let mismatch_workspace_error = manager
        .create(
            &workspace_mismatch_project,
            CreateSessionOptions {
                workspace_root: Some(workspace_root.clone()),
                roots: Some(vec![workspace_mismatch_project.clone(), secondary.clone()]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        mismatch_workspace_error,
        SessionManagerError::InvalidWorkspaceRoots(WorkspaceRootsError::FirstRootNotPrimary)
    ));
    assert!(
        !data_root
            .join("sessions")
            .join(project_dir_name(&workspace_mismatch_project))
            .exists()
    );
}

#[tokio::test]
async fn create_rejects_invalid_forked_from_before_reserving_directory() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let error = manager
        .create(
            &project_root,
            CreateSessionOptions {
                forked_from: Some("bad id".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionManagerError::Metadata(SessionMetaError::InvalidMetadata {
            field: "forkedFrom"
        })
    ));
    assert_eq!(error.to_string(), "Invalid session metadata: forkedFrom");
    assert!(
        !data_root
            .join("sessions")
            .join(project_dir_name(&project_root))
            .exists()
    );
}

#[tokio::test]
async fn open_derives_full_stream_and_reports_corrupt_stream() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                title: Some("Initial".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    session.append(user_input("hello")).await.unwrap();
    session
        .append(NewEvent::new(Event::SessionRenamed {
            payload: SessionRenamedPayload {
                title: "Renamed".to_owned(),
            },
        }))
        .await
        .unwrap();
    session
        .append(NewEvent::new(Event::SessionArchived {
            payload: SessionArchivedPayload { archived: true },
        }))
        .await
        .unwrap();
    let id = session.meta().id.clone();
    let reopened = manager.open(&id).await.unwrap();
    assert_eq!(reopened.meta().title, "Renamed");
    assert!(reopened.meta().archived);
    assert_eq!(reopened.meta().updated_at, FIXED_ISO);
    assert_eq!(reopened.directory(), session.directory());
    assert_eq!(
        reopened
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        4
    );

    let broken = manager
        .create(
            &project_root,
            CreateSessionOptions {
                title: Some("Broken".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let broken_id = broken.meta().id.clone();
    fs::write(broken.directory().join(STREAM_FILENAME), "not json\n").unwrap();
    let error = manager.open(&broken_id).await.unwrap_err();
    assert!(matches!(error, SessionManagerError::EventStore(_)));

    let missing = manager.open("missing-session").await.unwrap_err();
    assert!(matches!(
        missing,
        SessionManagerError::SessionNotFound { ref id } if id == "missing-session"
    ));
    assert!(matches!(
        manager.open("bad id").await.unwrap_err(),
        SessionManagerError::InvalidSessionId
    ));
}

#[tokio::test]
async fn open_for_mutation_uses_projection_without_loading_events() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let manager = fixed_manager(&data_root, Some(warnings.clone()));

    let session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                title: Some("Head title".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    session.append(user_input("hello")).await.unwrap();
    let id = session.meta().id.clone();
    let stream_path = session.directory().join(STREAM_FILENAME);
    OpenOptions::new()
        .append(true)
        .open(&stream_path)
        .unwrap()
        .write_all(b"{\"broken\":")
        .unwrap();

    let mutation = manager.open_for_mutation(&id).await.unwrap();
    assert_eq!(mutation.meta().title, "Head title");
    assert_eq!(mutation.meta().updated_at, FIXED_ISO);
    assert_eq!(mutation.events().last_seq(), 0);
    assert_eq!(mutation.directory(), session.directory());
    fs::write(
        session.directory().join(STATE_FILENAME),
        r#"{"title":"Sidecar title","archived":true}"#,
    )
    .unwrap();
    let mutation = manager.open_for_mutation(&id).await.unwrap();
    assert_eq!(mutation.meta().title, "Sidecar title");
    assert!(mutation.meta().archived);

    let project_sessions = data_root
        .join("sessions")
        .join(project_dir_name(&project_root));
    let broken_dir = project_sessions.join("broken-session");
    fs::create_dir_all(&broken_dir).unwrap();
    let first_line = serde_json::to_string(&EventRecord {
        seq: 1,
        ts: FIXED_ISO.to_owned(),
        corr: None,
        event: user_input("x").event,
    })
    .unwrap();
    fs::write(broken_dir.join(STREAM_FILENAME), format!("{first_line}\n")).unwrap();
    let error = manager
        .open_for_mutation("broken-session")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SessionManagerError::SessionMetadataUnavailable
    ));
    assert_eq!(error.to_string(), "Session metadata is unavailable");
    assert!(
        warnings
            .lock()
            .unwrap()
            .iter()
            .any(|message| { message.contains("first event is user.input, not session.created") })
    );

    assert!(matches!(
        manager
            .open_for_mutation("missing-session")
            .await
            .unwrap_err(),
        SessionManagerError::SessionNotFound { .. }
    ));
    assert!(matches!(
        manager.open_for_mutation("bad id").await.unwrap_err(),
        SessionManagerError::InvalidSessionId
    ));
}

#[tokio::test]
async fn directory_locates_across_projects_and_ignores_legacy_layout() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    let manager = fixed_manager(&data_root, None);

    let session_a = manager
        .create(
            &project_a,
            CreateSessionOptions {
                id: Some("session-a".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let session_b = manager
        .create(
            &project_b,
            CreateSessionOptions {
                id: Some("session-b".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        manager.directory(&session_a.meta().id).await.unwrap(),
        session_a.directory()
    );
    assert_eq!(
        manager.directory(&session_b.meta().id).await.unwrap(),
        session_b.directory()
    );
    assert!(matches!(
        manager.directory("missing-session").await.unwrap_err(),
        SessionManagerError::SessionNotFound { .. }
    ));
    assert!(matches!(
        manager.directory("bad id").await.unwrap_err(),
        SessionManagerError::InvalidSessionId
    ));

    let legacy_dir = data_root.join("sessions").join("legacy-session");
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(legacy_dir.join("events.jsonl"), "{}\n").unwrap();
    fs::write(data_root.join("sessions").join("not-a-dir"), "x").unwrap();
    assert!(matches!(
        manager.directory("legacy-session").await.unwrap_err(),
        SessionManagerError::SessionNotFound { .. }
    ));

    let empty_manager = fixed_manager(&temp.path().join("empty-data"), None);
    assert!(matches!(
        empty_manager
            .directory("missing-session")
            .await
            .unwrap_err(),
        SessionManagerError::SessionNotFound { .. }
    ));
}

#[tokio::test]
async fn delete_removes_session_recursively_and_prunes_empty_project_directory() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let first = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();
    let second = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();
    let first_id = first.meta().id.clone();
    let second_id = second.meta().id.clone();
    let first_dir = first.directory().to_path_buf();
    let project_dir = first_dir.parent().unwrap().to_path_buf();
    fs::write(first_dir.join("report.txt"), "bye").unwrap();

    manager.delete(&first_id).await.unwrap();
    assert!(!first_dir.exists());
    assert!(project_dir.is_dir());
    assert!(second.directory().is_dir());

    manager.delete(&second_id).await.unwrap();
    assert!(!project_dir.exists());
    assert!(data_root.join("sessions").is_dir());

    assert!(matches!(
        manager.delete(&second_id).await.unwrap_err(),
        SessionManagerError::SessionNotFound { .. }
    ));
    assert!(matches!(
        manager.delete("bad id").await.unwrap_err(),
        SessionManagerError::InvalidSessionId
    ));
}

#[tokio::test]
async fn default_manager_creates_and_reopens_session() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = SessionManager::new(&data_root);

    let session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                title: Some("Default clock".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = session.meta().id.clone();
    assert_eq!(id.len(), SESSION_ID_LENGTH);
    assert!(is_valid_session_id(&id));
    assert_eq!(session.meta().created_at.len(), 24);
    assert!(session.meta().created_at.ends_with('Z'));
    let reopened = manager.open(&id).await.unwrap();
    assert_eq!(reopened.meta().id, id);
    assert_eq!(reopened.meta().title, "Default clock");
    manager.delete(&id).await.unwrap();
    assert!(!session.directory().exists());
}

#[tokio::test]
async fn list_empty_and_missing_project_are_silent() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let missing_project = temp.path().join("missing-project");
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let manager = fixed_manager(&data_root, Some(warnings.clone()));

    assert!(manager.list(None).await.is_empty());
    assert!(manager.list(Some(&missing_project)).await.is_empty());
    assert!(warnings.lock().unwrap().is_empty());
}

#[tokio::test]
async fn list_filters_projects_and_sorts_by_updated_at_then_id() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    let manager = fixed_manager(&data_root, None);

    for (project, id) in [
        (&project_a, "session-c"),
        (&project_a, "session-a"),
        (&project_a, "session-b"),
        (&project_b, "session-0"),
    ] {
        manager
            .create(
                project,
                CreateSessionOptions {
                    id: Some(id.to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }

    let session_b = manager.open("session-b").await.unwrap();
    session_b
        .append(user_input("b").with_ts("2026-01-01T00:00:02.000Z"))
        .await
        .unwrap();
    let session_c = manager.open("session-c").await.unwrap();
    session_c
        .append(user_input("c").with_ts("2026-01-01T00:00:02.000Z"))
        .await
        .unwrap();
    let session_0 = manager.open("session-0").await.unwrap();
    session_0
        .append(user_input("0").with_ts("2026-01-01T00:00:01.000Z"))
        .await
        .unwrap();

    let ids = |metas: Vec<moros_core::session::SessionMeta>| {
        metas.into_iter().map(|meta| meta.id).collect::<Vec<_>>()
    };
    assert_eq!(
        ids(manager.list(Some(&project_a)).await),
        ["session-a", "session-b", "session-c"]
    );
    assert_eq!(ids(manager.list(Some(&project_b)).await), ["session-0"]);
    assert_eq!(
        ids(manager.list(None).await),
        ["session-a", "session-0", "session-b", "session-c"]
    );

    let updated = manager.list(Some(&project_a)).await;
    assert_eq!(updated[0].updated_at, FIXED_ISO);
    assert_eq!(updated[1].updated_at, "2026-01-01T00:00:02.000Z");
    assert_eq!(updated[1].title, "b");
    assert_eq!(updated[2].title, "c");
}

#[tokio::test]
async fn list_skips_broken_sessions_with_warnings_and_ignores_non_directories() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let manager = fixed_manager(&data_root, Some(warnings.clone()));

    manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("good".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let sessions_root = data_root.join("sessions");
    let project_directory = sessions_root.join(project_dir_name(&project_root));
    let broken_directory = project_directory.join("broken");
    fs::create_dir_all(&broken_directory).unwrap();
    fs::write(broken_directory.join(STREAM_FILENAME), "not json\n").unwrap();
    fs::write(project_directory.join("notes.txt"), "stray").unwrap();
    fs::write(sessions_root.join("stray.txt"), "stray").unwrap();

    let all = manager.list(None).await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].id, "good");
    let filtered = manager.list(Some(&project_root)).await;
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, "good");
    let warnings = warnings.lock().unwrap();
    assert!(!warnings.is_empty());
    assert!(warnings.iter().all(|message| message.contains("broken")));
}

#[tokio::test]
async fn list_filters_hash_collisions_by_plaintext_project_root() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    let manager = fixed_manager(&data_root, None);
    let source_root = temp.path().join("source-data");
    let source_manager = fixed_manager(&source_root, None);

    let session = source_manager
        .create(
            &project_b,
            CreateSessionOptions {
                id: Some("placed-under-wrong-hash".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let sessions_root = data_root.join("sessions");
    let wrong_hash_directory = sessions_root.join(project_dir_name(&project_a));
    let target_directory = wrong_hash_directory.join("placed-under-wrong-hash");
    fs::create_dir_all(&target_directory).unwrap();
    for entry in fs::read_dir(session.directory()).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), target_directory.join(entry.file_name())).unwrap();
        }
    }
    drop(session);

    assert!(manager.list(Some(&project_a)).await.is_empty());
    assert!(manager.list(Some(&project_b)).await.is_empty());
    let all = manager.list(None).await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].id, "placed-under-wrong-hash");
    assert_eq!(all[0].project_root, project_b.to_string_lossy());
}

#[tokio::test]
async fn resolve_id_exact_hit_only_locates_directory() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let manager = fixed_manager(&data_root, Some(warnings.clone()));

    let session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("exact-session".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    fs::write(session.directory().join(STREAM_FILENAME), "not json\n").unwrap();

    assert!(manager.list(None).await.is_empty());
    assert!(!warnings.lock().unwrap().is_empty());
    assert_eq!(
        manager.resolve_id("exact-session").await.unwrap(),
        "exact-session"
    );
    assert_eq!(
        manager
            .resolve_id_for_mutation("exact-session")
            .await
            .unwrap(),
        "exact-session"
    );
}

#[tokio::test]
async fn resolve_id_handles_exact_prefix_ambiguous_missing_and_invalid_ids() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    let manager = fixed_manager(&data_root, None);

    for (project, id) in [
        (&project_a, "alpha"),
        (&project_a, "alpha-one"),
        (&project_a, "alpha-two"),
        (&project_b, "gamma-one"),
    ] {
        manager
            .create(
                project,
                CreateSessionOptions {
                    id: Some(id.to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }

    assert_eq!(manager.resolve_id("alpha").await.unwrap(), "alpha");
    assert_eq!(manager.resolve_id("alpha-o").await.unwrap(), "alpha-one");
    assert_eq!(manager.resolve_id("alpha-t").await.unwrap(), "alpha-two");
    assert_eq!(manager.resolve_id("gamma").await.unwrap(), "gamma-one");
    assert_eq!(
        manager.resolve_id_for_mutation("gamma").await.unwrap(),
        "gamma-one"
    );

    let error = manager.resolve_id("alpha-").await.unwrap_err();
    match error {
        SessionManagerError::AmbiguousSessionPrefix { spec, ids } => {
            assert_eq!(spec, "alpha-");
            assert_eq!(ids, ["alpha-one", "alpha-two"]);
            assert_eq!(
                SessionManagerError::AmbiguousSessionPrefix {
                    spec: spec.clone(),
                    ids: ids.clone(),
                }
                .to_string(),
                "Ambiguous session prefix \"alpha-\": alpha-one, alpha-two"
            );
        }
        other => panic!("expected ambiguous prefix, got {other:?}"),
    }
    assert!(matches!(
        manager.resolve_id_for_mutation("alpha-").await,
        Err(SessionManagerError::AmbiguousSessionPrefix { .. })
    ));

    let error = manager.resolve_id("missing").await.unwrap_err();
    assert_eq!(error.to_string(), "Session missing does not exist");
    assert!(matches!(
        &error,
        SessionManagerError::SessionNotFound { id } if id == "missing"
    ));
    assert!(matches!(
        manager.resolve_id_for_mutation("missing").await,
        Err(SessionManagerError::SessionNotFound { id }) if id == "missing"
    ));

    assert!(matches!(
        manager.resolve_id("bad id").await,
        Err(SessionManagerError::InvalidSessionId)
    ));
    assert!(matches!(
        manager.resolve_id("").await,
        Err(SessionManagerError::InvalidSessionId)
    ));
}

#[tokio::test]
async fn list_warns_and_resolve_id_propagates_non_not_found_io_errors() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data-file-root");
    fs::create_dir_all(&data_root).unwrap();
    fs::write(data_root.join("sessions"), "not a directory").unwrap();
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let manager = fixed_manager(&data_root, Some(warnings.clone()));

    assert!(manager.list(None).await.is_empty());
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Cannot read sessions directory "));
    }
    assert!(matches!(
        manager.resolve_id("some-session").await,
        Err(SessionManagerError::Io(_))
    ));

    let project_error_root = temp.path().join("project-error-data");
    let project_root = temp.path().join("project");
    let project_error_warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let project_manager = fixed_manager(&project_error_root, Some(project_error_warnings.clone()));
    let sessions_root = project_error_root.join("sessions");
    fs::create_dir_all(&sessions_root).unwrap();
    fs::write(
        sessions_root.join(project_dir_name(&project_root)),
        "not a directory",
    )
    .unwrap();

    assert!(project_manager.list(Some(&project_root)).await.is_empty());
    {
        let warnings = project_error_warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Cannot read project session directory "));
    }
    assert!(project_manager.list(None).await.is_empty());
    assert_eq!(project_error_warnings.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn list_reads_many_sessions_concurrently_in_deterministic_order() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    for index in [5, 0, 9, 2, 11, 7, 1, 10, 3, 8, 4, 6] {
        manager
            .create(
                &project_root,
                CreateSessionOptions {
                    id: Some(format!("session-{index:02}")),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }

    let metas = manager.list(Some(&project_root)).await;
    let ids = metas.into_iter().map(|meta| meta.id).collect::<Vec<_>>();
    let expected = (0..12)
        .map(|index| format!("session-{index:02}"))
        .collect::<Vec<_>>();
    assert_eq!(ids, expected);
}

#[tokio::test]
async fn rename_appends_event_writes_state_and_refreshes_snapshot() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);
    let mut session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("rename-me".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    manager
        .rename(&mut session, "  Bug\tfix\nline2  ")
        .await
        .unwrap();

    assert_eq!(session.meta().title, "Bug fix line2");
    assert_eq!(session.meta().updated_at, FIXED_ISO);

    let state_path = session.directory().join(STATE_FILENAME);
    assert_eq!(
        fs::read_to_string(&state_path).unwrap(),
        "{\"title\":\"Bug fix line2\"}\n"
    );

    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].seq, 2);
    assert_eq!(records[1].ts, FIXED_ISO);
    let Event::SessionRenamed { payload } = &records[1].event else {
        panic!("second event should be session.renamed");
    };
    assert_eq!(payload.title, "Bug fix line2");

    let listed = manager.list(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Bug fix line2");
    let reopened = manager.open("rename-me").await.unwrap();
    assert_eq!(reopened.meta().title, "Bug fix line2");
    let lightweight = manager.open_for_mutation("rename-me").await.unwrap();
    assert_eq!(lightweight.meta().title, "Bug fix line2");
}

#[tokio::test]
async fn rename_cleans_truncates_and_collapses_whitespace() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);
    let mut session = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();

    manager
        .rename(&mut session, "  Hello\u{001b}[31m   World\nNext  ")
        .await
        .unwrap();
    assert_eq!(session.meta().title, "Hello [31m World Next");

    manager
        .rename(&mut session, "A\u{3000}\u{00a0}B")
        .await
        .unwrap();
    assert_eq!(session.meta().title, "A B");

    let long = "一".repeat(61);
    let expected = format!("{}…", "一".repeat(60));
    manager.rename(&mut session, &long).await.unwrap();
    assert_eq!(session.meta().title, expected);
    assert_eq!(session.meta().title.chars().count(), 61);

    let state_value: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(session.directory().join(STATE_FILENAME)).unwrap(),
    )
    .unwrap();
    assert_eq!(state_value["title"], expected);
}

#[tokio::test]
async fn rename_rejects_empty_titles_without_writing() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);
    let mut session = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();
    let state_path = session.directory().join(STATE_FILENAME);

    for invalid in ["", "   ", "\u{0000}\u{001f}\u{007f}\n\t"] {
        let error = manager.rename(&mut session, invalid).await.unwrap_err();
        assert!(matches!(error, SessionManagerError::EmptySessionTitle));
        assert_eq!(error.to_string(), "Session title must not be empty");
    }
    assert_eq!(session.meta().title, "New session");
    assert!(!state_path.exists());
    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 1);

    manager.rename(&mut session, "Valid title").await.unwrap();
    assert_eq!(session.meta().title, "Valid title");
    assert!(state_path.exists());
}

#[tokio::test]
async fn rename_merges_state_preserving_archived_and_refreshes_updated_at() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let tick = Arc::new(AtomicUsize::new(0));
    let tick_for_clock = tick.clone();
    let random = fixed_random_source();
    let manager = SessionManager::with_options(
        &data_root,
        SessionManagerOptions::new()
            .with_now(move || {
                fixed_time()
                    + Duration::from_secs(tick_for_clock.fetch_add(1, Ordering::Relaxed) as u64)
            })
            .with_random_bytes(move |length| random.as_ref()(length)),
    );
    let mut session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("clocked".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let initial_updated_at = session.meta().updated_at.clone();
    let state_path = session.directory().join(STATE_FILENAME);
    fs::write(&state_path, "{\"archived\":true,\"unknown\":1}\n").unwrap();

    manager.rename(&mut session, "Renamed").await.unwrap();

    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    let renamed_ts = records[1].ts.clone();
    assert!(renamed_ts > initial_updated_at);
    assert_eq!(session.meta().updated_at, renamed_ts);
    assert_eq!(
        fs::read_to_string(&state_path).unwrap(),
        "{\"title\":\"Renamed\",\"archived\":true}\n"
    );

    let listed = manager.list(Some(&project_root)).await;
    assert_eq!(listed[0].title, "Renamed");
    assert!(listed[0].archived);
    let reopened = manager.open("clocked").await.unwrap();
    assert_eq!(reopened.meta().title, "Renamed");
    assert!(!reopened.meta().archived);
}

#[tokio::test]
async fn archive_and_unarchive_append_events_preserve_title_and_refresh_snapshot() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);
    let mut session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("archive-me".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    manager.rename(&mut session, "Keep me").await.unwrap();
    let state_path = session.directory().join(STATE_FILENAME);

    manager.archive(&mut session, true).await.unwrap();
    assert!(session.meta().archived);
    assert_eq!(session.meta().title, "Keep me");
    assert_eq!(session.meta().updated_at, FIXED_ISO);
    assert_eq!(
        fs::read_to_string(&state_path).unwrap(),
        "{\"title\":\"Keep me\",\"archived\":true}\n"
    );
    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 3);
    let Event::SessionArchived { payload } = &records[2].event else {
        panic!("third event should be session.archived");
    };
    assert!(payload.archived);
    let listed = manager.list(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert!(listed[0].archived);
    assert_eq!(listed[0].title, "Keep me");
    let lightweight = manager.open_for_mutation("archive-me").await.unwrap();
    assert!(lightweight.meta().archived);
    assert_eq!(lightweight.meta().title, "Keep me");
    let reopened = manager.open("archive-me").await.unwrap();
    assert!(reopened.meta().archived);
    assert_eq!(reopened.meta().title, "Keep me");

    manager.archive(&mut session, false).await.unwrap();
    assert!(!session.meta().archived);
    assert_eq!(session.meta().title, "Keep me");
    assert_eq!(
        fs::read_to_string(&state_path).unwrap(),
        "{\"title\":\"Keep me\",\"archived\":false}\n"
    );
    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 4);
    let Event::SessionArchived { payload } = &records[3].event else {
        panic!("fourth event should be session.archived");
    };
    assert!(!payload.archived);
    let listed = manager.list(Some(&project_root)).await;
    assert!(!listed[0].archived);
    let reopened = manager.open("archive-me").await.unwrap();
    assert!(!reopened.meta().archived);

    manager.archive(&mut session, true).await.unwrap();
    manager.archive(&mut session, true).await.unwrap();
    assert!(session.meta().archived);
    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 6);
}

#[tokio::test]
async fn archive_refreshes_updated_at_from_event_timestamp() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let tick = Arc::new(AtomicUsize::new(0));
    let tick_for_clock = tick.clone();
    let random = fixed_random_source();
    let manager = SessionManager::with_options(
        &data_root,
        SessionManagerOptions::new()
            .with_now(move || {
                fixed_time()
                    + Duration::from_secs(tick_for_clock.fetch_add(1, Ordering::Relaxed) as u64)
            })
            .with_random_bytes(move |length| random.as_ref()(length)),
    );
    let mut session = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("clocked-archive".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let initial_updated_at = session.meta().updated_at.clone();

    manager.archive(&mut session, true).await.unwrap();
    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    let archived_ts = records[1].ts.clone();
    assert!(archived_ts > initial_updated_at);
    assert_eq!(session.meta().updated_at, archived_ts);
    let listed = manager.list(Some(&project_root)).await;
    assert!(listed[0].archived);
    assert_eq!(listed[0].updated_at, archived_ts);

    manager.archive(&mut session, false).await.unwrap();
    let records = session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    let unarchived_ts = records[2].ts.clone();
    assert!(unarchived_ts > archived_ts);
    assert_eq!(session.meta().updated_at, unarchived_ts);
    assert_eq!(
        fs::read_to_string(session.directory().join(STATE_FILENAME)).unwrap(),
        "{\"archived\":false}\n"
    );
}

#[tokio::test]
async fn refresh_reloads_external_events_and_replaces_snapshot() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);
    let mut stale = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("refresh-me".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let initial_updated_at = stale.meta().updated_at.clone();

    let other_manager = fixed_manager(&data_root, None);
    let mut external = other_manager.open("refresh-me").await.unwrap();
    other_manager
        .rename(&mut external, "External title")
        .await
        .unwrap();
    other_manager.archive(&mut external, true).await.unwrap();
    external
        .append(user_input("latest").with_ts("2026-06-01T00:00:00.000Z"))
        .await
        .unwrap();

    assert_eq!(stale.meta().title, "New session");
    assert!(!stale.meta().archived);
    assert_eq!(stale.meta().updated_at, initial_updated_at);
    assert_eq!(
        stale
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        1
    );

    manager.refresh(&mut stale).await.unwrap();
    assert_eq!(stale.meta().title, "External title");
    assert!(stale.meta().archived);
    assert_eq!(stale.meta().updated_at, "2026-06-01T00:00:00.000Z");
    let records = stale
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].seq, 1);
    assert_eq!(records[3].seq, 4);

    let appended = stale.append(user_input("after refresh")).await.unwrap();
    assert_eq!(appended.seq, 5);
    let listed = manager.list(Some(&project_root)).await;
    assert_eq!(listed[0].title, "External title");
    assert!(listed[0].archived);
}

#[tokio::test]
async fn is_auto_titleable_rejects_explicit_titles_and_title_projection() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let default_session = manager
        .create(&project_root, CreateSessionOptions::default())
        .await
        .unwrap();
    assert!(manager.is_auto_titleable(&default_session).await);

    let sentinel_title = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("blank-title".to_owned()),
                title: Some("  \u{0007}  ".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(manager.is_auto_titleable(&sentinel_title).await);

    let named = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("code-review".to_owned()),
                title: Some("Code review".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!manager.is_auto_titleable(&named).await);

    let mut renamed = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("manual-rename".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(manager.is_auto_titleable(&renamed).await);
    manager.rename(&mut renamed, "Manual title").await.unwrap();
    assert!(!manager.is_auto_titleable(&renamed).await);

    let state_only = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("state-only".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    fs::write(
        state_only.directory().join(STATE_FILENAME),
        "{\"title\":\"State only\"}\n",
    )
    .unwrap();
    assert!(!manager.is_auto_titleable(&state_only).await);

    let archived_only = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("archived-only".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    fs::write(
        archived_only.directory().join(STATE_FILENAME),
        "{\"archived\":true}\n",
    )
    .unwrap();
    assert!(manager.is_auto_titleable(&archived_only).await);
}

#[tokio::test]
async fn is_auto_titleable_fails_closed_on_unreadable_or_unexpected_stream() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let missing_stream = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("missing-stream".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    missing_stream.events().close().await;
    fs::remove_file(missing_stream.directory().join(STREAM_FILENAME)).unwrap();
    assert!(!manager.is_auto_titleable(&missing_stream).await);

    let invalid_stream = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("invalid-stream".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    invalid_stream.events().close().await;
    fs::write(
        invalid_stream.directory().join(STREAM_FILENAME),
        "not json\n",
    )
    .unwrap();
    assert!(!manager.is_auto_titleable(&invalid_stream).await);

    let unexpected_first_event = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("unexpected-first".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    unexpected_first_event.events().close().await;
    fs::write(
        unexpected_first_event.directory().join(STREAM_FILENAME),
        "{\"seq\":1,\"ts\":\"2023-11-14T22:13:20.123Z\",\"type\":\"user.input\",\"payload\":{\"text\":\"hello\"}}\n",
    )
    .unwrap();
    assert!(!manager.is_auto_titleable(&unexpected_first_event).await);
}

#[tokio::test]
async fn fork_copies_prefix_events_with_contiguous_seq_and_preserved_metadata() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let source = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("source-session".to_owned()),
                title: Some("Source".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let first = source
        .append(
            NewEvent::new(Event::UserInput {
                payload: UserInputPayload {
                    text: "earlier".to_owned(),
                    images: None,
                    replaces_input_seq: None,
                },
            })
            .with_corr("turn-1")
            .with_ts("2023-01-01T00:00:00.000Z"),
        )
        .await
        .unwrap();
    source
        .append(
            NewEvent::new(Event::UserInput {
                payload: UserInputPayload {
                    text: "edited".to_owned(),
                    images: None,
                    replaces_input_seq: Some(first.seq),
                },
            })
            .with_ts("2023-01-02T00:00:00.000Z"),
        )
        .await
        .unwrap();
    source.append(user_input("later")).await.unwrap();

    let original = source
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(original.len(), 4);

    let forked = manager.fork(&source, Some(original[2].seq)).await.unwrap();

    assert_eq!(forked.copied, 2);
    assert_ne!(forked.session.meta().id, source.meta().id);
    assert_eq!(forked.session.meta().title, "Fork of Source");
    assert_eq!(
        forked.session.meta().forked_from.as_deref(),
        Some("source-session")
    );
    assert_eq!(
        forked.session.meta().project_root,
        source.meta().project_root
    );
    assert_eq!(forked.session.meta().mode, source.meta().mode);

    let forked_events = forked
        .session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(
        forked_events
            .iter()
            .map(|record| record.seq)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    match &forked_events[0].event {
        Event::SessionCreated { payload } => {
            assert_eq!(payload.title, "Fork of Source");
            assert_eq!(payload.forked_from.as_deref(), Some("source-session"));
            assert_eq!(payload.project_root, source.meta().project_root);
        }
        other => panic!("expected session.created, got {other:?}"),
    }
    assert_eq!(forked_events[1].event, original[1].event);
    assert_eq!(forked_events[1].ts, "2023-01-01T00:00:00.000Z");
    assert_eq!(forked_events[1].corr.as_deref(), Some("turn-1"));
    assert_eq!(forked_events[2].event, original[2].event);
    assert_eq!(forked_events[2].ts, "2023-01-02T00:00:00.000Z");
    assert_eq!(forked_events[2].corr, None);
    let copied_texts = forked_events
        .iter()
        .filter_map(|record| match &record.event {
            Event::UserInput { payload } => Some(payload.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(copied_texts, ["earlier", "edited"]);

    let source_after = source
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(source_after, original);
    assert_eq!(source.meta().title, "Source");

    let follow_up = forked
        .session
        .append(user_input("fork follow-up"))
        .await
        .unwrap();
    assert_eq!(follow_up.seq, 4);
    let source_follow_up = source.append(user_input("source later")).await.unwrap();
    assert_eq!(source_follow_up.seq, 5);
    let forked_after = forked
        .session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(forked_after.len(), 4);
    assert_eq!(forked_after[3].seq, 4);
    assert_eq!(
        source
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        5
    );

    let reopened = manager
        .open(forked.session.meta().id.as_str())
        .await
        .unwrap();
    assert_eq!(reopened.meta().title, "Fork of Source");
    assert_eq!(
        reopened.meta().forked_from.as_deref(),
        Some("source-session")
    );
    assert_eq!(
        reopened
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        4
    );
    let listed = manager.list(Some(&project_root)).await;
    let listed_fork = listed
        .iter()
        .find(|meta| meta.id == forked.session.meta().id)
        .unwrap();
    assert_eq!(listed_fork.title, "Fork of Source");
    assert_eq!(listed_fork.forked_from.as_deref(), Some("source-session"));
}

#[tokio::test]
async fn fork_default_and_clamped_limits_copy_expected_event_counts() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let source = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("source-session".to_owned()),
                title: Some("Source".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    source.append(user_input("one")).await.unwrap();
    source.append(user_input("two")).await.unwrap();
    source.append(user_input("three")).await.unwrap();
    let original = source
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(original.len(), 4);

    let all = manager.fork(&source, None).await.unwrap();
    assert_eq!(all.copied, 3);
    let all_events = all
        .session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(all_events.len(), 4);
    assert_eq!(all_events[1..], original[1..]);

    let zero = manager.fork(&source, Some(0)).await.unwrap();
    assert_eq!(zero.copied, 0);
    let zero_events = zero
        .session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(zero_events.len(), 1);
    assert!(matches!(zero_events[0].event, Event::SessionCreated { .. }));

    let at_one = manager.fork(&source, Some(1)).await.unwrap();
    assert_eq!(at_one.copied, 0);
    assert_eq!(
        at_one
            .session
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        1
    );

    let partial = manager.fork(&source, Some(3)).await.unwrap();
    assert_eq!(partial.copied, 2);
    let partial_events = partial
        .session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(partial_events.len(), 3);
    assert_eq!(partial_events[1..], original[1..3]);

    let beyond = manager.fork(&source, Some(999)).await.unwrap();
    assert_eq!(beyond.copied, 3);
    let beyond_events = beyond
        .session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(beyond_events.len(), 4);
    assert_eq!(beyond_events[1..], original[1..]);

    let mut ids = vec![
        source.meta().id.clone(),
        all.session.meta().id.clone(),
        zero.session.meta().id.clone(),
        at_one.session.meta().id.clone(),
        partial.session.meta().id.clone(),
        beyond.session.meta().id.clone(),
    ];
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 6);
    assert_eq!(
        source
            .events()
            .read(EventReadOptions::default())
            .await
            .unwrap()
            .len(),
        4
    );
}

#[tokio::test]
async fn fork_inherits_mode_workspace_roots_and_title_contract() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let workspace_root = temp.path().join("workspace");
    let secondary = temp.path().join("secondary");
    let manager = fixed_manager(&data_root, None);

    let source = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("multi-root-source".to_owned()),
                mode: Some(Mode::Standard),
                title: Some("Source".to_owned()),
                workspace_root: Some(workspace_root.clone()),
                roots: Some(vec![workspace_root.clone(), secondary.clone()]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(source.meta().roots.as_ref().unwrap().len(), 2);

    let forked = manager.fork(&source, None).await.unwrap();
    assert_eq!(forked.copied, 0);
    assert_eq!(forked.session.meta().title, "Fork of Source");
    assert_eq!(forked.session.meta().mode, Mode::Standard);
    assert_eq!(
        forked.session.meta().project_root,
        source.meta().project_root
    );
    assert_eq!(
        forked.session.meta().workspace_root,
        source.meta().workspace_root
    );
    assert_eq!(forked.session.meta().roots, source.meta().roots);
    assert_eq!(
        forked.session.meta().forked_from.as_deref(),
        Some("multi-root-source")
    );

    let events = forked
        .session
        .events()
        .read(EventReadOptions::default())
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    match &events[0].event {
        Event::SessionCreated { payload } => {
            assert_eq!(payload.title, "Fork of Source");
            assert_eq!(payload.project_root, source.meta().project_root);
            assert_eq!(payload.workspace_root, source.meta().workspace_root);
            assert_eq!(payload.roots, source.meta().roots);
            assert_eq!(payload.mode, Mode::Standard);
            assert_eq!(payload.forked_from.as_deref(), Some("multi-root-source"));
        }
        other => panic!("expected session.created, got {other:?}"),
    }
    assert!(!manager.is_auto_titleable(&forked.session).await);

    let reopened = manager
        .open(forked.session.meta().id.as_str())
        .await
        .unwrap();
    assert_eq!(reopened.meta(), forked.session.meta());
    assert!(!manager.is_auto_titleable(&reopened).await);

    let listed = manager.list(Some(&project_root)).await;
    let listed_fork = listed
        .iter()
        .find(|meta| meta.id == forked.session.meta().id)
        .unwrap();
    assert_eq!(listed_fork.title, "Fork of Source");
    assert_eq!(listed_fork.workspace_root, source.meta().workspace_root);
    assert_eq!(listed_fork.roots, source.meta().roots);
    assert_eq!(
        listed_fork.forked_from.as_deref(),
        Some("multi-root-source")
    );
}

#[tokio::test]
async fn fork_propagates_source_stream_errors_without_creating_session() {
    let temp = tempdir().unwrap();
    let data_root = temp.path().join("data");
    let project_root = temp.path().join("project");
    let manager = fixed_manager(&data_root, None);

    let source = manager
        .create(
            &project_root,
            CreateSessionOptions {
                id: Some("source-session".to_owned()),
                title: Some("Source".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    source.append(user_input("one")).await.unwrap();
    source.append(user_input("two")).await.unwrap();
    source.events().close().await;

    let stream_path = source.directory().join(STREAM_FILENAME);
    let content = fs::read_to_string(&stream_path).unwrap();
    let lines = content.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    fs::write(
        &stream_path,
        format!("{}\nnot-json\n{}\n{}\n", lines[0], lines[1], lines[2]),
    )
    .unwrap();

    let reader = fixed_manager(&data_root, None);
    let stub = reader.open_for_mutation("source-session").await.unwrap();
    let error = reader.fork(&stub, None).await.unwrap_err();
    assert!(matches!(error, SessionManagerError::EventStore(_)));

    let listed = reader.list(Some(&project_root)).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "source-session");
    let project_directory = data_root
        .join("sessions")
        .join(project_dir_name(&project_root));
    assert_eq!(fs::read_dir(project_directory).unwrap().count(), 1);
}
