use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use moros_core::lsp::{LspClient, LspClientError, LspClientOptions, LspServerConfig, to_lsp_uri};
use moros_core::tools::LspClient as ToolLspClient;
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};
use tokio_util::sync::CancellationToken;

const MOCK_SERVER: &str = r#"
import json
import os
import sys
import time

MODE = sys.argv[1] if len(sys.argv) > 1 else "push"
LOG = sys.argv[2] if len(sys.argv) > 2 else ""
STDERR_TEXT = sys.argv[3] if len(sys.argv) > 3 else ""


def log(entry):
    if not LOG:
        return
    with open(LOG, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry, ensure_ascii=False) + "\n")


def send(message):
    body = json.dumps(message).encode("utf-8")
    sys.stdout.buffer.write(
        b"Content-Length: " + str(len(body)).encode("ascii") + b"\r\n\r\n" + body
    )
    sys.stdout.buffer.flush()


def read_message():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    if length is None:
        return None
    body = b""
    while len(body) < length:
        chunk = sys.stdin.buffer.read(length - len(body))
        if not chunk:
            return None
        body += chunk
    return json.loads(body.decode("utf-8"))


def sample_range():
    return {
        "start": {"line": 1, "character": 2},
        "end": {"line": 1, "character": 8},
    }


def diagnostic(message):
    return {
        "range": sample_range(),
        "severity": 1,
        "source": "mock",
        "message": message,
    }


log({"_event": "startup", "env": os.environ.get("MOROS_LSP_TEST_ENV")})
if STDERR_TEXT:
    sys.stderr.write(STDERR_TEXT)
    sys.stderr.flush()

while True:
    message = read_message()
    if message is None:
        break
    log(message)
    method = message.get("method")
    request_id = message.get("id")
    params = message.get("params") or {}
    if method is None:
        continue

    if method == "initialize":
        if MODE == "hang-initialize":
            while True:
                time.sleep(1)
        if MODE == "initialize-error":
            send({
                "jsonrpc": "2.0",
                "id": request_id,
                "error": {"code": -32603, "message": "init boom"},
            })
            continue
        capabilities = {
            "definitionProvider": True,
            "referencesProvider": True,
            "renameProvider": True,
        }
        if MODE == "pull":
            capabilities["diagnosticProvider"] = {
                "interFileDependencies": False,
                "workspaceDiagnostics": False,
            }
        send({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {"capabilities": capabilities},
        })
    elif method == "initialized":
        continue
    elif method == "workspace/didChangeConfiguration":
        continue
    elif method == "textDocument/didOpen":
        doc = params.get("textDocument", {})
        uri = doc.get("uri", "")
        text = doc.get("text", "")
        version = doc.get("version", 1)
        if MODE in ("push", "pull", "hang-request"):
            send({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {
                    "uri": uri,
                    "version": version,
                    "diagnostics": [diagnostic("sample diagnostic")],
                },
            })
        elif MODE == "stale-then-fresh":
            message_text = "sample diagnostic" if "value = 1" in text else "opened diagnostic"
            send({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {
                    "uri": uri,
                    "version": version,
                    "diagnostics": [diagnostic(message_text)],
                },
            })
    elif method == "textDocument/didChange":
        doc = params.get("textDocument", {})
        uri = doc.get("uri", "")
        version = doc.get("version", 1)
        changes = params.get("contentChanges") or []
        text = changes[0].get("text", "") if changes else ""
        if MODE == "push":
            message_text = "updated diagnostic" if "value = 2" in text else "sample diagnostic"
            send({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {
                    "uri": uri,
                    "version": version,
                    "diagnostics": [diagnostic(message_text)],
                },
            })
        elif MODE == "stale-then-fresh":
            send({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {
                    "uri": uri,
                    "version": 1,
                    "diagnostics": [diagnostic("stale diagnostic")],
                },
            })
            time.sleep(0.15)
            send({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {
                    "uri": uri,
                    "version": 2,
                    "diagnostics": [diagnostic("fresh diagnostic")],
                },
            })
    elif method == "textDocument/definition":
        if MODE == "hang-request":
            continue
        if MODE == "server-error":
            send({
                "jsonrpc": "2.0",
                "id": request_id,
                "error": {"code": -32601, "message": "Method not found"},
            })
            continue
        uri = params.get("textDocument", {}).get("uri", "")
        send({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": [{"uri": uri, "range": sample_range()}],
        })
    elif method == "textDocument/references":
        if MODE == "server-error":
            send({
                "jsonrpc": "2.0",
                "id": request_id,
                "error": {"code": -32603},
            })
            continue
        uri = params.get("textDocument", {}).get("uri", "")
        send({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": [
                {"uri": uri, "range": sample_range()},
                {
                    "uri": uri,
                    "range": {
                        "start": {"line": 2, "character": 0},
                        "end": {"line": 2, "character": 5},
                    },
                },
            ],
        })
    elif method == "textDocument/rename":
        uri = params.get("textDocument", {}).get("uri", "")
        new_name = params.get("newName", "")
        send({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {
                "changes": {
                    uri: [{"range": sample_range(), "newText": new_name}]
                }
            },
        })
    elif method == "textDocument/diagnostic":
        send({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {
                "kind": "full",
                "items": [diagnostic("pulled diagnostic")],
            },
        })
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": request_id, "result": None})
    elif method == "exit":
        break
    else:
        if request_id is not None:
            send({
                "jsonrpc": "2.0",
                "id": request_id,
                "error": {"code": -32601, "message": "Method not found"},
            })
