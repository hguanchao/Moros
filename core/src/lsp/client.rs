//! 单个 language server 的 stdio JSON-RPC 客户端：按需启动、握手、文档同步、请求、诊断等待与关闭清理。
//!
//! 对应原 `packages/core/src/lsp/client.ts`。复用 `lsp/protocol` 的 Content-Length 分帧与结果解析，
//! 通过 `tools/builtins/lsp.rs` 定义的 `LspClient` trait 暴露给工具层。

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{OnceCell, oneshot, watch};
use tokio_util::sync::CancellationToken;

use crate::lsp::config::{LspServerConfig, LspWarningCallback};
use crate::lsp::protocol::{
    LspDiagnostic, LspLocation, LspMessageReader, LspProtocolError, LspWorkspaceEdit,
    parse_diagnostics, parse_locations, parse_workspace_edit, serialize_lsp_message, to_lsp_uri,
};
use crate::tools::ToolFuture;

const SHUTDOWN_REQUEST_TIMEOUT_MS: u64 = 500;
const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_millis(1_000);
const STDERR_WARNING_CHAR_LIMIT: usize = 300;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const STDOUT_CHUNK_BYTES: usize = 8 * 1024;
const STDERR_CHUNK_BYTES: usize = 4 * 1024;

/// `LspClient::new` 的选项，对应原 TS `LspClientOptions`。
#[derive(Clone)]
pub struct LspClientOptions {
    pub server: LspServerConfig,
    pub project_root: PathBuf,
    pub request_timeout_ms: u64,
    pub env: Option<HashMap<String, String>>,
    pub on_warning: Option<LspWarningCallback>,
}

impl LspClientOptions {
    pub fn new(
        server: LspServerConfig,
        project_root: impl Into<PathBuf>,
        request_timeout_ms: u64,
    ) -> Self {
        Self {
            server,
            project_root: project_root.into(),
            request_timeout_ms,
            env: None,
            on_warning: None,
        }
    }

    pub fn with_env(mut self, env: HashMap<String, String>) -> Self {
        self.env = Some(env);
        self
    }

    pub fn with_on_warning<F>(mut self, on_warning: F) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        self.on_warning = Some(Arc::new(on_warning));
        self
    }
}

/// 客户端错误；Display 关键文案对齐 TS `LspAbortError` 与各 `Error` 消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspClientError {
    Aborted,
    Timeout(String),
    ServerError(String),
    Closed,
    Exited(String),
    NotRunning,
    WriteFailed(String),
    SpawnFailed(String),
    Protocol(LspProtocolError),
}

