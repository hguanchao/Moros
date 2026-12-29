//! MCP 客户端：把 JSON-RPC 的一问一答对上号（对应原 `mcp/client.ts`）。
//!
//! 传输层只管搬报文；这里负责请求 id、超时、取消、进度重置超时、服务端反向请求，
//! 以及 tools 相关的协议细节。连接一旦关闭，所有在途请求都以连接关闭错误收尾，
//! 不留下永不兑现的等待者。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::json_rpc::{JsonRpcMessage, METHOD_NOT_FOUND, McpError};
use super::transport::{McpTransport, TransportEvent};
use super::types::{McpCallResult, McpRoot, McpToolInfo};

/// 控制请求（握手、列工具、ping）的固定短超时。
pub const CONTROL_TIMEOUT_MS: u64 = 15_000;
/// 工具调用没配置时限时的默认值。
pub const DEFAULT_CALL_TIMEOUT_MS: u64 = 120_000;
/// 当前支持的最新协议版本；与 pi 的实现保持一致。
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";
/// 支持协商的协议版本。
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 4] = [
    LATEST_PROTOCOL_VERSION,
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];
/// list 系列方法的最大翻页数；防止对端用重复 cursor 把客户端拖死。
const MAX_LIST_PAGES: usize = 100;

/// 服务端通知回调。
pub type NotificationCallback = Arc<dyn Fn(&str, Option<&Value>) + Send + Sync>;
/// 非致命传输错误回调。
pub type ErrorCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// 连接关闭回调（由管理器用来切换状态与排期重连）。
pub type CloseCallback = Arc<dyn Fn() + Send + Sync>;
/// 进度通知回调。
pub type ProgressCallback = Arc<dyn Fn(&Value) + Send + Sync>;

/// MCP 客户端选项。
#[derive(Clone, Default)]
pub struct McpClientOptions {
    pub client_name: String,
    pub version: String,
    pub control_timeout_ms: Option<u64>,
    pub call_timeout_ms: u64,
    /// 工作区根；声明 roots 能力并回应 server 的 roots/list。
    pub roots: Option<Vec<McpRoot>>,
    pub on_notification: Option<NotificationCallback>,
    pub on_error: Option<ErrorCallback>,
    pub on_close: Option<CloseCallback>,
}

/// 单次 MCP 请求的选项。
#[derive(Clone, Default)]
pub struct McpRequestOptions {
    pub signal: Option<CancellationToken>,
    pub timeout_ms: Option<u64>,
    pub on_progress: Option<ProgressCallback>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientState {
    Idle,
    Connecting,
    Connected,
    Closed,
}

impl ClientState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Closed => "closed",
        }
    }
}

struct Pending {
    sender: oneshot::Sender<Result<Value, McpError>>,
    on_progress: Option<ProgressCallback>,
    progress_reset: Arc<Notify>,
    cancellable: bool,
}

struct ClientShared {
    options: McpClientOptions,
    state: StdMutex<ClientState>,
    next_id: AtomicU64,
    pending: StdMutex<HashMap<u64, Pending>>,
    server_capabilities: StdMutex<Option<Map<String, Value>>>,
    instructions: StdMutex<Option<String>>,
    dispatcher: StdMutex<Option<JoinHandle<()>>>,
}

impl ClientShared {
    fn remove_pending(&self, id: u64) -> Option<Pending> {
        lock_unpoisoned(&self.pending).remove(&id)
    }

    fn fail_all(&self, error: McpError) {
        let waiting: Vec<Pending> = lock_unpoisoned(&self.pending)
            .drain()
            .map(|(_, pending)| pending)
            .collect();
        for pending in waiting {
            let _ = pending.sender.send(Err(error.clone()));
        }
    }

    fn cancel_pending(
        &self,
        transport: &Arc<dyn McpTransport>,
        id: u64,
        error: McpError,
        reason: Option<&str>,
    ) {
        let Some(pending) = self.remove_pending(id) else {
            return;
        };
        let _ = pending.sender.send(Err(error));
        if pending.cancellable
            && let Some(reason) = reason
        {
            let message = JsonRpcMessage::notification(
                "notifications/cancelled",
                Some(json!({ "requestId": id, "reason": reason })),
            );
            let transport = Arc::clone(transport);
            tokio::spawn(async move {
                let _ = transport.send(message, None).await;
            });
        }
    }
}

