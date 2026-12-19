use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use moros_core::llm::adapter::chat_completions::CHAT_COMPLETIONS_ADAPTER;
use moros_core::llm::protocol::{ProtocolAdapter, StreamCallbacks};
use moros_core::llm::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, HttpRequestSpec, HttpTransport,
    HttpTransportOptions, ImageMediaType, JsonObject, ModelRequest, ModelResponse, ModelTool,
    ProviderApi, ProviderError, ReasoningEffort, SseChunkSource, StopReason, UserContent,
    is_retryable,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct MemorySource {
    chunks: VecDeque<Vec<u8>>,
}

impl MemorySource {
    fn from_body(body: Vec<u8>) -> Self {
        Self {
            chunks: VecDeque::from([body]),
        }
    }
}

impl SseChunkSource for MemorySource {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        Ok(self.chunks.pop_front())
    }
}

struct PendingSource;

impl SseChunkSource for PendingSource {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        std::future::pending().await
    }
}

fn base_request() -> ModelRequest {
    ModelRequest {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        api: ProviderApi::ChatCompletions,
        base_url: "https://api.example.com".to_string(),
        proxy_mode: None,
        http_proxy: None,
        api_key: "secret-key".to_string(),
        headers: None,
        timeout_ms: None,
        stream_idle_timeout_sec: None,
        max_tokens: 123,
        reasoning_effort: None,
        messages: vec![CanonicalMessage::User {
            content: UserContent::Text("hello".to_string()),
        }],
        tools: None,
    }
}

fn sse_body(events: &[&str]) -> Vec<u8> {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(event);
        body.push_str("\n\n");
    }
    body.into_bytes()
}

async fn parse_source_with_callbacks<S: SseChunkSource + Send>(
    request: &ModelRequest,
    source: S,
    texts: &mut Vec<String>,
    reasoning: &mut Vec<String>,
    cancel: Option<&CancellationToken>,
) -> Result<ModelResponse, ProviderError> {
    let mut on_text = |piece: &str| texts.push(piece.to_string());
    let mut on_reasoning = |piece: &str| reasoning.push(piece.to_string());
    let callbacks = StreamCallbacks {
        on_text: Some(&mut on_text),
        on_reasoning: Some(&mut on_reasoning),
    };
    CHAT_COMPLETIONS_ADAPTER
        .parse(source, request, callbacks, cancel)
        .await
}

async fn parse_events_capture(
    request: &ModelRequest,
    events: &[&str],
) -> Result<(ModelResponse, Vec<String>, Vec<String>), ProviderError> {
    let mut texts = Vec::new();
    let mut reasoning = Vec::new();
    let response = parse_source_with_callbacks(
        request,
        MemorySource::from_body(sse_body(events)),
        &mut texts,
        &mut reasoning,
        None,
    )
    .await?;
    Ok((response, texts, reasoning))
}

async fn parse_events(
    request: &ModelRequest,
    events: &[&str],
) -> Result<ModelResponse, ProviderError> {
    parse_events_capture(request, events)
        .await
        .map(|(response, _, _)| response)
}

fn object(value: Value) -> JsonObject {
    value.as_object().cloned().expect("object")
}

