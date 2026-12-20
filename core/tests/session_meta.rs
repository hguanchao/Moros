use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use moros_core::events::{
    Event, EventRecord, Mode, ModeSwitchedPayload, SessionArchivedPayload, SessionCreatedPayload,
    SessionRenamedPayload, UserInputPayload,
};
use moros_core::session::{
    STATE_FILENAME, STREAM_FILENAME, SessionState, derive_session_meta, read_session_meta,
    read_session_state,
};
use serde_json::json;
use tempfile::tempdir;

const T1: &str = "2026-12-20T10:00:00.000Z";
const T2: &str = "2026-12-20T10:00:01.000Z";
const T3: &str = "2026-12-20T10:00:02.000Z";
const T4: &str = "2026-12-20T10:00:03.000Z";
const T5: &str = "2026-12-20T10:00:04.000Z";

fn record(seq: u64, ts: &str, event: Event) -> EventRecord {
    EventRecord {
        seq,
        ts: ts.to_owned(),
        corr: None,
        event,
    }
}

fn created_event(title: &str) -> Event {
    Event::SessionCreated {
        payload: SessionCreatedPayload {
            title: title.to_owned(),
            project_root: "/project".to_owned(),
            workspace_root: None,
            roots: None,
            mode: Mode::Creator,
            forked_from: None,
        },
    }
}

fn user_event(text: &str) -> Event {
    Event::UserInput {
        payload: UserInputPayload {
            text: text.to_owned(),
            images: None,
            replaces_input_seq: None,
        },
    }
}

fn write_stream(directory: &Path, records: &[EventRecord]) {
    fs::create_dir_all(directory).unwrap();
    let mut content = String::new();
    for record in records {
        content.push_str(&serde_json::to_string(record).unwrap());
        content.push('\n');
    }
    fs::write(directory.join(STREAM_FILENAME), content).unwrap();
}

async fn projected(
    directory: &Path,
    id: &str,
) -> (Option<moros_core::session::SessionMeta>, Vec<String>) {
    let warnings = Mutex::new(Vec::new());
    let meta = read_session_meta(directory, id, |message| {
        warnings.lock().unwrap().push(message.to_owned());
    })
    .await;
    (meta, warnings.into_inner().unwrap())
}

#[tokio::test]
async fn projection_and_full_stream_derivation_agree_with_state_sidecar() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    let records = vec![
        record(
            1,
            T1,
            Event::SessionCreated {
                payload: SessionCreatedPayload {
                    title: "New session".to_owned(),
                    project_root: "/project".to_owned(),
                    workspace_root: None,
                    roots: None,
                    mode: Mode::Standard,
                    forked_from: None,
                },
            },
        ),
        record(2, T2, user_event("Fix login bug\nsecond line")),
        record(
            3,
            T4,
            Event::SessionRenamed {
                payload: SessionRenamedPayload {
                    title: "Renamed".to_owned(),
                },
            },
        ),
        record(
            4,
            T5,
            Event::SessionArchived {
                payload: SessionArchivedPayload { archived: true },
            },
        ),
    ];
    write_stream(&directory, &records);
    // 正常写入路径中 rename/archive 会同步写列表投影；这里补上同一份覆盖值。
    fs::write(
        directory.join(STATE_FILENAME),
        r#"{"title":"Renamed","archived":true}"#,
    )
    .unwrap();

    let derived = derive_session_meta("session-1", &records).unwrap();
    let (projected_meta, warnings) = projected(&directory, "session-1").await;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(projected_meta.as_ref(), Some(&derived));
    let meta = projected_meta.unwrap();
    assert_eq!(meta.id, "session-1");
    assert_eq!(meta.title, "Renamed");
    assert_eq!(meta.project_root, "/project");
    assert_eq!(meta.created_at, T1);
    assert_eq!(meta.updated_at, T5);
    assert_eq!(meta.mode, Mode::Standard);
    assert!(meta.archived);
}