/// MCP 客户端。
pub struct McpClient {
    shared: Arc<ClientShared>,
    transport: Arc<dyn McpTransport>,
}

impl McpClient {
    pub fn new(transport: Arc<dyn McpTransport>, options: McpClientOptions) -> Self {
        Self {
            shared: Arc::new(ClientShared {
                options,
                state: StdMutex::new(ClientState::Idle),
                next_id: AtomicU64::new(1),
                pending: StdMutex::new(HashMap::new()),
                server_capabilities: StdMutex::new(None),
                instructions: StdMutex::new(None),
                dispatcher: StdMutex::new(None),
            }),
            transport,
        }
    }

    pub fn state(&self) -> &'static str {
        lock_unpoisoned(&self.shared.state).as_str()
    }

    pub fn server_capabilities(&self) -> Option<Map<String, Value>> {
        lock_unpoisoned(&self.shared.server_capabilities).clone()
    }

    pub fn instructions(&self) -> Option<String> {
        lock_unpoisoned(&self.shared.instructions).clone()
    }

    fn control_timeout_ms(&self) -> u64 {
        self.shared
            .options
            .control_timeout_ms
            .unwrap_or(CONTROL_TIMEOUT_MS)
    }

    /// 握手：initialize → notifications/initialized。
    pub async fn connect(&self) -> Result<(), McpError> {
        {
            let mut state = lock_unpoisoned(&self.shared.state);
            if *state != ClientState::Idle {
                return Err(McpError::Transport(format!(
                    "Cannot connect MCP client in {} state",
                    state.as_str()
                )));
            }
            *state = ClientState::Connecting;
        }
        let (sender, receiver) = unbounded_channel();
        let dispatcher = tokio::spawn(dispatch_loop(
            Arc::clone(&self.shared),
            Arc::clone(&self.transport),
            receiver,
        ));
        *lock_unpoisoned(&self.shared.dispatcher) = Some(dispatcher);

        let result: Result<(), McpError> = async {
            self.transport.start(sender).await?;
            let capabilities = if self.shared.options.roots.is_some() {
                json!({ "roots": {} })
            } else {
                json!({})
            };
            let params = json!({
                "protocolVersion": LATEST_PROTOCOL_VERSION,
                "capabilities": capabilities,
                "clientInfo": {
                    "name": self.shared.options.client_name,
                    "version": self.shared.options.version,
                },
            });
            let result = self
                .request(
                    "initialize",
                    Some(params),
                    self.control_timeout_ms(),
                    McpRequestOptions::default(),
                    true,
                )
                .await?;
            let Some(object) = result.as_object() else {
                return Err(McpError::invalid_request("Invalid MCP initialize result"));
            };
            let Some(version) = object.get("protocolVersion").and_then(Value::as_str) else {
                return Err(McpError::invalid_request("Invalid MCP initialize result"));
            };
            if !SUPPORTED_PROTOCOL_VERSIONS.contains(&version) {
                return Err(McpError::Transport(format!(
                    "MCP server selected unsupported protocol version {version}"
                )));
            }
            let capabilities = object
                .get("capabilities")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let instructions = object
                .get("instructions")
                .and_then(Value::as_str)
                .map(str::to_string);
            *lock_unpoisoned(&self.shared.server_capabilities) = Some(capabilities);
            *lock_unpoisoned(&self.shared.instructions) = instructions;
            self.transport.set_protocol_version(version);
            self.send_raw(
                JsonRpcMessage::notification("notifications/initialized", None),
                None,
            )
            .await?;
            *lock_unpoisoned(&self.shared.state) = ClientState::Connected;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            self.close().await;
            return Err(error);
        }
        Ok(())
    }

    async fn send_raw(
        &self,
        message: Value,
        signal: Option<CancellationToken>,
    ) -> Result<(), McpError> {
        if *lock_unpoisoned(&self.shared.state) == ClientState::Closed {
            return Err(McpError::connection_closed());
        }
        self.transport.send(message, signal).await
    }

    async fn request(
        &self,
        method: &str,
        params: Option<Value>,
        timeout_ms: u64,
        options: McpRequestOptions,
        allow_connecting: bool,
    ) -> Result<Value, McpError> {
        {
            let state = *lock_unpoisoned(&self.shared.state);
            if state == ClientState::Closed
                || (state != ClientState::Connected && !allow_connecting)
            {
                return Err(McpError::ConnectionClosed(format!(
                    "MCP client is {}",
                    state.as_str()
                )));
            }
        }
        if options
            .signal
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(McpError::aborted());
        }
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        let request_params =
            add_progress_token(params, options.on_progress.is_some().then_some(id));
        let message = JsonRpcMessage::request(id, method, request_params);
        let (sender, mut receiver) = oneshot::channel();
        let progress_reset = Arc::new(Notify::new());
        let pending = Pending {
            sender,
            on_progress: options.on_progress.clone(),
            progress_reset: Arc::clone(&progress_reset),
            // 规范禁止取消 initialize；其余请求中止时通知对端，别让它白干。
            cancellable: method != "initialize",
        };
        lock_unpoisoned(&self.shared.pending).insert(id, pending);

        let send_transport = Arc::clone(&self.transport);
        let send_shared = Arc::clone(&self.shared);
        let send_message = message;
        let send_signal = options.signal.clone();
        tokio::spawn(async move {
            if let Err(error) = send_transport.send(send_message, send_signal).await {
                send_shared.cancel_pending(&send_transport, id, error, None);
            }
        });

        let signal = options.signal;
        let timeout_enabled = timeout_ms > 0;
        loop {
            let notified = progress_reset.notified();
            let outcome = if timeout_enabled {
                tokio::select! {
                    result = &mut receiver => Some(result),
                    _ = notified => None,
                    _ = tokio::time::sleep(Duration::from_millis(timeout_ms)) => {
                        let error = McpError::Timeout { timeout_ms };
                        self.shared.cancel_pending(
                            &self.transport,
                            id,
                            error.clone(),
                            Some("Request timed out"),
                        );
                        return Err(error);
                    }
                    _ = wait_cancelled(&signal) => {
                        let error = McpError::aborted();
                        self.shared.cancel_pending(
                            &self.transport,
                            id,
                            error.clone(),
                            Some("aborted"),
                        );
                        return Err(error);
                    }
                }
            } else {
                tokio::select! {
                    result = &mut receiver => Some(result),
                    _ = notified => None,
                    _ = wait_cancelled(&signal) => {
                        let error = McpError::aborted();
                        self.shared.cancel_pending(
                            &self.transport,
                            id,
                            error.clone(),
                            Some("aborted"),
                        );
                        return Err(error);
                    }
                }
            };
            if let Some(outcome) = outcome {
                return match outcome {
                    Ok(result) => result,
                    Err(_) => Err(McpError::connection_closed()),
                };
            }
        }
    }

    /// 列出远端工具，按 cursor 翻完所有页。
    pub async fn list_tools(
        &self,
        options: McpRequestOptions,
    ) -> Result<Vec<McpToolInfo>, McpError> {
        let mut tools = Vec::new();
        let mut cursors = HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let params = cursor.as_ref().map(|cursor| json!({ "cursor": cursor }));
            let result = self
                .request(
                    "tools/list",
                    params,
                    self.control_timeout_ms(),
                    options.clone(),
                    false,
                )
                .await?;
            let Some(object) = result.as_object() else {
                return Err(McpError::invalid_request("Invalid MCP tools/list result"));
            };
            let Some(items) = object.get("tools").and_then(Value::as_array) else {
                return Err(McpError::invalid_request("Invalid MCP tools/list result"));
            };
            for item in items {
                tools.push(read_tool(item)?);
            }
            match object.get("nextCursor") {
                None | Some(Value::Null) => return Ok(tools),
                Some(Value::String(next)) if next.is_empty() => return Ok(tools),
                Some(Value::String(next)) => {
                    if !cursors.insert(next.clone()) {
                        return Err(McpError::invalid_request(format!(
                            "MCP tools/list repeated cursor {next}"
                        )));
                    }
                    cursor = Some(next.clone());
                }
                Some(_) => {
                    return Err(McpError::invalid_request("Invalid MCP tools/list cursor"));
                }
            }
        }
        Err(McpError::invalid_request(format!(
            "MCP tools/list exceeded {MAX_LIST_PAGES} pages"
        )))
    }

    /// 调用远端工具；`is_error` 由结果表达，不作为协议错误抛出。
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Map<String, Value>,
        options: McpRequestOptions,
    ) -> Result<McpCallResult, McpError> {
        let timeout_ms = options
            .timeout_ms
            .unwrap_or(self.shared.options.call_timeout_ms);
        let params = json!({ "name": name, "arguments": Value::Object(arguments) });
        let result = self
            .request("tools/call", Some(params), timeout_ms, options, false)
            .await?;
        Ok(read_call_result(&result))
    }

    /// 健康检查：优先 ping；server 不实现 ping 时退回列一次工具。
    pub async fn ping(&self, options: McpRequestOptions) -> Result<(), McpError> {
        let ping_result = self
            .request(
                "ping",
                None,
                self.control_timeout_ms(),
                options.clone(),
                false,
            )
            .await;
        match ping_result {
            Ok(_) => Ok(()),
            Err(_) => {
                let mut list_options = options;
                list_options.timeout_ms = Some(self.control_timeout_ms());
                self.list_tools(list_options).await.map(|_| ())
            }
        }
    }

    /// 关闭连接并拒绝所有在途请求；可重复调用。
    pub async fn close(&self) {
        {
            let mut state = lock_unpoisoned(&self.shared.state);
            if *state == ClientState::Closed {
                return;
            }
            *state = ClientState::Closed;
        }
        self.shared.fail_all(McpError::connection_closed());
        self.transport.close().await;
        let dispatcher = lock_unpoisoned(&self.shared.dispatcher).take();
        if let Some(dispatcher) = dispatcher {
            dispatcher.abort();
            let _ = dispatcher.await;
        }
    }
}

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn add_progress_token(params: Option<Value>, token: Option<u64>) -> Option<Value> {
    let Some(token) = token else {
        return params;
    };
    let mut object = match params {
        Some(Value::Object(object)) => object,
        _ => Map::new(),
    };
    let mut meta = match object.get("_meta") {
        Some(Value::Object(meta)) => meta.clone(),
        _ => Map::new(),
    };
    meta.insert("progressToken".to_string(), Value::from(token));
    object.insert("_meta".to_string(), Value::Object(meta));
    Some(Value::Object(object))
}

