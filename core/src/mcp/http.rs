//! MCP Streamable HTTP 传输（对应原 `mcp/http-transport.ts`）。
//!
//! 客户端消息用 POST；响应可能是单个 JSON，也可能是 SSE 流（服务端在干活过程中把
//! 进度/结果推回来）。初始化完成后另开一条 GET 流接收服务端主动通知；404/405/406/501
//! 视为服务端没有该通道，安静停止，不影响工具调用。

use std::collections::BTreeMap;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::Response;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::json_rpc::{McpError, parse_json_rpc_message};
use super::transport::{McpTransport, TransportEvent, TransportFuture};
use crate::llm::sse::{SseOptions, SseStream};

const ERROR_BODY_CHARS: usize = 500;
const ERROR_BODY_READ_BYTES: usize = 4 * 1024;
const GET_STREAM_RETRY_DELAYS_MS: [u64; 5] = [1_000, 2_000, 4_000, 8_000, 16_000];

/// Streamable HTTP 传输选项。
pub struct HttpTransportOptions {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// 是否在初始化后打开 server→client 的 GET 事件流；默认 true。
    pub open_get_stream: bool,
}

struct HttpState {
    started: bool,
    closed: bool,
    session_id: Option<String>,
    protocol_version: Option<String>,
}

/// MCP Streamable HTTP 传输。
pub struct HttpTransport {
    url: String,
    custom_headers: HeaderMap,
    open_get_stream: bool,
    client: reqwest::Client,
    state: StdMutex<HttpState>,
    events: StdMutex<Option<UnboundedSender<TransportEvent>>>,
    get_task: StdMutex<Option<JoinHandle<()>>>,
    close_token: CancellationToken,
    closed_emitted: AtomicBool,
}

impl HttpTransport {
    pub fn new(options: HttpTransportOptions) -> Result<Self, McpError> {
        let mut custom_headers = HeaderMap::new();
        for (name, value) in &options.headers {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                McpError::Transport(format!("invalid MCP header name {name}: {error}"))
            })?;
            let header_value = HeaderValue::from_str(value).map_err(|error| {
                McpError::Transport(format!("invalid MCP header value for {name}: {error}"))
            })?;
            custom_headers.insert(header_name, header_value);
        }
        let client = reqwest::Client::builder()
            .build()
            .map_err(|error| McpError::Transport(error.to_string()))?;
        Ok(Self {
            url: options.url,
            custom_headers,
            open_get_stream: options.open_get_stream,
            client,
            state: StdMutex::new(HttpState {
                started: false,
                closed: false,
                session_id: None,
                protocol_version: None,
            }),
            events: StdMutex::new(None),
            get_task: StdMutex::new(None),
            close_token: CancellationToken::new(),
            closed_emitted: AtomicBool::new(false),
        })
    }

    fn emit_closed_once(&self) {
        if self.closed_emitted.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(sender) = self
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            let _ = sender.send(TransportEvent::Closed);
        }
    }

    fn events_sender(&self) -> Option<UnboundedSender<TransportEvent>> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn capture_session(&self, response: &Response) {
        let Some(session) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
        else {
            return;
        };
        if session.is_empty() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.session_id = Some(session.to_string());
    }

    fn build_headers(&self, accept: &str, with_content_type: bool) -> Result<HeaderMap, McpError> {
        let (session_id, protocol_version) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (state.session_id.clone(), state.protocol_version.clone())
        };
        let mut headers = HeaderMap::new();
        if with_content_type {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        headers.insert(
            ACCEPT,
            HeaderValue::from_str(accept)
                .map_err(|error| McpError::Transport(error.to_string()))?,
        );
        if let Some(session_id) = session_id
            && let Ok(value) = HeaderValue::from_str(&session_id)
        {
            headers.insert("mcp-session-id", value);
        }
        if let Some(version) = protocol_version
            && let Ok(value) = HeaderValue::from_str(&version)
        {
            headers.insert("mcp-protocol-version", value);
        }
        for (name, value) in &self.custom_headers {
            headers.insert(name.clone(), value.clone());
        }
        Ok(headers)
    }

    fn start_get_stream(&self) {
        if !self.open_get_stream {
            return;
        }
        let closed = self.state.lock().unwrap_or_else(|e| e.into_inner()).closed;
        if closed || self.close_token.is_cancelled() {
            return;
        }
        let mut slot = self.get_task.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }
        let Ok(headers) = self.build_headers("text/event-stream", false) else {
            return;
        };
        let Some(events) = self.events_sender() else {
            return;
        };
        let client = self.client.clone();
        let url = self.url.clone();
        let close = self.close_token.clone();
        let handle = tokio::spawn(async move {
            run_get_stream(client, url, headers, events, close).await;
        });
        *slot = Some(handle);
    }
}