#[test]
fn builds_request_body_and_messages() {
    let mut request = base_request();
    request.max_tokens = 256;
    request.reasoning_effort = Some(ReasoningEffort::Max);
    let mut call_arguments = JsonObject::new();
    call_arguments.insert("command".into(), Value::String("ls".into()));
    request.messages = vec![
        CanonicalMessage::System {
            content: "system prompt".to_string(),
        },
        CanonicalMessage::User {
            content: UserContent::Parts(vec![
                CanonicalPart::Text {
                    text: "look".to_string(),
                },
                CanonicalPart::Image {
                    media_type: ImageMediaType::Png,
                    data: "AAAA".to_string(),
                },
            ]),
        },
        CanonicalMessage::Assistant {
            content: "running".to_string(),
            tool_calls: Some(vec![CanonicalToolCall {
                id: "call_1".to_string(),
                name: "bash".to_string(),
                arguments: call_arguments.clone(),
                item_id: Some("ignored".to_string()),
            }]),
        },
        CanonicalMessage::Tool {
            tool_call_id: "call_1".to_string(),
            content: "ok".to_string(),
            is_error: Some(false),
        },
    ];
    let mut parameters = JsonObject::new();
    parameters.insert("type".into(), Value::String("object".into()));
    request.tools = Some(vec![ModelTool {
        name: "bash".to_string(),
        description: "Run a command".to_string(),
        parameters,
    }]);
    request.headers = Some(BTreeMap::from([(
        "x-custom".to_string(),
        "yes".to_string(),
    )]));

    let body = CHAT_COMPLETIONS_ADAPTER.body(&request);
    assert_eq!(body["model"], json!("test-model"));
    assert_eq!(body["max_tokens"], json!(256));
    assert_eq!(body["max_completion_tokens"], json!(256));
    assert_eq!(body["stream"], json!(true));
    assert_eq!(body["stream_options"]["include_usage"], json!(true));
    assert_eq!(body["reasoning_effort"], json!("xhigh"));
    assert_eq!(
        body["messages"][0],
        json!({"role": "system", "content": "system prompt"})
    );
    assert_eq!(
        body["messages"][1],
        json!({
            "role": "user",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            ],
        })
    );
    assert_eq!(
        body["messages"][2],
        json!({
            "role": "assistant",
            "content": "running",
            "tool_calls": [{
                "id": "call_1",
                "type": "function",
                "function": {"name": "bash", "arguments": "{\"command\":\"ls\"}"},
            }],
        })
    );
    assert_eq!(
        body["messages"][3],
        json!({"role": "tool", "tool_call_id": "call_1", "content": "ok"})
    );
    assert_eq!(
        body["tools"][0],
        json!({
            "type": "function",
            "function": {
                "name": "bash",
                "description": "Run a command",
                "parameters": {"type": "object"},
            },
        })
    );
    assert_eq!(
        body["messages"][2]["tool_calls"][0]["function"]["arguments"],
        json!("{\"command\":\"ls\"}")
    );
}

#[test]
fn builds_empty_assistant_content_as_null_and_omits_empty_tools() {
    let mut request = base_request();
    request.messages = vec![CanonicalMessage::Assistant {
        content: String::new(),
        tool_calls: None,
    }];
    let body = CHAT_COMPLETIONS_ADAPTER.body(&request);
    assert_eq!(
        body["messages"][0],
        json!({"role": "assistant", "content": null})
    );
    assert!(body.get("tools").is_none());
    assert!(body.get("reasoning_effort").is_none());

    request.tools = Some(vec![]);
    let body = CHAT_COMPLETIONS_ADAPTER.body(&request);
    assert!(body.get("tools").is_none());
}

#[test]
fn maps_reasoning_effort_and_endpoint_variants() {
    let cases = [
        (None, None),
        (Some(ReasoningEffort::Off), None),
        (Some(ReasoningEffort::Minimal), Some("low")),
        (Some(ReasoningEffort::Low), Some("low")),
        (Some(ReasoningEffort::Medium), Some("medium")),
        (Some(ReasoningEffort::High), Some("high")),
        (Some(ReasoningEffort::Xhigh), Some("xhigh")),
        (Some(ReasoningEffort::Max), Some("xhigh")),
    ];
    for (effort, expected) in cases {
        let mut request = base_request();
        request.reasoning_effort = effort;
        let body = CHAT_COMPLETIONS_ADAPTER.body(&request);
        assert_eq!(
            body.get("reasoning_effort").and_then(Value::as_str),
            expected
        );
    }

    let request = base_request();
    for (base, expected) in [
        (
            "https://api.example.com",
            "https://api.example.com/v1/chat/completions",
        ),
        (
            "https://api.example.com/",
            "https://api.example.com/v1/chat/completions",
        ),
        (
            "https://api.example.com/v1",
            "https://api.example.com/v1/chat/completions",
        ),
        (
            "https://api.example.com/v1/",
            "https://api.example.com/v1/chat/completions",
        ),
        (
            "https://api.example.com/v1/chat/completions/",
            "https://api.example.com/v1/chat/completions",
        ),
        (
            "https://api.example.com/custom/chat/completions",
            "https://api.example.com/custom/chat/completions",
        ),
    ] {
        assert_eq!(CHAT_COMPLETIONS_ADAPTER.endpoint(base, &request), expected);
    }
}