async fn wait_cancelled(signal: &Option<CancellationToken>) {
    match signal {
        Some(signal) => signal.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

async fn dispatch_loop(
    shared: Arc<ClientShared>,
    transport: Arc<dyn McpTransport>,
    mut receiver: UnboundedReceiver<TransportEvent>,
) {
    while let Some(event) = receiver.recv().await {
        match event {
            TransportEvent::Message(message) => handle_message(&shared, &transport, message),
            TransportEvent::Error(text) => {
                if let Some(callback) = &shared.options.on_error {
                    callback(&text);
                }
            }
            TransportEvent::Closed => {
                finish_closed(&shared);
                return;
            }
        }
    }
    finish_closed(&shared);
}

fn finish_closed(shared: &ClientShared) {
    {
        let mut state = lock_unpoisoned(&shared.state);
        if *state == ClientState::Closed {
            return;
        }
        *state = ClientState::Closed;
    }
    shared.fail_all(McpError::connection_closed());
    if let Some(callback) = &shared.options.on_close {
        callback();
    }
}

fn handle_message(
    shared: &Arc<ClientShared>,
    transport: &Arc<dyn McpTransport>,
    message: JsonRpcMessage,
) {
    match message {
        JsonRpcMessage::Response { id, outcome } => {
            let Some(id) = id.as_u64() else {
                return;
            };
            let Some(pending) = shared.remove_pending(id) else {
                return;
            };
            let result = match outcome {
                Ok(result) => Ok(result),
                Err(error) => Err(McpError::Rpc {
                    code: error.code,
                    message: error.message,
                    data: error.data,
                }),
            };
            let _ = pending.sender.send(result);
        }
        JsonRpcMessage::Request { id, method, .. } => {
            let response = if method == "ping" {
                JsonRpcMessage::success_response(id, json!({}))
            } else if method == "roots/list" {
                match &shared.options.roots {
                    Some(roots) => JsonRpcMessage::success_response(id, json!({ "roots": roots })),
                    None => JsonRpcMessage::error_response(
                        id,
                        METHOD_NOT_FOUND,
                        format!("This client does not support {method}"),
                    ),
                }
            } else {
                JsonRpcMessage::error_response(
                    id,
                    METHOD_NOT_FOUND,
                    format!("This client does not support {method}"),
                )
            };
            let send_transport = Arc::clone(transport);
            let send_shared = Arc::clone(shared);
            tokio::spawn(async move {
                if let Err(error) = send_transport.send(response, None).await
                    && let Some(callback) = &send_shared.options.on_error
                {
                    callback(&error.to_string());
                }
            });
        }
        JsonRpcMessage::Notification { method, params } => {
            if method == "notifications/progress"
                && let Some(Value::Object(object)) = &params
                && let Some(token) = object.get("progressToken").and_then(Value::as_u64)
            {
                let pending = {
                    let guard = lock_unpoisoned(&shared.pending);
                    guard.get(&token).map(|pending| {
                        (
                            Arc::clone(&pending.progress_reset),
                            pending.on_progress.clone(),
                        )
                    })
                };
                if let Some((reset, on_progress)) = pending {
                    reset.notify_one();
                    if let Some(on_progress) = on_progress {
                        on_progress(&Value::Object(object.clone()));
                    }
                }
            }
            if let Some(callback) = &shared.options.on_notification {
                callback(&method, params.as_ref());
            }
        }
    }
}

fn read_tool(value: &Value) -> Result<McpToolInfo, McpError> {
    let Some(object) = value.as_object() else {
        return Err(McpError::invalid_request(
            "Invalid tool entry in MCP tools/list result",
        ));
    };
    let Some(name) = object.get("name").and_then(Value::as_str) else {
        return Err(McpError::invalid_request(
            "Invalid tool entry in MCP tools/list result",
        ));
    };
    let description = object
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut schema = object
        .get("inputSchema")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if !schema.contains_key("type") || schema.get("type").is_some_and(Value::is_null) {
        schema.insert("type".to_string(), Value::String("object".to_string()));
    }
    if !schema.contains_key("properties") {
        schema.insert("properties".to_string(), Value::Object(Map::new()));
    }
    Ok(McpToolInfo {
        name: name.to_string(),
        description,
        input_schema: schema,
    })
}

fn read_call_result(result: &Value) -> McpCallResult {
    let Some(object) = result.as_object() else {
        return McpCallResult {
            content: "The MCP server returned no result.".to_string(),
            is_error: true,
        };
    };
    let is_error = object.get("isError") == Some(&Value::Bool(true));
    let blocks = object
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut parts: Vec<String> = Vec::new();
    for block in blocks {
        let Some(block) = block.as_object() else {
            continue;
        };
        let block_type = block
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        match block_type {
            "text" => {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    parts.push(text.to_string());
                }
            }
            "image" => {
                let mime = block
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("image");
                let bytes = block
                    .get("data")
                    .and_then(Value::as_str)
                    .map(base64_decoded_len)
                    .unwrap_or(0);
                parts.push(format!(
                    "[image content ({mime}, {bytes} bytes) is not shown here]"
                ));
            }
            "resource" => {
                let empty = Map::new();
                let resource = block
                    .get("resource")
                    .and_then(Value::as_object)
                    .unwrap_or(&empty);
                let uri = resource
                    .get("uri")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                if let Some(text) = resource.get("text").and_then(Value::as_str) {
                    parts.push(format!("[resource {uri}]\n{text}"));
                } else {
                    let mime = resource
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown type");
                    let bytes = resource
                        .get("blob")
                        .and_then(Value::as_str)
                        .map(base64_decoded_len)
                        .unwrap_or(0);
                    parts.push(format!(
                        "[binary resource {uri} ({mime}, {bytes} bytes) is not shown here]"
                    ));
                }
            }
            "resource_link" => {
                let uri = block
                    .get("uri")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                parts.push(format!("[resource link {uri}]"));
            }
            other => parts.push(format!("[{other} content is not shown here]")),
        }
    }
    if parts.is_empty()
        && let Some(structured) = object.get("structuredContent")
    {
        parts.push(serde_json::to_string_pretty(structured).unwrap_or_else(|_| "null".to_string()));
    }
    if parts.is_empty() {
        parts.push(
            if is_error {
                "The MCP server reported a failure without details."
            } else {
                "The MCP server returned no content."
            }
            .to_string(),
        );
    }
    McpCallResult {
        content: parts.join("\n\n"),
        is_error,
    }
}

/// 按 Node `Buffer.byteLength(value, "base64")` 的口径估算解码后的字节数。
fn base64_decoded_len(text: &str) -> usize {
    let valid = text
        .bytes()
        .take_while(|byte| *byte != b'=')
        .filter(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
        .count();
    valid * 6 / 8
}

impl fmt::Debug for McpClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpClient")
            .field("state", &self.state())
            .finish()
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