impl McpTransport for HttpTransport {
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
                        "MCP HTTP transport already started".to_string(),
                    ));
                }
                state.started = true;
            }
            *self.events.lock().unwrap_or_else(|e| e.into_inner()) = Some(events);
            Ok(())
        })
    }

    fn set_protocol_version(&self, version: &str) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return;
            }
            state.protocol_version = Some(version.to_string());
        }
        self.start_get_stream();
    }

    fn send(
        &self,
        message: Value,
        signal: Option<CancellationToken>,
    ) -> TransportFuture<'_, Result<(), McpError>> {
        Box::pin(async move {
            {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if !state.started || state.closed {
                    return Err(McpError::connection_closed());
                }
            }
            let headers = self.build_headers("application/json, text/event-stream", true)?;
            let body = serde_json::to_string(&message)
                .map_err(|error| McpError::Transport(error.to_string()))?;
            let request = self
                .client
                .post(&self.url)
                .headers(headers)
                .body(body)
                .send();
            let response = cancellable(request, &self.close_token, signal.as_ref()).await?;
            self.capture_session(&response);
            let status = response.status();
            if !status.is_success() {
                let code = status.as_u16();
                let body = read_error_body(response).await;
                return Err(McpError::Http {
                    status: code,
                    message: format!("MCP HTTP request failed with status {code}"),
                    body,
                });
            }
            let content_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .map(|value| {
                    value
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase()
                });
            let Some(events) = self.events_sender() else {
                return Err(McpError::connection_closed());
            };
            if content_type.as_deref() == Some("text/event-stream") {
                let is_notification = !message
                    .as_object()
                    .is_some_and(|object| object.contains_key("id"));
                if is_notification {
                    let close = self.close_token.clone();
                    tokio::spawn(async move {
                        let _ = consume_sse(response, events, close, signal).await;
                    });
                    return Ok(());
                }
                let text = consume_sse(response, events, self.close_token.clone(), signal).await;
                return text;
            }
            let text = cancellable(response.text(), &self.close_token, signal.as_ref()).await?;
            if text.trim().is_empty() {
                return Ok(());
            }
            let parsed: Value = serde_json::from_str(&text).map_err(|_| {
                McpError::ConnectionClosed("MCP HTTP response was not valid JSON".to_string())
            })?;
            if let Value::Array(items) = parsed {
                for item in items {
                    let parsed = parse_json_rpc_message(item)?;
                    let _ = events.send(TransportEvent::Message(parsed));
                }
            } else {
                let parsed = parse_json_rpc_message(parsed)?;
                let _ = events.send(TransportEvent::Message(parsed));
            }
            Ok(())
        })
    }

    fn close(&self) -> TransportFuture<'_, ()> {
        Box::pin(async move {
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.closed {
                    return;
                }
                state.closed = true;
            }
            self.close_token.cancel();
            let handle = self
                .get_task
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(handle) = handle {
                handle.abort();
                let _ = handle.await;
            }
            self.emit_closed_once();
        })
    }
}

async fn cancellable<T, F>(
    future: F,
    close: &CancellationToken,
    signal: Option<&CancellationToken>,
) -> Result<T, McpError>
where
    F: std::future::Future<Output = Result<T, reqwest::Error>>,
{
    tokio::pin!(future);
    match signal {
        None => tokio::select! {
            result = &mut future => result.map_err(|error| McpError::Transport(error.to_string())),
            _ = close.cancelled() => Err(McpError::aborted()),
        },
        Some(signal) => tokio::select! {
            result = &mut future => result.map_err(|error| McpError::Transport(error.to_string())),
            _ = close.cancelled() => Err(McpError::aborted()),
            _ = signal.cancelled() => Err(McpError::aborted()),
        },
    }
}

async fn read_error_body(mut response: Response) -> String {
    let mut bytes = Vec::new();
    while bytes.len() < ERROR_BODY_READ_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = ERROR_BODY_READ_BYTES - bytes.len();
                let take = chunk.len().min(remaining);
                bytes.extend_from_slice(&chunk[..take]);
                if take < chunk.len() || bytes.len() >= ERROR_BODY_READ_BYTES {
                    break;
                }
            }
            _ => break,
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let total_chars = text.chars().count();
    let mut truncated: String = text.chars().take(ERROR_BODY_CHARS).collect();
    if total_chars > ERROR_BODY_CHARS {
        truncated.push('…');
    }
    truncated
}