impl fmt::Display for LspClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aborted => formatter.write_str("LSP request aborted"),
            Self::Timeout(method) => write!(formatter, "LSP {method} timed out"),
            Self::ServerError(message) => formatter.write_str(message),
            Self::Closed => formatter.write_str("LSP client closed"),
            Self::Exited(server_id) => write!(formatter, "LSP {server_id} exited"),
            Self::NotRunning => formatter.write_str("LSP server is not running"),
            Self::WriteFailed(message) => {
                write!(formatter, "LSP server is not running: {message}")
            }
            Self::SpawnFailed(message) => formatter.write_str(message),
            Self::Protocol(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for LspClientError {}

struct DiagnosticWaiter {
    key: u64,
    expected_version: u64,
    sender: oneshot::Sender<()>,
}

struct State {
    closed: bool,
    pending: HashMap<u64, oneshot::Sender<Result<Value, LspClientError>>>,
    diagnostics: HashMap<String, Vec<LspDiagnostic>>,
    diagnostic_versions: HashMap<String, u64>,
    diagnostic_waiters: HashMap<String, Vec<DiagnosticWaiter>>,
    document_versions: HashMap<String, u64>,
    document_texts: HashMap<String, String>,
    capabilities: Map<String, Value>,
    terminate_tx: Option<oneshot::Sender<()>>,
    exited_rx: Option<watch::Receiver<bool>>,
    supervisor: Option<tokio::task::AbortHandle>,
}

impl State {
    fn new() -> Self {
        Self {
            closed: false,
            pending: HashMap::new(),
            diagnostics: HashMap::new(),
            diagnostic_versions: HashMap::new(),
            diagnostic_waiters: HashMap::new(),
            document_versions: HashMap::new(),
            document_texts: HashMap::new(),
            capabilities: Map::new(),
            terminate_tx: None,
            exited_rx: None,
            supervisor: None,
        }
    }
}

struct Inner {
    options: LspClientOptions,
    state: Mutex<State>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    ready: OnceCell<Result<(), LspClientError>>,
    document_lock: tokio::sync::Mutex<()>,
    next_id: AtomicU64,
    waiter_seq: AtomicU64,
    running: AtomicBool,
}

impl Inner {
    fn new(options: LspClientOptions) -> Self {
        Self {
            options,
            state: Mutex::new(State::new()),
            stdin: tokio::sync::Mutex::new(None),
            ready: OnceCell::new(),
            document_lock: tokio::sync::Mutex::new(()),
            next_id: AtomicU64::new(1),
            waiter_seq: AtomicU64::new(1),
            running: AtomicBool::new(false),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn write_message(&self, message: &Value) -> Result<(), LspClientError> {
        let encoded = serialize_lsp_message(message);
        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(LspClientError::NotRunning);
        };
        stdin
            .write_all(encoded.as_bytes())
            .await
            .map_err(|error| LspClientError::WriteFailed(error.to_string()))?;
        stdin
            .flush()
            .await
            .map_err(|error| LspClientError::WriteFailed(error.to_string()))?;
        Ok(())
    }

    async fn send_notification(&self, method: &str, params: Value) -> Result<(), LspClientError> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.write_message(&message).await
    }

    fn emit_warning(&self, message: String) {
        if let Some(on_warning) = &self.options.on_warning {
            on_warning(message);
        }
    }

    fn fail_all(&self, error: LspClientError) {
        let senders: Vec<_> = {
            let mut state = self.lock_state();
            state.pending.drain().map(|(_, sender)| sender).collect()
        };
        for sender in senders {
            let _ = sender.send(Err(error.clone()));
        }
    }
}

struct PendingGuard {
    inner: Arc<Inner>,
    id: u64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        let mut state = self.inner.lock_state();
        state.pending.remove(&self.id);
    }
}

struct WaiterGuard {
    inner: Arc<Inner>,
    uri: String,
    key: u64,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let mut state = self.inner.lock_state();
        let mut remove_uri = false;
        if let Some(waiters) = state.diagnostic_waiters.get_mut(&self.uri) {
            waiters.retain(|waiter| waiter.key != self.key);
            remove_uri = waiters.is_empty();
        }
        if remove_uri {
            state.diagnostic_waiters.remove(&self.uri);
        }
    }
}

/// 单个 language server 的 stdio 客户端；按需启动、可并发请求、支持取消与关闭清理。
pub struct LspClient {
    inner: Arc<Inner>,
}

impl LspClient {
    pub fn new(options: LspClientOptions) -> Self {
        Self {
            inner: Arc::new(Inner::new(options)),
        }
    }

    pub fn is_running(&self) -> bool {
        self.inner.running.load(Ordering::Acquire)
    }

    /// 首次调用时启动 server 并完成 `initialize`/`initialized` 握手；结果（含失败）缓存。
    pub async fn start(&self) -> Result<(), LspClientError> {
        let result = self.inner.ready.get_or_init(|| self.initialize()).await;
        result.clone()
    }

