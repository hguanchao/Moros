use std::sync::Arc;

use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::host::app::{AppHost, AppHostOptions};
use moros_desktop_lib::state::AppState;

fn serve_models_once(body: &str) -> (String, std::thread::JoinHandle<String>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut raw = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let read = stream.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&buffer[..read]);
            if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let request = String::from_utf8_lossy(&raw).to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).unwrap();
        stream.flush().unwrap();
        request
    });
    (format!("http://{address}/v1"), handle)
}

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
fn user_instructions_get_command_returns_snapshot_and_maps_errors() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    let path = home.join(".moros").join("AGENTS.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "Use concise answers.\n").unwrap();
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

    let snapshot =
        invoke_command_result(&webview, "user_instructions_get", serde_json::json!({})).unwrap();
    assert_eq!(snapshot["content"], "Use concise answers.\n");
    let revision = snapshot["revision"].as_str().unwrap();
    assert_eq!(revision.len(), 64);
    assert_eq!(snapshot["oversized"], false);
    assert_eq!(snapshot["maxBytes"], 32 * 1024);
    assert_eq!(snapshot.as_object().unwrap().len(), 4);

    std::fs::write(&path, "x".repeat(32 * 1024 + 1)).unwrap();
    let oversized =
        invoke_command_result(&webview, "user_instructions_get", serde_json::json!({})).unwrap();
    assert_eq!(
        oversized,
        serde_json::json!({
            "content": "",
            "revision": null,
            "oversized": true,
            "maxBytes": 32 * 1024
        })
    );

    std::fs::write(&path, [0xff]).unwrap();
    let error = invoke_command_result(&webview, "user_instructions_get", serde_json::json!({}))
        .unwrap_err();
    assert_eq!(error["message"], "个性化指令文件不是有效的 UTF-8 文本");
    assert!(error.get("code").is_none());
}

#[test]
fn user_instructions_save_command_roundtrips_and_maps_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    let path = home.join(".moros").join("AGENTS.md");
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

    let initial = invoke_command_result(
        &webview,
        "user_instructions_save",
        serde_json::json!({ "content": "中文规则\n", "expectedRevision": null }),
    )
    .unwrap();
    let first_revision = initial["revision"].as_str().unwrap();
    assert_eq!(first_revision.len(), 64);
    assert_eq!(initial["content"], "中文规则\n");
    assert_eq!(initial["oversized"], false);
    assert_eq!(initial["maxBytes"], 32 * 1024);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "中文规则\n");

    let conflict = invoke_command_result(
        &webview,
        "user_instructions_save",
        serde_json::json!({ "content": "stale", "expectedRevision": null }),
    )
    .unwrap_err();
    assert_eq!(conflict["code"], "user-instructions-conflict");
    assert_eq!(
        conflict["message"],
        "个性化指令文件已在其他位置修改，请重新加载后再保存"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "中文规则\n");

    let updated = invoke_command_result(
        &webview,
        "user_instructions_save",
        serde_json::json!({ "content": "更新规则\n", "expectedRevision": first_revision }),
    )
    .unwrap();
    let latest_revision = updated["revision"].as_str().unwrap();
    assert_eq!(updated["content"], "更新规则\n");
    assert_ne!(latest_revision, first_revision);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

    let too_long = invoke_command_result(
        &webview,
        "user_instructions_save",
        serde_json::json!({
            "content": "x".repeat(40_001),
            "expectedRevision": latest_revision
        }),
    )
    .unwrap_err();
    assert_eq!(too_long["code"], "invalid-request");
    assert_eq!(
        too_long["message"],
        "content must be at most 40000 characters"
    );

    let bad_revision = invoke_command_result(
        &webview,
        "user_instructions_save",
        serde_json::json!({ "content": "rules", "expectedRevision": "ABC" }),
    )
    .unwrap_err();
    assert_eq!(bad_revision["code"], "invalid-request");
    assert_eq!(
        bad_revision["message"],
        "expectedRevision must be a 64-character lowercase hex string"
    );

    let too_large = invoke_command_result(
        &webview,
        "user_instructions_save",
        serde_json::json!({
            "content": "中".repeat(11_000),
            "expectedRevision": latest_revision
        }),
    )
    .unwrap_err();
    assert_eq!(too_large["message"], "个性化指令不能超过 32 KiB");
    assert!(too_large.get("code").is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

    let loaded =
        invoke_command_result(&webview, "user_instructions_get", serde_json::json!({})).unwrap();
    assert_eq!(loaded["content"], "更新规则\n");
    assert_eq!(loaded["revision"], latest_revision);
}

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

