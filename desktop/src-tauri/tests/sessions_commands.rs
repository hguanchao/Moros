use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use moros_core::events::{Event, ImageMediaType, UserInputImage, UserInputPayload};
use moros_core::session::{AttachmentStore, CreateSessionOptions, NewEvent, SessionManager};
use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
use moros_desktop_lib::host::workspace::create_task_workspace;
use moros_desktop_lib::state::AppState;

fn invoke_command(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    tauri::test::get_ipc_response(
        webview,
        tauri::webview::InvokeRequest {
            cmd: cmd.to_owned(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(any(windows, target_os = "android")) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_owned(),
        },
    )
    .unwrap()
    .deserialize::<serde_json::Value>()
    .unwrap()
}

fn invoke_command_result(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    body: serde_json::Value,
) -> Result<serde_json::Value, serde_json::Value> {
    tauri::test::get_ipc_response(
        webview,
        tauri::webview::InvokeRequest {
            cmd: cmd.to_owned(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(any(windows, target_os = "android")) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_owned(),
        },
    )
    .map(|response| response.deserialize::<serde_json::Value>().unwrap())
}

async fn append_image_input(
    manager: &SessionManager,
    project_root: &Path,
    session_id: &str,
    attachment_id: &str,
    bytes: &[u8],
) {
    let session = manager
        .create(
            project_root,
            CreateSessionOptions {
                id: Some(session_id.to_owned()),
                title: Some("With Image".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    AttachmentStore::new()
        .put(session.directory(), attachment_id, bytes)
        .await
        .unwrap();
    session
        .append(NewEvent::new(Event::UserInput {
            payload: UserInputPayload {
                text: "look".to_owned(),
                images: Some(vec![UserInputImage {
                    attachment_id: attachment_id.to_owned(),
                    media_type: ImageMediaType::Png,
                    width: 10,
                    height: 20,
                    bytes: bytes.len() as u32,
                    source_url: None,
                }]),
                replaces_input_seq: None,
            },
        }))
        .await
        .unwrap();
}

#[test]
fn attachment_read_command_returns_data_url_and_enforces_scope_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents.clone(),
        home_dir: home.clone(),
    }))
    .unwrap();
    let task_root = Path::new(host.task_root()).to_path_buf();
    let manager = SessionManager::new(home.join(".moros"));
    let bytes = [0x89, b'P', b'N', b'G'];
    tauri::async_runtime::block_on(append_image_input(
        &manager,
        &task_root,
        "attach-cmd-1",
        "img_1",
        &bytes,
    ));
    let other_project = temp.path().join("other");
    std::fs::create_dir_all(&other_project).unwrap();
    tauri::async_runtime::block_on(append_image_input(
        &manager,
        &other_project,
        "other-cmd-1",
        "img_2",
        &bytes,
    ));
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let response = invoke_command_result(
        &webview,
        "attachment_read",
        serde_json::json!({ "sessionId": "attach-cmd-1", "attachmentId": "img_1" }),
    )
    .unwrap();
    let expected_data_url = format!("data:image/png;base64,{}", STANDARD.encode(bytes));
    assert_eq!(
        response,
        serde_json::json!({
            "attachmentId": "img_1",
            "mediaType": "image/png",
            "width": 10,
            "height": 20,
            "dataUrl": expected_data_url,
        })
    );

    let invalid = invoke_command_result(
        &webview,
        "attachment_read",
        serde_json::json!({ "sessionId": "attach-cmd-1", "attachmentId": "../img_1" }),
    )
    .unwrap_err();
    assert_eq!(invalid["code"], "invalid-request");
    assert_eq!(invalid["message"], "Invalid attachment ID");

    let empty_session = invoke_command_result(
        &webview,
        "attachment_read",
        serde_json::json!({ "sessionId": "", "attachmentId": "img_1" }),
    )
    .unwrap_err();
    assert_eq!(empty_session["code"], "invalid-request");
    assert_eq!(empty_session["message"], "Session ID must not be empty");

    let denied = invoke_command_result(
        &webview,
        "attachment_read",
        serde_json::json!({ "sessionId": "other-cmd-1", "attachmentId": "img_2" }),
    )
    .unwrap_err();
    assert!(denied.get("code").is_none());
    assert_eq!(
        denied["message"],
        "Session other-cmd-1 belongs to another project"
    );
}

#[test]
fn sessions_events_command_returns_folded_page_and_validates_arguments_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    }))
    .unwrap();
    let task_root = Path::new(host.task_root()).to_path_buf();
    let other_project = temp.path().join("other");
    std::fs::create_dir_all(&other_project).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    tauri::async_runtime::block_on(async {
        let session = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    id: Some("events-cmd-1".to_owned()),
                    title: Some("Events".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        for (text, replaces_input_seq) in [("first", None), ("revised", Some(2)), ("third", None)] {
            session
                .append(NewEvent::new(Event::UserInput {
                    payload: UserInputPayload {
                        text: text.to_owned(),
                        images: None,
                        replaces_input_seq,
                    },
                }))
                .await
                .unwrap();
        }
        manager
            .create(
                &other_project,
                CreateSessionOptions {
                    id: Some("other-events-cmd-1".to_owned()),
                    title: Some("Other".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let page = invoke_command_result(
        &webview,
        "sessions_events",
        serde_json::json!({ "id": "events-cmd-1", "beforeSeq": 4, "limit": 2 }),
    )
    .unwrap();
    assert_eq!(page["revisionSeq"], 3);
    assert_eq!(page["lastSeq"], 4);
    let seqs: Vec<u64> = page["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [1, 3]);
    assert_eq!(page["events"][1]["type"], "user.input");
    assert_eq!(page["events"][1]["payload"]["text"], "revised");
    assert!(page.get("revisionSeq").is_some());
    assert!(page.get("revision_seq").is_none());

    let default_page = invoke_command_result(
        &webview,
        "sessions_events",
        serde_json::json!({ "id": "events-cmd" }),
    )
    .unwrap();
    let all_seqs: Vec<u64> = default_page["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(all_seqs, [1, 3, 4]);
    assert_eq!(default_page["revisionSeq"], 3);
    assert_eq!(default_page["lastSeq"], 4);

    for (body, expected) in [
        (
            serde_json::json!({ "id": "", "beforeSeq": 4, "limit": 2 }),
            "Session ID must not be empty",
        ),
        (
            serde_json::json!({ "id": "events-cmd-1", "beforeSeq": 0 }),
            "beforeSeq must be a positive integer",
        ),
        (
            serde_json::json!({ "id": "events-cmd-1", "limit": 501 }),
            "limit must be between 1 and 500",
        ),
    ] {
        let invalid = invoke_command_result(&webview, "sessions_events", body).unwrap_err();
        assert_eq!(invalid["code"], "invalid-request");
        assert_eq!(invalid["message"], expected);
    }

    let denied = invoke_command_result(
        &webview,
        "sessions_events",
        serde_json::json!({ "id": "other-events-cmd-1" }),
    )
    .unwrap_err();
    assert!(denied.get("code").is_none());
    assert_eq!(
        denied["message"],
        "Session other-events-cmd-1 belongs to another project"
    );
}

#[test]
fn sessions_change_stats_command_returns_stats_and_validates_through_ipc() {
    use moros_core::events::{FileChangeOp, FileChangedPayload};
    use moros_core::session::FileSnapshotStore;

    fn file_changed(path: &str, before: Option<String>, after: Option<String>) -> Event {
        Event::FileChanged {
            payload: FileChangedPayload {
                path: path.to_owned(),
                op: FileChangeOp::Modify,
                before,
                after,
                snapshot_id: format!("snap-{path}"),
            },
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    }))
    .unwrap();
    let task_root = Path::new(host.task_root()).to_path_buf();
    let other_project = temp.path().join("other");
    std::fs::create_dir_all(&other_project).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    tauri::async_runtime::block_on(async {
        let store = FileSnapshotStore::new(home.join(".moros").join("snapshots"));
        let a0 = store.put(b"x\n").await.unwrap();
        let a1 = store.put(b"x\ny\n").await.unwrap();
        let same = store.put(b"same\n").await.unwrap();
        let changed = store.put(b"changed\n").await.unwrap();
        let old_file = store.put(b"p\nq\n").await.unwrap();
        let new_file = store.put(b"line1\nline2\n").await.unwrap();
        let good = store.put(b"ok\n").await.unwrap();
        let missing = "0".repeat(64);

        let session = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    id: Some("change-stats-cmd-1".to_owned()),
                    title: Some("Change Stats".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        for event in [
            file_changed("a.txt", Some(a0), Some(a1)),
            file_changed("revert.txt", Some(same.clone()), Some(changed.clone())),
            file_changed("revert.txt", Some(changed), Some(same)),
            file_changed("old.txt", Some(old_file), None),
            file_changed("broken.txt", Some(missing), Some(good)),
            file_changed("new.txt", None, Some(new_file)),
        ] {
            session.append(NewEvent::new(event)).await.unwrap();
        }
        manager
            .create(
                &other_project,
                CreateSessionOptions {
                    id: Some("other-change-stats-cmd-1".to_owned()),
                    title: Some("Other Change Stats".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let stats = invoke_command_result(
        &webview,
        "sessions_change_stats",
        serde_json::json!({ "id": "change-stats-cmd-1" }),
    )
    .unwrap();
    assert_eq!(
        stats,
        serde_json::json!({ "files": 3, "added": 3, "removed": 2 })
    );
    assert_eq!(stats.as_object().unwrap().len(), 3);

    let too_long = "a".repeat(201);
    for (id, expected) in [
        ("", "Session ID must not be empty"),
        (
            too_long.as_str(),
            "Session ID must be at most 200 characters",
        ),
    ] {
        let invalid = invoke_command_result(
            &webview,
            "sessions_change_stats",
            serde_json::json!({ "id": id }),
        )
        .unwrap_err();
        assert_eq!(invalid["code"], "invalid-request");
        assert_eq!(invalid["message"], expected);
    }

    let denied = invoke_command_result(
        &webview,
        "sessions_change_stats",
        serde_json::json!({ "id": "other-change-stats-cmd-1" }),
    )
    .unwrap_err();
    assert!(denied.get("code").is_none());
    assert_eq!(
        denied["message"],
        "Session other-change-stats-cmd-1 belongs to another project"
    );
}

#[test]
fn sessions_changes_command_returns_summaries_and_validates_through_ipc() {
    use moros_core::events::FileChangeOp;

    fn file_changed(path: &str, op: FileChangeOp) -> Event {
        Event::FileChanged {
            payload: moros_core::events::FileChangedPayload {
                path: path.to_owned(),
                op,
                before: None,
                after: None,
                snapshot_id: format!("snap-{path}"),
            },
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    }))
    .unwrap();
    let task_root = Path::new(host.task_root()).to_path_buf();
    let other_project = temp.path().join("other");
    std::fs::create_dir_all(&other_project).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    tauri::async_runtime::block_on(async {
        let session = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    id: Some("changes-cmd-1".to_owned()),
                    title: Some("Changes".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        for (path, op) in [
            ("src/a.ts", FileChangeOp::Create),
            ("src/b.ts", FileChangeOp::Modify),
            ("src/a.ts", FileChangeOp::Delete),
        ] {
            session
                .append(NewEvent::new(file_changed(path, op)))
                .await
                .unwrap();
        }
        let other = manager
            .create(
                &other_project,
                CreateSessionOptions {
                    id: Some("other-changes-cmd-1".to_owned()),
                    title: Some("Other Changes".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        other
            .append(NewEvent::new(file_changed(
                "src/x.ts",
                FileChangeOp::Modify,
            )))
            .await
            .unwrap();
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let changes = invoke_command_result(
        &webview,
        "sessions_changes",
        serde_json::json!({ "id": "changes-cmd-1" }),
    )
    .unwrap();
    let changes = changes.as_array().unwrap();
    assert_eq!(changes.len(), 3);
    let seqs: Vec<u64> = changes
        .iter()
        .map(|change| change["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [2, 3, 4]);
    let ops: Vec<&str> = changes
        .iter()
        .map(|change| change["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["create", "modify", "delete"]);
    assert_eq!(changes[0]["path"], "src/a.ts");
    assert_eq!(changes[1]["path"], "src/b.ts");
    assert_eq!(changes[2]["path"], "src/a.ts");
    for change in changes {
        let object = change.as_object().unwrap();
        assert_eq!(object.len(), 4);
        assert!(change["ts"].as_str().is_some_and(|ts| !ts.is_empty()));
        assert!(change.get("before").is_none());
        assert!(change.get("after").is_none());
        assert!(change.get("snapshotId").is_none());
    }

    let missing =
        invoke_command_result(&webview, "sessions_changes", serde_json::json!({})).unwrap_err();
    assert!(missing.get("code").is_none());
    assert_eq!(missing["message"], "No session is active");

    let invalid = invoke_command_result(
        &webview,
        "sessions_changes",
        serde_json::json!({ "id": "" }),
    )
    .unwrap_err();
    assert_eq!(invalid["code"], "invalid-request");
    assert_eq!(invalid["message"], "Session ID must not be empty");

    let denied = invoke_command_result(
        &webview,
        "sessions_changes",
        serde_json::json!({ "id": "other-changes-cmd-1" }),
    )
    .unwrap_err();
    assert!(denied.get("code").is_none());
    assert_eq!(
        denied["message"],
        "Session other-changes-cmd-1 belongs to another project"
    );
}

#[test]
fn sessions_replay_command_returns_raw_events_and_validates_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    }))
    .unwrap();
    let task_root = Path::new(host.task_root()).to_path_buf();
    let other_project = temp.path().join("other");
    std::fs::create_dir_all(&other_project).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    tauri::async_runtime::block_on(async {
        let session = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    id: Some("replay-cmd-1".to_owned()),
                    title: Some("Replay".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        for (text, replaces_input_seq) in [("first", None), ("revised", Some(2))] {
            session
                .append(NewEvent::new(Event::UserInput {
                    payload: UserInputPayload {
                        text: text.to_owned(),
                        images: None,
                        replaces_input_seq,
                    },
                }))
                .await
                .unwrap();
        }
        manager
            .create(
                &other_project,
                CreateSessionOptions {
                    id: Some("other-replay-cmd-1".to_owned()),
                    title: Some("Other Replay".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let events = invoke_command_result(
        &webview,
        "sessions_replay",
        serde_json::json!({ "id": "replay-cmd-1" }),
    )
    .unwrap();
    let events = events.as_array().unwrap();
    let seqs: Vec<u64> = events
        .iter()
        .map(|event| event["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [1, 2, 3]);
    let inputs: Vec<&str> = events
        .iter()
        .filter(|event| event["type"] == "user.input")
        .map(|event| event["payload"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(inputs, ["first", "revised"]);

    let folded = invoke_command_result(
        &webview,
        "sessions_events",
        serde_json::json!({ "id": "replay-cmd-1" }),
    )
    .unwrap();
    let folded_inputs: Vec<&str> = folded["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["type"] == "user.input")
        .map(|event| event["payload"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(folded_inputs, ["revised"]);

    for (body, expected) in [
        (
            serde_json::json!({ "id": "" }),
            "Session ID must not be empty",
        ),
        (
            serde_json::json!({ "id": "a".repeat(201) }),
            "Session ID must be at most 200 characters",
        ),
    ] {
        let invalid = invoke_command_result(&webview, "sessions_replay", body).unwrap_err();
        assert_eq!(invalid["code"], "invalid-request");
        assert_eq!(invalid["message"], expected);
    }

    let denied = invoke_command_result(
        &webview,
        "sessions_replay",
        serde_json::json!({ "id": "other-replay-cmd-1" }),
    )
    .unwrap_err();
    assert!(denied.get("code").is_none());
    assert_eq!(
        denied["message"],
        "Session other-replay-cmd-1 belongs to another project"
    );
}

#[test]
fn message_feedback_command_persists_feedback_and_validates_through_ipc() {
    use moros_core::events::{LlmResponsePayload, Usage};

    fn response_event() -> Event {
        Event::LlmResponse {
            payload: LlmResponsePayload {
                text: "answer".to_owned(),
                reasoning: None,
                tool_calls: Vec::new(),
                consumed_task_ids: None,
                usage: Usage::default(),
                stop_reason: "stop".to_owned(),
            },
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    }))
    .unwrap();
    let task_root = Path::new(host.task_root()).to_path_buf();
    let other_project = temp.path().join("other");
    std::fs::create_dir_all(&other_project).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    let (input_seq, response_seq, other_response_seq) = tauri::async_runtime::block_on(async {
        let session = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    id: Some("feedback-cmd-1".to_owned()),
                    title: Some("Feedback".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let input_seq = session
            .append(NewEvent::new(Event::UserInput {
                payload: UserInputPayload {
                    text: "question".to_owned(),
                    images: None,
                    replaces_input_seq: None,
                },
            }))
            .await
            .unwrap()
            .seq;
        let response_seq = session
            .append(NewEvent::new(response_event()))
            .await
            .unwrap()
            .seq;
        let other = manager
            .create(
                &other_project,
                CreateSessionOptions {
                    id: Some("other-feedback-cmd-1".to_owned()),
                    title: Some("Other Feedback".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let other_response_seq = other
            .append(NewEvent::new(response_event()))
            .await
            .unwrap()
            .seq;
        (input_seq, response_seq, other_response_seq)
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    for rating in ["up", "down", "none"] {
        let response = invoke_command_result(
            &webview,
            "message_feedback",
            serde_json::json!({
                "sessionId": "feedback-cmd-1",
                "targetSeq": response_seq,
                "rating": rating,
            }),
        )
        .unwrap();
        assert_eq!(response, serde_json::Value::Null);
    }
    let page = invoke_command_result(
        &webview,
        "sessions_events",
        serde_json::json!({ "id": "feedback-cmd-1" }),
    )
    .unwrap();
    let events = page["events"].as_array().unwrap();
    let feedbacks: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["type"] == "message.feedback")
        .collect();
    assert_eq!(feedbacks.len(), 3);
    for (event, rating) in feedbacks.iter().zip(["up", "down", "none"]) {
        assert_eq!(event["payload"]["targetSeq"], response_seq);
        assert_eq!(event["payload"]["rating"], rating);
        assert!(event["payload"].get("target_seq").is_none());
    }

    for (body, expected) in [
        (
            serde_json::json!({
                "sessionId": "",
                "targetSeq": response_seq,
                "rating": "up",
            }),
            "Session ID must not be empty",
        ),
        (
            serde_json::json!({
                "sessionId": "feedback-cmd-1",
                "targetSeq": 0,
                "rating": "up",
            }),
            "targetSeq must be a positive integer",
        ),
        (
            serde_json::json!({
                "sessionId": "feedback-cmd-1",
                "targetSeq": response_seq,
                "rating": "love",
            }),
            "rating must be one of up, down, none",
        ),
    ] {
        let invalid = invoke_command_result(&webview, "message_feedback", body).unwrap_err();
        assert_eq!(invalid["code"], "invalid-request");
        assert_eq!(invalid["message"], expected);
    }

    let non_response = invoke_command_result(
        &webview,
        "message_feedback",
        serde_json::json!({
            "sessionId": "feedback-cmd-1",
            "targetSeq": input_seq,
            "rating": "up",
        }),
    )
    .unwrap_err();
    assert!(non_response.get("code").is_none());
    assert_eq!(
        non_response["message"],
        format!("Feedback target is not a response: {input_seq}")
    );

    let denied = invoke_command_result(
        &webview,
        "message_feedback",
        serde_json::json!({
            "sessionId": "other-feedback-cmd-1",
            "targetSeq": other_response_seq,
            "rating": "up",
        }),
    )
    .unwrap_err();
    assert!(denied.get("code").is_none());
    assert_eq!(
        denied["message"],
        "Session other-feedback-cmd-1 belongs to another project"
    );
}

#[test]
fn sessions_list_command_returns_session_page_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let task_root = tauri::async_runtime::block_on(create_task_workspace(&documents)).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    for (id, title) in [("first-1", "First"), ("second-1", "Second")] {
        tauri::async_runtime::block_on(manager.create(
            &task_root,
            CreateSessionOptions {
                id: Some(id.to_owned()),
                title: Some(title.to_owned()),
                ..Default::default()
            },
        ))
        .unwrap();
    }
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    }))
    .unwrap();
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let first_page = invoke_command(
        &webview,
        "sessions_list",
        serde_json::json!({
            "query": { "target": { "kind": "tasks" }, "limit": 1 }
        }),
    );
    assert_eq!(first_page["items"].as_array().unwrap().len(), 1);
    assert_eq!(first_page["nextCursor"], 1);
    let item = &first_page["items"][0];
    assert!(item["id"].is_string());
    assert!(item["title"].is_string());
    assert_eq!(item["projectRoot"], task_root.as_str());
    assert!(item["createdAt"].is_string());
    assert!(item["updatedAt"].is_string());
    assert!(matches!(
        item["mode"].as_str(),
        Some("standard" | "creator")
    ));
    assert_eq!(item["archived"], false);
    assert!(item.get("workspaceRoot").is_none());
    assert!(item.get("roots").is_none());
    assert!(item.get("forkedFrom").is_none());

    let searched = invoke_command(
        &webview,
        "sessions_list",
        serde_json::json!({
            "query": { "query": "second" }
        }),
    );
    assert_eq!(searched["items"].as_array().unwrap().len(), 1);
    assert_eq!(searched["items"][0]["id"], "second-1");
    assert_eq!(searched["items"][0]["title"], "Second");
    assert!(searched.get("nextCursor").is_none());
}

#[test]
fn archived_sessions_list_command_returns_archived_page_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let task_root = tauri::async_runtime::block_on(create_task_workspace(&documents)).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    let mut archived = tauri::async_runtime::block_on(manager.create(
        &task_root,
        CreateSessionOptions {
            id: Some("archived-1".to_owned()),
            title: Some("Archived Task".to_owned()),
            ..Default::default()
        },
    ))
    .unwrap();
    tauri::async_runtime::block_on(manager.archive(&mut archived, true)).unwrap();
    tauri::async_runtime::block_on(manager.create(
        &task_root,
        CreateSessionOptions {
            id: Some("active-1".to_owned()),
            title: Some("Active Task".to_owned()),
            ..Default::default()
        },
    ))
    .unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    }))
    .unwrap();
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let page = invoke_command(
        &webview,
        "archived_sessions_list",
        serde_json::json!({
            "query": { "query": "archived", "projectRoot": task_root, "limit": 50 }
        }),
    );
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], "archived-1");
    assert_eq!(page["items"][0]["title"], "Archived Task");
    assert_eq!(page["items"][0]["archived"], true);
    assert_eq!(page["items"][0]["projectRoot"], task_root.as_str());
    assert!(matches!(
        page["items"][0]["mode"].as_str(),
        Some("standard" | "creator")
    ));
    assert_eq!(page["projects"], serde_json::json!([task_root]));
    assert!(page.get("nextCursor").is_none());
}

#[test]
fn archived_session_restore_command_restores_session_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let task_root = tauri::async_runtime::block_on(create_task_workspace(&documents)).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    let mut archived = tauri::async_runtime::block_on(manager.create(
        &task_root,
        CreateSessionOptions {
            id: Some("restore-1".to_owned()),
            title: Some("Restorable".to_owned()),
            ..Default::default()
        },
    ))
    .unwrap();
    tauri::async_runtime::block_on(manager.archive(&mut archived, true)).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    }))
    .unwrap();
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let response = invoke_command(
        &webview,
        "archived_session_restore",
        serde_json::json!({ "id": "restore-1" }),
    );
    assert!(response.is_null());

    let archived_page = invoke_command(
        &webview,
        "archived_sessions_list",
        serde_json::json!({ "query": {} }),
    );
    assert_eq!(archived_page["items"], serde_json::json!([]));
    assert_eq!(archived_page["projects"], serde_json::json!([]));

    let sessions = invoke_command(
        &webview,
        "sessions_list",
        serde_json::json!({ "query": {} }),
    );
    assert_eq!(sessions["items"].as_array().unwrap().len(), 1);
    assert_eq!(sessions["items"][0]["id"], "restore-1");
    assert_eq!(sessions["items"][0]["archived"], false);
}

#[test]
fn archived_session_delete_command_deletes_session_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        user_data.join("desktop-state.json"),
        r#"{ "pinnedSessionIds": ["delete-1", "keep-1"] }"#,
    )
    .unwrap();
    let task_root = tauri::async_runtime::block_on(create_task_workspace(&documents)).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    let mut archived = tauri::async_runtime::block_on(manager.create(
        &task_root,
        CreateSessionOptions {
            id: Some("delete-1".to_owned()),
            title: Some("Deletable".to_owned()),
            ..Default::default()
        },
    ))
    .unwrap();
    tauri::async_runtime::block_on(manager.archive(&mut archived, true)).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data.clone(),
        documents_dir: documents,
        home_dir: home,
    }))
    .unwrap();
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let response = invoke_command(
        &webview,
        "archived_session_delete",
        serde_json::json!({ "id": "delete-1" }),
    );
    assert!(response.is_null());

    let archived_page = invoke_command(
        &webview,
        "archived_sessions_list",
        serde_json::json!({ "query": {} }),
    );
    assert_eq!(archived_page["items"], serde_json::json!([]));
    assert_eq!(archived_page["projects"], serde_json::json!([]));

    let stored: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["keep-1"]));
}

#[test]
fn session_pin_command_persists_pins_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let task_root = tauri::async_runtime::block_on(create_task_workspace(&documents)).unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    tauri::async_runtime::block_on(manager.create(
        &task_root,
        CreateSessionOptions {
            id: Some("pin-cmd-1".to_owned()),
            title: Some("Pinnable".to_owned()),
            ..Default::default()
        },
    ))
    .unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data.clone(),
        documents_dir: documents,
        home_dir: home,
    }))
    .unwrap();
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let pinned = invoke_command(
        &webview,
        "session_pin",
        serde_json::json!({ "id": "pin-cmd-1", "pinned": true }),
    );
    assert_eq!(pinned, serde_json::json!(["pin-cmd-1"]));
    let stored: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["pin-cmd-1"]));

    let unpinned = invoke_command(
        &webview,
        "session_pin",
        serde_json::json!({ "id": "pin-cmd-1", "pinned": false }),
    );
    assert_eq!(unpinned, serde_json::json!([]));
    let stored: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["pinnedSessionIds"], serde_json::json!([]));
}
