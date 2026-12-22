//! 本地 MCP server 的 stdio 传输（对应原 `mcp/stdio-transport.ts` + `line-reader.ts`）。
//!
//! 报文按行分帧，stdout 只认 JSON-RPC，stderr 只作为诊断回调给管理器。单行超过上限
//! 会被丢弃并报错，不把内存交给对端。关闭遵循 MCP 约定：关闭 stdin → 宽限 → 杀进程树。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;

use super::json_rpc::{JsonRpcMessage, McpError, parse_json_rpc_message};
use super::transport::{McpTransport, TransportEvent, TransportFuture};

/// 单帧安全上限；超过视为协议错误。
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const STDIN_CLOSE_GRACE_MS: u64 = 500;

type StderrCallback = Arc<dyn Fn(String) + Send + Sync>;

/// stdio 传输选项。
pub struct StdioTransportOptions {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// 叠加在宿主环境之上的变量；默认继承宿主环境。
    pub env: BTreeMap<String, String>,
    /// false 时只传 `env`，不继承宿主环境。
    pub inherit_env: bool,
    pub max_message_bytes: usize,
    /// 关闭时杀进程树的等待上限。
    pub close_timeout_ms: u64,
    pub on_stderr: Option<StderrCallback>,
}

struct StdioState {
    started: bool,
    closed: bool,
    pid: Option<u32>,
}

struct ExitSignal {
    exited: AtomicBool,
    notify: Notify,
}

/// 本地 MCP server 的 stdio 传输。
pub struct StdioTransport {
    options: StdioTransportOptions,
    state: StdMutex<StdioState>,
    stdin: AsyncMutex<Option<ChildStdin>>,
    events: StdMutex<Option<UnboundedSender<TransportEvent>>>,
    exit: Arc<ExitSignal>,
    closed_emitted: Arc<AtomicBool>,
}

impl StdioTransport {
    pub fn new(options: StdioTransportOptions) -> Self {
        Self {
            options,
            state: StdMutex::new(StdioState {
                started: false,
                closed: false,
                pid: None,
            }),
            stdin: AsyncMutex::new(None),
            events: StdMutex::new(None),
            exit: Arc::new(ExitSignal {
                exited: AtomicBool::new(false),
                notify: Notify::new(),
            }),
            closed_emitted: Arc::new(AtomicBool::new(false)),
        }
    }

    fn emit(&self, event: TransportEvent) {
        let sender = self
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(sender) = sender {
            let _ = sender.send(event);
        }
    }

    fn emit_closed_once(&self) {
        if self.closed_emitted.swap(true, Ordering::SeqCst) {
            return;
        }
        self.emit(TransportEvent::Closed);
    }

    fn is_closed(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closed
    }
}

impl McpTransport for StdioTransport {
    fn start(
        &self,
        events: UnboundedSender<TransportEvent>,
    ) -> TransportFuture<'_, Result<(), McpError>> {
        Box::pin(async move {
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.closed {
                    return Err(McpError::connection_closed());
                }
                if state.started {
                    return Err(McpError::Transport(
                        "MCP stdio transport already started".to_string(),
                    ));
                }
                state.started = true;
            }
            *self.events.lock().unwrap_or_else(|e| e.into_inner()) = Some(events.clone());

            let mut command = Command::new(&self.options.command);
            command
                .args(&self.options.args)
                .current_dir(&self.options.cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(false);
            if self.options.inherit_env {
                for (key, value) in &self.options.env {
                    command.env(key, value);
                }
            } else {
                command.env_clear();
                for (key, value) in &self.options.env {
                    command.env(key, value);
                }
            }
            #[cfg(windows)]
            {
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                command.creation_flags(CREATE_NO_WINDOW);
            }
            #[cfg(unix)]
            {
                // 独立进程组，关闭时才能带走 npx/uvx 这类包装器的子进程。
                command.process_group(0);
            }

            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.started = false;
                    return Err(McpError::Transport(format!(
                        "spawn {} failed: {error}",
                        self.options.command
                    )));
                }
            };
            let pid = child.id();
            self.state.lock().unwrap_or_else(|e| e.into_inner()).pid = pid;
            let stdin = child.stdin.take();
            *self.stdin.lock().await = stdin;
            let Some(stdout) = child.stdout.take() else {
                return Err(McpError::Transport(
                    "MCP stdio transport did not capture stdout".to_string(),
                ));
            };
            let Some(stderr) = child.stderr.take() else {
                return Err(McpError::Transport(
                    "MCP stdio transport did not capture stderr".to_string(),
                ));
            };

