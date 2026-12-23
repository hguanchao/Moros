use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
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

fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(&[0, 0, 0, 13]);
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes
}

#[test]
fn images_from_workspace_command_returns_preview_and_validates_paths_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(documents.join("outside.png"), png_header(10, 20)).unwrap();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        std::fs::write(
            Path::new(host.task_root()).join("shot.png"),
            png_header(10, 20),
        )
        .unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let bytes = png_header(10, 20);
    let expected_data_url = format!("data:image/png;base64,{}", STANDARD.encode(&bytes));
    for path in ["shot.png", "root:1/shot.png"] {
        let response = invoke_command(
            &webview,
            "images_from_workspace",
            serde_json::json!({ "path": path }),
        )
        .unwrap();
        assert!(response["id"].as_str().is_some_and(|id| !id.is_empty()));
        assert_eq!(response["mediaType"], "image/png");
        assert_eq!(response["width"], 10);
        assert_eq!(response["height"], 20);
        assert_eq!(response["bytes"], bytes.len());
        assert_eq!(response["dataUrl"], expected_data_url);
    }

    let invalid = invoke_command(
        &webview,
        "images_from_workspace",
        serde_json::json!({ "path": "" }),
    )
    .unwrap_err();
    assert_eq!(invalid["code"], "invalid-request");
    assert_eq!(invalid["message"], "Workspace image path must not be empty");

    let escaped = invoke_command(
        &webview,
        "images_from_workspace",
        serde_json::json!({ "path": "../outside.png" }),
    )
    .unwrap_err();
    assert!(escaped.get("code").is_none());
    assert_eq!(escaped["message"], "Path escapes the project root");
}

#[test]
fn images_from_bytes_command_accepts_base64_and_validates_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = tauri::async_runtime::block_on(async {
        AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap()
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let bytes = png_header(10, 20);
    let encoded = STANDARD.encode(&bytes);
    let expected_data_url = format!("data:image/png;base64,{encoded}");
    for body in [
        serde_json::json!({ "bytesBase64": encoded, "mediaType": "image/png" }),
        serde_json::json!({ "bytesBase64": encoded }),
    ] {
        let response = invoke_command(&webview, "images_from_bytes", body).unwrap();
        assert!(response["id"].as_str().is_some_and(|id| !id.is_empty()));
        assert_eq!(response["mediaType"], "image/png");
        assert_eq!(response["width"], 10);
        assert_eq!(response["height"], 20);
        assert_eq!(response["bytes"], bytes.len());
        assert_eq!(response["dataUrl"], expected_data_url);
    }

    let mismatch = invoke_command(
        &webview,
        "images_from_bytes",
        serde_json::json!({ "bytesBase64": encoded, "mediaType": "image/jpeg" }),
    )
    .unwrap_err();
    assert!(mismatch.get("code").is_none());
    assert_eq!(mismatch["message"], "Unsupported image type: image/jpeg");

    let empty = invoke_command(
        &webview,
        "images_from_bytes",
        serde_json::json!({ "bytesBase64": "" }),
    )
    .unwrap_err();
    assert!(empty.get("code").is_none());
    assert_eq!(empty["message"], "Image is empty");

    let invalid_base64 = invoke_command(
        &webview,
        "images_from_bytes",
        serde_json::json!({ "bytesBase64": "not base64!" }),
    )
    .unwrap_err();
    assert_eq!(invalid_base64["code"], "invalid-request");
    assert_eq!(
        invalid_base64["message"],
        "Image bytes must be valid base64"
    );

    let media_type_too_long = invoke_command(
        &webview,
        "images_from_bytes",
        serde_json::json!({ "bytesBase64": encoded, "mediaType": "a".repeat(101) }),
    )
    .unwrap_err();
    assert_eq!(media_type_too_long["code"], "invalid-request");
    assert_eq!(
        media_type_too_long["message"],
        "Image media type is too long"
    );
}
