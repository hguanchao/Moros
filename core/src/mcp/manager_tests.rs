use serde_json::json;
use std::sync::atomic::AtomicBool;
use tokio::sync::mpsc::UnboundedSender;

use super::*;
use crate::mcp::json_rpc::{JsonRpcMessage, parse_json_rpc_message};
use crate::mcp::transport::{McpTransport, TransportEvent, TransportFuture};

type Behavior = Arc<dyn Fn(&Value) -> Vec<Value> + Send + Sync>;

struct FakeTransport {
    sent: StdMutex<Vec<Value>>,
    sink: StdMutex<Option<UnboundedSender<TransportEvent>>>,
    behavior: Behavior,
    closed: AtomicBool,
}

impl FakeTransport {
    fn new(behavior: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            sent: StdMutex::new(Vec::new()),
            sink: StdMutex::new(None),
            behavior: Arc::new(behavior),
            closed: AtomicBool::new(false),
        })
    }

    fn emit_closed(&self) {
        if let Some(sender) = lock_unpoisoned(&self.sink).clone() {
            let _ = sender.send(TransportEvent::Closed);
        }
    }
}

impl McpTransport for FakeTransport {
    fn start(
        &self,
        events: UnboundedSender<TransportEvent>,
    ) -> TransportFuture<'_, Result<(), McpError>> {
        *lock_unpoisoned(&self.sink) = Some(events);
        Box::pin(async { Ok(()) })
    }

    fn send(
        &self,
        message: Value,
        _signal: Option<CancellationToken>,
    ) -> TransportFuture<'_, Result<(), McpError>> {
        lock_unpoisoned(&self.sent).push(message.clone());
        if let Some(sink) = lock_unpoisoned(&self.sink).clone() {
            for reply in (self.behavior)(&message) {
                let parsed = parse_json_rpc_message(reply).expect("valid server reply");
                let _ = sink.send(TransportEvent::Message(parsed));
            }
        }
        Box::pin(async { Ok(()) })
    }

    fn close(&self) -> TransportFuture<'_, ()> {
        Box::pin(async move {
            if !self.closed.swap(true, Ordering::SeqCst) {
                self.emit_closed();
            }
        })
    }
}

fn server_behavior(
    tool_count: usize,
    tools: Vec<&'static str>,
) -> impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static {
    move |message| {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Vec::new();
        };
        let Some(id) = message.get("id").cloned() else {
            return Vec::new();
        };
        let result = match method {
            "initialize" => json!({
                "protocolVersion": "2025-11-25",
                "capabilities": { "tools": { "listChanged": true } },
            }),
            "tools/list" => {
                let tools: Vec<Value> = (0..tool_count)
                    .map(|index| {
                        let name = tools
                            .get(index)
                            .copied()
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("tool-{index}"));
                        json!({
                            "name": name,
                            "description": "test tool",
                            "inputSchema": { "type": "object", "properties": {} },
                        })
                    })
                    .collect();
                json!({ "tools": tools })
            }
            "ping" => json!({}),
            "tools/call" => {
                let tool = message
                    .get("params")
                    .and_then(|params| params.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                json!({ "content": [{ "type": "text", "text": format!("echo:{tool}") }] })
            }
            _ => json!({}),
        };
        vec![JsonRpcMessage::success_response(id, result)]
    }
}

fn stdio_config(name: &str) -> McpServerConfig {
    serde_json::from_value(json!({
        "name": name,
        "type": "stdio",
        "command": "fake-server",
    }))
    .expect("config")
}

fn test_manager(
    root: PathBuf,
    configs: Vec<McpServerConfig>,
    factory: TransportFactory,
    delays: Vec<u64>,
) -> Arc<McpManager> {
    Arc::new(McpManager::new(McpManagerOptions {
        project_root: root,
        roots: None,
        servers: configs,
        version: "0.1.0".to_string(),
        env: Some(HashMap::new()),
        transport_factory: Some(factory),
        reconnect_delays_ms: Some(delays),
        startup_settle_ms: Some(1_000),
    }))
}