            let max_message_bytes = self.options.max_message_bytes;
            let stdout_events = events.clone();
            let stdout_task = tokio::spawn(async move {
                read_stdout(stdout, stdout_events, max_message_bytes).await;
            });
            let on_stderr = self.options.on_stderr.clone();
            let stderr_events = events.clone();
            let stderr_task = tokio::spawn(async move {
                read_stderr(stderr, stderr_events, on_stderr).await;
            });

            let exit = Arc::clone(&self.exit);
            let closed_emitted = Arc::clone(&self.closed_emitted);
            tokio::spawn(async move {
                let _ = child.wait().await;
                let _ = stdout_task.await;
                let _ = stderr_task.await;
                exit.exited.store(true, Ordering::SeqCst);
                exit.notify.notify_one();
                if !closed_emitted.swap(true, Ordering::SeqCst) {
                    let _ = events.send(TransportEvent::Closed);
                }
            });
            Ok(())
        })
    }

    fn send(
        &self,
        message: Value,
        signal: Option<CancellationToken>,
    ) -> TransportFuture<'_, Result<(), McpError>> {
        Box::pin(async move {
            if self.is_closed() {
                return Err(McpError::connection_closed());
            }
            if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
                return Err(McpError::aborted());
            }
            let mut payload = serde_json::to_string(&message)
                .map_err(|error| McpError::Transport(error.to_string()))?;
            payload.push('\n');
            let mut guard = self.stdin.lock().await;
            let Some(stdin) = guard.as_mut() else {
                return Err(McpError::connection_closed());
            };
            let write = async {
                stdin
                    .write_all(payload.as_bytes())
                    .await
                    .map_err(|error| McpError::Transport(error.to_string()))?;
                stdin
                    .flush()
                    .await
                    .map_err(|error| McpError::Transport(error.to_string()))
            };
            match signal {
                Some(signal) => {
                    tokio::select! {
                        result = write => result,
                        _ = signal.cancelled() => Err(McpError::aborted()),
                    }
                }
                None => write.await,
            }
        })
    }

    fn close(&self) -> TransportFuture<'_, ()> {
        Box::pin(async move {
            let (started, pid) = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.closed {
                    return;
                }
                state.closed = true;
                (state.started, state.pid)
            };
            if !started {
                self.emit_closed_once();
                return;
            }
            self.stdin.lock().await.take();
            let grace = STDIN_CLOSE_GRACE_MS.min(self.options.close_timeout_ms);
            wait_for_exit(&self.exit, grace).await;
            if !self.exit.exited.load(Ordering::SeqCst)
                && let Some(pid) = pid
            {
                kill_process_tree(pid, false).await;
                wait_for_exit(&self.exit, self.options.close_timeout_ms).await;
            }
            if !self.exit.exited.load(Ordering::SeqCst)
                && let Some(pid) = pid
            {
                kill_process_tree(pid, true).await;
                wait_for_exit(&self.exit, 1_000).await;
            }
            self.emit_closed_once();
        })
    }
}

async fn wait_for_exit(exit: &ExitSignal, timeout_ms: u64) {
    if exit.exited.load(Ordering::SeqCst) {
        return;
    }
    let notified = exit.notify.notified();
    if exit.exited.load(Ordering::SeqCst) {
        return;
    }
    let _ = tokio::time::timeout(Duration::from_millis(timeout_ms), notified).await;
}

