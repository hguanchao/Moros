use moros_desktop_lib::commands::register_commands;

#[test]
fn window_commands_are_registered_and_return_contract_shapes() {
    let app = register_commands(tauri::test::mock_builder())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let invoke = |cmd: &str, body: serde_json::Value| {
        tauri::test::get_ipc_response(
            &webview,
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
    };

    let state = invoke("window_state", serde_json::json!({}))
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
    assert_eq!(
        state,
        serde_json::json!({ "maximized": false, "fullScreen": false })
    );

    for (cmd, body) in [
        ("window_minimize", serde_json::json!({})),
        ("window_toggle_maximize", serde_json::json!({})),
        ("window_set_theme", serde_json::json!({ "dark": true })),
        ("window_set_theme", serde_json::json!({ "dark": null })),
        ("window_set_theme", serde_json::json!({})),
        ("window_close", serde_json::json!({})),
    ] {
        let response = invoke(cmd, body).unwrap_or_else(|error| panic!("{cmd} failed: {error}"));
        assert_eq!(
            response
                .deserialize::<serde_json::Value>()
                .unwrap_or(serde_json::Value::Null),
            serde_json::Value::Null,
            "{cmd} should return null"
        );
    }
}
