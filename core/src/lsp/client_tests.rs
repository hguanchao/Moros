use super::*;
use serde_json::json;

fn test_server(
    initialization_options: Option<Map<String, Value>>,
    settings: Option<Map<String, Value>>,
) -> LspServerConfig {
    LspServerConfig {
        id: "test-server".to_owned(),
        language_ids: vec!["typescript".to_owned()],
        extensions: vec![".ts".to_owned()],
        command: "lsp-bin".to_owned(),
        args: Vec::new(),
        initialization_options,
        settings,
    }
}

#[test]
fn build_initialize_params_matches_contract() {
    let project_root = std::env::temp_dir().join("moros lsp project");
    let options = LspClientOptions::new(test_server(None, None), &project_root, 1_000);
    let params = build_initialize_params(&options);
    let object = params.as_object().unwrap();
    let root_uri = to_lsp_uri(&project_root);
    assert_eq!(object["processId"], json!(std::process::id()));
    assert_eq!(object["rootUri"], json!(root_uri));
    assert_eq!(
        object["workspaceFolders"],
        json!([{"uri": root_uri, "name": "moros lsp project"}])
    );
    assert!(!object.contains_key("initializationOptions"));
    let capabilities = object["capabilities"].as_object().unwrap();
    assert_eq!(capabilities["workspace"]["workspaceFolders"], json!(true));
    assert_eq!(
        capabilities["textDocument"]["diagnostic"]["dynamicRegistration"],
        json!(false)
    );
    assert_eq!(
        capabilities["textDocument"]["definition"]["linkSupport"],
        json!(true)
    );
    assert!(capabilities["textDocument"]["references"].is_object());
    assert!(capabilities["textDocument"]["rename"].is_object());
    assert!(capabilities["textDocument"]["publishDiagnostics"].is_object());

    let initialization_options = json!({"experiment": true}).as_object().unwrap().clone();
    let settings = json!({"typescript": {"inlayHints": true}})
        .as_object()
        .unwrap()
        .clone();
    let options = LspClientOptions::new(
        test_server(Some(initialization_options), Some(settings)),
        &project_root,
        1_000,
    );
    let params = build_initialize_params(&options);
    assert_eq!(params["initializationOptions"], json!({"experiment": true}));
}

#[test]
fn capability_and_error_helpers_match_contract() {
    let capabilities = initialize_capabilities(&json!({
        "capabilities": {
            "diagnosticProvider": {"interFileDependencies": false}
        }
    }));
    assert!(has_pull_diagnostics(&capabilities));
    assert_eq!(
        capabilities["diagnosticProvider"],
        json!({"interFileDependencies": false})
    );

    assert!(!has_pull_diagnostics(&initialize_capabilities(
        &json!({"capabilities": {"diagnosticProvider": true}})
    )));
    assert!(!has_pull_diagnostics(&initialize_capabilities(
        &json!({"capabilities": []})
    )));
    assert!(initialize_capabilities(&json!({"capabilities": "bad"})).is_empty());
    assert!(initialize_capabilities(&json!(null)).is_empty());

    assert_eq!(diagnostic_covers(Some(3), Some(5)), 3);
    assert_eq!(diagnostic_covers(Some(8), Some(5)), 5);
    assert_eq!(diagnostic_covers(None, Some(4)), 4);
    assert_eq!(diagnostic_covers(Some(2), None), 0);
    assert_eq!(diagnostic_covers(None, None), 0);

    assert_eq!(
        jsonrpc_error_detail(json!({"code": -1}).as_object().unwrap()),
        "LSP request failed"
    );
    assert_eq!(
        jsonrpc_error_detail(json!({"message": null}).as_object().unwrap()),
        "LSP request failed"
    );
    assert_eq!(
        jsonrpc_error_detail(json!({"message": "boom"}).as_object().unwrap()),
        "boom"
    );
    assert_eq!(
        jsonrpc_error_detail(json!({"message": 42}).as_object().unwrap()),
        "42"
    );

    assert_eq!(truncate_stderr_warning("  hello  \n"), "hello");
    assert_eq!(
        truncate_stderr_warning(&"x".repeat(350)).chars().count(),
        300
    );
}

#[test]
fn client_error_display_matches_ts_messages() {
    assert_eq!(LspClientError::Aborted.to_string(), "LSP request aborted");
    assert_eq!(
        LspClientError::Timeout("textDocument/definition".to_owned()).to_string(),
        "LSP textDocument/definition timed out"
    );
    assert_eq!(LspClientError::Closed.to_string(), "LSP client closed");
    assert_eq!(
        LspClientError::Exited("test-server".to_owned()).to_string(),
        "LSP test-server exited"
    );
    assert_eq!(
        LspClientError::NotRunning.to_string(),
        "LSP server is not running"
    );
    assert_eq!(
        LspClientError::ServerError("Method not found".to_owned()).to_string(),
        "Method not found"
    );
    assert_eq!(
        LspClientError::WriteFailed("broken pipe".to_owned()).to_string(),
        "LSP server is not running: broken pipe"
    );
    assert_eq!(
        LspClientError::SpawnFailed("LSP x failed to start: nope".to_owned()).to_string(),
        "LSP x failed to start: nope"
    );
    assert_eq!(
        LspClientError::Protocol(LspProtocolError::MissingContentLength).to_string(),
        "LSP message is missing Content-Length"
    );
}
