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
