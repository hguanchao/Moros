use std::sync::Arc;

use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
use moros_desktop_lib::host::workspace::create_task_workspace;
use moros_desktop_lib::state::AppState;

fn invoke_result(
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

fn invoke(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    invoke_result(webview, cmd, body).unwrap()
}

fn setup() -> (
    tempfile::TempDir,
    tauri::App<tauri::test::MockRuntime>,
    tauri::WebviewWindow<tauri::test::MockRuntime>,
    std::path::PathBuf,
) {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    let project = temp.path().join("demo-project");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let task_root = tauri::async_runtime::block_on(create_task_workspace(&documents)).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    }))
    .unwrap();
    let observer = Arc::new(|_| {});
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(observer, host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let canonical = std::fs::canonicalize(&project).unwrap();
    let raw = canonical.to_string_lossy().into_owned();
    let root = raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_owned();
    let _ = task_root;
    (temp, app, webview, root.into())
}

#[test]
fn project_register_prepare_forget_git_and_system_commands_round_trip() {
    let (_temp, _app, webview, root) = setup();
    let root_text = root.to_string_lossy().into_owned();

    let selection = invoke(
        &webview,
        "register_project",
        serde_json::json!({ "root": root_text, "name": "Demo" }),
    );
    assert_eq!(selection["project"]["root"], root_text);
    assert_eq!(selection["project"]["name"], "Demo");
    assert_eq!(selection["recentProjects"].as_array().unwrap().len(), 1);

    let prepared = invoke(
        &webview,
        "prepare_workspace",
        serde_json::json!({ "target": { "kind": "project", "root": root_text } }),
    );
    assert_eq!(prepared["root"], root_text);
    assert_eq!(prepared["name"], "demo-project");

    let branches = invoke(
        &webview,
        "git_branches",
        serde_json::json!({ "root": root_text }),
    );
    assert_eq!(branches["branches"], serde_json::json!([]));
    let status = invoke(
        &webview,
        "git_workspace_status",
        serde_json::json!({ "root": root_text }),
    );
    assert_eq!(status["staged"], serde_json::json!([]));

    let forgotten = invoke(
        &webview,
        "forget_project",
        serde_json::json!({ "root": root_text }),
    );
    assert_eq!(forgotten, serde_json::json!([]));

    let invalid = invoke_result(
        &webview,
        "create_project_dialog",
        serde_json::json!({ "name": "../escape" }),
    );
    assert!(invalid.is_err());
}

#[test]
fn session_lifecycle_commands_create_activate_rename_fork_and_export() {
    let (_temp, _app, webview, root) = setup();
    let root_text = root.to_string_lossy().into_owned();
    invoke(
        &webview,
        "register_project",
        serde_json::json!({ "root": root_text }),
    );

    let created = invoke(
        &webview,
        "sessions_create",
        serde_json::json!({ "input": { "target": { "kind": "project", "root": root_text } } }),
    );
    let session_id = created["session"]["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(created["project"]["root"], root_text);

    invoke(
        &webview,
        "sessions_rename",
        serde_json::json!({ "id": session_id, "title": "Renamed" }),
    );
    let activated = invoke(
        &webview,
        "sessions_activate",
        serde_json::json!({ "id": session_id }),
    );
    assert_eq!(activated["session"]["meta"]["title"], "Renamed");
    assert_eq!(activated["session"]["running"], false);
    assert_eq!(activated["session"]["approval"], "ask");

    let forked = invoke(
        &webview,
        "sessions_activate",
        serde_json::json!({ "id": session_id }),
    );
    let _ = forked;
    let fork = invoke(
        &webview,
        "sessions_fork",
        serde_json::json!({ "id": session_id }),
    );
    assert!(fork["meta"]["id"].as_str().is_some());
    assert_eq!(fork["meta"]["forkedFrom"], session_id);

    let export_path = std::path::Path::new(&root_text).join("moros-export.md");
    let exported = invoke(
        &webview,
        "sessions_export",
        serde_json::json!({ "id": session_id, "path": export_path.to_string_lossy() }),
    );
    assert!(exported.is_object());
    assert!(export_path.is_file());

    let checkpoint = invoke(&webview, "sessions_checkpoint", serde_json::json!({}));
    assert!(checkpoint.is_null() || checkpoint.is_object());

    let live = invoke(
        &webview,
        "chat_live",
        serde_json::json!({ "sessionId": session_id }),
    );
    assert_eq!(live["live"]["running"], false);
    assert_eq!(live["queued"], serde_json::json!([]));

    let bad_send = invoke_result(
        &webview,
        "chat_send",
        serde_json::json!({ "input": { "sessionId": session_id, "text": "  " } }),
    );
    assert!(bad_send.is_err());
}

#[test]
fn skill_upsert_detail_remove_trust_and_diagnostics_commands() {
    let (_temp, _app, webview, root) = setup();
    let root_text = root.to_string_lossy().into_owned();
    invoke(
        &webview,
        "register_project",
        serde_json::json!({ "root": root_text }),
    );
    let prepared = invoke(
        &webview,
        "prepare_workspace",
        serde_json::json!({ "target": { "kind": "project", "root": root_text } }),
    );
    assert!(prepared["trust"]["required"].is_boolean());

    let trust_accept = invoke(
        &webview,
        "trust_accept",
        serde_json::json!({ "remember": false }),
    );
    assert!(trust_accept.get("decision").is_some());

    let created = invoke(
        &webview,
        "skill_upsert",
        serde_json::json!({
            "draft": { "name": "demo-skill", "description": "Demo", "body": "Do the thing." }
        }),
    );
    let path = created["path"].as_str().unwrap().to_owned();
    assert_eq!(created["name"], "demo-skill");

    let detail = invoke(
        &webview,
        "skill_detail",
        serde_json::json!({ "path": path }),
    );
    assert_eq!(detail["body"], "Do the thing.");
    invoke(
        &webview,
        "skill_remove",
        serde_json::json!({ "path": path }),
    );

    let doctor = invoke(&webview, "doctor", serde_json::json!({}));
    assert!(doctor.is_object());
    let audit = invoke(&webview, "audit_query", serde_json::json!({}));
    assert!(audit.is_array());

    let invalid_model = invoke_result(
        &webview,
        "settings_test_model",
        serde_json::json!({ "input": { "api": "chat-completions" } }),
    );
    assert!(invalid_model.is_err());
}