#[test]
fn builds_headers_with_defaults_auth_and_custom_overrides() {
    let mut request = base_request();
    request.headers = Some(BTreeMap::from([
        ("content-type".to_string(), "text/plain".to_string()),
        ("x-custom".to_string(), "yes".to_string()),
        ("user-agent".to_string(), "custom-agent".to_string()),
    ]));
    let headers = CHAT_COMPLETIONS_ADAPTER.headers(&request).unwrap();
    assert_eq!(headers.get("content-type").unwrap(), "application/json");
    assert_eq!(headers.get("accept").unwrap(), "text/event-stream");
    assert_eq!(headers.get("x-custom").unwrap(), "yes");
    assert_eq!(headers.get("user-agent").unwrap(), "custom-agent");
    assert_eq!(headers.get("authorization").unwrap(), "Bearer secret-key");

    request.api_key.clear();
    let headers = CHAT_COMPLETIONS_ADAPTER.headers(&request).unwrap();
    assert!(headers.get("authorization").is_none());

    let mut request = base_request();
    request.headers = Some(BTreeMap::from([(
        "x-bad".to_string(),
        "bad\nvalue".to_string(),
    )]));
    let error = CHAT_COMPLETIONS_ADAPTER.headers(&request).unwrap_err();
    assert!(error.message.contains("Invalid request header"));
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));

    let mut request = base_request();
    request.headers = Some(BTreeMap::from([(
        "bad name".to_string(),
        "value".to_string(),
    )]));
    let error = CHAT_COMPLETIONS_ADAPTER.headers(&request).unwrap_err();
    assert!(error.message.contains("Invalid request header"));
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn parses_text_reasoning_usage_and_callbacks() {
    let request = base_request();
    let events = [
        r#"{"choices":[{"delta":{"role":"assistant","reasoning_content":"Let me","reasoning":"duplicate"}}]}"#,
        r#"{"choices":[{"delta":{"reasoning_content":"","reasoning":" think","reasoning_text":" dup"}}]}"#,
        r#"{"choices":[{"delta":{"content":"Hi "}}]}"#,
        r#"{"choices":[{"delta":{"content":""}}]}"#,
        r#"{"choices":[{"delta":{"content":"there"}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":4,"prompt_tokens_details":{"cached_tokens":3}}}"#,
        "[DONE]",
    ];
    let (response, texts, reasoning) = parse_events_capture(&request, &events).await.unwrap();
    assert_eq!(response.text, "Hi there");
    assert_eq!(response.reasoning.as_deref(), Some("Let me think"));
    assert!(response.tool_calls.is_empty());
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert_eq!(response.usage.as_ref().unwrap().input_tokens, 10);
    assert_eq!(response.usage.as_ref().unwrap().output_tokens, 4);
    assert_eq!(response.usage.as_ref().unwrap().cache_read_tokens, Some(3));
    assert_eq!(response.usage.as_ref().unwrap().cache_write_tokens, None);
    assert_eq!(texts, vec!["Hi ", "there"]);
    assert_eq!(reasoning, vec!["Let me", " think"]);
}

#[tokio::test]
async fn merges_usage_and_reads_provider_cache_aliases() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2,"prompt_tokens_details":{"cached_tokens":4,"cache_write_tokens":2}}}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":0,"completion_tokens":3}}"#,
        ],
    )
    .await
    .unwrap();
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 3);
    assert_eq!(usage.cache_read_tokens, Some(4));
    assert_eq!(usage.cache_write_tokens, Some(2));

    let response = parse_events(
        &request,
        &[
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":20,"completion_tokens":5,"prompt_cache_hit_tokens":7,"prompt_cache_miss_tokens":6}}"#,
        ],
    )
    .await
    .unwrap();
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 20);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, Some(7));
    assert_eq!(usage.cache_write_tokens, Some(6));

    let response = parse_events(
        &request,
        &[
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":8,"completion_tokens":1,"cached_tokens":5}}"#,
        ],
    )
    .await
    .unwrap();
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 8);
    assert_eq!(usage.output_tokens, 1);
    assert_eq!(usage.cache_read_tokens, Some(5));
    assert_eq!(usage.cache_write_tokens, None);
}

#[tokio::test]
async fn accumulates_tool_calls_by_index_without_duplicating_id_or_name() {
    let request = base_request();
    let events = [
        r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call_1","type":"function","function":{"name":"bash","arguments":"{\"command\":"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call_1","function":{"name":"bash","arguments":"\"ls\"}"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_0","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        "[DONE]",
    ];
    let response = parse_events(&request, &events).await.unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 2);
    assert_eq!(response.tool_calls[0].id, "call_0");
    assert_eq!(response.tool_calls[0].name, "read");
    assert_eq!(
        response.tool_calls[0].arguments,
        object(json!({"path": "a"}))
    );
    assert_eq!(response.tool_calls[0].item_id, None);
    assert_eq!(response.tool_calls[1].id, "call_1");
    assert_eq!(response.tool_calls[1].name, "bash");
    assert_eq!(
        response.tool_calls[1].arguments,
        object(json!({"command": "ls"}))
    );
}

