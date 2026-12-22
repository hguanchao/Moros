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
mod tests {
    use super::super::json_rpc::parse_json_rpc_message;
    use super::super::transport::TransportFuture;
    use super::*;
    use std::sync::atomic::AtomicBool;
    use tokio::sync::mpsc::UnboundedSender;

    type Behavior = Arc<dyn Fn(&Value, &UnboundedSender<TransportEvent>) + Send + Sync>;

    struct ScriptedTransport {
        sent: Arc<StdMutex<Vec<Value>>>,
        sink: StdMutex<Option<UnboundedSender<TransportEvent>>>,
        behavior: Behavior,
        closed: AtomicBool,
    }

    impl ScriptedTransport {
        fn new(
            behavior: impl Fn(&Value, &UnboundedSender<TransportEvent>) + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                sent: Arc::new(StdMutex::new(Vec::new())),
                sink: StdMutex::new(None),
                behavior: Arc::new(behavior),
                closed: AtomicBool::new(false),
            })
        }

        fn emit(&self, value: Value) {
            let parsed = parse_json_rpc_message(value).expect("valid server message");
            if let Some(sender) = self.sink.lock().unwrap().clone() {
                let _ = sender.send(TransportEvent::Message(parsed));
            }
        }

        fn sent(&self) -> Vec<Value> {
            self.sent.lock().unwrap().clone()
        }
    }

    impl McpTransport for ScriptedTransport {
        fn start(
            &self,
            events: UnboundedSender<TransportEvent>,
        ) -> TransportFuture<'_, Result<(), McpError>> {
            *self.sink.lock().unwrap() = Some(events);
            Box::pin(async { Ok(()) })
        }

        fn send(
            &self,
            message: Value,
            _signal: Option<CancellationToken>,
        ) -> TransportFuture<'_, Result<(), McpError>> {
            self.sent.lock().unwrap().push(message.clone());
            if let Some(sink) = self.sink.lock().unwrap().clone() {
                (self.behavior)(&message, &sink);
            }
            Box::pin(async { Ok(()) })
        }

        fn close(&self) -> TransportFuture<'_, ()> {
            Box::pin(async move {
                if !self.closed.swap(true, Ordering::SeqCst)
                    && let Some(sink) = self.sink.lock().unwrap().clone()
                {
                    let _ = sink.send(TransportEvent::Closed);
                }
            })
        }
    }

    async fn wait_until(mut predicate: impl FnMut() -> bool) {
        for _ in 0..400 {
            if predicate() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("condition did not become true in time");
    }

    fn plain_options() -> McpClientOptions {
        McpClientOptions {
            client_name: "moros-test".to_string(),
            version: "0.1.0".to_string(),
            control_timeout_ms: Some(2_000),
            call_timeout_ms: 2_000,
            ..McpClientOptions::default()
        }
    }

    #[tokio::test]
    async fn handshake_paginates_tools_and_defaults_missing_schema() {
        let transport = ScriptedTransport::new(|message, sink| {
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            let Some(id) = message.get("id").cloned() else {
                return;
            };
            let result = match method {
                "initialize" => json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": { "tools": { "listChanged": true } },
                    "instructions": "hello",
                }),
                "tools/list" => {
                    let cursor = message
                        .get("params")
                        .and_then(|params| params.get("cursor"))
                        .and_then(Value::as_str);
                    if cursor.is_none() {
                        json!({
                            "tools": [{
                                "name": "first",
                                "description": "First",
                                "inputSchema": { "properties": { "q": { "type": "string" } } }
                            }],
                            "nextCursor": "page-2",
                        })
                    } else {
                        json!({
                            "tools": [
                                { "name": "second", "inputSchema": { "type": null } },
                                { "name": "third", "inputSchema": { "type": "array", "properties": null } },
                            ],
                            "nextCursor": "",
                        })
                    }
                }
                _ => json!({}),
            };
            let response =
                parse_json_rpc_message(JsonRpcMessage::success_response(id, result)).unwrap();
            let _ = sink.send(TransportEvent::Message(response));
        });
        let client = Arc::new(McpClient::new(transport.clone(), plain_options()));
        client.connect().await.expect("connect");
        assert_eq!(client.state(), "connected");
        assert_eq!(
            client.server_capabilities().unwrap().get("tools"),
            Some(&json!({ "listChanged": true }))
        );
        assert_eq!(client.instructions().as_deref(), Some("hello"));

        let tools = client
            .list_tools(McpRequestOptions::default())
            .await
            .expect("list tools");
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0].name, "first");
        assert_eq!(tools[0].input_schema.get("type"), Some(&json!("object")));
        assert_eq!(tools[1].description, "");
        assert_eq!(tools[1].input_schema.get("type"), Some(&json!("object")));
        assert_eq!(tools[1].input_schema.get("properties"), Some(&json!({})));
        assert_eq!(tools[2].input_schema.get("type"), Some(&json!("array")));
        assert_eq!(tools[2].input_schema.get("properties"), Some(&Value::Null));

        let sent = transport.sent();
        let initialize = sent
            .iter()
            .find(|message| message.get("method") == Some(&json!("initialize")))
            .unwrap();
        assert_eq!(
            initialize
                .get("params")
                .and_then(|p| p.get("protocolVersion")),
            Some(&json!(LATEST_PROTOCOL_VERSION))
        );
        assert_eq!(
            initialize
                .get("params")
                .and_then(|p| p.get("clientInfo"))
                .and_then(|c| c.get("name")),
            Some(&json!("moros-test"))
        );
        assert!(sent.iter().any(|message| {
            message.get("method") == Some(&json!("notifications/initialized"))
                && !message.as_object().unwrap().contains_key("id")
        }));
        let list_requests: Vec<&Value> = sent
            .iter()
            .filter(|message| message.get("method") == Some(&json!("tools/list")))
            .collect();
        assert_eq!(list_requests.len(), 2);
        assert!(!list_requests[0].as_object().unwrap().contains_key("params"));
        assert_eq!(
            list_requests[1].get("params"),
            Some(&json!({ "cursor": "page-2" }))
        );
        client.close().await;
    }

    #[tokio::test]
    async fn rejects_invalid_tool_list_and_repeated_cursor() {
        let transport = ScriptedTransport::new(|message, sink| {
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            let Some(id) = message.get("id").cloned() else {
                return;
            };
            let result = match method {
                "initialize" => json!({ "protocolVersion": "2025-11-25", "capabilities": {} }),
                "tools/list" => json!({ "tools": [], "nextCursor": "same" }),
                _ => json!({}),
            };
            let response =
                parse_json_rpc_message(JsonRpcMessage::success_response(id, result)).unwrap();
            let _ = sink.send(TransportEvent::Message(response));
        });
        let client = Arc::new(McpClient::new(transport, plain_options()));
        client.connect().await.unwrap();
        // 第一页空工具、nextCursor="same"；第二页仍回 "same" 时必须报重复。
        let error = client
            .list_tools(McpRequestOptions::default())
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "MCP tools/list repeated cursor same");
        client.close().await;
    }

    #[tokio::test]
    async fn answers_reverse_requests_and_emits_progress_and_notifications() {
        let seen_requests = Arc::new(StdMutex::new(Vec::<Value>::new()));
        let seen_notifications = Arc::new(StdMutex::new(Vec::<String>::new()));
        let progress = Arc::new(StdMutex::new(Vec::<Value>::new()));
        let behavior_seen = Arc::clone(&seen_requests);
        let transport = ScriptedTransport::new(move |message, _sink| {
            if message.get("method") == Some(&json!("tools/call")) {
                behavior_seen.lock().unwrap().push(message.clone());
            }
        });
        let mut options = plain_options();
        options.roots = Some(vec![McpRoot {
            uri: "file:///workspace".to_string(),
            name: "workspace".to_string(),
        }]);
        let notification_seen = Arc::clone(&seen_notifications);
        options.on_notification = Some(Arc::new(move |method, _| {
            notification_seen.lock().unwrap().push(method.to_string());
        }));
        let client = Arc::new(McpClient::new(transport.clone(), options));

        // 握手响应由额外包装动态返回；这里直接在 send 行为外补齐。
        let transport_behavior = Arc::clone(&transport);
        tokio::spawn(async move {
            wait_until(|| {
                transport_behavior
                    .sent()
                    .iter()
                    .any(|message| message.get("method") == Some(&json!("initialize")))
            })
            .await;
            let sent = transport_behavior.sent();
            let init = sent
                .iter()
                .find(|message| message.get("method") == Some(&json!("initialize")))
                .unwrap()
                .get("id")
                .unwrap()
                .clone();
            transport_behavior.emit(JsonRpcMessage::success_response(
                init,
                json!({ "protocolVersion": "2025-11-25", "capabilities": { "tools": {} } }),
            ));
        });
        client.connect().await.expect("connect");

        transport.emit(json!({ "jsonrpc": "2.0", "id": "ping-1", "method": "ping" }));
        transport.emit(json!({ "jsonrpc": "2.0", "id": 42, "method": "roots/list" }));
        transport.emit(json!({ "jsonrpc": "2.0", "id": 43, "method": "sampling/createMessage" }));
        transport.emit(json!({
            "jsonrpc": "2.0",
            "method": "notifications/custom",
            "params": { "ok": true }
        }));
        wait_until(|| {
            let sent = transport.sent();
            sent.iter()
                .any(|message| message.get("id") == Some(&json!("ping-1")))
                && sent
                    .iter()
                    .any(|message| message.get("id") == Some(&json!(42)))
                && sent
                    .iter()
                    .any(|message| message.get("id") == Some(&json!(43)))
        })
        .await;
        let sent = transport.sent();
        let ping = sent
            .iter()
            .find(|message| message.get("id") == Some(&json!("ping-1")))
            .unwrap();
        assert_eq!(ping.get("result"), Some(&json!({})));
        let roots = sent
            .iter()
            .find(|message| message.get("id") == Some(&json!(42)))
            .unwrap();
        assert_eq!(
            roots.get("result"),
            Some(&json!({ "roots": [{ "uri": "file:///workspace", "name": "workspace" }] }))
        );
        let unsupported = sent
            .iter()
            .find(|message| message.get("id") == Some(&json!(43)))
            .unwrap();
        assert_eq!(
            unsupported.get("error").and_then(|e| e.get("code")),
            Some(&json!(METHOD_NOT_FOUND))
        );
        assert_eq!(
            seen_notifications.lock().unwrap().as_slice(),
            ["notifications/custom"]
        );

        let progress_seen = Arc::clone(&progress);
        let call = {
            let transport = Arc::clone(&transport);
            let progress_seen = Arc::clone(&progress_seen);
            let seen_requests = Arc::clone(&seen_requests);
            let client = Arc::clone(&client);
            async move {
                let handle = tokio::spawn(async move {
                    client
                        .call_tool(
                            "echo",
                            Map::from_iter([("text".to_string(), json!("hi"))]),
                            McpRequestOptions {
                                timeout_ms: Some(400),
                                on_progress: Some(Arc::new(move |params| {
                                    progress_seen.lock().unwrap().push(params.clone());
                                })),
                                ..McpRequestOptions::default()
                            },
                        )
                        .await
                });
                wait_until(|| !seen_requests.lock().unwrap().is_empty()).await;
                let request = seen_requests.lock().unwrap()[0].clone();
                let id = request.get("id").cloned().unwrap();
                assert_eq!(
                    request
                        .get("params")
                        .and_then(|p| p.get("_meta"))
                        .and_then(|m| m.get("progressToken")),
                    Some(&id)
                );
                for step in 1..=3 {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    transport.emit(json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": { "progressToken": id, "progress": step }
                    }));
                }
                transport.emit(JsonRpcMessage::success_response(
                    id,
                    json!({ "content": [{ "type": "text", "text": "echo:hi" }] }),
                ));
                handle.await.unwrap()
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(2), call)
            .await
            .expect("progress keeps request alive")
            .expect("call ok");
        assert_eq!(result.content, "echo:hi");
        assert!(!result.is_error);
        assert_eq!(progress.lock().unwrap().len(), 3);
        client.close().await;
    }

    #[tokio::test]
    async fn times_out_and_cancels_requests_with_notifications() {
        let requests = Arc::new(StdMutex::new(Vec::<Value>::new()));
        let recorded = Arc::clone(&requests);
        let transport = ScriptedTransport::new(move |message, _sink| {
            if message.get("method") == Some(&json!("tools/call")) {
                recorded.lock().unwrap().push(message.clone());
            }
        });
        let client = Arc::new(McpClient::new(transport.clone(), plain_options()));
        let init_transport = Arc::clone(&transport);
        let init_task = tokio::spawn(async move {
            wait_until(|| {
                init_transport
                    .sent()
                    .iter()
                    .any(|message| message.get("method") == Some(&json!("initialize")))
            })
            .await;
            let id = init_transport
                .sent()
                .iter()
                .find(|message| message.get("method") == Some(&json!("initialize")))
                .unwrap()
                .get("id")
                .unwrap()
                .clone();
            init_transport.emit(JsonRpcMessage::success_response(
                id,
                json!({ "protocolVersion": "2025-11-25", "capabilities": {} }),
            ));
        });
        client.connect().await.unwrap();
        init_task.await.unwrap();

        let timeout_error = client
            .call_tool(
                "hang",
                Map::new(),
                McpRequestOptions {
                    timeout_ms: Some(30),
                    ..McpRequestOptions::default()
                },
            )
            .await
            .unwrap_err();
        assert_eq!(
            timeout_error.to_string(),
            "MCP request timed out after 30ms"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        let hang = requests.lock().unwrap()[0].clone();
        let hang_id = hang.get("id").unwrap();
        let sent = transport.sent();
        let timeout_cancel = sent
            .iter()
            .find(|message| message.get("method") == Some(&json!("notifications/cancelled")))
            .unwrap();
        assert_eq!(
            timeout_cancel.get("params"),
            Some(&json!({ "requestId": hang_id, "reason": "Request timed out" }))
        );

        let cancel = CancellationToken::new();
        let call_client = Arc::clone(&client);
        let call_handle = tokio::spawn({
            let signal = cancel.clone();
            async move {
                call_client
                    .call_tool(
                        "slow",
                        Map::new(),
                        McpRequestOptions {
                            signal: Some(signal),
                            ..McpRequestOptions::default()
                        },
                    )
                    .await
            }
        });
        wait_until(|| requests.lock().unwrap().len() == 2).await;
        cancel.cancel();
        let abort_error = call_handle.await.unwrap().unwrap_err();
        assert_eq!(abort_error.to_string(), "MCP request aborted");
        tokio::time::sleep(Duration::from_millis(20)).await;
        let slow = requests.lock().unwrap()[1].clone();
        let slow_id = slow.get("id").unwrap();
        let sent = transport.sent();
        let aborted_cancel = sent
            .iter()
            .rfind(|message| message.get("method") == Some(&json!("notifications/cancelled")))
            .unwrap();
        assert_eq!(
            aborted_cancel.get("params"),
            Some(&json!({ "requestId": slow_id, "reason": "aborted" }))
        );
        client.close().await;
    }

    #[tokio::test]
    async fn close_fails_pending_requests() {
        let requests = Arc::new(StdMutex::new(Vec::<u64>::new()));
        let recorded = Arc::clone(&requests);
        let transport = ScriptedTransport::new(move |message, _sink| {
            if let Some(method) = message.get("method").and_then(Value::as_str)
                && method == "tools/call"
                && let Some(id) = message.get("id").and_then(Value::as_u64)
            {
                recorded.lock().unwrap().push(id);
            }
        });
        let client = Arc::new(McpClient::new(transport.clone(), plain_options()));
        let init_transport = Arc::clone(&transport);
        let init = tokio::spawn(async move {
            wait_until(|| {
                init_transport
                    .sent()
                    .iter()
                    .any(|message| message.get("method") == Some(&json!("initialize")))
            })
            .await;
            let id = init_transport
                .sent()
                .iter()
                .find(|message| message.get("method") == Some(&json!("initialize")))
                .unwrap()
                .get("id")
                .unwrap()
                .clone();
            init_transport.emit(JsonRpcMessage::success_response(
                id,
                json!({ "protocolVersion": "2025-11-25", "capabilities": {} }),
            ));
        });
        client.connect().await.unwrap();
        init.await.unwrap();
        let call_client = Arc::clone(&client);
        let call = tokio::spawn(async move {
            call_client
                .call_tool("wait", Map::new(), McpRequestOptions::default())
                .await
        });
        wait_until(|| !requests.lock().unwrap().is_empty()).await;
        client.close().await;
        let error = call.await.unwrap().unwrap_err();
        assert_eq!(error.to_string(), "MCP connection closed");
    }

    #[test]
    fn formats_call_results_and_structured_fallback() {
        let text = read_call_result(&json!({
            "content": [
                { "type": "text", "text": "hello" },
                { "type": "image", "mimeType": "image/png", "data": "aGVsbG8=" },
                { "type": "resource", "resource": { "uri": "file:///a.txt", "text": "file body" } },
                { "type": "resource", "resource": { "uri": "file:///b.bin", "blob": "aGVsbG8=" } },
                { "type": "resource_link", "uri": "file:///c" },
                { "type": "audio" },
                { "not": "a block with type" },
            ]
        }));
        assert!(!text.is_error);
        assert_eq!(
            text.content,
            "hello\n\n[image content (image/png, 5 bytes) is not shown here]\n\n[resource file:///a.txt]\nfile body\n\n[binary resource file:///b.bin (unknown type, 5 bytes) is not shown here]\n\n[resource link file:///c]\n\n[audio content is not shown here]\n\n[unknown content is not shown here]"
        );
        let structured = read_call_result(&json!({
            "content": [],
            "structuredContent": { "answer": 42 }
        }));
        assert_eq!(structured.content, "{\n  \"answer\": 42\n}");
        let failed = read_call_result(&json!({ "isError": true, "content": [] }));
        assert!(failed.is_error);
        assert_eq!(
            failed.content,
            "The MCP server reported a failure without details."
        );
        let empty = read_call_result(&json!({}));
        assert!(!empty.is_error);
        assert_eq!(empty.content, "The MCP server returned no content.");
        let missing = read_call_result(&json!(null));
        assert!(missing.is_error);
        assert_eq!(missing.content, "The MCP server returned no result.");
        assert_eq!(base64_decoded_len("aGVsbG8="), 5);
        assert_eq!(base64_decoded_len("YQ=="), 1);
        assert_eq!(base64_decoded_len(""), 0);
    }
}
