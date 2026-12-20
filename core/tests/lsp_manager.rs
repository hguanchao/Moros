use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use moros_core::lsp::{LspManager, LspManagerOptions, to_lsp_uri};
use moros_core::tools::LspManager as ToolLspManager;
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};
use tokio::sync::Semaphore;

const MOCK_SERVER: &str = r#"
import json
import os
import sys

LOG = sys.argv[1]


def log(entry):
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


log({"_event": "startup", "env": os.environ.get("MOROS_LSP_MANAGER_ENV")})
sys.stderr.write("manager stderr\n")
sys.stderr.flush()

while True:
    message = read_message()
    if message is None:
        break
    log(message)
    method = message.get("method")
    request_id = message.get("id")
    params = message.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": request_id, "result": {"capabilities": {}}})
    elif method == "textDocument/definition":
        uri = params.get("textDocument", {}).get("uri", "")
        send(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "result": [
                    {
                        "uri": uri,
                        "range": {
                            "start": {"line": 1, "character": 2},
                            "end": {"line": 1, "character": 8},
                        },
                    }
                ],
            }
        )
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": request_id, "result": None})
    elif method == "exit":
        break
"#;

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::create_dir_all(project.join(".moros")).unwrap();
        Self {
            _temp: temp,
            root,
            home,
            project,
        }
    }

    fn write_user_config(&self, value: &Value) {
        write_json(&self.home.join(".moros").join("lsp.json"), value);
    }

    fn write_project_config(&self, value: &Value) {
        write_json(&self.project.join(".moros").join("lsp.json"), value);
    }

    fn file_text(&self, relative: &str) -> String {
        self.project.join(relative).to_string_lossy().into_owned()
    }

    fn options(&self, max_results: usize) -> LspManagerOptions {
        LspManagerOptions::new(&self.home, &self.project, 1_000, max_results)
    }
}