#[tokio::test]
async fn projection_without_state_reads_head_only_while_derive_folds_full_stream() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    let records = vec![
        record(1, T1, created_event("New session")),
        record(2, T2, user_event("Fix login bug\nsecond line")),
        record(
            3,
            T3,
            Event::ModeSwitched {
                payload: ModeSwitchedPayload {
                    from: Mode::Creator,
                    to: Mode::Standard,
                },
            },
        ),
        record(
            4,
            T4,
            Event::SessionRenamed {
                payload: SessionRenamedPayload {
                    title: "Renamed".to_owned(),
                },
            },
        ),
        record(
            5,
            T5,
            Event::SessionArchived {
                payload: SessionArchivedPayload { archived: true },
            },
        ),
    ];
    write_stream(&directory, &records);

    let derived = derive_session_meta("session-1", &records).unwrap();
    assert_eq!(derived.title, "Renamed");
    assert_eq!(derived.mode, Mode::Standard);
    assert!(derived.archived);

    let (projected_meta, warnings) = projected(&directory, "session-1").await;
    assert!(warnings.is_empty(), "{warnings:?}");
    let meta = projected_meta.unwrap();
    assert_eq!(meta.title, "Fix login bug");
    assert_eq!(meta.mode, Mode::Creator);
    assert!(!meta.archived);
    assert_eq!(meta.updated_at, T5);
}

#[tokio::test]
async fn state_sidecar_overrides_title_and_archived() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    let records = vec![
        record(1, T1, created_event("New session")),
        record(2, T2, user_event("Derived title")),
    ];
    write_stream(&directory, &records);
    let stream_before = fs::read(directory.join(STREAM_FILENAME)).unwrap();
    fs::write(
        directory.join(STATE_FILENAME),
        r#"{"title":"手工标题","archived":true}"#,
    )
    .unwrap();

    let (meta, warnings) = projected(&directory, "session-1").await;
    assert!(warnings.is_empty(), "{warnings:?}");
    let meta = meta.unwrap();
    assert_eq!(meta.title, "手工标题");
    assert!(meta.archived);
    assert_eq!(meta.updated_at, T2);
    assert_eq!(
        derive_session_meta("session-1", &records).unwrap().title,
        "Derived title"
    );
    assert!(!derive_session_meta("session-1", &records).unwrap().archived);
    assert_eq!(
        fs::read(directory.join(STREAM_FILENAME)).unwrap(),
        stream_before
    );
}

#[tokio::test]
async fn invalid_state_discards_whole_object_and_falls_back_to_stream() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    let records = vec![
        record(1, T1, created_event("New session")),
        record(2, T2, user_event("From stream")),
    ];
    write_stream(&directory, &records);

    for raw in [
        r#"{"title":"","archived":true}"#,
        r#"{"title":null,"archived":true}"#,
        r#"{"title":"kept","archived":"yes"}"#,
        r#"{"title":"kept","archived":null}"#,
        "[]",
        "not json",
    ] {
        fs::write(directory.join(STATE_FILENAME), raw).unwrap();
        let (meta, warnings) = projected(&directory, "session-1").await;
        assert!(warnings.is_empty(), "{raw}: {warnings:?}");
        let meta = meta.unwrap();
        assert_eq!(meta.title, "From stream", "{raw}");
        assert!(!meta.archived, "{raw}");
    }

    fs::write(
        directory.join(STATE_FILENAME),
        r#"{"title":"   ","archived":false,"ignored":123}"#,
    )
    .unwrap();
    let meta = read_session_meta(&directory, "session-1", |_| {})
        .await
        .unwrap();
    assert_eq!(meta.title, "   ");
    assert!(!meta.archived);

    fs::remove_file(directory.join(STATE_FILENAME)).unwrap();
    let meta = read_session_meta(&directory, "session-1", |_| {})
        .await
        .unwrap();
    assert_eq!(meta.title, "From stream");
}

