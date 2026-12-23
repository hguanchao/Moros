use std::sync::Arc;

use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
use moros_desktop_lib::state::AppState;

fn invoke_command(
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
fn file_read_picked_command_reads_whitelisted_file_and_rejects_others_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let notes = temp.path().join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let display = notes.to_string_lossy().into_owned();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.prepare_picked_file(&notes).await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let unpicked = invoke_command(
        &webview,
        "file_read_picked",
        serde_json::json!({ "path": temp.path().join("unpicked.txt").to_string_lossy() }),
    )
    .unwrap_err();
    assert_eq!(
        unpicked["message"],
        "File was not picked in this session; pick it again to attach it"
    );
    assert!(unpicked.get("code").is_none());

    let response = invoke_command(
        &webview,
        "file_read_picked",
        serde_json::json!({ "path": display }),
    )
    .unwrap();
    assert_eq!(response["path"], display);
    assert_eq!(response["bytes"], 5);
    assert_eq!(response["text"], "hello");
    assert_eq!(response["binary"], false);
    assert_eq!(response["truncated"], false);
    assert!(response["mtimeMs"].is_number());

    let invalid = invoke_command(
        &webview,
        "file_read_picked",
        serde_json::json!({ "path": "" }),
    )
    .unwrap_err();
    assert_eq!(invalid["code"], "invalid-request");
    assert_eq!(invalid["message"], "Picked file path must not be empty");
}