fn write_json(path: &Path, value: &Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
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

fn write_mock_script(root: &Path) -> (PathBuf, PathBuf) {
    let script_path = root.join("mock_lsp_server.py");
    let log_path = root.join("manager_lsp.log");
    std::fs::write(&script_path, MOCK_SERVER).unwrap();
    (script_path, log_path)
}

fn mock_server_json(script_path: &Path, log_path: &Path) -> Value {
    json!({
        "id": "test-server",
        "languageIds": ["typescript"],
        "extensions": [".ts"],
        "command": python_executable(),
        "args": [
            script_path.to_string_lossy(),
            log_path.to_string_lossy()
        ]
    })
}

fn read_log(path: &Path) -> Vec<Value> {
    let contents = std::fs::read_to_string(path).unwrap_or_default();
    contents
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

trait ResultExt<T> {
    fn unwrap_error(self) -> String;
}

impl<T> ResultExt<T> for Result<T, String> {
    fn unwrap_error(self) -> String {
        match self {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        }
    }
}

async fn wait_until(description: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn selection_defaults_custom_extension_and_errors() {
    let fixture = Fixture::new();
    fixture.write_user_config(&json!({"servers": []}));
    let manager = LspManager::new(fixture.options(12));
    assert_eq!(manager.max_results(), 12);

    let context = manager
        .for_file(&fixture.file_text("src/index.ts"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "typescript");
    assert_eq!(context.language_id, "typescript");
    let context = manager
        .for_file(&fixture.file_text("src/view.tsx"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "typescript");
    assert_eq!(context.language_id, "typescriptreact");
    let context = manager
        .for_file(&fixture.file_text("src/app.py"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "python");
    assert_eq!(context.language_id, "python");
    let context = manager
        .for_file(&fixture.file_text("src/lib.rs"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "rust");
    assert_eq!(context.language_id, "rust");

    let no_extension = if cfg!(windows) {
        r"C:\moros-lsp-test\README"
    } else {
        "/moros-lsp-test/README"
    };
    let expected_absolute = std::path::absolute(no_extension).unwrap();
    assert_eq!(
        manager.for_file(no_extension).await.unwrap_error(),
        format!(
            "No LSP language mapping for {}",
            expected_absolute.display()
        )
    );
    assert_eq!(
        manager
            .for_file(&fixture.file_text("notes.txt"))
            .await
            .unwrap_error(),
        "No LSP server configured for .txt"
    );
    manager.close().await;

    let fixture = Fixture::new();
    fixture.write_user_config(&json!({
        "defaults": false,
        "servers": [
            {
                "id": "python-ts-ext",
                "languageIds": ["python"],
                "extensions": [".ts"],
                "command": "a-lsp",
                "args": []
            },
            {
                "id": "typescript",
                "languageIds": ["typescript"],
                "extensions": [".py"],
                "command": "b-lsp",
                "args": []
            },
            {
                "id": "foo",
                "languageIds": [],
                "extensions": [".FOO"],
                "command": "foo-lsp",
                "args": []
            }
        ]
    }));
    let manager = LspManager::new(fixture.options(10));
    let context = manager
        .for_file(&fixture.file_text("src/main.ts"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "python-ts-ext");
    assert_eq!(context.language_id, "typescript");
    let context = manager
        .for_file(&fixture.file_text("src/main.FOO"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "foo");
    assert_eq!(context.language_id, ".foo");
    assert_eq!(
        manager
            .for_file(&fixture.file_text("src/main.rs"))
            .await
            .unwrap_error(),
        "No LSP server configured for rust"
    );
    manager.close().await;

    let fixture = Fixture::new();
    fixture.write_user_config(&json!({"enabled": false, "servers": []}));
    let manager = LspManager::new(fixture.options(10));
    assert_eq!(
        manager
            .for_file(&fixture.file_text("src/main.ts"))
            .await
            .unwrap_error(),
        "LSP is disabled"
    );
    manager.close().await;
}

#[tokio::test]
async fn trust_gating_merges_overrides_and_warns_once() {
    let fixture = Fixture::new();
    fixture.write_user_config(&json!({
        "defaults": false,
        "servers": [{
            "id": "user",
            "languageIds": ["typescript"],
            "extensions": [".ts"],
            "command": "user-cmd",
            "args": []
        }]
    }));
    fixture.write_project_config(&json!({
        "defaults": false,
        "servers": [
            {
                "id": "project",
                "languageIds": ["python"],
                "extensions": [".py"],
                "command": "project-cmd",
                "args": []
            },
            {
                "id": "user",
                "languageIds": ["typescript"],
                "extensions": [".ts"],
                "command": "user-overridden",
                "args": []
            }
        ]
    }));

    let untrusted_calls = Arc::new(AtomicUsize::new(0));
    let untrusted_root = Arc::new(Mutex::new(None));
    let calls = Arc::clone(&untrusted_calls);
    let seen_root = Arc::clone(&untrusted_root);
    let manager = LspManager::new(fixture.options(10).with_is_trusted(move |root| {
        let calls = Arc::clone(&calls);
        let seen_root = Arc::clone(&seen_root);
        let root = root.to_path_buf();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            *seen_root.lock().unwrap() = Some(root);
            Ok(false)
        }
    }));
    let context = manager
        .for_file(&fixture.file_text("src/main.ts"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "user");
    assert_eq!(context.server.command, "user-cmd");
    assert_eq!(
        manager
            .for_file(&fixture.file_text("src/main.py"))
            .await
            .unwrap_error(),
        "No LSP server configured for python"
    );
    assert_eq!(untrusted_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        untrusted_root.lock().unwrap().as_deref(),
        Some(fixture.project.as_path())
    );
    manager.close().await;

    let trusted_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&trusted_calls);
    let manager = LspManager::new(fixture.options(10).with_is_trusted(move |_root| {
        let calls = Arc::clone(&calls);
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(true)
        }
    }));
    let context = manager
        .for_file(&fixture.file_text("src/main.ts"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "user");
    assert_eq!(context.server.command, "user-overridden");
    let context = manager
        .for_file(&fixture.file_text("src/main.py"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "project");
    assert_eq!(context.server.command, "project-cmd");
    assert_eq!(trusted_calls.load(Ordering::SeqCst), 1);
    manager.close().await;

    let fixture = Fixture::new();
    let invalid_path = fixture.home.join(".moros").join("lsp.json");
    std::fs::write(&invalid_path, "{ not-json").unwrap();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&warnings);
    let manager = LspManager::new(
        fixture
            .options(10)
            .with_on_warning(move |message| captured.lock().unwrap().push(message)),
    );
    assert_eq!(
        manager
            .for_file(&fixture.file_text("src/main.ts"))
            .await
            .unwrap_error(),
        "No LSP server configured for typescript"
    );
    assert_eq!(
        manager
            .for_file(&fixture.file_text("src/main.rs"))
            .await
            .unwrap_error(),
        "No LSP server configured for rust"
    );
    let warnings = warnings.lock().unwrap().clone();
    assert_eq!(warnings.len(), 1, "warnings: {warnings:?}");
    assert!(
        warnings[0].starts_with("Invalid LSP config "),
        "warning: {}",
        warnings[0]
    );
    assert!(warnings[0].contains(&invalid_path.to_string_lossy().into_owned()));
    manager.close().await;
}

#[tokio::test]
async fn concurrent_for_file_dedupes_config_load_and_client_creation() {
    let fixture = Fixture::new();
    fixture.write_user_config(&json!({
        "defaults": false,
        "servers": [{
            "id": "ts",
            "languageIds": ["typescript"],
            "extensions": [".ts"],
            "command": "ts-lsp",
            "args": []
        }]
    }));
    let entered = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let entered_callback = Arc::clone(&entered);
    let release_callback = Arc::clone(&release);
    let calls_callback = Arc::clone(&calls);
    let manager = Arc::new(LspManager::new(fixture.options(10).with_is_trusted(
        move |_root| {
            let entered = Arc::clone(&entered_callback);
            let release = Arc::clone(&release_callback);
            let calls = Arc::clone(&calls_callback);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                entered.add_permits(1);
                let permit = release.acquire().await.map_err(|error| error.to_string())?;
                permit.forget();
                Ok(true)
            }
        },
    )));

    let first_path = fixture.file_text("src/a.ts");
    let first_manager = Arc::clone(&manager);
    let first = tokio::spawn(async move { first_manager.for_file(&first_path).await });
    let permit = entered.acquire().await.unwrap();
    permit.forget();

    let mut rest = Vec::new();
    for index in 0..5 {
        let path = fixture.file_text(&format!("src/f{index}.ts"));
        let manager = Arc::clone(&manager);
        rest.push(tokio::spawn(async move { manager.for_file(&path).await }));
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    release.add_permits(1);

    let first_context = first.await.unwrap().unwrap();
    assert_eq!(first_context.server.id, "ts");
    assert_eq!(first_context.language_id, "typescript");
    for task in rest {
        let context = task.await.unwrap().unwrap();
        assert_eq!(context.server.id, "ts");
        assert_eq!(context.language_id, "typescript");
        assert!(Arc::ptr_eq(&first_context.client, &context.client));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    manager.close().await;
}

#[tokio::test]
async fn close_during_config_load_prevents_client_creation() {
    let fixture = Fixture::new();
    fixture.write_user_config(&json!({
        "defaults": false,
        "servers": [{
            "id": "ts",
            "languageIds": ["typescript"],
            "extensions": [".ts"],
            "command": "ts-lsp",
            "args": []
        }]
    }));
    let entered = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let entered_callback = Arc::clone(&entered);
    let release_callback = Arc::clone(&release);
    let calls_callback = Arc::clone(&calls);
    let manager = Arc::new(LspManager::new(fixture.options(10).with_is_trusted(
        move |_root| {
            let entered = Arc::clone(&entered_callback);
            let release = Arc::clone(&release_callback);
            let calls = Arc::clone(&calls_callback);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                entered.add_permits(1);
                let permit = release.acquire().await.map_err(|error| error.to_string())?;
                permit.forget();
                Ok(true)
            }
        },
    )));

    let path = fixture.file_text("src/main.ts");
    let task_manager = Arc::clone(&manager);
    let task = tokio::spawn(async move { task_manager.for_file(&path).await });
    let permit = entered.acquire().await.unwrap();
    permit.forget();
    manager.close().await;
    release.add_permits(1);

    assert_eq!(task.await.unwrap().unwrap_error(), "LSP manager is closed");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        manager
            .for_file(&fixture.file_text("src/main.ts"))
            .await
            .unwrap_error(),
        "LSP manager is closed"
    );
    manager.close().await;
}

#[tokio::test]
async fn close_is_idempotent_and_closes_running_clients() {
    let fixture = Fixture::new();
    let (script_path, log_path) = write_mock_script(&fixture.root);
    fixture.write_user_config(&json!({
        "defaults": false,
        "servers": [mock_server_json(&script_path, &log_path)]
    }));
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.insert(
        "MOROS_LSP_MANAGER_ENV".to_owned(),
        "from-manager".to_owned(),
    );
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&warnings);
    let manager = LspManager::new(
        fixture
            .options(10)
            .with_env(env)
            .with_on_warning(move |message| captured.lock().unwrap().push(message)),
    );
    let file = fixture.file_text("src/main.ts");
    let context = manager.for_file(&file).await.unwrap();
    assert_eq!(context.server.id, "test-server");
    assert!(!context.client.is_running());

    let uri = to_lsp_uri(Path::new(&file));
    context
        .client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();
    assert!(context.client.is_running());
    let definitions = context.client.definition(&uri, 0, 0, None).await.unwrap();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].uri, uri);
    assert_eq!(definitions[0].range.start.line, 1);
    wait_until("startup log", || {
        read_log(&log_path)
            .iter()
            .any(|entry| entry.get("_event").and_then(Value::as_str) == Some("startup"))
    })
    .await;
    let startup = read_log(&log_path)
        .into_iter()
        .find(|entry| entry.get("_event").and_then(Value::as_str) == Some("startup"))
        .unwrap();
    assert_eq!(startup["env"], json!("from-manager"));
    wait_until("stderr warning", || {
        warnings
            .lock()
            .unwrap()
            .contains(&"LSP test-server: manager stderr".to_owned())
    })
    .await;

    manager.close().await;
    assert!(!context.client.is_running());
    let log = read_log(&log_path);
    assert!(
        log.iter()
            .any(|entry| entry.get("method").and_then(Value::as_str) == Some("shutdown"))
    );
    assert!(
        log.iter()
            .any(|entry| entry.get("method").and_then(Value::as_str) == Some("exit"))
    );
    manager.close().await;
    assert_eq!(
        manager.for_file(&file).await.unwrap_error(),
        "LSP manager is closed"
    );
}

#[tokio::test]
async fn tool_manager_trait_adapter_returns_context_and_maps_errors() {
    let fixture = Fixture::new();
    let (script_path, log_path) = write_mock_script(&fixture.root);
    fixture.write_user_config(&json!({
        "defaults": false,
        "servers": [mock_server_json(&script_path, &log_path)]
    }));
    let concrete = Arc::new(LspManager::new(fixture.options(7)));
    let trait_manager: Arc<dyn ToolLspManager> = concrete.clone();
    assert_eq!(trait_manager.max_results(), 7);

    let file = fixture.file_text("src/main.ts");
    let concrete_context = concrete.for_file(&file).await.unwrap();
    let context = trait_manager.for_file(&file).await.unwrap();
    assert_eq!(context.language_id, "typescript");
    let uri = to_lsp_uri(Path::new(&file));
    context
        .client
        .sync_document(&uri, "typescript", "const value = 1;\n", None)
        .await
        .unwrap();
    assert!(concrete_context.client.is_running());
    let definitions = context.client.definition(&uri, 0, 0, None).await.unwrap();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].uri, uri);
    assert_eq!(definitions[0].range.start.line, 1);
    assert_eq!(definitions[0].range.end.character, 8);

    concrete.close().await;
    assert!(!concrete_context.client.is_running());
    assert_eq!(
        trait_manager.for_file(&file).await.unwrap_error(),
        "LSP manager is closed"
    );
}