"#;

struct MockServer {
    _temp: TempDir,
    project_root: PathBuf,
    log_path: PathBuf,
    server: LspServerConfig,
}

impl MockServer {
    fn options(&self, timeout_ms: u64) -> LspClientOptions {
        LspClientOptions::new(self.server.clone(), &self.project_root, timeout_ms)
    }

    fn uri(&self) -> String {
        to_lsp_uri(&self.project_root.join("src").join("index.ts"))
    }

    fn log(&self) -> Vec<Value> {
        read_log(&self.log_path)
    }
}

#[derive(Clone, Default)]
struct WarningLog(Arc<Mutex<Vec<String>>>);

impl WarningLog {
    fn callback(&self) -> impl Fn(String) + Send + Sync + 'static {
        let messages = Arc::clone(&self.0);
        move |message| messages.lock().unwrap().push(message)
    }

    fn messages(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

fn python_executable() -> String {
    static PYTHON: OnceLock<String> = OnceLock::new();
    PYTHON
        .get_or_init(|| {
            let candidates: &[&str] = if cfg!(windows) {
                &["python", "python3"]
            } else {
                &["python3", "python"]
            };
            for candidate in candidates {
                if let Ok(output) = std::process::Command::new(candidate)
                    .args(["-c", "import sys; print(sys.executable)"])
                    .output()
                    && output.status.success()
                {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                    if !path.is_empty() {
                        return path;
                    }
                }
            }
            panic!("Python 3 is required to run LSP mock server tests");
        })
        .clone()
}

fn mock_server(mode: &str, stderr_text: &str) -> MockServer {
    let temp = tempdir().unwrap();
    let project_root = temp.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let log_path = temp.path().join("lsp.log");
    let script_path = temp.path().join("mock_lsp_server.py");
    std::fs::write(&script_path, MOCK_SERVER).unwrap();
    let server = LspServerConfig {
        id: "test-server".to_owned(),
        language_ids: vec!["typescript".to_owned()],
        extensions: vec![".ts".to_owned()],
        command: python_executable(),
        args: vec![
            script_path.to_string_lossy().into_owned(),
            mode.to_owned(),
            log_path.to_string_lossy().into_owned(),
            stderr_text.to_owned(),
        ],
        initialization_options: None,
        settings: None,
    };
    MockServer {
        _temp: temp,
        project_root,
        log_path,
        server,
    }
}

fn read_log(path: &Path) -> Vec<Value> {
    let contents = std::fs::read_to_string(path).unwrap_or_default();
    contents
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn method_is(method: &str) -> impl Fn(&Value) -> bool + '_ {
    move |entry: &Value| entry.get("method").and_then(Value::as_str) == Some(method)
}

fn requests_with_method<'a>(log: &'a [Value], method: &str) -> Vec<&'a Value> {
    log.iter()
        .filter(|entry| method_is(method)(entry) && entry.get("id").is_some())
        .collect()
}

