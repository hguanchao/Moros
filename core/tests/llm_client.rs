use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use moros_core::llm::{
    CanonicalMessage, CanonicalPart, CompleteOptions, ImageMediaType, LlmClient, LlmClientOptions,
    ModelRequest, ProviderApi, RetryLimits, RetrySleep, StopReason, StreamDeltaCallback,
    UserContent, is_retryable,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

type MockResponse = (u16, Vec<(&'static str, String)>, Vec<u8>);

struct MockServer {
    addr: SocketAddr,
    captured: Arc<Mutex<Vec<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn spawn(responses: Vec<MockResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);
        let handle = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            for (status, headers, body) in responses {
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            if Instant::now() >= deadline {
                                return;
                            }
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(error) => panic!("accept failed: {error}"),
                    }
                };
                let raw = read_http_request(&mut stream);
                captured_clone.lock().unwrap().push(raw);
                let header_refs: Vec<(&str, &str)> = headers
                    .iter()
                    .map(|(name, value)| (*name, value.as_str()))
                    .collect();
                let _ = write_response(&mut stream, status, &header_refs, &body);
            }
        });
        Self {
            addr,
            captured,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn finish(mut self) -> Vec<String> {
        self.handle.take().unwrap().join().unwrap();
        self.captured.lock().unwrap().clone()
    }
}

fn read_http_request(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut raw = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let read = stream.read(&mut buffer).expect("read request");
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
        let Some(header_end) = raw.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..header_end]);
        let content_length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        if raw.len() >= header_end + 4 + content_length {
            return String::from_utf8_lossy(&raw[..header_end + 4 + content_length]).into_owned();
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn retryable_error_response(headers: Vec<(&'static str, String)>) -> MockResponse {
    (
        429,
        headers,
        br#"{"error":{"message":"Slow down","code":"rate_limit"}}"#.to_vec(),
    )
}

fn sse_response(events: &[&str]) -> MockResponse {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(event);
        body.push_str("\n\n");
    }
    (
        200,
        vec![
            ("content-type", "text/event-stream".to_string()),
            ("cache-control", "no-cache".to_string()),
        ],
        body.into_bytes(),
    )
}

fn complete_chat_sse(text: &str) -> MockResponse {
    let delta = json!({
        "choices": [{"delta": {"content": text}, "finish_reason": "stop"}]
    })
    .to_string();
    sse_response(&[&delta, "[DONE]"])
}

fn base_request(base_url: &str) -> ModelRequest {
    ModelRequest {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        api: ProviderApi::ChatCompletions,
        base_url: base_url.to_string(),
        proxy_mode: None,
        http_proxy: None,
        api_key: "secret-key".to_string(),
        headers: Some(BTreeMap::from([("x-test".to_string(), "yes".to_string())])),
        timeout_ms: Some(5_000),
        stream_idle_timeout_sec: None,
        max_tokens: 64,
        reasoning_effort: None,
        messages: vec![CanonicalMessage::User {
            content: UserContent::Text("hello".to_string()),
        }],
        tools: None,
    }
}

fn fixed_client(retry: RetryLimits) -> (LlmClient, Arc<Mutex<Vec<u64>>>) {
    let slept = Arc::new(Mutex::new(Vec::new()));
    let sleep_sink = Arc::clone(&slept);
    let sleep: RetrySleep = Arc::new(move |delay| -> Pin<Box<dyn Future<Output = ()> + Send>> {
        sleep_sink.lock().unwrap().push(delay);
        Box::pin(async {})
    });
    let client = LlmClient::new(LlmClientOptions {
        env: Some(HashMap::new()),
        now: Some(Arc::new(|| 1_000_000)),
        random: Some(Arc::new(|| 0.5)),
        sleep: Some(sleep),
        retry,
    });
    (client, slept)
}

fn collector() -> (Arc<Mutex<Vec<String>>>, StreamDeltaCallback) {
    let chunks = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&chunks);
    let callback: StreamDeltaCallback =
        Arc::new(move |piece| sink.lock().unwrap().push(piece.to_string()));
    (chunks, callback)
}

fn request_body(raw: &str) -> Value {
    let (_, body) = raw.split_once("\r\n\r\n").expect("http body separator");
    serde_json::from_str(body).expect("json request body")
}

