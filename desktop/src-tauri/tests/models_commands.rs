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
fn models_list_command_returns_redacted_catalog_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
            "providers": {
                "fake": {
                    "api": "chat-completions",
                    "baseUrl": "https://provider.example/v1",
                    "apiKey": "sk-very-secret",
                    "models": [
                        {
                            "id": "fake-model",
                            "name": "Fake One",
                            "maxTokens": 1000,
                            "reasoning": true,
                            "input": ["text"],
                            "contextWindow": 8000
                        }
                    ]
                }
            }
        }"#,
    )
    .unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        "provider = \"fake\"\nmodel = \"fake-model\"\n",
    )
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

    let response = invoke_command(&webview, "models_list", serde_json::json!({}));

    assert_eq!(response["providers"][0]["name"], "fake");
    assert_eq!(response["providers"][0]["models"][0]["id"], "fake-model");
    assert_eq!(response["providers"][0]["models"][0]["name"], "Fake One");
    assert_eq!(response["providers"][0]["models"][0]["maxTokens"], 1000);
    assert_eq!(response["providers"][0]["models"][0]["contextWindow"], 8000);
    assert_eq!(response["selected"]["provider"], "fake");
    assert_eq!(response["selected"]["model"], "fake-model");
    let serialized = response.to_string();
    assert!(!serialized.contains("apiKey"));
    assert!(!serialized.contains("baseUrl"));
    assert!(!serialized.contains("sk-very-secret"));
    assert!(!serialized.contains("cost"));
}
