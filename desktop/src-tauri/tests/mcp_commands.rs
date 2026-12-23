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
fn mcp_status_command_returns_initialized_snapshot_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let response = invoke_command(&webview, "mcp_status", serde_json::json!({})).unwrap();

    assert_eq!(response.as_array().unwrap().len(), 1);
    assert_eq!(response[0]["name"], "disabled");
    assert_eq!(response[0]["status"], "disabled");
    assert!(response[0]["detail"].is_string());
    assert!(!response.to_string().contains("secret-server.mjs"));
}

#[test]
fn mcp_reconnect_command_returns_message_maps_errors_and_validates_name_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let message = invoke_command(
        &webview,
        "mcp_reconnect",
        serde_json::json!({ "name": "disabled" }),
    )
    .unwrap();
    assert_eq!(message, "disabled is disabled in config.toml");

    let missing = invoke_command(
        &webview,
        "mcp_reconnect",
        serde_json::json!({ "name": "missing" }),
    )
    .unwrap_err();
    assert_eq!(missing["message"], "Unknown MCP server: missing");

    let empty =
        invoke_command(&webview, "mcp_reconnect", serde_json::json!({ "name": "" })).unwrap_err();
    assert_eq!(empty["code"], "invalid-request");

    let too_long = invoke_command(
        &webview,
        "mcp_reconnect",
        serde_json::json!({ "name": "a".repeat(201) }),
    )
    .unwrap_err();
    assert_eq!(too_long["code"], "invalid-request");

    let statuses = invoke_command(&webview, "mcp_status", serde_json::json!({})).unwrap();
    assert_eq!(statuses[0]["status"], "disabled");
}

#[test]
fn mcp_health_command_returns_check_lines_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let response = invoke_command(&webview, "mcp_health", serde_json::json!({})).unwrap();

    assert_eq!(response, serde_json::json!(["disabled: disabled"]));
    assert!(!response.to_string().contains("secret-server.mjs"));
}

#[test]
fn mcp_server_upsert_command_writes_config_and_returns_form_detail_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let response = invoke_command(
        &webview,
        "mcp_server_upsert",
        serde_json::json!({
            "name": "docs",
            "draft": {
                "type": "http",
                "url": "http://127.0.0.1:1/mcp",
                "headers": { "X-Test": "1" }
            }
        }),
    )
    .unwrap();
    assert_eq!(
        response,
        serde_json::json!({
            "type": "http",
            "name": "docs",
            "url": "http://127.0.0.1:1/mcp",
            "headers": { "X-Test": "1" }
        })
    );
    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(text.contains("[mcp_servers.docs]"));
    assert!(text.contains("url = \"http://127.0.0.1:1/mcp\""));

    let invalid_name = invoke_command(
        &webview,
        "mcp_server_upsert",
        serde_json::json!({
            "name": "bad name",
            "draft": { "type": "stdio", "command": "node" }
        }),
    )
    .unwrap_err();
    assert_eq!(invalid_name["code"], "invalid-request");

    let invalid_url = invoke_command(
        &webview,
        "mcp_server_upsert",
        serde_json::json!({
            "name": "bad",
            "draft": { "type": "http", "url": "ftp://example.com/mcp" }
        }),
    )
    .unwrap_err();
    assert_eq!(invalid_url["code"], "invalid-request");

    let unknown_field = invoke_command(
        &webview,
        "mcp_server_upsert",
        serde_json::json!({
            "name": "extra",
            "draft": { "type": "stdio", "command": "node", "disabled": true }
        }),
    );
    assert!(unknown_field.is_err());

    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(!text.contains("[mcp_servers.bad]"));
    assert!(!text.contains("[mcp_servers.extra]"));
}

