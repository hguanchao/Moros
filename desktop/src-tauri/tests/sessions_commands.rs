use std::sync::Arc;

use moros_core::session::{CreateSessionOptions, SessionManager};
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
