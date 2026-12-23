use std::sync::Arc;

use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
use moros_desktop_lib::host::workspace::create_task_workspace;
use moros_desktop_lib::state::AppState;

const PROVIDERS: &str = r#"{
  "providers": {
    "fake": {
      "api": "chat-completions",
      "baseUrl": "https://fake.test/v1",
      "apiKey": "secret-key",
      "models": [
        { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"], "contextWindow": 8000 },
        {
          "id": "fake-model-2",
          "name": "Fake Two",
          "maxTokens": 2000,
          "reasoning": true,
          "reasoningEfforts": ["minimal", "high"],
          "input": ["text", "image"],
          "capabilities": ["structured-output"],
          "contextWindow": 16000
        }
      ]
    }
  }
}"#;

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

#[test]
fn workspace_defaults_command_returns_effective_config_and_validates_targets() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    std::fs::create_dir_all(project.join(".moros")).unwrap();
    std::fs::write(
        project.join(".moros/project.toml"),
        "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"auto\"\nreasoning_effort = \"high\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(home.join(".moros/providers.json"), PROVIDERS).unwrap();
    let trusted_key = serde_json::to_string(
        &moros_core::session::normalize_project_root(&project).to_string_lossy(),
    )
    .unwrap();
    std::fs::write(
        home.join(".moros/config.toml"),
        format!(
            "provider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\n\n[trusts]\n{trusted_key} = true\n"
        ),
    )
    .unwrap();
    let task_root = tauri::async_runtime::block_on(create_task_workspace(&documents)).unwrap();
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

    let trusted = invoke_command_result(
        &webview,
        "workspace_defaults",
        serde_json::json!({
            "target": { "kind": "project", "root": project.to_string_lossy() }
        }),
    )
    .unwrap();
    assert_eq!(
        trusted,
        serde_json::json!({
            "provider": "fake",
            "model": "fake-model-2",
            "reasoningEffort": "high",
            "approval": "auto"
        })
    );

    let tasks = invoke_command_result(
        &webview,
        "workspace_defaults",
        serde_json::json!({ "target": { "kind": "tasks" } }),
    )
    .unwrap();
    assert_eq!(
        tasks,
        serde_json::json!({
            "provider": "fake",
            "model": "fake-model",
            "reasoningEffort": "off",
            "approval": "yolo"
        })
    );

    let missing = invoke_command_result(
        &webview,
        "workspace_defaults",
        serde_json::json!({
            "target": { "kind": "project", "root": temp.path().join("missing").to_string_lossy() }
        }),
    )
    .unwrap_err();
    assert_eq!(missing["code"], "invalid-project");
    assert_eq!(missing["message"], "The project folder is not accessible");

    let task_as_project = invoke_command_result(
        &webview,
        "workspace_defaults",
        serde_json::json!({
            "target": { "kind": "project", "root": task_root }
        }),
    )
    .unwrap_err();
    assert_eq!(task_as_project["code"], "invalid-project");
    assert_eq!(
        task_as_project["message"],
        "The tasks workspace cannot be selected as a project"
    );
}
