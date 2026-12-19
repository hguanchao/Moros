use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use moros_core::llm::{
    CLIENT_USER_AGENT, HttpRequestSpec, HttpTransport, HttpTransportOptions, ModelRequest,
    ProviderApi, ProviderError, ProxyMode, is_retryable,
};
use reqwest::header::{HeaderMap, HeaderValue};
use tokio_util::sync::CancellationToken;

fn transport() -> HttpTransport {
    HttpTransport::new(HttpTransportOptions {
        env: Some(HashMap::new()),
    })
}

fn request(
    timeout_ms: Option<u64>,
    proxy_mode: Option<ProxyMode>,
    http_proxy: Option<&str>,
) -> ModelRequest {
    ModelRequest {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        api: ProviderApi::ChatCompletions,
        base_url: "https://test.invalid/v1".to_string(),
        proxy_mode,
        http_proxy: http_proxy.map(str::to_string),
        api_key: "test".to_string(),
        headers: None,
        timeout_ms,
        stream_idle_timeout_sec: None,
        max_tokens: 100,
        reasoning_effort: None,
        messages: vec![],
        tools: None,
    }
}

fn json_spec(url: String, body: &str) -> HttpRequestSpec {
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    HttpRequestSpec {
        url,
        headers,
        body: body.to_string(),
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
        let Some(header_end) = find_header_end(&raw) else {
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

fn find_header_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|window| window == b"\r\n\r\n")
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        205 => "Reset Content",
        402 => "Payment Required",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        _ => "Status",
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let reason = status_reason(status);
    let mut head = if matches!(status, 204 | 205) {
        format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n")
    } else {
        format!(
            "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        )
    };
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn spawn_responder(
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept response connection");
        let _ = read_http_request(&mut stream);
        let header_refs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let _ = write_response(&mut stream, status, &header_refs, &body);
    });
    (addr, handle)
}

fn spawn_capturing_responder(
    status: u16,
    body: &str,
) -> (SocketAddr, Arc<Mutex<String>>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(String::new()));
    let captured_clone = Arc::clone(&captured);
    let body = body.to_string();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept captured connection");
        let raw = read_http_request(&mut stream);
        *captured_clone.lock().unwrap() = raw;
        let _ = write_response(&mut stream, status, &[], body.as_bytes());
    });
    (addr, captured, handle)
}

async fn response_bytes(
    response: reqwest::Response,
    _signal: CancellationToken,
) -> Result<Vec<u8>, ProviderError> {
    response
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|error| ProviderError::new(error.to_string()))
}

#[tokio::test]
async fn posts_json_with_default_user_agent_and_passes_response_to_consume() {
    let (addr, captured, handle) = spawn_capturing_responder(200, "reply");
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    headers.insert("x-test", HeaderValue::from_static("yes"));
    let spec = HttpRequestSpec {
        url: format!("http://{addr}/v1/chat"),
        headers,
        body: "{\"a\":1}".to_string(),
    };
    let req = request(Some(5_000), None, None);
    let body = transport()
        .with_response(&req, spec, None, |response, signal| async move {
            assert!(!signal.is_cancelled());
            assert_eq!(response.status().as_u16(), 200);
            response
                .bytes()
                .await
                .map(|bytes| bytes.to_vec())
                .map_err(|error| ProviderError::new(error.to_string()))
        })
        .await
        .unwrap();

    assert_eq!(body, b"reply");
    let raw = captured.lock().unwrap().clone();
    let lower = raw.to_ascii_lowercase();
    assert!(raw.starts_with("POST /v1/chat HTTP/1.1\r\n"));
    assert!(lower.contains(&format!(
        "user-agent: {}\r\n",
        CLIENT_USER_AGENT.to_ascii_lowercase()
    )));
    assert!(lower.contains("x-test: yes\r\n"));
    assert!(lower.contains("content-type: application/json\r\n"));
    assert!(raw.ends_with("{\"a\":1}"));
    handle.join().unwrap();
}

#[tokio::test]
async fn preserves_explicit_user_agent_header() {
    let (addr, captured, handle) = spawn_capturing_responder(200, "ok");
    let mut headers = HeaderMap::new();
    headers.insert("user-agent", HeaderValue::from_static("custom-agent/1.0"));
    let spec = HttpRequestSpec {
        url: format!("http://{addr}/ua"),
        headers,
        body: "{}".to_string(),
    };
    let req = request(Some(5_000), None, None);
    let _: Vec<u8> = transport()
        .with_response(&req, spec, None, response_bytes)
        .await
        .unwrap();

    let raw = captured.lock().unwrap().to_ascii_lowercase();
    assert!(raw.contains("user-agent: custom-agent/1.0\r\n"));
    assert!(!raw.contains(&format!(
        "user-agent: {}\r\n",
        CLIENT_USER_AGENT.to_ascii_lowercase()
    )));
    handle.join().unwrap();
}