async fn wait_for_method(path: &Path, method: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(entry) = read_log(path)
            .into_iter()
            .find(|entry| method_is(method)(entry))
        {
            return entry;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for method {method}; log: {:#?}",
            read_log(path)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_for_predicate(path: &Path, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(entry) = read_log(path).into_iter().find(&predicate) {
            return entry;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for log entry; log: {:#?}",
            read_log(path)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn tool_trait_adapter_exposes_client() {
    let mock = mock_server("push", "");
    let concrete = Arc::new(LspClient::new(mock.options(2_000)));
    let tool: Arc<dyn ToolLspClient> = concrete.clone();
    let uri = mock.uri();
    tool.sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();
    let definitions = tool.definition(&uri, 1, 2, None).await.unwrap();
    assert_eq!(definitions.len(), 1);
    let references = tool.references(&uri, 1, 2, true, None).await.unwrap();
    assert_eq!(references.len(), 2);
    let diagnostics = tool.diagnostics(&uri, None).await.unwrap();
    assert_eq!(diagnostics[0].message, "sample diagnostic");
    let edit = tool.rename(&uri, 1, 2, "adapter", None).await.unwrap();
    assert_eq!(
        edit.changes.as_ref().unwrap().get(&uri).unwrap()[0].new_text,
        "adapter"
    );

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let error = tool
        .definition(&uri, 1, 2, Some(&cancelled))
        .await
        .unwrap_err();
    assert_eq!(error, "LSP request aborted");
    concrete.close().await;
    assert!(!concrete.is_running());
}

#[tokio::test]
async fn full_flow_handshake_sync_requests_diagnostics_and_close() {
    let mock = mock_server("push", "");
    let mut server = mock.server.clone();
    server.initialization_options = Some(json!({"experiment": true}).as_object().unwrap().clone());
    server.settings = Some(
        json!({"typescript": {"inlayHints": true}})
            .as_object()
            .unwrap()
            .clone(),
    );
    let warnings = WarningLog::default();
    let options = LspClientOptions::new(server, &mock.project_root, 2_000)
        .with_on_warning(warnings.callback());
    let client = LspClient::new(options);
    let uri = mock.uri();
    assert!(!client.is_running());

    let text1 = "const value = 1;\nvalue;\n";
    client
        .sync_document(&uri, "typescript", text1, None)
        .await
        .unwrap();
    assert!(client.is_running());

    let definitions = client.definition(&uri, 1, 2, None).await.unwrap();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].uri, uri);
    assert_eq!(definitions[0].range.start.line, 1);
    assert_eq!(definitions[0].range.start.character, 2);
    assert_eq!(definitions[0].range.end.line, 1);
    assert_eq!(definitions[0].range.end.character, 8);

    let references = client.references(&uri, 1, 2, true, None).await.unwrap();
    assert_eq!(references.len(), 2);
    assert_eq!(references[1].range.start.line, 2);

    let edit = client.rename(&uri, 1, 2, "renamed", None).await.unwrap();
    let edits = edit.changes.as_ref().unwrap().get(&uri).unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].new_text, "renamed");

    let diagnostics = client.diagnostics(&uri, None).await.unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "sample diagnostic");

    client
        .sync_document(&uri, "typescript", text1, None)
        .await
        .unwrap();
    let text2 = "const value = 2;\nvalue;\n";
    client
        .sync_document(&uri, "typescript", text2, None)
        .await
        .unwrap();
    let diagnostics = client.diagnostics(&uri, None).await.unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "updated diagnostic");

    client.close().await;
    assert!(!client.is_running());
    client.close().await;

    let log = mock.log();
    let initialize = requests_with_method(&log, "initialize");
    assert_eq!(initialize.len(), 1);
    let params = &initialize[0]["params"];
    assert_eq!(params["processId"], json!(std::process::id()));
    let root_uri = to_lsp_uri(&mock.project_root);
    assert_eq!(params["rootUri"], json!(root_uri));
    assert_eq!(
        params["workspaceFolders"],
        json!([{"uri": root_uri, "name": "project"}])
    );
    assert_eq!(params["initializationOptions"], json!({"experiment": true}));
    assert_eq!(
        params["capabilities"]["textDocument"]["diagnostic"]["dynamicRegistration"],
        json!(false)
    );
    assert_eq!(
        params["capabilities"]["textDocument"]["definition"]["linkSupport"],
        json!(true)
    );

    let methods: Vec<&str> = log
        .iter()
        .filter_map(|entry| entry.get("method").and_then(Value::as_str))
        .collect();
    let initialize_pos = methods
        .iter()
        .position(|method| *method == "initialize")
        .unwrap();
    let initialized_pos = methods
        .iter()
        .position(|method| *method == "initialized")
        .unwrap();
    let settings_pos = methods
        .iter()
        .position(|method| *method == "workspace/didChangeConfiguration")
        .unwrap();
    assert!(initialize_pos < initialized_pos && initialized_pos < settings_pos);
    let settings_notification = log
        .iter()
        .find(|entry| method_is("workspace/didChangeConfiguration")(entry))
        .unwrap();
    assert_eq!(
        settings_notification["params"]["settings"],
        json!({"typescript": {"inlayHints": true}})
    );
    assert_eq!(
        methods
            .iter()
            .filter(|method| **method == "textDocument/didOpen")
            .count(),
        1
    );
    let did_changes: Vec<&Value> = log
        .iter()
        .filter(|entry| method_is("textDocument/didChange")(entry))
        .collect();
    assert_eq!(did_changes.len(), 1);
    assert_eq!(
        did_changes[0]["params"]["textDocument"]["version"],
        json!(2)
    );
    assert_eq!(
        did_changes[0]["params"]["contentChanges"][0]["text"],
        json!(text2)
    );
    let did_open = log
        .iter()
        .find(|entry| method_is("textDocument/didOpen")(entry))
        .unwrap();
    assert_eq!(did_open["params"]["textDocument"]["version"], json!(1));
    assert_eq!(
        did_open["params"]["textDocument"]["languageId"],
        json!("typescript")
    );
    assert_eq!(did_open["params"]["textDocument"]["text"], json!(text1));
    assert!(methods.contains(&"textDocument/definition"));
    assert!(methods.contains(&"textDocument/references"));
    assert!(methods.contains(&"textDocument/rename"));
    let shutdown = requests_with_method(&log, "shutdown");
    assert_eq!(shutdown.len(), 1);
    assert_eq!(shutdown[0]["params"], Value::Null);
    assert_eq!(
        methods.iter().filter(|method| **method == "exit").count(),
        1
    );
    assert!(
        warnings.messages().is_empty(),
        "unexpected warnings: {:?}",
        warnings.messages()
    );
}