async fn wait_for_status(
    manager: &Arc<McpManager>,
    mut predicate: impl FnMut(&McpStatus) -> bool,
) -> McpStatus {
    for _ in 0..400 {
        if let Some(status) = manager.status().into_iter().next()
            && predicate(&status)
        {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("status did not match in time: {:?}", manager.status());
}

#[tokio::test]
async fn reconnects_after_disconnect_and_calls_tools_on_new_connection() {
    let created: Arc<StdMutex<Vec<Arc<FakeTransport>>>> = Arc::new(StdMutex::new(Vec::new()));
    let created_factory = Arc::clone(&created);
    let attempt = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let factory: TransportFactory = Arc::new(move |_, _| {
        let index = attempt.fetch_add(1, Ordering::SeqCst);
        let transport = if index == 0 {
            FakeTransport::new(server_behavior(1, vec!["echo"]))
        } else {
            FakeTransport::new(server_behavior(2, vec!["echo", "second"]))
        };
        created_factory.lock().unwrap().push(Arc::clone(&transport));
        Ok(transport)
    });
    let root = tempfile::tempdir().unwrap();
    let manager = test_manager(
        root.path().to_path_buf(),
        vec![stdio_config("fixture")],
        factory,
        vec![30],
    );
    manager.start();
    manager.await_startup().await;
    let status = manager.status().remove(0);
    assert_eq!(status.status, McpConnectionStatus::Connected);
    assert_eq!(status.detail, "1 tool(s)");
    assert_eq!(manager.tool_infos().len(), 1);
    let result = manager
        .call_tool("fixture", "echo", Map::new(), McpRequestOptions::default())
        .await;
    assert_eq!(result.content, "echo:echo");
    assert!(!result.is_error);
    assert_eq!(manager.health_check().await, vec!["fixture: ok"]);

    created.lock().unwrap()[0].emit_closed();
    let status = wait_for_status(&manager, |status| {
        status.status == McpConnectionStatus::Unreachable
            && status.detail.contains("(retrying: attempt 1/1)")
    })
    .await;
    assert!(status.detail.contains("Connection closed"));
    let status = wait_for_status(&manager, |status| {
        status.status == McpConnectionStatus::Connected && status.detail == "2 tool(s)"
    })
    .await;
    assert_eq!(status.detail, "2 tool(s)");
    assert_eq!(created.lock().unwrap().len(), 2);
    let result = manager
        .call_tool(
            "fixture",
            "second",
            Map::new(),
            McpRequestOptions::default(),
        )
        .await;
    assert_eq!(result.content, "echo:second");

    manager.close().await;
    assert!(
        manager
            .status()
            .iter()
            .all(|status| status.status == McpConnectionStatus::Disabled)
    );
}

#[tokio::test]
async fn failed_startup_exhausts_retries_until_manual_reconnect_recovers() {
    let fail = Arc::new(AtomicBool::new(true));
    let attempt = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fail_factory = Arc::clone(&fail);
    let attempt_factory = Arc::clone(&attempt);
    let factory: TransportFactory = Arc::new(move |_, _| {
        attempt_factory.fetch_add(1, Ordering::SeqCst);
        let fail_flag = Arc::clone(&fail_factory);
        Ok(FakeTransport::new(move |message| {
            let Some(id) = message.get("id").cloned() else {
                return Vec::new();
            };
            if fail_flag.load(Ordering::SeqCst) {
                return vec![JsonRpcMessage::error_response(id, -32000, "rejected")];
            }
            let result = match message.get("method").and_then(Value::as_str).unwrap_or("") {
                "initialize" => json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": { "tools": {} },
                }),
                "tools/list" => json!({
                    "tools": [{ "name": "echo", "inputSchema": { "type": "object" } }]
                }),
                _ => json!({}),
            };
            vec![JsonRpcMessage::success_response(id, result)]
        }))
    });
    let root = tempfile::tempdir().unwrap();
    let manager = test_manager(
        root.path().to_path_buf(),
        vec![stdio_config("fixture")],
        factory,
        vec![20, 20],
    );
    manager.start();
    manager.await_startup().await;
    let status = wait_for_status(&manager, |status| {
        status.status == McpConnectionStatus::Unreachable
            && status
                .detail
                .contains("retries exhausted; reconnect from /mcps")
    })
    .await;
    assert!(status.detail.contains("rejected"), "{}", status.detail);
    assert_eq!(attempt.load(Ordering::SeqCst), 3);

    let message = manager.reconnect("fixture").await.expect("reconnect");
    assert_eq!(message, "Could not reconnect fixture: rejected");
    let status = wait_for_status(&manager, |status| {
        status.detail.contains("(retrying: attempt 1/2)")
    })
    .await;
    assert_eq!(status.status, McpConnectionStatus::Unreachable);
    fail.store(false, Ordering::SeqCst);
    let message = manager.reconnect("fixture").await.expect("reconnect");
    assert_eq!(message, "Reconnected fixture: 1 tool(s)");
    let status = manager.status().remove(0);
    assert_eq!(status.status, McpConnectionStatus::Connected);
    assert_eq!(status.detail, "1 tool(s)");
    let error = manager.reconnect("missing").await.unwrap_err();
    assert_eq!(error.to_string(), "Unknown MCP server: missing");
    manager.close().await;
}