#[tokio::test]
async fn complete_sends_request_streams_text_and_reasoning() {
    let server = MockServer::spawn(vec![sse_response(&[
        r#"{"choices":[{"delta":{"reasoning_content":"think ","content":"hel"}}]}"#,
        r#"{"choices":[{"delta":{"content":"lo"},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":5}}"#,
        "[DONE]",
    ])]);
    let (client, slept) = fixed_client(RetryLimits::default());
    let (text_chunks, on_text) = collector();
    let (reasoning_chunks, on_reasoning) = collector();
    let request = base_request(&server.base_url());

    let response = client
        .complete(
            &request,
            CompleteOptions {
                on_text: Some(on_text),
                on_reasoning: Some(on_reasoning),
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(response.text, "hello");
    assert_eq!(response.reasoning.as_deref(), Some("think "));
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert!(response.tool_calls.is_empty());
    let usage = response.usage.expect("usage");
    assert_eq!(usage.input_tokens, 12);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(*text_chunks.lock().unwrap(), vec!["hel", "lo"]);
    assert_eq!(*reasoning_chunks.lock().unwrap(), vec!["think "]);
    assert!(slept.lock().unwrap().is_empty());

    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    let raw = &requests[0];
    let lower = raw.to_ascii_lowercase();
    assert!(raw.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(lower.contains("authorization: bearer secret-key\r\n"));
    assert!(lower.contains("content-type: application/json\r\n"));
    assert!(lower.contains("accept: text/event-stream\r\n"));
    assert!(lower.contains("x-test: yes\r\n"));
    assert!(lower.contains("user-agent: moros/"));
    let body = request_body(raw);
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["stream"], true);
    assert_eq!(body["max_tokens"], 64);
    assert_eq!(
        body["messages"][0],
        json!({"role": "user", "content": "hello"})
    );
}

#[tokio::test]
async fn retries_incomplete_stream_and_clears_partial_text_on_notice() {
    let server = MockServer::spawn(vec![
        sse_response(&[r#"{"choices":[{"delta":{"content":"par"}}]}"#]),
        complete_chat_sse("full"),
    ]);
    let (client, slept) = fixed_client(RetryLimits::default());
    let buffer = Arc::new(Mutex::new(String::new()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let text_sink = Arc::clone(&buffer);
    let seen_sink = Arc::clone(&seen);
    let on_text: StreamDeltaCallback = Arc::new(move |piece| {
        text_sink.lock().unwrap().push_str(piece);
        seen_sink.lock().unwrap().push(piece.to_string());
    });
    let retries = Arc::new(AtomicUsize::new(0));
    let retry_buffer = Arc::clone(&buffer);
    let retry_count = Arc::clone(&retries);
    let on_retry: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        retry_buffer.lock().unwrap().clear();
        retry_count.fetch_add(1, Ordering::SeqCst);
    });

    let response = client
        .complete(
            &base_request(&server.base_url()),
            CompleteOptions {
                on_text: Some(on_text),
                on_retry: Some(on_retry),
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(response.text, "full");
    assert_eq!(*buffer.lock().unwrap(), "full");
    assert_eq!(*seen.lock().unwrap(), vec!["par", "full"]);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    assert_eq!(*slept.lock().unwrap(), vec![500]);
    assert_eq!(server.finish().len(), 2);
}

#[tokio::test]
async fn does_not_retry_non_retryable_stream_errors() {
    let server = MockServer::spawn(vec![sse_response(&["not-json"])]);
    let (client, slept) = fixed_client(RetryLimits::default());
    let retries = Arc::new(AtomicUsize::new(0));
    let retry_count = Arc::clone(&retries);
    let on_retry: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        retry_count.fetch_add(1, Ordering::SeqCst);
    });

    let error = client
        .complete(
            &base_request(&server.base_url()),
            CompleteOptions {
                on_retry: Some(on_retry),
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap_err();

    assert_eq!(
        error.message,
        "Chat Completions stream contained invalid JSON"
    );
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
    assert_eq!(retries.load(Ordering::SeqCst), 0);
    assert!(slept.lock().unwrap().is_empty());
    assert_eq!(server.finish().len(), 1);
}

#[tokio::test]
async fn uses_default_three_retries_and_resolves_backoff() {
    let server = MockServer::spawn(vec![
        retryable_error_response(vec![]),
        retryable_error_response(vec![]),
        retryable_error_response(vec![]),
        complete_chat_sse("done"),
    ]);
    let (client, slept) = fixed_client(RetryLimits::default());
    let retries = Arc::new(AtomicUsize::new(0));
    let retry_count = Arc::clone(&retries);
    let on_retry: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        retry_count.fetch_add(1, Ordering::SeqCst);
    });

    let response = client
        .complete(
            &base_request(&server.base_url()),
            CompleteOptions {
                on_retry: Some(on_retry),
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(response.text, "done");
    assert_eq!(retries.load(Ordering::SeqCst), 0);
    assert_eq!(*slept.lock().unwrap(), vec![500, 1000, 2000]);
    assert_eq!(server.finish().len(), 4);
}

#[tokio::test]
async fn client_and_per_call_retry_limits_compose() {
    let server = MockServer::spawn(vec![retryable_error_response(vec![])]);
    let (client, slept) = fixed_client(RetryLimits {
        max_retries: Some(0),
        max_delay_ms: None,
    });

    let error = client
        .complete(
            &base_request(&server.base_url()),
            CompleteOptions::default(),
        )
        .await
        .unwrap_err();

    assert_eq!(error.message, "Slow down");
    assert_eq!(error.status, Some(429));
    assert!(slept.lock().unwrap().is_empty());
    assert_eq!(server.finish().len(), 1);

    let server = MockServer::spawn(vec![
        retryable_error_response(vec![("retry-after-ms", "9999".to_string())]),
        complete_chat_sse("ok"),
    ]);
    let (client, slept) = fixed_client(RetryLimits {
        max_retries: Some(0),
        max_delay_ms: Some(10),
    });
    let response = client
        .complete(
            &base_request(&server.base_url()),
            CompleteOptions {
                retry: RetryLimits {
                    max_retries: Some(1),
                    max_delay_ms: Some(50),
                },
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(response.text, "ok");
    assert_eq!(*slept.lock().unwrap(), vec![50]);
    assert_eq!(server.finish().len(), 2);
}

#[tokio::test]
async fn validates_messages_before_transport() {
    let mut request = base_request("http://127.0.0.1:1");
    request.messages = vec![CanonicalMessage::User {
        content: UserContent::Parts(vec![CanonicalPart::Image {
            media_type: ImageMediaType::Png,
            data: "not base64!".to_string(),
        }]),
    }];
    let retries = Arc::new(AtomicUsize::new(0));
    let retry_count = Arc::clone(&retries);
    let on_retry: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        retry_count.fetch_add(1, Ordering::SeqCst);
    });

    let error = LlmClient::default()
        .complete(
            &request,
            CompleteOptions {
                on_retry: Some(on_retry),
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap_err();

    assert_eq!(error.message, "Image data must be valid Base64");
    assert_eq!(error.status, None);
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
    assert_eq!(retries.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn pre_cancelled_signal_aborts_before_transport() {
    let (client, slept) = fixed_client(RetryLimits::default());
    let token = CancellationToken::new();
    token.cancel();
    let started = Instant::now();

    let error = client
        .complete(
            &base_request("http://127.0.0.1:1"),
            CompleteOptions {
                signal: Some(token),
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap_err();

    assert_eq!(error.message, "Request aborted");
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
    assert!(started.elapsed() < Duration::from_millis(100));
    assert!(slept.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_during_stream_aborts_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured);
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept streaming connection");
        let raw = read_http_request(&mut stream);
        captured_clone.lock().unwrap().push(raw);
        let head = b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 1000\r\n\r\n";
        let _ = stream.write_all(head);
        let _ = stream.write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"part\"}}]}\n\n");
        let _ = stream.flush();
        thread::sleep(Duration::from_millis(150));
    });
    let (client, slept) = fixed_client(RetryLimits::default());
    let token = CancellationToken::new();
    let trigger = token.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(15)).await;
        trigger.cancel();
    });
    let retries = Arc::new(AtomicUsize::new(0));
    let retry_count = Arc::clone(&retries);
    let on_retry: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        retry_count.fetch_add(1, Ordering::SeqCst);
    });
    let started = Instant::now();

    let error = client
        .complete(
            &base_request(&format!("http://{addr}")),
            CompleteOptions {
                signal: Some(token),
                on_retry: Some(on_retry),
                ..CompleteOptions::default()
            },
        )
        .await
        .unwrap_err();
    let elapsed = started.elapsed();
    canceller.await.unwrap();
    handle.join().unwrap();

    assert_eq!(error.message, "Request aborted");
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
    assert_eq!(retries.load(Ordering::SeqCst), 0);
    assert!(slept.lock().unwrap().is_empty());
    assert!(elapsed < Duration::from_millis(130), "elapsed: {elapsed:?}");
    assert_eq!(captured.lock().unwrap().len(), 1);
}