#[test]
fn config_summary_command_returns_redacted_summary_through_ipc() {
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
                        { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"] }
                    ]
                }
            }
        }"#,
    )
    .unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"provider = "fake"
model = "fake-model"
reasoning_effort = "high"
approval = "auto"
shell_path = "/bin/zsh"
http_proxy = "http://127.0.0.1:7890"
unknown_top = 1

[mcp_servers.one]
command = "node"
args = ["secret-server.mjs"]
"#,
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

    let response = tauri::test::get_ipc_response(
        &webview,
        tauri::webview::InvokeRequest {
            cmd: "config_summary".to_owned(),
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

    assert_eq!(response["provider"], "fake");
    assert_eq!(response["model"], "fake-model");
    assert_eq!(response["reasoningEffort"], "high");
    assert_eq!(response["approval"], "auto");
    assert_eq!(response["shellPath"], "/bin/zsh");
    assert_eq!(response["httpProxy"], "http://127.0.0.1:7890");
    assert_eq!(response["providers"], serde_json::json!(["fake"]));
    assert_eq!(response["mcpServers"][0]["name"], "one");
    assert_eq!(response["mcpServers"][0]["type"], "stdio");
    assert_eq!(response["mcpServers"][0]["enabled"], true);
    assert_eq!(response["skipped"][0]["path"], "unknown_top");
    let serialized = response.to_string();
    assert!(!serialized.contains("apiKey"));
    assert!(!serialized.contains("baseUrl"));
    assert!(!serialized.contains("sk-very-secret"));
    assert!(!serialized.contains("secret-server.mjs"));
}

#[test]
fn settings_update_command_validates_patch_and_roundtrips_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
            "providers": {
                "fake": {
                    "api": "chat-completions",
                    "baseUrl": "https://fake.test/v1",
                    "apiKey": "secret-key",
                    "models": [
                        { "id": "sample", "maxTokens": 1000, "reasoning": true, "input": ["text"] }
                    ]
                }
            }
        }"#,
    )
    .unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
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

    let invalid = invoke_command_result(
        &webview,
        "settings_update",
        serde_json::json!({ "patch": { "ui": { "theme": "blue" } } }),
    )
    .unwrap_err();
    assert_eq!(invalid["code"], "invalid-request");
    assert!(
        invalid["message"]
            .as_str()
            .unwrap()
            .contains("Invalid option at ui.theme")
    );

    let non_object = invoke_command_result(
        &webview,
        "settings_update",
        serde_json::json!({ "patch": null }),
    )
    .unwrap_err();
    assert_eq!(non_object["code"], "invalid-request");
    assert_eq!(non_object["message"], "Invalid input: expected object");

    let unknown = invoke_command_result(
        &webview,
        "settings_update",
        serde_json::json!({ "patch": { "provider": "ghost", "model": "sample" } }),
    )
    .unwrap_err();
    assert_eq!(unknown["message"], "Unknown provider: ghost");
    assert!(unknown.get("code").is_none());

    let unpaired = invoke_command_result(
        &webview,
        "settings_update",
        serde_json::json!({ "patch": { "model": "sample" } }),
    )
    .unwrap_err();
    assert_eq!(
        unpaired["message"],
        "provider and model must be updated together"
    );
    assert!(unpaired.get("code").is_none());
    assert!(!config_path.exists());

    let updated = invoke_command_result(
        &webview,
        "settings_update",
        serde_json::json!({
            "patch": {
                "provider": "fake",
                "model": "sample",
                "reasoningEffort": "high",
                "approval": "auto",
                "ui": { "theme": "dark", "fontSize": 16 },
                "limits": { "maxTurns": 7 }
            }
        }),
    )
    .unwrap();
    assert_eq!(updated["config"]["provider"], "fake");
    assert_eq!(updated["config"]["model"], "sample");
    assert_eq!(updated["config"]["reasoningEffort"], "high");
    assert_eq!(updated["config"]["approval"], "auto");
    assert_eq!(updated["config"]["ui"]["theme"], "dark");
    assert_eq!(updated["config"]["ui"]["fontSize"], 16);
    assert_eq!(updated["config"]["limits"]["maxTurns"], 7);
    let written = std::fs::read_to_string(&config_path).unwrap();
    assert!(written.contains("provider = \"fake\""));
    assert!(written.contains("model = \"sample\""));
    assert!(written.contains("theme = \"dark\""));

    let loaded = invoke_command_result(&webview, "settings_get", serde_json::json!({})).unwrap();
    assert_eq!(loaded["config"]["provider"], "fake");
    assert_eq!(loaded["config"]["model"], "sample");
    assert_eq!(loaded["config"]["ui"]["theme"], "dark");
    assert_eq!(loaded["providers"][0]["apiKey"]["display"], "***");
}