async fn consume_sse(
    response: Response,
    events: UnboundedSender<TransportEvent>,
    close: CancellationToken,
    signal: Option<CancellationToken>,
) -> Result<(), McpError> {
    let extra = signal.unwrap_or_default();
    let mut stream = SseStream::new(response, SseOptions::default());
    loop {
        let next = tokio::select! {
            result = stream.next_message() => result,
            _ = close.cancelled() => return Err(McpError::aborted()),
            _ = extra.cancelled() => return Err(McpError::aborted()),
        };
        let message = match next {
            Ok(Some(message)) => message,
            Ok(None) => return Ok(()),
            Err(error) => {
                if close.is_cancelled() || extra.is_cancelled() {
                    return Err(McpError::aborted());
                }
                return Err(McpError::Transport(error.to_string()));
            }
        };
        if message.data.is_empty() || message.data == "[DONE]" {
            continue;
        }
        let parsed: Value = serde_json::from_str(&message.data).map_err(|_| {
            McpError::ConnectionClosed("MCP SSE event was not valid JSON".to_string())
        })?;
        let parsed = parse_json_rpc_message(parsed)?;
        let _ = events.send(TransportEvent::Message(parsed));
    }
}

async fn run_get_stream(
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    events: UnboundedSender<TransportEvent>,
    close: CancellationToken,
) {
    let mut attempts = 0usize;
    loop {
        if close.is_cancelled() {
            return;
        }
        let response = tokio::select! {
            result = client.get(&url).headers(headers.clone()).send() => result,
            _ = close.cancelled() => return,
        };
        let response = match response {
            Ok(response) => response,
            Err(_) => {
                if close.is_cancelled() || !sleep_get_retry(&mut attempts, &close).await {
                    return;
                }
                continue;
            }
        };
        if !response.status().is_success() {
            let status = response.status().as_u16();
            if matches!(status, 404 | 405 | 406 | 501) {
                return;
            }
            if !sleep_get_retry(&mut attempts, &close).await {
                return;
            }
            continue;
        }
        attempts = 0;
        let _ = consume_sse(response, events.clone(), close.clone(), None).await;
        if close.is_cancelled() || !sleep_get_retry(&mut attempts, &close).await {
            return;
        }
    }
}