#[tokio::test]
async fn read_session_state_returns_default_on_missing_or_invalid_files() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    assert_eq!(
        read_session_state(&directory).await,
        SessionState::default()
    );

    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join(STATE_FILENAME), b"\xff\xfe").unwrap();
    assert_eq!(
        read_session_state(&directory).await,
        SessionState::default()
    );

    fs::write(
        directory.join(STATE_FILENAME),
        r#"{"title":"T","archived":true,"extra":{"nested":1}}"#,
    )
    .unwrap();
    assert_eq!(
        read_session_state(&directory).await,
        SessionState {
            title: Some("T".to_owned()),
            archived: Some(true),
        }
    );

    fs::write(
        directory.join(STATE_FILENAME),
        r#"{"title":"","archived":true}"#,
    )
    .unwrap();
    assert_eq!(
        read_session_state(&directory).await,
        SessionState::default()
    );
}

#[tokio::test]
async fn missing_stream_is_silent_but_corrupt_first_events_warn() {
    let temp = tempdir().unwrap();

    let missing = temp.path().join("missing-session");
    let (meta, warnings) = projected(&missing, "missing-session").await;
    assert!(meta.is_none());
    assert!(warnings.is_empty(), "{warnings:?}");

    let not_created = temp.path().join("not-created");
    fs::create_dir_all(&not_created).unwrap();
    fs::write(
        not_created.join(STREAM_FILENAME),
        format!(
            "{}\n",
            serde_json::to_string(&record(1, T1, user_event("x"))).unwrap()
        ),
    )
    .unwrap();
    let (meta, warnings) = projected(&not_created, "not-created").await;
    assert!(meta.is_none());
    assert_eq!(
        warnings,
        vec![format!(
            "Skipped session directory {}: first event is user.input, not session.created",
            not_created.display()
        )]
    );

    let malformed = temp.path().join("malformed-session");
    fs::create_dir_all(&malformed).unwrap();
    fs::write(malformed.join(STREAM_FILENAME), "not json\n").unwrap();
    let (meta, warnings) = projected(&malformed, "malformed-session").await;
    assert!(meta.is_none());
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].starts_with(&format!(
            "Skipped session directory {}: ",
            malformed.display()
        )),
        "{warnings:?}"
    );

    let empty_file = temp.path().join("empty-session");
    fs::create_dir_all(&empty_file).unwrap();
    fs::write(empty_file.join(STREAM_FILENAME), "").unwrap();
    let (meta, warnings) = projected(&empty_file, "empty-session").await;
    assert!(meta.is_none());
    assert_eq!(warnings.len(), 1);
}

#[tokio::test]
async fn truncated_tail_falls_back_to_file_mtime() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    fs::create_dir_all(&directory).unwrap();
    let first_line = serde_json::to_string(&record(1, T1, created_event("New session"))).unwrap();
    let mut content = first_line;
    content.push('\n');
    content.push_str(&"x".repeat(9_000));
    let stream_path = directory.join(STREAM_FILENAME);
    fs::write(&stream_path, content).unwrap();
    let fixed = UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
    OpenOptions::new()
        .write(true)
        .open(&stream_path)
        .unwrap()
        .set_modified(fixed)
        .unwrap();

    let (meta, warnings) = projected(&directory, "session-1").await;
    assert!(warnings.is_empty(), "{warnings:?}");
    let meta = meta.unwrap();
    assert_eq!(meta.created_at, T1);
    assert_eq!(meta.updated_at, "2023-11-14T22:13:20.123Z");
    assert_eq!(meta.title, "Untitled session");
}

#[tokio::test]
async fn head_window_is_fault_tolerant_for_following_lines() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    fs::create_dir_all(&directory).unwrap();
    let first_line = serde_json::to_string(&record(1, T1, created_event("New session"))).unwrap();
    let content = format!(
        "{first_line}\n{{\"type\":\"user.input\",\"payload\":{{\"text\":\"Head title\"}}}}\n{{\"broken\":"
    );
    fs::write(directory.join(STREAM_FILENAME), content).unwrap();

    let (meta, warnings) = projected(&directory, "session-1").await;
    assert!(warnings.is_empty(), "{warnings:?}");
    let meta = meta.unwrap();
    assert_eq!(meta.title, "Head title");
    assert_eq!(meta.created_at, T1);
}