    pub async fn sync_document(
        &self,
        uri: &str,
        language_id: &str,
        text: &str,
        signal: Option<&CancellationToken>,
    ) -> Result<(), LspClientError> {
        check_cancelled(signal)?;
        self.start().await?;
        check_cancelled(signal)?;

        let _document_guard = tokio::select! {
            guard = self.inner.document_lock.lock() => guard,
            _ = wait_cancelled(signal) => return Err(LspClientError::Aborted),
        };

        enum Update {
            Open,
            Change(u64),
            Unchanged,
        }

        let (update, previous_text, previous_version) = {
            let mut state = self.inner.lock_state();
            let previous_text = state.document_texts.get(uri).cloned();
            let previous_version = state.document_versions.get(uri).copied();
            let update = match previous_text.as_deref() {
                Some(previous) if previous == text => Update::Unchanged,
                Some(_) => {
                    let version = previous_version.unwrap_or(1) + 1;
                    state.document_versions.insert(uri.to_owned(), version);
                    state.document_texts.insert(uri.to_owned(), text.to_owned());
                    Update::Change(version)
                }
                None => {
                    state.document_versions.insert(uri.to_owned(), 1);
                    state.document_texts.insert(uri.to_owned(), text.to_owned());
                    Update::Open
                }
            };
            (update, previous_text, previous_version)
        };

        let result = match update {
            Update::Unchanged => return Ok(()),
            Update::Open => {
                self.inner
                    .send_notification(
                        "textDocument/didOpen",
                        json!({
                            "textDocument": {
                                "uri": uri,
                                "languageId": language_id,
                                "version": 1,
                                "text": text
                            }
                        }),
                    )
                    .await
            }
            Update::Change(version) => {
                self.inner
                    .send_notification(
                        "textDocument/didChange",
                        json!({
                            "textDocument": {"uri": uri, "version": version},
                            "contentChanges": [{"text": text}]
                        }),
                    )
                    .await
            }
        };

        if let Err(error) = result {
            let mut state = self.inner.lock_state();
            match previous_text {
                Some(previous_text) => {
                    state.document_texts.insert(uri.to_owned(), previous_text);
                    if let Some(previous_version) = previous_version {
                        state
                            .document_versions
                            .insert(uri.to_owned(), previous_version);
                    }
                }
                None => {
                    state.document_texts.remove(uri);
                    state.document_versions.remove(uri);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    pub async fn definition(
        &self,
        uri: &str,
        line: u64,
        character: u64,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<LspLocation>, LspClientError> {
        check_cancelled(signal)?;
        self.start().await?;
        check_cancelled(signal)?;
        let result = self
            .send_request_raw(
                "textDocument/definition",
                json!({
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": character}
                }),
                signal,
                None,
            )
            .await?;
        Ok(parse_locations(&result))
    }

    pub async fn references(
        &self,
        uri: &str,
        line: u64,
        character: u64,
        include_declaration: bool,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<LspLocation>, LspClientError> {
        check_cancelled(signal)?;
        self.start().await?;
        check_cancelled(signal)?;
        let result = self
            .send_request_raw(
                "textDocument/references",
                json!({
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": character},
                    "context": {"includeDeclaration": include_declaration}
                }),
                signal,
                None,
            )
            .await?;
        Ok(parse_locations(&result))
    }

    pub async fn rename(
        &self,
        uri: &str,
        line: u64,
        character: u64,
        new_name: &str,
        signal: Option<&CancellationToken>,
    ) -> Result<LspWorkspaceEdit, LspClientError> {
        check_cancelled(signal)?;
        self.start().await?;
        check_cancelled(signal)?;
        let result = self
            .send_request_raw(
                "textDocument/rename",
                json!({
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": character},
                    "newName": new_name
                }),
                signal,
                None,
            )
            .await?;
        Ok(parse_workspace_edit(&result))
    }

    pub async fn diagnostics(
        &self,
        uri: &str,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<LspDiagnostic>, LspClientError> {
        check_cancelled(signal)?;
        self.start().await?;
        check_cancelled(signal)?;

        let pull = {
            let state = self.inner.lock_state();
            has_pull_diagnostics(&state.capabilities)
        };
        if pull {
            let result = self
                .send_request_raw(
                    "textDocument/diagnostic",
                    json!({"textDocument": {"uri": uri}}),
                    signal,
                    None,
                )
                .await?;
            return Ok(parse_diagnostics(&result));
        }

        let (mut receiver, key) = {
            let mut state = self.inner.lock_state();
            let current_version = state.document_versions.get(uri).copied().unwrap_or(0);
            if state.diagnostic_versions.get(uri).copied() == Some(current_version) {
                return Ok(state.diagnostics.get(uri).cloned().unwrap_or_default());
            }
            let key = self.inner.waiter_seq.fetch_add(1, Ordering::Relaxed);
            let (sender, receiver) = oneshot::channel();
            state
                .diagnostic_waiters
                .entry(uri.to_owned())
                .or_default()
                .push(DiagnosticWaiter {
                    key,
                    expected_version: current_version,
                    sender,
                });
            (receiver, key)
        };

        let _guard = WaiterGuard {
            inner: Arc::clone(&self.inner),
            uri: uri.to_owned(),
            key,
        };
        let timeout = Duration::from_millis(self.inner.options.request_timeout_ms);
        tokio::select! {
            _ = &mut receiver => Ok(self.cached_diagnostics(uri)),
            _ = tokio::time::sleep(timeout) => Ok(self.cached_diagnostics(uri)),
            _ = wait_cancelled(signal) => Err(LspClientError::Aborted),
        }
    }

    pub async fn close(&self) {
        let has_process = {
            let mut state = self.inner.lock_state();
            if state.closed {
                return;
            }
            state.closed = true;
            state.terminate_tx.is_some()
        };

        // 关闭开始时立刻拒绝已有请求，避免与随后 exit 导致的进程退出错误竞争。
        self.inner.fail_all(LspClientError::Closed);

        if !has_process {
            self.inner.stdin.lock().await.take();
            self.inner.running.store(false, Ordering::Release);
            return;
        }

        if self.inner.running.load(Ordering::Acquire) {
            let _ = self
                .send_request_raw(
                    "shutdown",
                    Value::Null,
                    None,
                    Some(SHUTDOWN_REQUEST_TIMEOUT_MS),
                )
                .await;
            let _ = self.inner.send_notification("exit", Value::Null).await;
        }

        let (exited_rx, supervisor) = self.begin_termination();
        self.inner.fail_all(LspClientError::Closed);
        self.await_process_exit(exited_rx, supervisor).await;
        self.inner.stdin.lock().await.take();
        self.inner.running.store(false, Ordering::Release);
    }

    async fn initialize(&self) -> Result<(), LspClientError> {
        {
            let state = self.inner.lock_state();
            if state.closed {
                return Err(LspClientError::Closed);
            }
        }
        let result = self.spawn_and_handshake().await;
        if result.is_err() {
            let (exited_rx, supervisor) = self.begin_termination();
            self.inner.fail_all(LspClientError::Closed);
            self.await_process_exit(exited_rx, supervisor).await;
            self.inner.stdin.lock().await.take();
            self.inner.running.store(false, Ordering::Release);
        }
        result
    }

    async fn spawn_and_handshake(&self) -> Result<(), LspClientError> {
        let server = &self.inner.options.server;
        let mut command = tokio::process::Command::new(&server.command);
        command
            .args(&server.args)
            .current_dir(&self.inner.options.project_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(env) = &self.inner.options.env {
            command.env_clear();
            command.envs(env);
        }
        configure_command(&mut command);

        let mut child = command.spawn().map_err(|error| {
            LspClientError::SpawnFailed(format!("LSP {} failed to start: {error}", server.id))
        })?;

        if self.inner.lock_state().closed {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Err(LspClientError::Closed);
        }

        let pid = child.id();
        let Some(stdin) = child.stdin.take() else {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Err(LspClientError::SpawnFailed(format!(
                "LSP {} failed to start: missing stdin",
                server.id
            )));
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (exit_tx, exit_rx) = watch::channel(false);
        let (terminate_tx, terminate_rx) = oneshot::channel::<()>();

        let closed_after_spawn = {
            let mut state = self.inner.lock_state();
            if state.closed {
                true
            } else {
                state.terminate_tx = Some(terminate_tx);
                state.exited_rx = Some(exit_rx);
                false
            }
        };
        if closed_after_spawn {
            drop(stdin);
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Err(LspClientError::Closed);
        }
        *self.inner.stdin.lock().await = Some(stdin);
        self.inner.running.store(true, Ordering::Release);

        if let Some(stdout) = stdout {
            let weak = Arc::downgrade(&self.inner);
            let server_id = server.id.clone();
            tokio::spawn(async move {
                read_stdout_loop(stdout, weak, server_id).await;
            });
        }
        if let Some(stderr) = stderr {
            let server_id = server.id.clone();
            let on_warning = self.inner.options.on_warning.clone();
            tokio::spawn(async move {
                read_stderr_loop(stderr, server_id, on_warning).await;
            });
        }
        let weak = Arc::downgrade(&self.inner);
        let server_id = server.id.clone();
        let supervisor = tokio::spawn(async move {
            supervise_process(child, pid, terminate_rx, exit_tx, weak, server_id).await;
        });
        {
            let mut state = self.inner.lock_state();
            state.supervisor = Some(supervisor.abort_handle());
        }

        let initialize_result = self
            .send_request_raw(
                "initialize",
                build_initialize_params(&self.inner.options),
                None,
                None,
            )
            .await?;
        let capabilities = initialize_capabilities(&initialize_result);
        {
            let mut state = self.inner.lock_state();
            state.capabilities = capabilities;
        }
        self.inner
            .send_notification("initialized", json!({}))
            .await?;
        if let Some(settings) = &self.inner.options.server.settings {
            self.inner
                .send_notification(
                    "workspace/didChangeConfiguration",
                    json!({"settings": Value::Object(settings.clone())}),
                )
                .await?;
        }
        Ok(())
    }

    async fn send_request_raw(
        &self,
        method: &str,
        params: Value,
        signal: Option<&CancellationToken>,
        timeout_ms: Option<u64>,
    ) -> Result<Value, LspClientError> {
        check_cancelled(signal)?;
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        {
            let mut state = self.inner.lock_state();
            state.pending.insert(id, sender);
        }
        let _guard = PendingGuard {
            inner: Arc::clone(&self.inner),
            id,
        };
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        self.inner.write_message(&message).await?;
        let timeout =
            Duration::from_millis(timeout_ms.unwrap_or(self.inner.options.request_timeout_ms));
        let result = tokio::select! {
            response = receiver => match response {
                Ok(response) => response,
                Err(_) => Err(LspClientError::Closed),
            },
            _ = tokio::time::sleep(timeout) => Err(LspClientError::Timeout(method.to_owned())),
            _ = wait_cancelled(signal) => Err(LspClientError::Aborted),
        };
        let should_cancel = matches!(
            &result,
            Err(LspClientError::Timeout(_) | LspClientError::Aborted)
        );
        if should_cancel {
            send_cancel_request(&self.inner, id);
        }
        result
    }

    fn cached_diagnostics(&self, uri: &str) -> Vec<LspDiagnostic> {
        let state = self.inner.lock_state();
        state.diagnostics.get(uri).cloned().unwrap_or_default()
    }

    fn begin_termination(
        &self,
    ) -> (
        Option<watch::Receiver<bool>>,
        Option<tokio::task::AbortHandle>,
    ) {
        let (terminate_tx, exited_rx, supervisor) = {
            let mut state = self.inner.lock_state();
            (
                state.terminate_tx.take(),
                state.exited_rx.clone(),
                state.supervisor.take(),
            )
        };
        drop(terminate_tx);
        (exited_rx, supervisor)
    }

    async fn await_process_exit(
        &self,
        exited_rx: Option<watch::Receiver<bool>>,
        supervisor: Option<tokio::task::AbortHandle>,
    ) {
        let Some(mut rx) = exited_rx else {
            return;
        };
        let wait = async {
            if *rx.borrow() {
                return;
            }
            while rx.changed().await.is_ok() {
                if *rx.borrow() {
                    return;
                }
            }
        };
        if tokio::time::timeout(SHUTDOWN_WAIT_TIMEOUT, wait)
            .await
            .is_err()
            && let Some(handle) = supervisor
        {
            handle.abort();
        }
    }
}

impl crate::tools::builtins::lsp::LspClient for LspClient {
    fn sync_document<'a>(
        &'a self,
        uri: &'a str,
        language_id: &'a str,
        text: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<(), String>> {
        Box::pin(async move {
            LspClient::sync_document(self, uri, language_id, text, signal)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn definition<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>> {
        Box::pin(async move {
            LspClient::definition(self, uri, line, character, signal)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn references<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        include_declaration: bool,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>> {
        Box::pin(async move {
            LspClient::references(self, uri, line, character, include_declaration, signal)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn diagnostics<'a>(
        &'a self,
        uri: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspDiagnostic>, String>> {
        Box::pin(async move {
            LspClient::diagnostics(self, uri, signal)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn rename<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        new_name: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<LspWorkspaceEdit, String>> {
        Box::pin(async move {
            LspClient::rename(self, uri, line, character, new_name, signal)
                .await
                .map_err(|error| error.to_string())
        })
    }
}

fn build_initialize_params(options: &LspClientOptions) -> Value {
    let root_uri = to_lsp_uri(&options.project_root);
    let name = options
        .project_root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "workspace".to_owned());
    let mut params = Map::new();
    params.insert("processId".to_owned(), json!(std::process::id()));
    params.insert("rootUri".to_owned(), Value::String(root_uri.clone()));
    params.insert("capabilities".to_owned(), client_capabilities());
    params.insert(
        "workspaceFolders".to_owned(),
        json!([{"uri": root_uri, "name": name}]),
    );
    if let Some(initialization_options) = &options.server.initialization_options {
        params.insert(
            "initializationOptions".to_owned(),
            Value::Object(initialization_options.clone()),
        );
    }
    Value::Object(params)
}

fn client_capabilities() -> Value {
    json!({
        "workspace": {
            "workspaceFolders": true
        },
        "textDocument": {
            "synchronization": {"dynamicRegistration": false},
            "definition": {"linkSupport": true},
            "references": {},
            "rename": {},
            "publishDiagnostics": {},
            "diagnostic": {
                "dynamicRegistration": false,
                "relatedDocumentSupport": false
            }
        }
    })
}

fn initialize_capabilities(result: &Value) -> Map<String, Value> {
    result
        .as_object()
        .and_then(|object| object.get("capabilities"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn has_pull_diagnostics(capabilities: &Map<String, Value>) -> bool {
    matches!(
        capabilities.get("diagnosticProvider"),
        Some(Value::Object(_))
    )
}

fn diagnostic_covers(reported: Option<u64>, latest_sent: Option<u64>) -> u64 {
    match (reported, latest_sent) {
        (Some(reported), Some(sent)) => reported.min(sent),
        (None, Some(sent)) => sent,
        (_, None) => 0,
    }
}

fn jsonrpc_error_detail(error: &Map<String, Value>) -> String {
    match error.get("message") {
        Some(Value::String(message)) => message.clone(),
        None | Some(Value::Null) => "LSP request failed".to_owned(),
        Some(value) => value.to_string(),
    }
}

fn truncate_stderr_warning(text: &str) -> String {
    text.chars()
        .take(STDERR_WARNING_CHAR_LIMIT)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn check_cancelled(signal: Option<&CancellationToken>) -> Result<(), LspClientError> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        Err(LspClientError::Aborted)
    } else {
        Ok(())
    }
}

async fn wait_cancelled(signal: Option<&CancellationToken>) {
    match signal {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

fn send_cancel_request(inner: &Arc<Inner>, id: u64) {
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        let _ = inner
            .send_notification("$/cancelRequest", json!({"id": id}))
            .await;
    });
}

fn handle_message(inner: &Arc<Inner>, message: Value) {
    let Value::Object(object) = message else {
        return;
    };
    let id = object.get("id");
    if let Some(numeric_id) = id.and_then(Value::as_u64)
        && (object.contains_key("result") || object.contains_key("error"))
    {
        let sender = {
            let mut state = inner.lock_state();
            state.pending.remove(&numeric_id)
        };
        let Some(sender) = sender else {
            return;
        };
        let response = if let Some(Value::Object(error)) = object.get("error") {
            Err(LspClientError::ServerError(jsonrpc_error_detail(error)))
        } else {
            Ok(object.get("result").cloned().unwrap_or(Value::Null))
        };
        let _ = sender.send(response);
        return;
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return;
    };
    if method == "textDocument/publishDiagnostics" {
        handle_publish_diagnostics(inner, object.get("params"));
        return;
    }
    let Some(request_id) = id.and_then(|value| match value {
        Value::Number(number) if number.is_u64() => Some(value.clone()),
        Value::String(text) => Some(Value::String(text.clone())),
        _ => None,
    }) else {
        return;
    };
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        let response = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "error": {"code": -32601, "message": "Method not found"}
        });
        let _ = inner.write_message(&response).await;
    });
}

fn handle_publish_diagnostics(inner: &Arc<Inner>, params: Option<&Value>) {
    let Some(Value::Object(params)) = params else {
        return;
    };
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return;
    };
    let Some(diagnostics_value) = params.get("diagnostics") else {
        return;
    };
    if !diagnostics_value.is_array() {
        return;
    }
    let diagnostics = parse_diagnostics(diagnostics_value);
    let reported = params.get("version").and_then(Value::as_u64);
    let uri = uri.to_owned();
    let mut notified = Vec::new();
    {
        let mut state = inner.lock_state();
        let covers = diagnostic_covers(reported, state.document_versions.get(&uri).copied());
        let existing_version = state.diagnostic_versions.get(&uri).copied();
        if existing_version.is_none_or(|existing| covers >= existing) {
            state.diagnostics.insert(uri.clone(), diagnostics);
            state.diagnostic_versions.insert(uri.clone(), covers);
        }
        if let Some(waiters) = state.diagnostic_waiters.remove(&uri) {
            let mut remaining = Vec::new();
            for waiter in waiters {
                if waiter.expected_version <= covers {
                    notified.push(waiter.sender);
                } else {
                    remaining.push(waiter);
                }
            }
            if !remaining.is_empty() {
                state.diagnostic_waiters.insert(uri, remaining);
            }
        }
    }
    for sender in notified {
        let _ = sender.send(());
    }
}

fn configure_command(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        command.creation_flags(CREATE_NO_WINDOW);
    }
}

async fn terminate_process(child: &mut Child, pid: Option<u32>) {
    #[cfg(windows)]
    {
        if let Some(pid) = pid {
            let mut command = tokio::process::Command::new("taskkill");
            command
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
            if let Ok(status) = command.status().await
                && status.success()
            {
                return;
            }
        }
        let _ = child.start_kill();
    }
    #[cfg(unix)]
    {
        if let Some(pid) = pid {
            let status = tokio::process::Command::new("kill")
                .args(["-s", "TERM", "--", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
            if matches!(status, Ok(status) if status.success()) {
                return;
            }
        }
        let _ = child.start_kill();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid, child.start_kill());
    }
}

async fn supervise_process(
    mut child: Child,
    pid: Option<u32>,
    terminate_rx: oneshot::Receiver<()>,
    exit_tx: watch::Sender<bool>,
    weak: Weak<Inner>,
    server_id: String,
) {
    tokio::select! {
        _ = child.wait() => {}
        _ = terminate_rx => {
            terminate_process(&mut child, pid).await;
            let _ = child.wait().await;
        }
    }
    if let Some(inner) = weak.upgrade() {
        inner.running.store(false, Ordering::Release);
        inner.fail_all(LspClientError::Exited(server_id));
        let mut state = inner.lock_state();
        state.terminate_tx = None;
    }
    let _ = exit_tx.send(true);
}

async fn read_stdout_loop(mut stdout: ChildStdout, weak: Weak<Inner>, server_id: String) {
    let mut reader = LspMessageReader::new();
    let mut buffer = [0u8; STDOUT_CHUNK_BYTES];
    loop {
        let bytes_read = match stdout.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(bytes_read) => bytes_read,
        };
        let Some(inner) = weak.upgrade() else {
            break;
        };
        let mut messages = Vec::new();
        if let Err(error) = reader.push(&buffer[..bytes_read], |message| messages.push(message)) {
            inner.emit_warning(format!("LSP {server_id} protocol error: {error}"));
        }
        for message in messages {
            handle_message(&inner, message);
        }
    }
    if let Some(inner) = weak.upgrade() {
        inner.fail_all(LspClientError::Exited(server_id));
    }
}

async fn read_stderr_loop(
    mut stderr: ChildStderr,
    server_id: String,
    on_warning: Option<LspWarningCallback>,
) {
    let mut buffer = [0u8; STDERR_CHUNK_BYTES];
    loop {
        let bytes_read = match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(bytes_read) => bytes_read,
        };
        let text = String::from_utf8_lossy(&buffer[..bytes_read]);
        if let Some(on_warning) = &on_warning {
            on_warning(format!(
                "LSP {server_id}: {}",
                truncate_stderr_warning(&text)
            ));
        }
    }
}

#[cfg(test)]
mod tests {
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
}