#[tokio::test]
async fn parses_empty_tool_arguments_and_rejects_malformed_payloads() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"noop","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            "[DONE]",
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls[0].arguments, object(json!({})));

    let error = parse_events(
        &request,
        &[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bad","arguments":"{"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            "[DONE]",
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Malformed arguments for tool bad");
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(&request, &["not json"]).await.unwrap_err();
    assert_eq!(
        error.message,
        "Chat Completions stream contained invalid JSON"
    );
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
}

#[tokio::test]
async fn maps_finish_reasons_and_requires_completion_marker() {
    let request = base_request();
    for (reason, expected) in [
        ("stop", StopReason::EndTurn),
        ("end", StopReason::EndTurn),
        ("length", StopReason::MaxTokens),
        ("tool_calls", StopReason::ToolUse),
        ("function_call", StopReason::ToolUse),
    ] {
        let event = format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{reason}"}}]}}"#);
        let response = parse_events(&request, &[event.as_str()]).await.unwrap();
        assert_eq!(response.stop_reason, expected, "finish_reason: {reason}");
    }

    let response = parse_events(&request, &["[DONE]"]).await.unwrap();
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert_eq!(response.text, "");

    for events in [
        &[][..],
        &[r#"{"choices":[{"delta":{"content":"partial"}}]}"#][..],
    ] {
        let error = parse_events(&request, events).await.unwrap_err();
        assert_eq!(
            error.message,
            "Chat Completions stream ended before a completion marker"
        );
        assert_eq!(error.retryable, Some(true));
        assert!(is_retryable(&error));
    }

    let response = parse_events(
        &request,
        &[r#"{"choices":[{"delta":{"content":"partial"}}]}"#, "[DONE]"],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "partial");
    assert_eq!(response.stop_reason, StopReason::EndTurn);

    let error = parse_events(
        &request,
        &[r#"{"choices":[{"delta":{},"finish_reason":"content_filter"}]}"#],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Provider finish_reason: content_filter");
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(
        &request,
        &[r#"{"choices":[{"delta":{},"finish_reason":"network_error"}]}"#],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Provider finish_reason: network_error");
    assert_eq!(error.retryable, Some(true));

    let error = parse_events(
        &request,
        &[r#"{"choices":[{"delta":{},"finish_reason":"weird_reason"}]}"#],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Provider finish_reason: weird_reason");
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn infers_tool_use_but_preserves_max_tokens_for_truncated_streams() {
    let request = base_request();
    let tool_chunk = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":"{}"}}]},"finish_reason":"stop"}]}"#;
    let response = parse_events(&request, &[tool_chunk, "[DONE]"])
        .await
        .unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 1);

    let tool_length_chunk = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":"{}"}}]},"finish_reason":"length"}]}"#;
    let response = parse_events(&request, &[tool_length_chunk, "[DONE]"])
        .await
        .unwrap();
    assert_eq!(response.stop_reason, StopReason::MaxTokens);
    assert_eq!(response.tool_calls.len(), 1);
}

#[tokio::test]
async fn pre_cancelled_token_aborts_stream() {
    let request = base_request();
    let token = CancellationToken::new();
    token.cancel();
    let mut texts = Vec::new();
    let mut reasoning = Vec::new();
    let error = parse_source_with_callbacks(
        &request,
        PendingSource,
        &mut texts,
        &mut reasoning,
        Some(&token),
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Request aborted");
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
}

#[tokio::test]
async fn integrates_with_http_transport_and_reqwest_response() {
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        let mut buffer = [0_u8; 4096];
        let mut raw = Vec::new();
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&buffer[..read]);
            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&raw[..position]);
                let length = head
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
                if raw.len() >= position + 4 + length {
                    break;
                }
            }
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse.len(),
            sse
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });

    let request = base_request();
    let headers = CHAT_COMPLETIONS_ADAPTER.headers(&request).unwrap();
    let spec = HttpRequestSpec {
        url: CHAT_COMPLETIONS_ADAPTER.endpoint(&format!("http://{addr}"), &request),
        headers,
        body: Value::Object(CHAT_COMPLETIONS_ADAPTER.body(&request)).to_string(),
    };
    let transport = HttpTransport::new(HttpTransportOptions {
        env: Some(std::collections::HashMap::new()),
    });
    let mut texts = Vec::new();
    let request_ref = &request;
    let response = transport
        .with_response(&request, spec, None, |response, signal| {
            let texts_ref = &mut texts;
            async move {
                let mut on_text = |piece: &str| texts_ref.push(piece.to_string());
                let callbacks = StreamCallbacks {
                    on_text: Some(&mut on_text),
                    on_reasoning: None,
                };
                CHAT_COMPLETIONS_ADAPTER
                    .parse(response, request_ref, callbacks, Some(&signal))
                    .await
            }
        })
        .await
        .unwrap();
    assert_eq!(response.text, "hello");
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert_eq!(texts, vec!["hello"]);
    handle.join().unwrap();
}