#[tokio::test]
async fn maps_provider_error_responses_like_typescript() {
    let cases = [
        (
            402_u16,
            r#"{"error":{"message":"Insufficient credits","type":"insufficient_quota"}}"#,
            "Insufficient credits",
            Some("insufficient_quota"),
            false,
        ),
        (
            429,
            r#"{"error":{"message":"Slow down","code":"rate_limit_exceeded"}}"#,
            "Slow down",
            Some("rate_limit_exceeded"),
            true,
        ),
        (
            502,
            "gateway failure",
            "Provider request failed (15 bytes)",
            None,
            true,
        ),
    ];
    for (status, body, expected_message, expected_type, expected_retryable) in cases {
        let (addr, handle) = spawn_responder(
            status,
            vec![("content-type", "application/json".to_string())],
            body.as_bytes().to_vec(),
        );
        let req = request(Some(5_000), None, None);
        let spec = json_spec(format!("http://{addr}/v1/chat"), "{}");
        let error = transport()
            .with_response::<(), _, _>(&req, spec, None, |_response, _signal| async {
                Err(ProviderError::new("unexpected consume"))
            })
            .await
            .unwrap_err();
        assert_eq!(error.message, expected_message);
        assert_eq!(error.status, Some(status));
        assert_eq!(error.error_type.as_deref(), expected_type);
        assert_eq!(error.retryable, None);
        assert_eq!(is_retryable(&error), expected_retryable);
        let headers = error
            .headers
            .as_ref()
            .expect("response headers should be kept");
        assert_eq!(
            headers
                .get("content-type")
                .and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn maps_ok_null_body_statuses_to_retryable_no_body_error() {
    for status in [204_u16, 205] {
        let (addr, handle) = spawn_responder(status, vec![], vec![]);
        let req = request(Some(5_000), None, None);
        let spec = json_spec(format!("http://{addr}/empty"), "{}");
        let error = transport()
            .with_response::<(), _, _>(&req, spec, None, |_response, _signal| async {
                Err(ProviderError::new("unexpected consume"))
            })
            .await
            .unwrap_err();
        assert_eq!(error.message, "Provider response has no body");
        assert_eq!(error.retryable, Some(true));
        assert_eq!(error.status, None);
        assert_eq!(error.headers, None);
        assert!(is_retryable(&error));
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn consume_errors_pass_through() {
    let (addr, handle) = spawn_responder(200, vec![], b"ok".to_vec());
    let req = request(Some(5_000), None, None);
    let spec = json_spec(format!("http://{addr}/consume"), "{}");
    let error = transport()
        .with_response::<(), _, _>(&req, spec, None, |_response, _signal| async {
            Err(ProviderError::new("consume failed").with_retryable(false))
        })
        .await
        .unwrap_err();
    assert_eq!(error.message, "consume failed");
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
    handle.join().unwrap();
}

fn spawn_delayed_response(delay: Duration) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept delayed connection");
        let _ = read_http_request(&mut stream);
        thread::sleep(delay);
        let _ = write_response(&mut stream, 200, &[], b"late");
    });
    (addr, handle)
}

#[tokio::test]
async fn overall_timeout_covers_waiting_for_response_headers() {
    let (addr, handle) = spawn_delayed_response(Duration::from_millis(200));
    let req = request(Some(30), None, None);
    let spec = json_spec(format!("http://{addr}/slow"), "{}");
    let started = Instant::now();
    let error = transport()
        .with_response::<(), _, _>(&req, spec, None, |_response, _signal| async {
            Err(ProviderError::new("unexpected consume"))
        })
        .await
        .unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(error.message, "Provider request timed out");
    assert_eq!(error.retryable, Some(true));
    assert_eq!(error.status, None);
    assert_eq!(error.headers, None);
    assert_eq!(error.error_type, None);
    assert!(is_retryable(&error));
    assert!(elapsed < Duration::from_millis(150), "elapsed: {elapsed:?}");
    handle.join().unwrap();
}

#[tokio::test]
async fn overall_timeout_covers_consuming_response_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept slow body connection");
        let _ = read_http_request(&mut stream);
        let head = b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 10\r\n\r\nx";
        let _ = stream.write_all(head);
        let _ = stream.flush();
        thread::sleep(Duration::from_millis(200));
        let _ = stream.write_all(b"0123456789");
    });
    let req = request(Some(30), None, None);
    let spec = json_spec(format!("http://{addr}/slow-body"), "{}");
    let started = Instant::now();
    let error = transport()
        .with_response::<Vec<u8>, _, _>(&req, spec, None, response_bytes)
        .await
        .unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(error.message, "Provider request timed out");
    assert_eq!(error.retryable, Some(true));
    assert!(elapsed < Duration::from_millis(150), "elapsed: {elapsed:?}");
    handle.join().unwrap();
}