#[test]
fn settings_upsert_provider_command_validates_and_preserves_secret_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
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

    let empty_name = invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({ "name": "", "draft": {} }),
    )
    .unwrap_err();
    assert_eq!(empty_name["code"], "invalid-request");
    assert_eq!(empty_name["message"], "Provider name must not be empty");

    let long_name = invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({ "name": "x".repeat(101), "draft": {} }),
    )
    .unwrap_err();
    assert_eq!(long_name["code"], "invalid-request");
    assert_eq!(
        long_name["message"],
        "Provider name must be at most 100 characters"
    );

    let unknown_key = invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({ "name": "fixture", "draft": { "bogus": 1 } }),
    )
    .unwrap_err();
    assert_eq!(unknown_key["code"], "invalid-request");
    assert_eq!(unknown_key["message"], "Unrecognized key: \"bogus\"");

    let non_object = invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({ "name": "fixture", "draft": null }),
    )
    .unwrap_err();
    assert_eq!(non_object["code"], "invalid-request");
    assert_eq!(non_object["message"], "Invalid input: expected object");

    let missing_fields = invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({ "name": "unconfigured", "draft": { "models": [] } }),
    )
    .unwrap_err();
    assert!(missing_fields.get("code").is_none());
    assert!(
        missing_fields["message"]
            .as_str()
            .unwrap()
            .starts_with("Invalid provider unconfigured:")
    );
    assert!(!providers_path.exists());

    let created = invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({
            "name": "fixture",
            "draft": {
                "api": "chat-completions",
                "baseUrl": "https://fixture.example/v1",
                "apiKey": "secret-key",
                "timeoutMs": 60_000,
                "models": [
                    { "id": "sample", "maxTokens": 1000, "reasoning": true, "input": ["text"] }
                ]
            }
        }),
    )
    .unwrap();
    assert_eq!(created["providers"][0]["name"], "fixture");
    assert_eq!(created["providers"][0]["apiKey"]["display"], "***");
    assert_eq!(created["providers"][0]["timeoutMs"], 60_000);
    assert_eq!(created["providers"][0]["models"][0]["id"], "sample");
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");

    let cleared = invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({
            "name": "fixture",
            "draft": { "apiKey": "***", "models": [] }
        }),
    )
    .unwrap();
    assert_eq!(cleared["providers"][0]["apiKey"]["display"], "***");
    assert_eq!(cleared["providers"][0]["timeoutMs"], 120_000);
    assert_eq!(cleared["providers"][0]["models"], serde_json::json!([]));
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");
    assert_eq!(raw["providers"]["fixture"]["timeoutMs"], 120_000);

    let loaded = invoke_command_result(&webview, "settings_get", serde_json::json!({})).unwrap();
    assert_eq!(loaded["providers"][0]["name"], "fixture");
    assert_eq!(loaded["providers"][0]["apiKey"]["display"], "***");
    assert_eq!(loaded["providers"][0]["models"], serde_json::json!([]));
    let catalog = invoke_command_result(&webview, "models_list", serde_json::json!({})).unwrap();
    assert_eq!(catalog["providers"][0]["name"], "fixture");
    assert_eq!(catalog["providers"][0]["models"], serde_json::json!([]));
}