async fn kill_process_tree(pid: u32, force: bool) {
    #[cfg(windows)]
    {
        let _ = force;
        use std::process::Stdio as StdStdio;
        use tokio::process::Command as TokioCommand;
        let mut command = TokioCommand::new("taskkill");
        command
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(StdStdio::null())
            .stdout(StdStdio::null())
            .stderr(StdStdio::null());
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        let _ = command.status().await;
    }
    #[cfg(unix)]
    {
        let signal = if force { "-KILL" } else { "-TERM" };
        let group = format!("-{pid}");
        use std::process::Stdio as StdStdio;
        use tokio::process::Command as TokioCommand;
        let status = TokioCommand::new("kill")
            .args([signal, &group])
            .stdin(StdStdio::null())
            .stdout(StdStdio::null())
            .stderr(StdStdio::null())
            .status()
            .await;
        if !matches!(status, Ok(status) if status.success()) {
            let _ = TokioCommand::new("kill")
                .args([signal, &pid.to_string()])
                .stdin(StdStdio::null())
                .stdout(StdStdio::null())
                .stderr(StdStdio::null())
                .status()
                .await;
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (pid, force);
    }
}

async fn read_stdout(
    stdout: tokio::process::ChildStdout,
    events: UnboundedSender<TransportEvent>,
    max_message_bytes: usize,
) {
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut line: Vec<u8> = Vec::new();
    let mut oversize = false;
    loop {
        let chunk = match reader.fill_buf().await {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = events.send(TransportEvent::Error(error.to_string()));
                return;
            }
        };
        if chunk.is_empty() {
            break;
        }
        if let Some(newline) = chunk.iter().position(|byte| *byte == b'\n') {
            append_line_chunk(
                &mut line,
                &mut oversize,
                &chunk[..newline],
                max_message_bytes,
                &events,
            );
            reader.consume(newline + 1);
            if !oversize {
                dispatch_line(&line, &events);
            }
            line.clear();
            oversize = false;
        } else {
            let length = chunk.len();
            append_line_chunk(&mut line, &mut oversize, chunk, max_message_bytes, &events);
            reader.consume(length);
        }
    }
    if !oversize && !line.is_empty() {
        let text = String::from_utf8_lossy(&line);
        if !text.trim().is_empty() {
            let _ = events.send(TransportEvent::Error(
                "MCP stdio server closed with an incomplete JSON-RPC message".to_string(),
            ));
        }
    }
}

fn append_line_chunk(
    line: &mut Vec<u8>,
    oversize: &mut bool,
    chunk: &[u8],
    max_message_bytes: usize,
    events: &UnboundedSender<TransportEvent>,
) {
    if *oversize {
        return;
    }
    if line.len().saturating_add(chunk.len()) > max_message_bytes {
        line.clear();
        *oversize = true;
        let _ = events.send(TransportEvent::Error(format!(
            "MCP stdio message exceeds {max_message_bytes} bytes"
        )));
        return;
    }
    line.extend_from_slice(chunk);
}

fn dispatch_line(line: &[u8], events: &UnboundedSender<TransportEvent>) {
    let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
    let text = String::from_utf8_lossy(trimmed);
    if text.trim().is_empty() {
        return;
    }
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            let _ = events.send(TransportEvent::Error(error.to_string()));
            return;
        }
    };
    match parse_json_rpc_message(value) {
        Ok(message) => {
            let _ = events.send(TransportEvent::Message(message));
        }
        Err(error) => {
            let _ = events.send(TransportEvent::Error(error.to_string()));
        }
    }
}

async fn read_stderr(
    stderr: tokio::process::ChildStderr,
    events: UnboundedSender<TransportEvent>,
    on_stderr: Option<StderrCallback>,
) {
    let mut reader = BufReader::new(stderr);
    let mut buffer = [0u8; 4096];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => return,
            Ok(length) => {
                let text = String::from_utf8_lossy(&buffer[..length]).to_string();
                if let Some(callback) = &on_stderr {
                    callback(text);
                }
            }
            Err(error) => {
                let _ = events.send(TransportEvent::Error(error.to_string()));
                return;
            }
        }
    }
}

/// 把任意 `JsonRpcMessage` 序列化为线上对象。
pub fn message_to_value(message: &JsonRpcMessage) -> Value {
    match message {
        JsonRpcMessage::Request { id, method, params } => {
            let mut value = JsonRpcMessage::request(0, method, params.clone());
            if let Value::Object(object) = &mut value {
                object.insert("id".to_string(), id.clone());
            }
            value
        }
        JsonRpcMessage::Notification { method, params } => {
            JsonRpcMessage::notification(method, params.clone())
        }
        JsonRpcMessage::Response { id, outcome } => match outcome {
            Ok(result) => JsonRpcMessage::success_response(id.clone(), result.clone()),
            Err(error) => JsonRpcMessage::error_response(id.clone(), error.code, &error.message),
        },
    }
}