#[tokio::test]
async fn health_check_failure_marks_unreachable_and_schedules_retry() {
    let healthy = Arc::new(AtomicBool::new(true));
    let factory_healthy = Arc::clone(&healthy);
    let factory: TransportFactory = Arc::new(move |_, _| {
        let healthy = Arc::clone(&factory_healthy);
        Ok(FakeTransport::new(move |message| {
            let Some(method) = message.get("method").and_then(Value::as_str) else {
                return Vec::new();
            };
            let Some(id) = message.get("id").cloned() else {
                return Vec::new();
            };
            if !healthy.load(Ordering::SeqCst) && matches!(method, "ping" | "tools/list") {
                return vec![JsonRpcMessage::error_response(
                    id,
                    -32000,
                    "fixture offline",
                )];
            }
            let result = match method {
                "initialize" => json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": { "tools": {} },
                }),
                "tools/list" => json!({
                    "tools": [{ "name": "echo", "inputSchema": { "type": "object" } }]
                }),
                "ping" => json!({}),
                _ => json!({}),
            };
            vec![JsonRpcMessage::success_response(id, result)]
        }))
    });
    let root = tempfile::tempdir().unwrap();
    let manager = test_manager(
        root.path().to_path_buf(),
        vec![stdio_config("fixture")],
        factory,
        vec![40, 40],
    );
    manager.start();
    manager.await_startup().await;
    assert_eq!(manager.health_check().await, vec!["fixture: ok"]);

    healthy.store(false, Ordering::SeqCst);
    assert_eq!(
        manager.health_check().await,
        vec!["fixture: failed (fixture offline)"]
    );
    let status = manager.status().remove(0);
    assert_eq!(status.status, McpConnectionStatus::Unreachable);
    assert!(
        status.detail.contains("fixture offline"),
        "{}",
        status.detail
    );
    assert!(
        status.detail.contains("(retrying: attempt 1/2)"),
        "{}",
        status.detail
    );
    manager.close().await;
}

#[tokio::test]
async fn sse_transport_is_reported_unsupported_without_spawning() {
    let factory: TransportFactory = Arc::new(|_, _| panic!("factory must not be called for sse"));
    let config: McpServerConfig = serde_json::from_value(json!({
        "name": "legacy",
        "type": "sse",
        "url": "http://127.0.0.1:9/sse",
    }))
    .expect("config");
    let root = tempfile::tempdir().unwrap();
    let manager = test_manager(root.path().to_path_buf(), vec![config], factory, vec![20]);
    manager.start();
    manager.await_startup().await;
    let status = manager.status().remove(0);
    assert_eq!(status.status, McpConnectionStatus::Unreachable);
    assert_eq!(
        status.detail,
        "SSE transport is not supported; use Streamable HTTP instead"
    );
    manager.close().await;
}

#[test]
fn redacts_credentials_from_status_text() {
    let text = "Authorization: Bearer secret-token api_key=abc123 password: hunter2";
    let redacted = redact_text(text);
    assert!(!redacted.contains("secret-token"));
    assert!(!redacted.contains("abc123"));
    assert!(!redacted.contains("hunter2"));
    assert!(redacted.contains("***"));
}