#[test]
fn settings_delete_provider_command_validates_and_roundtrips_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let config_path = home.join(".moros").join("config.toml");
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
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

    for (name, model) in [("other", "other-model"), ("fixture", "sample")] {
        invoke_command_result(
            &webview,
            "settings_upsert_provider",
            serde_json::json!({
                "name": name,
                "draft": {
                    "api": "chat-completions",
                    "baseUrl": format!("https://{name}.example/v1"),
                    "apiKey": format!("{name}-key"),
                    "models": [
                        { "id": model, "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                    ]
                }
            }),
        )
        .unwrap();
    }
    invoke_command_result(
        &webview,
        "settings_update",
        serde_json::json!({ "patch": { "provider": "fixture", "model": "sample" } }),
    )
    .unwrap();

    let empty_name = invoke_command_result(
        &webview,
        "settings_delete_provider",
        serde_json::json!({ "name": "" }),
    )
    .unwrap_err();
    assert_eq!(empty_name["code"], "invalid-request");
    assert_eq!(empty_name["message"], "Provider name must not be empty");

    let long_name = invoke_command_result(
        &webview,
        "settings_delete_provider",
        serde_json::json!({ "name": "x".repeat(101) }),
    )
    .unwrap_err();
    assert_eq!(long_name["code"], "invalid-request");
    assert_eq!(
        long_name["message"],
        "Provider name must be at most 100 characters"
    );

    let unknown = invoke_command_result(
        &webview,
        "settings_delete_provider",
        serde_json::json!({ "name": "missing" }),
    )
    .unwrap_err();
    assert_eq!(unknown["message"], "Unknown provider: missing");
    assert!(unknown.get("code").is_none());

    let deleted = invoke_command_result(
        &webview,
        "settings_delete_provider",
        serde_json::json!({ "name": "fixture" }),
    )
    .unwrap();
    assert_eq!(deleted["providers"].as_array().unwrap().len(), 1);
    assert_eq!(deleted["providers"][0]["name"], "other");
    assert_eq!(deleted["providers"][0]["apiKey"]["display"], "***");
    assert_eq!(deleted["config"]["provider"], serde_json::Value::Null);
    assert_eq!(deleted["config"]["model"], serde_json::Value::Null);
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert!(raw["providers"].get("fixture").is_none());
    assert_eq!(raw["providers"]["other"]["apiKey"], "other-key");
    let written = std::fs::read_to_string(&config_path).unwrap_or_default();
    assert!(!written.contains("provider ="));
    assert!(!written.contains("model ="));

    let loaded = invoke_command_result(&webview, "settings_get", serde_json::json!({})).unwrap();
    assert_eq!(loaded["providers"].as_array().unwrap().len(), 1);
    assert_eq!(loaded["providers"][0]["name"], "other");
    assert_eq!(loaded["config"]["provider"], serde_json::Value::Null);
    let catalog = invoke_command_result(&webview, "models_list", serde_json::json!({})).unwrap();
    assert_eq!(catalog["providers"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["providers"][0]["name"], "other");
    assert_eq!(catalog["providers"][0]["models"][0]["id"], "other-model");
}

#[test]
fn settings_rename_provider_command_validates_and_roundtrips_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let config_path = home.join(".moros").join("config.toml");
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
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

    for (name, model) in [("other", "other-model"), ("fixture", "fixture-model")] {
        invoke_command_result(
            &webview,
            "settings_upsert_provider",
            serde_json::json!({
                "name": name,
                "draft": {
                    "api": "chat-completions",
                    "baseUrl": format!("https://{name}.example/v1"),
                    "apiKey": format!("{name}-key"),
                    "headers": { "Authorization": "Bearer secret", "X-Normal": "visible" },
                    "models": [
                        { "id": model, "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                    ]
                }
            }),
        )
        .unwrap();
    }
    invoke_command_result(
        &webview,
        "settings_update",
        serde_json::json!({ "patch": { "provider": "fixture", "model": "fixture-model" } }),
    )
    .unwrap();

    let empty_from = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "", "to": "x" }),
    )
    .unwrap_err();
    assert_eq!(empty_from["code"], "invalid-request");
    assert_eq!(empty_from["message"], "Provider name must not be empty");

    let empty_to = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "fixture", "to": "" }),
    )
    .unwrap_err();
    assert_eq!(empty_to["code"], "invalid-request");
    assert_eq!(empty_to["message"], "Provider name must not be empty");

    let long_to = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "fixture", "to": "x".repeat(101) }),
    )
    .unwrap_err();
    assert_eq!(long_to["code"], "invalid-request");
    assert_eq!(
        long_to["message"],
        "Provider name must be at most 100 characters"
    );

    let blank_to = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "fixture", "to": "   " }),
    )
    .unwrap_err();
    assert_eq!(blank_to["message"], "Provider name must not be empty");
    assert!(blank_to.get("code").is_none());

    let unknown = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "missing", "to": "x" }),
    )
    .unwrap_err();
    assert_eq!(unknown["message"], "Unknown provider: missing");
    assert!(unknown.get("code").is_none());

    let conflict = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "fixture", "to": " other " }),
    )
    .unwrap_err();
    assert_eq!(conflict["message"], "Provider other already exists");
    assert!(conflict.get("code").is_none());

    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        raw["providers"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["other", "fixture"]
    );
    let loaded = invoke_command_result(&webview, "settings_get", serde_json::json!({})).unwrap();
    assert_eq!(loaded["config"]["provider"], "fixture");

    let renamed = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "fixture", "to": "  alpha  " }),
    )
    .unwrap();
    assert_eq!(
        renamed["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|provider| provider["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["alpha", "other"]
    );
    assert_eq!(renamed["config"]["provider"], "alpha");
    assert_eq!(renamed["config"]["model"], "fixture-model");
    assert_eq!(renamed["providers"][0]["apiKey"]["display"], "***");
    assert_eq!(renamed["providers"][0]["headers"]["Authorization"], "***");
    assert_eq!(renamed["providers"][0]["headers"]["X-Normal"], "visible");
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert!(raw["providers"].get("fixture").is_none());
    assert_eq!(raw["providers"]["alpha"]["apiKey"], "fixture-key");
    assert_eq!(
        raw["providers"]["alpha"]["headers"]["Authorization"],
        "Bearer secret"
    );
    assert_eq!(
        raw["providers"]["alpha"]["models"][0]["id"],
        "fixture-model"
    );
    let written = std::fs::read_to_string(&config_path).unwrap_or_default();
    assert!(written.contains("provider = \"alpha\""));
    assert!(written.contains("model = \"fixture-model\""));

    let loaded = invoke_command_result(&webview, "settings_get", serde_json::json!({})).unwrap();
    assert_eq!(
        loaded["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|provider| provider["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["alpha", "other"]
    );
    assert_eq!(loaded["config"]["provider"], "alpha");
    let catalog = invoke_command_result(&webview, "models_list", serde_json::json!({})).unwrap();
    assert_eq!(catalog["providers"][0]["name"], "alpha");
    assert_eq!(catalog["providers"][0]["models"][0]["id"], "fixture-model");
    let summary = invoke_command_result(&webview, "config_summary", serde_json::json!({})).unwrap();
    assert_eq!(summary["provider"], "alpha");
    assert_eq!(summary["model"], "fixture-model");

    let same_name = invoke_command_result(
        &webview,
        "settings_rename_provider",
        serde_json::json!({ "from": "other", "to": " other " }),
    )
    .unwrap();
    assert_eq!(
        same_name["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|provider| provider["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["alpha", "other"]
    );
    assert_eq!(same_name["config"]["provider"], "alpha");
}

#[test]
fn settings_reveal_secret_command_validates_and_returns_expression_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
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

    for (name, api_key) in [
        ("fixture", "${MOROS_TEST_KEY}"),
        ("literal", "sk-literal-secret"),
        ("command", "!printf token"),
        ("blank", ""),
    ] {
        invoke_command_result(
            &webview,
            "settings_upsert_provider",
            serde_json::json!({
                "name": name,
                "draft": {
                    "api": "chat-completions",
                    "baseUrl": format!("https://{name}.example/v1"),
                    "apiKey": api_key,
                    "models": [
                        { "id": "sample", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                    ]
                }
            }),
        )
        .unwrap();
    }

    let empty_name = invoke_command_result(
        &webview,
        "settings_reveal_secret",
        serde_json::json!({ "name": "" }),
    )
    .unwrap_err();
    assert_eq!(empty_name["code"], "invalid-request");
    assert_eq!(empty_name["message"], "Provider name must not be empty");

    let long_name = invoke_command_result(
        &webview,
        "settings_reveal_secret",
        serde_json::json!({ "name": "x".repeat(101) }),
    )
    .unwrap_err();
    assert_eq!(long_name["code"], "invalid-request");
    assert_eq!(
        long_name["message"],
        "Provider name must be at most 100 characters"
    );

    let unknown = invoke_command_result(
        &webview,
        "settings_reveal_secret",
        serde_json::json!({ "name": "missing" }),
    )
    .unwrap_err();
    assert_eq!(unknown["message"], "Unknown provider: missing");
    assert!(unknown.get("code").is_none());

    let raw_before = std::fs::read_to_string(&providers_path).unwrap();
    for (name, expected) in [
        ("fixture", "${MOROS_TEST_KEY}"),
        ("literal", "sk-literal-secret"),
        ("command", "!printf token"),
        ("blank", ""),
    ] {
        let value = invoke_command_result(
            &webview,
            "settings_reveal_secret",
            serde_json::json!({ "name": name }),
        )
        .unwrap();
        assert_eq!(value, serde_json::json!(expected));
    }
    assert_eq!(
        std::fs::read_to_string(&providers_path).unwrap(),
        raw_before
    );

    let loaded = invoke_command_result(&webview, "settings_get", serde_json::json!({})).unwrap();
    let providers = loaded["providers"].as_array().unwrap();
    let fixture = providers
        .iter()
        .find(|provider| provider["name"] == "fixture")
        .unwrap();
    assert_eq!(fixture["apiKey"]["display"], "${MOROS_TEST_KEY}");
    let literal = providers
        .iter()
        .find(|provider| provider["name"] == "literal")
        .unwrap();
    assert_eq!(literal["apiKey"]["display"], "***");
}

#[test]
fn settings_lookup_model_metadata_command_validates_and_returns_metadata_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let cache_path = home.join("model-catalog.json");
    let cache_contents = serde_json::json!({
        "fetchedAt": now_ms,
        "catalog": {
            "desktop-cache-only": { "name": "From Desktop Cache", "contextWindow": 4096 }
        }
    })
    .to_string();
    std::fs::write(&cache_path, &cache_contents).unwrap();
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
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

    let empty = invoke_command_result(
        &webview,
        "settings_lookup_model_metadata",
        serde_json::json!({ "id": "" }),
    )
    .unwrap_err();
    assert_eq!(empty["code"], "invalid-request");
    assert_eq!(empty["message"], "Model ID must not be empty");

    let long = invoke_command_result(
        &webview,
        "settings_lookup_model_metadata",
        serde_json::json!({ "id": "x".repeat(201) }),
    )
    .unwrap_err();
    assert_eq!(long["code"], "invalid-request");
    assert_eq!(long["message"], "Model ID must be at most 200 characters");

    let cached = invoke_command_result(
        &webview,
        "settings_lookup_model_metadata",
        serde_json::json!({ "id": "desktop-cache-only" }),
    )
    .unwrap();
    assert_eq!(
        cached,
        serde_json::json!({ "name": "From Desktop Cache", "contextWindow": 4096 })
    );
    assert!(cached.get("context_window").is_none());
    assert!(cached.get("maxTokens").is_none());

    let prefixed = invoke_command_result(
        &webview,
        "settings_lookup_model_metadata",
        serde_json::json!({ "id": "auto/desktop-cache-only" }),
    )
    .unwrap();
    assert_eq!(prefixed, cached);

    let bundled = invoke_command_result(
        &webview,
        "settings_lookup_model_metadata",
        serde_json::json!({ "id": "glm-4.7" }),
    )
    .unwrap();
    assert_eq!(
        bundled,
        serde_json::json!({
            "name": "GLM-4.7",
            "contextWindow": 202752,
            "maxTokens": 16384,
            "input": ["text"],
            "reasoningEfforts": ["medium"]
        })
    );

    let unknown = invoke_command_result(
        &webview,
        "settings_lookup_model_metadata",
        serde_json::json!({ "id": "unknown-model" }),
    )
    .unwrap();
    assert_eq!(unknown, serde_json::Value::Null);

    let boundary = invoke_command_result(
        &webview,
        "settings_lookup_model_metadata",
        serde_json::json!({ "id": "x".repeat(200) }),
    )
    .unwrap();
    assert_eq!(boundary, serde_json::Value::Null);
    assert_eq!(
        std::fs::read_to_string(&cache_path).unwrap(),
        cache_contents
    );
}

#[test]
fn settings_discover_models_command_validates_and_returns_models_through_ipc() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let host = tauri::async_runtime::block_on(AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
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

    invoke_command_result(
        &webview,
        "settings_upsert_provider",
        serde_json::json!({
            "name": "fixture",
            "draft": {
                "api": "chat-completions",
                "baseUrl": "https://fixture.example/v1",
                "apiKey": "saved-ipc-key",
                "models": [
                    { "id": "seed", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                ]
            }
        }),
    )
    .unwrap();
    let providers_path = home.join(".moros").join("providers.json");
    let raw_before = std::fs::read_to_string(&providers_path).unwrap();

    let not_object = invoke_command_result(
        &webview,
        "settings_discover_models",
        serde_json::json!({ "input": null }),
    )
    .unwrap_err();
    assert_eq!(not_object["code"], "invalid-request");
    assert_eq!(not_object["message"], "Invalid input: expected object");

    let unknown_key = invoke_command_result(
        &webview,
        "settings_discover_models",
        serde_json::json!({
            "input": {
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "timeoutMs": 1000
            }
        }),
    )
    .unwrap_err();
    assert_eq!(unknown_key["code"], "invalid-request");
    assert_eq!(unknown_key["message"], "Unrecognized key: \"timeoutMs\"");

    for (input, expected) in [
        (
            serde_json::json!({
                "api": "bogus",
                "baseUrl": "http://127.0.0.1:1/v1"
            }),
            "Invalid option at api",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": ""
            }),
            "Base URL must not be empty",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "apiKey": 7
            }),
            "Invalid input: expected string at apiKey",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "providerName": ""
            }),
            "Provider name must not be empty",
        ),
    ] {
        let error = invoke_command_result(
            &webview,
            "settings_discover_models",
            serde_json::json!({ "input": input }),
        )
        .unwrap_err();
        assert_eq!(error["code"], "invalid-request");
        assert_eq!(error["message"], expected);
    }

    let missing_key = invoke_command_result(
        &webview,
        "settings_discover_models",
        serde_json::json!({
            "input": {
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1"
            }
        }),
    )
    .unwrap_err();
    assert_eq!(missing_key["message"], "请先填写 API Key");
    assert!(missing_key.get("code").is_none());

    let unknown_provider = invoke_command_result(
        &webview,
        "settings_discover_models",
        serde_json::json!({
            "input": {
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "apiKey": "   ",
                "providerName": "missing"
            }
        }),
    )
    .unwrap_err();
    assert_eq!(unknown_provider["message"], "Unknown provider: missing");
    assert!(unknown_provider.get("code").is_none());

    let (base_url, handle) = serve_models_once(
        r#"{"data":[{"id":"ipc-model","name":"IPC Model","context_window":32000,"reasoning":true}]}"#,
    );
    let direct = invoke_command_result(
        &webview,
        "settings_discover_models",
        serde_json::json!({
            "input": {
                "api": "anthropic-messages",
                "baseUrl": base_url,
                "apiKey": "direct-key"
            }
        }),
    )
    .unwrap();
    assert_eq!(
        direct,
        serde_json::json!([{
            "id": "ipc-model",
            "name": "IPC Model",
            "contextWindow": 32000,
            "reasoning": true
        }])
    );
    let captured = handle.join().unwrap();
    assert!(captured.starts_with("GET /v1/models "));
    let lower = captured.to_ascii_lowercase();
    assert!(lower.contains("x-api-key: direct-key"));
    assert!(lower.contains("anthropic-version: 2023-06-01"));

    let (base_url, handle) =
        serve_models_once(r#"{"data":[{"id":"saved-ipc-model","context_window":8000}]}"#);
    let saved = invoke_command_result(
        &webview,
        "settings_discover_models",
        serde_json::json!({
            "input": {
                "api": "chat-completions",
                "baseUrl": base_url,
                "providerName": "fixture"
            }
        }),
    )
    .unwrap();
    assert_eq!(
        saved,
        serde_json::json!([{ "id": "saved-ipc-model", "contextWindow": 8000 }])
    );
    let captured = handle.join().unwrap();
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer saved-ipc-key")
    );
    assert_eq!(
        std::fs::read_to_string(&providers_path).unwrap(),
        raw_before
    );
    assert!(!home.join(".moros").join("config.toml").exists());
}