#[test]
fn mcp_server_remove_command_deletes_server_and_validates_name_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    std::fs::write(
        &config_path,
        r#"[mcp_servers.first]
command = "node"
args = ["first.mjs"]
disabled = true

[mcp_servers.second]
command = "node"
args = ["second.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let response = invoke_command(
        &webview,
        "mcp_server_remove",
        serde_json::json!({ "name": "second" }),
    )
    .unwrap();
    assert_eq!(response, serde_json::Value::Null);
    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(text.contains("[mcp_servers.first]"));
    assert!(!text.contains("[mcp_servers.second]"));
    assert!(!text.contains("second.mjs"));

    let status = invoke_command(&webview, "mcp_status", serde_json::json!({})).unwrap();
    assert_eq!(status.as_array().unwrap().len(), 1);
    assert_eq!(status[0]["name"], "first");

    let invalid_name = invoke_command(
        &webview,
        "mcp_server_remove",
        serde_json::json!({ "name": "bad name" }),
    )
    .unwrap_err();
    assert_eq!(invalid_name["code"], "invalid-request");
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), text);

    let missing = invoke_command(
        &webview,
        "mcp_server_remove",
        serde_json::json!({ "name": "missing" }),
    )
    .unwrap();
    assert_eq!(missing, serde_json::Value::Null);
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), text);

    let remaining = invoke_command(
        &webview,
        "mcp_server_remove",
        serde_json::json!({ "name": "first" }),
    )
    .unwrap();
    assert_eq!(remaining, serde_json::Value::Null);
    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(!text.contains("[mcp_servers.first]"));
    assert!(!text.contains("first.mjs"));
    let status = invoke_command(&webview, "mcp_status", serde_json::json!({})).unwrap();
    assert!(status.as_array().unwrap().is_empty());
}

#[test]
fn mcp_server_detail_command_returns_form_detail_or_null_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"[mcp_servers.runner]
command = "node"
args = ["runner.mjs"]
timeout = 30
disabled = true

[mcp_servers.runner.env]
TOKEN = "secret"
"#,
    )
    .unwrap();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let detail = invoke_command(
        &webview,
        "mcp_server_detail",
        serde_json::json!({ "name": "runner" }),
    )
    .unwrap();
    assert_eq!(
        detail,
        serde_json::json!({
            "type": "stdio",
            "name": "runner",
            "command": "node",
            "args": ["runner.mjs"],
            "env": { "TOKEN": "secret" }
        })
    );

    let missing = invoke_command(
        &webview,
        "mcp_server_detail",
        serde_json::json!({ "name": "missing" }),
    )
    .unwrap();
    assert_eq!(missing, serde_json::Value::Null);

    let invalid = invoke_command(
        &webview,
        "mcp_server_detail",
        serde_json::json!({ "name": "bad name" }),
    )
    .unwrap_err();
    assert_eq!(invalid["code"], "invalid-request");
}

#[test]
fn mcp_reload_command_rereads_manual_config_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    std::fs::write(
        &config_path,
        r#"[mcp_servers.first]
command = "node"
args = ["first.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = tauri::async_runtime::block_on(async {
        let host = AppHost::open(AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        })
        .await
        .unwrap();
        host.initialize().await.unwrap();
        host
    });
    let app = register_commands(tauri::test::mock_builder())
        .manage(AppState::with_host(Arc::new(|_| {}), host))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let manual = r#"[mcp_servers.manual]
command = "node"
args = ["manual.mjs"]
disabled = true
"#;
    std::fs::write(&config_path, manual).unwrap();
    let before = invoke_command(&webview, "mcp_status", serde_json::json!({})).unwrap();
    assert_eq!(before[0]["name"], "first");

    let response = invoke_command(&webview, "mcp_reload", serde_json::json!({})).unwrap();
    assert_eq!(response, serde_json::Value::Null);

    let statuses = invoke_command(&webview, "mcp_status", serde_json::json!({})).unwrap();
    assert_eq!(statuses.as_array().unwrap().len(), 1);
    assert_eq!(statuses[0]["name"], "manual");
    assert_eq!(statuses[0]["status"], "disabled");
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), manual);
}
