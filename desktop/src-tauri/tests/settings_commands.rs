use std::sync::Arc;

use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
use moros_desktop_lib::state::AppState;

#[test]
fn settings_get_command_returns_redacted_snapshot_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
            "providers": {
                "literal": {
                    "api": "chat-completions",
                    "baseUrl": "https://a.example/v1",
                    "apiKey": "sk-very-secret",
                    "models": []
                }
            }
        }"#,
    )
    .unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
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
            cmd: "settings_get".to_owned(),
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

    assert_eq!(response["config"]["reasoningEffort"], "off");
    assert_eq!(response["config"]["approval"], "ask");
    assert_eq!(response["config"]["ui"]["theme"], "auto");
    assert_eq!(response["config"]["ui"]["fontSize"], 14);
    assert_eq!(response["config"]["mcpServers"], serde_json::json!([]));
    assert_eq!(response["skipped"], serde_json::json!([]));
    assert_eq!(
        response["configPath"],
        home.join(".moros")
            .join("config.toml")
            .to_string_lossy()
            .as_ref()
    );
    assert_eq!(
        response["providersPath"],
        home.join(".moros")
            .join("providers.json")
            .to_string_lossy()
            .as_ref()
    );
    assert_eq!(
        response["providers"],
        serde_json::json!([{
            "name": "literal",
            "api": "chat-completions",
            "baseUrl": "https://a.example/v1",
            "timeoutMs": 120000,
            "models": [],
            "apiKey": { "display": "***", "source": "literal" }
        }])
    );
}