#[tokio::test]
async fn workspace_roots_and_fork_fields_round_trip() {
    let temp = tempdir().unwrap();
    let directory = temp.path().join("session-1");
    let records = vec![
        record(
            1,
            "2026-12-20T18:00:00.000+08:00",
            Event::SessionCreated {
                payload: SessionCreatedPayload {
                    title: "Explicit".to_owned(),
                    project_root: "/project".to_owned(),
                    workspace_root: Some("/workspace".to_owned()),
                    roots: Some(vec!["/workspace".to_owned(), "/extra".to_owned()]),
                    mode: Mode::Standard,
                    forked_from: Some("parent-1".to_owned()),
                },
            },
        ),
        record(
            2,
            "2026-12-20T18:00:01.250+08:00",
            Event::UserInput {
                payload: UserInputPayload {
                    text: "hello".to_owned(),
                    images: None,
                    replaces_input_seq: None,
                },
            },
        ),
    ];
    write_stream(&directory, &records);

    let (meta, warnings) = projected(&directory, "session-1").await;
    assert!(warnings.is_empty(), "{warnings:?}");
    let meta = meta.unwrap();
    assert_eq!(meta.title, "Explicit");
    assert_eq!(meta.workspace_root.as_deref(), Some("/workspace"));
    assert_eq!(
        meta.roots.as_deref(),
        Some(&["/workspace".to_owned(), "/extra".to_owned()][..])
    );
    assert_eq!(meta.forked_from.as_deref(), Some("parent-1"));
    assert_eq!(meta.created_at, "2026-12-20T18:00:00.000+08:00");
    assert_eq!(meta.updated_at, "2026-12-20T18:00:01.250+08:00");
    assert_eq!(
        serde_json::to_value(&meta).unwrap(),
        json!({
            "id": "session-1",
            "title": "Explicit",
            "projectRoot": "/project",
            "workspaceRoot": "/workspace",
            "roots": ["/workspace", "/extra"],
            "createdAt": "2026-12-20T18:00:00.000+08:00",
            "updatedAt": "2026-12-20T18:00:01.250+08:00",
            "mode": "standard",
            "archived": false,
            "forkedFrom": "parent-1"
        })
    );
}

#[tokio::test]
async fn invalid_metadata_warns_and_skips_directory() {
    let temp = tempdir().unwrap();

    let bad_id = temp.path().join("session-1");
    write_stream(&bad_id, &[record(1, T1, created_event("t"))]);
    let (meta, warnings) = projected(&bad_id, "bad id").await;
    assert!(meta.is_none());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("Invalid session id"), "{warnings:?}");

    let bad_fork = temp.path().join("session-1");
    let mut created = created_event("t");
    if let Event::SessionCreated { payload } = &mut created {
        payload.forked_from = Some("bad id".to_owned());
    }
    write_stream(&bad_fork, &[record(1, T1, created)]);
    let (meta, warnings) = projected(&bad_fork, "session-1").await;
    assert!(meta.is_none());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("forkedFrom"), "{warnings:?}");

    let bad_created_ts = temp.path().join("session-1");
    write_stream(
        &bad_created_ts,
        &[record(1, "not-a-time", created_event("t"))],
    );
    let (meta, warnings) = projected(&bad_created_ts, "session-1").await;
    assert!(meta.is_none());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("createdAt"), "{warnings:?}");

    let bad_updated_ts = temp.path().join("session-1");
    write_stream(
        &bad_updated_ts,
        &[
            record(1, T1, created_event("t")),
            record(2, "not-a-time", user_event("x")),
        ],
    );
    let (meta, warnings) = projected(&bad_updated_ts, "session-1").await;
    assert!(meta.is_none());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("updatedAt"), "{warnings:?}");
}
