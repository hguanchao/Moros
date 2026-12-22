use std::sync::Arc;

use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
use moros_desktop_lib::state::AppState;

#[test]
fn app_state_command_returns_initial_snapshot_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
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

    let response = tauri::test::get_ipc_response(
        &webview,
        tauri::webview::InvokeRequest {
            cmd: "app_state".to_owned(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(any(windows, target_os = "android")) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(serde_json::json!({})),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_owned(),
        },
    )
    .unwrap()
    .deserialize::<serde_json::Value>()
    .unwrap();

    assert_eq!(response["version"], env!("CARGO_PKG_VERSION"));
    assert!(response["taskRoot"].as_str().unwrap().ends_with("Moros"));
    assert_eq!(response["sidebarWidth"], 280);
    assert_eq!(response["panelWidth"], 320);
    assert_eq!(response["recentProjects"], serde_json::json!([]));
    assert_eq!(response["pinnedSessionIds"], serde_json::json!([]));
    assert_eq!(
        response["project"]["target"],
        serde_json::json!({ "kind": "tasks" })
    );
    assert_eq!(response["project"]["name"], "Moros");
    assert_eq!(response["project"]["root"], response["taskRoot"]);
    assert_eq!(
        response["project"]["trust"],
        serde_json::json!({
            "required": false,
            "decision": true,
            "files": [],
            "skillDirectories": []
        })
    );
    assert_eq!(
        response["project"]["models"],
        serde_json::json!({ "providers": [] })
    );
    assert_eq!(response["project"]["skills"], serde_json::json!([]));
    assert_eq!(response["project"]["mcp"], serde_json::json!([]));
    assert_eq!(response["project"]["warnings"], serde_json::json!([]));
}