#[tokio::test]
async fn stderr_warning_truncates_and_env_replaces() {
    let stderr_text = format!("{}   \n", "x".repeat(350));
    let mock = mock_server("push", &stderr_text);
    let warnings = WarningLog::default();
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.insert("MOROS_LSP_TEST_ENV".to_owned(), "from-options".to_owned());
    let options = mock
        .options(2_000)
        .with_env(env)
        .with_on_warning(warnings.callback());
    let client = LspClient::new(options);
    client.start().await.unwrap();

    let expected_warning = format!("LSP test-server: {}", "x".repeat(300));
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if warnings.messages().contains(&expected_warning) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "warnings were {:?}",
            warnings.messages()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let startup = wait_for_predicate(&mock.log_path, |entry| {
        entry.get("_event").and_then(Value::as_str) == Some("startup")
    })
    .await;
    assert_eq!(startup["env"], json!("from-options"));
    let log = mock.log();
    let initialize = requests_with_method(&log, "initialize");
    assert_eq!(initialize.len(), 1);
    assert!(
        !initialize[0]["params"]
            .as_object()
            .unwrap()
            .contains_key("initializationOptions")
    );
    assert_eq!(warnings.messages(), vec![expected_warning]);
    client.close().await;
}

#[tokio::test]
async fn push_diagnostics_wait_timeout_and_abort() {
    let mock = mock_server("delayed-diagnostics", "");
    let client = LspClient::new(mock.options(1_000));
    let uri = mock.uri();
    client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();

    let started = Instant::now();
    let diagnostics = client.diagnostics(&uri, None).await.unwrap();
    let elapsed = started.elapsed();
    assert!(diagnostics.is_empty());
    assert!(elapsed >= Duration::from_millis(800), "elapsed {elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "elapsed {elapsed:?}");

    let token = CancellationToken::new();
    let cancel_token = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel_token.cancel();
    });
    let started = Instant::now();
    let error = client.diagnostics(&uri, Some(&token)).await.unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(error, LspClientError::Aborted);
    assert!(elapsed < Duration::from_secs(1), "elapsed {elapsed:?}");
    client.close().await;
}

