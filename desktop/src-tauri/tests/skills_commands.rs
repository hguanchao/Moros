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
fn skills_list_command_returns_sorted_summaries_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros/skills/user-beta")).unwrap();
    std::fs::create_dir_all(home.join(".agents/skills/agent-alpha")).unwrap();
    std::fs::write(
        home.join(".moros/skills/user-beta/SKILL.md"),
        "---\nname: user-beta\ndescription: Beta desc\n---\nBODY-SECRET\n",
    )
    .unwrap();
    std::fs::write(
        home.join(".agents/skills/agent-alpha/SKILL.md"),
        "---\nname: agent-alpha\ndescription: Alpha desc\n---\nalpha body\n",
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

    let response = invoke_command(&webview, "skills_list", serde_json::json!({}));

    assert_eq!(response.as_array().unwrap().len(), 2);
    assert_eq!(response[0]["name"], "agent-alpha");
    assert_eq!(response[0]["description"], "Alpha desc");
    assert_eq!(response[0]["scope"], "user");
    assert!(response[0]["path"].as_str().unwrap().ends_with("SKILL.md"));
    assert_eq!(response[1]["name"], "user-beta");
    assert_eq!(response[1]["description"], "Beta desc");
    assert!(!response.to_string().contains("BODY-SECRET"));
}