#[tokio::test]
async fn cancellation_aborts_before_or_during_request() {
    let req = request(Some(5_000), None, None);
    let spec = json_spec("http://127.0.0.1:1/never".to_string(), "{}");
    let token = CancellationToken::new();
    token.cancel();
    let started = Instant::now();
    let error = transport()
        .with_response::<(), _, _>(&req, spec, Some(&token), |_response, _signal| async {
            Err(ProviderError::new("unexpected consume"))
        })
        .await
        .unwrap_err();
    assert_eq!(error.message, "Request aborted");
    assert_eq!(error.retryable, Some(false));
    assert_eq!(error.status, None);
    assert!(!is_retryable(&error));
    assert!(started.elapsed() < Duration::from_millis(100));

    let (addr, handle) = spawn_delayed_response(Duration::from_millis(200));
    let spec = json_spec(format!("http://{addr}/cancel"), "{}");
    let token = CancellationToken::new();
    let trigger = token.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        trigger.cancel();
    });
    let started = Instant::now();
    let error = transport()
        .with_response::<(), _, _>(&req, spec, Some(&token), |_response, _signal| async {
            Err(ProviderError::new("unexpected consume"))
        })
        .await
        .unwrap_err();
    let elapsed = started.elapsed();
    canceller.await.unwrap();
    assert_eq!(error.message, "Request aborted");
    assert_eq!(error.retryable, Some(false));
    assert!(elapsed < Duration::from_millis(150), "elapsed: {elapsed:?}");
    handle.join().unwrap();
}

#[tokio::test]
async fn direct_mode_ignores_explicit_and_env_proxy() {
    let (addr, captured, handle) = spawn_capturing_responder(200, "direct");
    let mut env = HashMap::new();
    env.insert("HTTPS_PROXY".to_string(), "http://127.0.0.1:1".to_string());
    let transport = HttpTransport::new(HttpTransportOptions { env: Some(env) });
    let req = request(
        Some(5_000),
        Some(ProxyMode::Direct),
        Some("http://127.0.0.1:1"),
    );
    let spec = json_spec(format!("http://{addr}/direct"), "{}");
    let body = transport
        .with_response(&req, spec, None, response_bytes)
        .await
        .unwrap();
    assert_eq!(body, b"direct");
    let raw = captured.lock().unwrap().clone();
    assert!(raw.starts_with("POST /direct HTTP/1.1\r\n"));
    handle.join().unwrap();
}

#[tokio::test]
async fn explicit_and_env_proxy_selection_matches_contract() {
    let (addr, captured, handle) = spawn_capturing_responder(200, "manual");
    let proxy_url = format!("http://{addr}");
    let req = request(Some(5_000), Some(ProxyMode::Manual), Some(&proxy_url));
    let spec = json_spec("http://example.invalid/manual".to_string(), "{}");
    let body = transport()
        .with_response(&req, spec, None, response_bytes)
        .await
        .unwrap();
    assert_eq!(body, b"manual");
    let raw = captured.lock().unwrap().clone();
    assert!(raw.starts_with("POST http://example.invalid/manual HTTP/1.1\r\n"));
    handle.join().unwrap();

    let (addr, captured, handle) = spawn_capturing_responder(200, "env");
    let mut env = HashMap::new();
    env.insert("HTTPS_PROXY".to_string(), format!("http://{addr}"));
    let transport = HttpTransport::new(HttpTransportOptions { env: Some(env) });
    let req = request(Some(5_000), None, None);
    let spec = json_spec("http://example.invalid/env".to_string(), "{}");
    let body = transport
        .with_response(&req, spec, None, response_bytes)
        .await
        .unwrap();
    assert_eq!(body, b"env");
    let raw = captured.lock().unwrap().clone();
    assert!(raw.starts_with("POST http://example.invalid/env HTTP/1.1\r\n"));
    handle.join().unwrap();

    let (addr, captured, handle) = spawn_capturing_responder(200, "explicit-wins");
    let mut env = HashMap::new();
    env.insert("HTTPS_PROXY".to_string(), "http://127.0.0.1:1".to_string());
    let transport = HttpTransport::new(HttpTransportOptions { env: Some(env) });
    let explicit = format!("http://{addr}");
    let req = request(Some(5_000), Some(ProxyMode::System), Some(&explicit));
    let spec = json_spec("http://example.invalid/precedence".to_string(), "{}");
    let body = transport
        .with_response(&req, spec, None, response_bytes)
        .await
        .unwrap();
    assert_eq!(body, b"explicit-wins");
    let raw = captured.lock().unwrap().clone();
    assert!(raw.starts_with("POST http://example.invalid/precedence HTTP/1.1\r\n"));
    handle.join().unwrap();
}