#[tokio::test]
async fn versioned_diagnostics_ignore_stale_push_until_current_version() {
    let mock = mock_server("stale-then-fresh", "");
    let client = LspClient::new(mock.options(2_000));
    let uri = mock.uri();
    client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();
    let diagnostics = client.diagnostics(&uri, None).await.unwrap();
    assert_eq!(diagnostics[0].message, "sample diagnostic");

    client
        .sync_document(&uri, "typescript", "const value = 2;\n", None)
        .await
        .unwrap();
    wait_for_method(&mock.log_path, "textDocument/didChange").await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    let started = Instant::now();
    let diagnostics = client.diagnostics(&uri, None).await.unwrap();
    assert_eq!(diagnostics[0].message, "fresh diagnostic");
    assert!(started.elapsed() < Duration::from_secs(1));
    client.close().await;
}

#[tokio::test]
async fn pull_diagnostics_uses_text_document_diagnostic_when_advertised() {
    let mock = mock_server("pull", "");
    let client = LspClient::new(mock.options(2_000));
    let uri = mock.uri();
    client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();
    let diagnostics = client.diagnostics(&uri, None).await.unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "pulled diagnostic");
    client.close().await;

    let log = mock.log();
    let pull_requests = requests_with_method(&log, "textDocument/diagnostic");
    assert_eq!(pull_requests.len(), 1);
    assert_eq!(
        pull_requests[0]["params"]["textDocument"]["uri"],
        json!(uri)
    );
    let initialize = requests_with_method(&log, "initialize");
    assert_eq!(initialize.len(), 1);
    assert!(
        !initialize[0]["params"]
            .as_object()
            .unwrap()
            .contains_key("initializationOptions")
    );
}

#[tokio::test]
async fn request_timeout_sends_cancel_and_abort_returns_aborted() {
    let mock = mock_server("hang-request", "");
    let client = LspClient::new(mock.options(1_000));
    let uri = mock.uri();
    client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();

    let error = client.definition(&uri, 1, 2, None).await.unwrap_err();
    assert_eq!(
        error,
        LspClientError::Timeout("textDocument/definition".to_owned())
    );
    assert_eq!(error.to_string(), "LSP textDocument/definition timed out");
    let cancel_entry = wait_for_method(&mock.log_path, "$/cancelRequest").await;
    let log = mock.log();
    let definition_request = requests_with_method(&log, "textDocument/definition")[0];
    let definition_id = definition_request["id"].clone();
    assert_eq!(cancel_entry["params"]["id"], definition_id);

    let token = CancellationToken::new();
    let cancel_token = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel_token.cancel();
    });
    let started = Instant::now();
    let error = client
        .definition(&uri, 1, 2, Some(&token))
        .await
        .unwrap_err();
    assert_eq!(error, LspClientError::Aborted);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "elapsed {:?}",
        started.elapsed()
    );
    wait_for_predicate(&mock.log_path, |entry| {
        method_is("$/cancelRequest")(entry)
            && entry.get("params").and_then(|params| params.get("id")) != Some(&definition_id)
    })
    .await;

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let before_count = requests_with_method(&mock.log(), "textDocument/definition").len();
    let error = client
        .definition(&uri, 1, 2, Some(&cancelled))
        .await
        .unwrap_err();
    assert_eq!(error, LspClientError::Aborted);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        requests_with_method(&mock.log(), "textDocument/definition").len(),
        before_count
    );
    client.close().await;
}