async fn sleep_get_retry(attempts: &mut usize, close: &CancellationToken) -> bool {
    let Some(delay) = GET_STREAM_RETRY_DELAYS_MS.get(*attempts).copied() else {
        return false;
    };
    *attempts += 1;
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_millis(delay)) => !close.is_cancelled(),
        _ = close.cancelled() => false,
    }
}
#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex as StdMutex};

    use serde_json::{Map, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::mcp::client::{McpClient, McpClientOptions, McpRequestOptions};

    #[derive(Clone, Debug)]
    struct TestRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: String,
    }

    struct TestResponse {
        status: u16,
        content_type: &'static str,
        body: String,
        extra_headers: Vec<(String, String)>,
    }

    fn json_response(value: Value) -> TestResponse {
        TestResponse {
            status: 200,
            content_type: "application/json",
            body: value.to_string(),
            extra_headers: Vec::new(),
        }
    }

    fn find_header_end(bytes: &[u8]) -> Option<usize> {
        bytes.windows(4).position(|window| window == b"\r\n\r\n")
    }

    async fn read_request(stream: &mut TcpStream) -> Option<TestRequest> {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = stream.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
            let Some(head_end) = find_header_end(&buffer) else {
                continue;
            };
            let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
            let mut lines = head.split("\r\n");
            let mut request_line = lines.next()?.split(' ');
            let method = request_line.next()?.to_string();
            let path = request_line.next()?.to_string();
            let mut headers = HashMap::new();
            for line in lines {
                if let Some((name, value)) = line.split_once(':') {
                    headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                }
            }
            let length = headers
                .get("content-length")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            let mut body = buffer[head_end + 4..].to_vec();
            while body.len() < length {
                let read = stream.read(&mut chunk).await.ok()?;
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read]);
            }
            body.truncate(length.min(body.len()));
            return Some(TestRequest {
                method,
                path,
                headers,
                body: String::from_utf8_lossy(&body).to_string(),
            });
        }
    }

    async fn spawn_http_server(
        handler: impl Fn(TestRequest) -> TestResponse + Send + Sync + 'static,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let Some(request) = read_request(&mut stream).await else {
                        return;
                    };
                    let response = handler(request);
                    let reason = match response.status {
                        200 => "OK",
                        202 => "Accepted",
                        _ => "Error",
                    };
                    let mut head = format!(
                        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        response.status,
                        reason,
                        response.content_type,
                        response.body.len()
                    );
                    for (name, value) in response.extra_headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(response.body.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (format!("http://{address}/mcp"), handle)
    }

    #[tokio::test]
    async fn streamable_http_posts_json_reads_sse_and_tracks_session_headers() {
        let recorded = Arc::new(StdMutex::new(Vec::<TestRequest>::new()));
        let recorder = Arc::clone(&recorded);
        let (url, server) = spawn_http_server(move |request| {
            recorder.lock().unwrap().push(request.clone());
            if request.method == "GET" {
                return TestResponse {
                    status: 405,
                    content_type: "text/plain",
                    body: String::new(),
                    extra_headers: Vec::new(),
                };
            }
            let message: Value = serde_json::from_str(&request.body).expect("json body");
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "initialize" => {
                    let mut response = json_response(json!({
                        "jsonrpc": "2.0",
                        "id": message.get("id"),
                        "result": {
                            "protocolVersion": "2025-06-18",
                            "capabilities": { "tools": {} },
                            "instructions": "http fixture",
                        }
                    }));
                    response
                        .extra_headers
                        .push(("mcp-session-id".to_string(), "sess-1".to_string()));
                    response
                }
                "notifications/initialized" => TestResponse {
                    status: 202,
                    content_type: "application/json",
                    body: String::new(),
                    extra_headers: Vec::new(),
                },
                "tools/list" => json_response(json!({
                    "jsonrpc": "2.0",
                    "id": message.get("id"),
                    "result": {
                        "tools": [{
                            "name": "echo",
                            "description": "Echo",
                            "inputSchema": { "type": "object", "properties": {} }
                        }]
                    }
                })),
                "tools/call" => {
                    let name = message
                        .get("params")
                        .and_then(|params| params.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if name == "explode" {
                        TestResponse {
                            status: 500,
                            content_type: "text/plain",
                            body: "boom from server".to_string(),
                            extra_headers: Vec::new(),
                        }
                    } else {
                        let event = json!({
                            "jsonrpc": "2.0",
                            "id": message.get("id"),
                            "result": { "content": [{ "type": "text", "text": "sse:ok" }] }
                        });
                        TestResponse {
                            status: 200,
                            content_type: "text/event-stream",
                            body: format!("event: message\ndata: {event}\n\n"),
                            extra_headers: Vec::new(),
                        }
                    }
                }
                _ => json_response(json!({
                    "jsonrpc": "2.0",
                    "id": message.get("id"),
                    "result": {}
                })),
            }
        })
        .await;

        let mut headers = BTreeMap::new();
        headers.insert("X-Test".to_string(), "1".to_string());
        let transport = Arc::new(
            HttpTransport::new(HttpTransportOptions {
                url,
                headers,
                open_get_stream: true,
            })
            .expect("transport"),
        );
        let client = Arc::new(McpClient::new(
            transport,
            McpClientOptions {
                client_name: "moros-http-test".to_string(),
                version: "0.1.0".to_string(),
                control_timeout_ms: Some(2_000),
                call_timeout_ms: 2_000,
                ..McpClientOptions::default()
            },
        ));
        client.connect().await.expect("connect");
        assert_eq!(client.instructions().as_deref(), Some("http fixture"));
        let tools = client
            .list_tools(McpRequestOptions::default())
            .await
            .expect("list tools");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "echo");
        let result = client
            .call_tool("echo", Map::new(), McpRequestOptions::default())
            .await
            .expect("call tool");
        assert_eq!(result.content, "sse:ok");
        let error = client
            .call_tool("explode", Map::new(), McpRequestOptions::default())
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "MCP HTTP request failed with status 500: boom from server"
        );
        for _ in 0..100 {
            if recorded
                .lock()
                .unwrap()
                .iter()
                .any(|request| request.method == "GET")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let requests = recorded.lock().unwrap().clone();
        let initialize = requests
            .iter()
            .find(|request| request.body.contains("\"initialize\""))
            .unwrap();
        assert_eq!(initialize.path, "/mcp");
        assert_eq!(
            initialize.headers.get("x-test").map(String::as_str),
            Some("1")
        );
        assert!(!initialize.headers.contains_key("mcp-session-id"));
        let list = requests
            .iter()
            .find(|request| request.body.contains("\"tools/list\""))
            .unwrap();
        assert_eq!(
            list.headers.get("mcp-session-id").map(String::as_str),
            Some("sess-1")
        );
        assert_eq!(
            list.headers.get("mcp-protocol-version").map(String::as_str),
            Some("2025-06-18")
        );
        assert_eq!(list.headers.get("x-test").map(String::as_str), Some("1"));
        let get = requests
            .iter()
            .find(|request| request.method == "GET")
            .expect("GET stream attempted");
        assert_eq!(
            get.headers.get("accept").map(String::as_str),
            Some("text/event-stream")
        );
        assert_eq!(
            get.headers.get("mcp-session-id").map(String::as_str),
            Some("sess-1")
        );
        client.close().await;
        server.abort();
    }
}
