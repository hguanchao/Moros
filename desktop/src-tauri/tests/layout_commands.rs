use std::sync::Arc;

use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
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
fn sidebar_set_width_command_clamps_and_persists_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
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

    let state_path = user_data.join("desktop-state.json");
    let response = invoke_command(
        &webview,
        "sidebar_set_width",
        serde_json::json!({ "width": 360 }),
    );
    assert_eq!(response, serde_json::json!(360));
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["sidebarWidth"], 360);

    let response = invoke_command(
        &webview,
        "sidebar_set_width",
        serde_json::json!({ "width": 9999 }),
    );
    assert_eq!(response, serde_json::json!(480));
    let response = invoke_command(
        &webview,
        "sidebar_set_width",
        serde_json::json!({ "width": -5 }),
    );
    assert_eq!(response, serde_json::json!(200));
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["sidebarWidth"], 200);
}

#[test]
fn panel_set_width_command_clamps_and_persists_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        user_data.join("desktop-state.json"),
        r#"{ "sidebarWidth": 300 }"#,
    )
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

    let state_path = user_data.join("desktop-state.json");
    let response = invoke_command(
        &webview,
        "panel_set_width",
        serde_json::json!({ "width": 420 }),
    );
    assert_eq!(response, serde_json::json!(420));
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["panelWidth"], 420);
    assert_eq!(stored["sidebarWidth"], 300);

    let response = invoke_command(
        &webview,
        "panel_set_width",
        serde_json::json!({ "width": 9999 }),
    );
    assert_eq!(response, serde_json::json!(560));
    let response = invoke_command(
        &webview,
        "panel_set_width",
        serde_json::json!({ "width": -5 }),
    );
    assert_eq!(response, serde_json::json!(260));
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["panelWidth"], 260);
    assert_eq!(stored["sidebarWidth"], 300);
}