#[tokio::test]
async fn jsonrpc_errors_spawn_failures_and_init_cleanup() {
    let mock = mock_server("server-error", "");
    let client = LspClient::new(mock.options(2_000));
    let uri = mock.uri();
    client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();
    let error = client.definition(&uri, 1, 2, None).await.unwrap_err();
    assert_eq!(
        error,
        LspClientError::ServerError("Method not found".to_owned())
    );
    assert_eq!(error.to_string(), "Method not found");
    let error = client
        .references(&uri, 1, 2, false, None)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        LspClientError::ServerError("LSP request failed".to_owned())
    );
    let edit = client.rename(&uri, 1, 2, "renamed", None).await.unwrap();
    assert_eq!(
        edit.changes.as_ref().unwrap().get(&uri).unwrap()[0].new_text,
        "renamed"
    );
    client.close().await;

    let mut missing_server = mock.server.clone();
    missing_server.command = if cfg!(windows) {
        "moros-definitely-missing-lsp.exe".to_owned()
    } else {
        "moros-definitely-missing-lsp".to_owned()
    };
    missing_server.args.clear();
    let missing = LspClient::new(LspClientOptions::new(
        missing_server,
        &mock.project_root,
        500,
    ));
    let error = missing.start().await.unwrap_err();
    match &error {
        LspClientError::SpawnFailed(message) => assert!(
            message.contains("LSP test-server failed to start"),
            "message: {message}"
        ),
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(!missing.is_running());
    missing.close().await;

    let error_mock = mock_server("initialize-error", "");
    let error_client = LspClient::new(error_mock.options(1_000));
    let error = error_client.start().await.unwrap_err();
    assert_eq!(error, LspClientError::ServerError("init boom".to_owned()));
    assert!(!error_client.is_running());
    error_client.close().await;

    let hang_mock = mock_server("hang-initialize", "");
    let hang_client = LspClient::new(hang_mock.options(200));
    let started = Instant::now();
    let error = hang_client.start().await.unwrap_err();
    assert_eq!(error, LspClientError::Timeout("initialize".to_owned()));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!hang_client.is_running());
    hang_client.close().await;

    let cancel_mock = mock_server("push", "");
    let cancel_client = LspClient::new(cancel_mock.options(1_000));
    let token = CancellationToken::new();
    token.cancel();
    let cancel_uri = cancel_mock.uri();
    let error = cancel_client
        .definition(&cancel_uri, 0, 0, Some(&token))
        .await
        .unwrap_err();
    assert_eq!(error, LspClientError::Aborted);
    assert!(!cancel_client.is_running());
    assert!(!cancel_mock.log_path.exists());
    cancel_client.close().await;
}

#[tokio::test]
async fn close_rejects_pending_requests_with_closed() {
    let mock = mock_server("hang-request", "");
    let client = Arc::new(LspClient::new(mock.options(5_000)));
    let uri = mock.uri();
    client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();

    let pending_client = Arc::clone(&client);
    let pending_uri = uri.clone();
    let pending =
        tokio::spawn(async move { pending_client.definition(&pending_uri, 1, 2, None).await });
    wait_for_method(&mock.log_path, "textDocument/definition").await;
    client.close().await;
    let result = pending.await.unwrap();
    assert_eq!(result, Err(LspClientError::Closed));
    assert!(!client.is_running());

    let log = mock.log();
    assert_eq!(requests_with_method(&log, "shutdown").len(), 1);
    assert!(log.iter().any(|entry| method_is("exit")(entry)));
    client.close().await;

    let after_close = client.definition(&uri, 1, 2, None).await.unwrap_err();
    assert!(
        matches!(
            after_close,
            LspClientError::NotRunning
                | LspClientError::WriteFailed(_)
                | LspClientError::Closed
                | LspClientError::Exited(_)
        ),
        "unexpected error: {after_close:?}"
    );
}
