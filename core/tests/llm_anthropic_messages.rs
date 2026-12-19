use std::collections::{BTreeMap, VecDeque};

use moros_core::llm::adapter::anthropic_messages::ANTHROPIC_MESSAGES_ADAPTER;
use moros_core::llm::protocol::{ProtocolAdapter, StreamCallbacks};
use moros_core::llm::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, ImageMediaType, JsonObject, ModelRequest,
    ModelResponse, ModelTool, ProviderApi, ProviderError, ReasoningEffort, SseChunkSource,
    StopReason, UserContent, is_retryable,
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
        model: "claude-test".to_string(),
        api: ProviderApi::AnthropicMessages,
        base_url: "https://api.anthropic.com".to_string(),
        proxy_mode: None,
        http_proxy: None,
        api_key: "secret-key".to_string(),
        headers: None,
        timeout_ms: None,
        stream_idle_timeout_sec: None,
        max_tokens: 4096,
        reasoning_effort: None,
        messages: vec![CanonicalMessage::User {
            content: UserContent::Text("hello".to_string()),
        }],
        tools: None,
    }
}

fn sse_body(events: &[(&str, &str)]) -> Vec<u8> {
    let mut body = String::new();
    for (event, data) in events {
        if !event.is_empty() {
            body.push_str("event: ");
            body.push_str(event);
            body.push('\n');
        }
        body.push_str("data: ");
        body.push_str(data);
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
    ANTHROPIC_MESSAGES_ADAPTER
        .parse(source, request, callbacks, cancel)
        .await
}

async fn parse_events_capture(
    request: &ModelRequest,
    events: &[(&str, &str)],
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
    events: &[(&str, &str)],
) -> Result<ModelResponse, ProviderError> {
    parse_events_capture(request, events)
        .await
        .map(|(response, _, _)| response)
}

fn object(value: Value) -> JsonObject {
    value.as_object().cloned().expect("object")
}

#[test]
fn builds_request_body_with_merged_system_messages() {
    let mut request = base_request();
    request.messages = vec![
        CanonicalMessage::System {
            content: "first".to_string(),
        },
        CanonicalMessage::User {
            content: UserContent::Text("hi".to_string()),
        },
        CanonicalMessage::System {
            content: "second".to_string(),
        },
    ];
    let body = ANTHROPIC_MESSAGES_ADAPTER.body(&request);
    assert_eq!(body["model"], json!("claude-test"));
    assert_eq!(body["max_tokens"], json!(4096));
    assert_eq!(body["stream"], json!(true));
    assert_eq!(body["system"], json!("first\n\nsecond"));
    assert_eq!(
        body["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "hi"}]}])
    );
    assert!(body.get("tools").is_none());
    assert!(body.get("thinking").is_none());

    let mut request = base_request();
    request.messages = vec![
        CanonicalMessage::System {
            content: String::new(),
        },
        CanonicalMessage::User {
            content: UserContent::Text("hi".to_string()),
        },
    ];
    let body = ANTHROPIC_MESSAGES_ADAPTER.body(&request);
    assert!(body.get("system").is_none());
}

#[test]
fn converts_messages_tools_images_and_groups_tool_results() {
    let mut request = base_request();
    let mut call_arguments = JsonObject::new();
    call_arguments.insert("command".into(), Value::String("ls".into()));
    request.messages = vec![
        CanonicalMessage::User {
            content: UserContent::Parts(vec![
                CanonicalPart::Text {
                    text: "look".to_string(),
                },
                CanonicalPart::Image {
                    media_type: ImageMediaType::Jpeg,
                    data: "AAAA".to_string(),
                },
            ]),
        },
        CanonicalMessage::Assistant {
            content: "running".to_string(),
            tool_calls: Some(vec![
                CanonicalToolCall {
                    id: "call_1".to_string(),
                    name: "bash".to_string(),
                    arguments: call_arguments,
                    item_id: Some("ignored".to_string()),
                },
                CanonicalToolCall {
                    id: "call_2".to_string(),
                    name: "read".to_string(),
                    arguments: JsonObject::new(),
                    item_id: None,
                },
            ]),
        },
        CanonicalMessage::Tool {
            tool_call_id: "call_1".to_string(),
            content: "ok".to_string(),
            is_error: Some(false),
        },
        CanonicalMessage::Tool {
            tool_call_id: "call_2".to_string(),
            content: "failed".to_string(),
            is_error: Some(true),
        },
        CanonicalMessage::Assistant {
            content: String::new(),
            tool_calls: None,
        },
    ];
    let mut parameters = JsonObject::new();
    parameters.insert("type".into(), Value::String("object".into()));
    request.tools = Some(vec![ModelTool {
        name: "bash".to_string(),
        description: "Run a command".to_string(),
        parameters,
    }]);

    let body = ANTHROPIC_MESSAGES_ADAPTER.body(&request);
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    assert_eq!(
        body["messages"][0],
        json!({
            "role": "user",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "AAAA"}},
            ],
        })
    );
    assert_eq!(
        body["messages"][1],
        json!({
            "role": "assistant",
            "content": [
                {"type": "text", "text": "running"},
                {"type": "tool_use", "id": "call_1", "name": "bash", "input": {"command": "ls"}},
                {"type": "tool_use", "id": "call_2", "name": "read", "input": {}},
            ],
        })
    );
    assert_eq!(
        body["messages"][2],
        json!({
            "role": "user",
            "content": [
                {"type": "tool_result", "tool_use_id": "call_1", "content": "ok", "is_error": false},
                {"type": "tool_result", "tool_use_id": "call_2", "content": "failed", "is_error": true},
            ],
        })
    );
    assert_eq!(
        body["tools"],
        json!([{
            "name": "bash",
            "description": "Run a command",
            "input_schema": {"type": "object"},
        }])
    );
}

#[test]
fn maps_reasoning_effort_to_clamped_budget() {
    let cases = [
        (ReasoningEffort::Minimal, 10_000_u64, 1024_u64),
        (ReasoningEffort::Low, 10_000, 1024),
        (ReasoningEffort::Medium, 10_000, 2000),
        (ReasoningEffort::High, 10_000, 3500),
        (ReasoningEffort::Xhigh, 10_000, 4500),
        (ReasoningEffort::Max, 10_000, 5000),
        (ReasoningEffort::Minimal, 1500, 1024),
        (ReasoningEffort::Xhigh, 4096, 1843),
        (ReasoningEffort::Max, 4096, 2048),
        (ReasoningEffort::Minimal, 1025, 1024),
    ];
    for (effort, max_tokens, expected) in cases {
        let mut request = base_request();
        request.max_tokens = max_tokens;
        request.reasoning_effort = Some(effort);
        let body = ANTHROPIC_MESSAGES_ADAPTER.body(&request);
        assert_eq!(
            body["thinking"]["budget_tokens"],
            json!(expected),
            "effort: {effort:?}, max_tokens: {max_tokens}"
        );
        assert_eq!(body["thinking"]["type"], json!("enabled"));
    }

    for effort in [
        None,
        Some(ReasoningEffort::Off),
        Some(ReasoningEffort::Minimal),
    ] {
        let mut request = base_request();
        request.max_tokens = 1024;
        request.reasoning_effort = effort;
        let body = ANTHROPIC_MESSAGES_ADAPTER.body(&request);
        assert!(body.get("thinking").is_none());
    }
}

#[test]
fn builds_endpoint_and_headers() {
    let request = base_request();
    for (base, expected) in [
        (
            "https://api.anthropic.com",
            "https://api.anthropic.com/v1/messages",
        ),
        (
            "https://api.anthropic.com/",
            "https://api.anthropic.com/v1/messages",
        ),
        (
            "https://api.anthropic.com/v1",
            "https://api.anthropic.com/v1/messages",
        ),
        (
            "https://api.anthropic.com/v1/",
            "https://api.anthropic.com/v1/messages",
        ),
        (
            "https://api.anthropic.com/v1/messages",
            "https://api.anthropic.com/v1/messages",
        ),
        (
            "https://api.anthropic.com/v1/messages/",
            "https://api.anthropic.com/v1/messages",
        ),
    ] {
        assert_eq!(
            ANTHROPIC_MESSAGES_ADAPTER.endpoint(base, &request),
            expected
        );
    }

    let mut request = base_request();
    request.headers = Some(BTreeMap::from([
        ("anthropic-version".to_string(), "1999-01-01".to_string()),
        ("x-custom".to_string(), "yes".to_string()),
    ]));
    let headers = ANTHROPIC_MESSAGES_ADAPTER.headers(&request).unwrap();
    assert_eq!(headers.get("content-type").unwrap(), "application/json");
    assert_eq!(headers.get("accept").unwrap(), "text/event-stream");
    assert_eq!(headers.get("x-api-key").unwrap(), "secret-key");
    assert_eq!(headers.get("anthropic-version").unwrap(), "2023-06-01");
    assert_eq!(headers.get("x-custom").unwrap(), "yes");

    request.api_key = "bad\nkey".to_string();
    let error = ANTHROPIC_MESSAGES_ADAPTER.headers(&request).unwrap_err();
    assert!(error.message.contains("Invalid request header"));
    assert_eq!(error.retryable, Some(false));

    request.api_key = String::new();
    let headers = ANTHROPIC_MESSAGES_ADAPTER.headers(&request).unwrap();
    assert_eq!(headers.get("x-api-key").unwrap(), "");
}

#[tokio::test]
async fn parses_text_thinking_usage_and_callbacks() {
    let request = base_request();
    let events = [
        (
            "message_start",
            r#"{"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0,"cache_read_input_tokens":3,"cache_creation_input_tokens":2}}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"Start"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":" think"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":"Hi"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":" there"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":""}}"#,
        ),
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ];
    let (response, texts, reasoning) = parse_events_capture(&request, &events).await.unwrap();
    assert_eq!(response.text, "Hi there");
    assert_eq!(response.reasoning.as_deref(), Some("Start think"));
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert!(response.tool_calls.is_empty());
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 15);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, Some(3));
    assert_eq!(usage.cache_write_tokens, Some(2));
    assert_eq!(texts, vec!["Hi", " there"]);
    assert_eq!(reasoning, vec!["Start", " think"]);
}

#[tokio::test]
async fn parses_tool_use_by_block_index_and_empty_arguments() {
    let request = base_request();
    let events = [
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"call_2","name":"bash"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"command\":"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"ls\"}"}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_0","name":"read"}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"working"}}"#,
        ),
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ];
    let response = parse_events(&request, &events).await.unwrap();
    assert_eq!(response.text, "working");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 2);
    assert_eq!(response.tool_calls[0].id, "call_0");
    assert_eq!(response.tool_calls[0].name, "read");
    assert_eq!(response.tool_calls[0].arguments, object(json!({})));
    assert_eq!(response.tool_calls[0].item_id, None);
    assert_eq!(response.tool_calls[1].id, "call_2");
    assert_eq!(response.tool_calls[1].name, "bash");
    assert_eq!(
        response.tool_calls[1].arguments,
        object(json!({"command": "ls"}))
    );

    let error = parse_events(
        &request,
        &[
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_1","name":"bad"}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}"#,
            ),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Malformed arguments for tool bad");
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn usage_delta_only_overrides_present_fields() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[
            (
                "message_start",
                r#"{"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0,"cache_read_input_tokens":4,"cache_creation_input_tokens":2}}}"#,
            ),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"cache_read_input_tokens":7,"output_tokens":5}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap();
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 19);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, Some(7));
    assert_eq!(usage.cache_write_tokens, Some(2));

    let response = parse_events(
        &request,
        &[
            (
                "message_start",
                r#"{"type":"message_start","message":{"usage":{"input_tokens":3,"output_tokens":1}}}"#,
            ),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap();
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 3);
    assert_eq!(usage.output_tokens, 1);
    assert_eq!(usage.cache_read_tokens, None);
    assert_eq!(usage.cache_write_tokens, None);
}

#[tokio::test]
async fn maps_stop_reasons_and_requires_message_stop() {
    let request = base_request();
    for (reason, expected) in [
        ("end_turn", StopReason::EndTurn),
        ("pause_turn", StopReason::EndTurn),
        ("stop_sequence", StopReason::EndTurn),
        ("max_tokens", StopReason::MaxTokens),
        ("model_context_window_exceeded", StopReason::MaxTokens),
        ("tool_use", StopReason::ToolUse),
    ] {
        let data = format!(r#"{{"type":"message_delta","delta":{{"stop_reason":"{reason}"}}}}"#);
        let response = parse_events(
            &request,
            &[
                ("message_delta", data.as_str()),
                ("message_stop", r#"{"type":"message_stop"}"#),
            ],
        )
        .await
        .unwrap();
        assert_eq!(response.stop_reason, expected, "stop_reason: {reason}");
    }

    let error = parse_events(
        &request,
        &[
            (
                "message_start",
                r#"{"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"half"}}"#,
            ),
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Anthropic stream ended before message_stop");
    assert_eq!(error.retryable, Some(true));
    assert!(is_retryable(&error));

    let response = parse_events(
        &request,
        &[
            (
                "message_start",
                r#"{"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"done"}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "done");

    let error = parse_events(
        &request,
        &[
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"explanation":"not allowed"}}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "not allowed");
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(
        &request,
        &[
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"refusal"}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "The model refused to complete the request");
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(
        &request,
        &[
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"sensitive"}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Provider stopped with: sensitive");
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(
        &request,
        &[
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"weird_reason"}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Unhandled stop reason: weird_reason");
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn promotes_tool_use_but_preserves_max_tokens_and_ignores_missing_stop_reason() {
    let request = base_request();
    let tool_start = r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_1","name":"bash"}}"#;
    let tool_args = r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#;
    let response = parse_events(
        &request,
        &[
            ("content_block_start", tool_start),
            ("content_block_delta", tool_args),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            ),
            ("message_delta", r#"{"type":"message_delta","delta":{}}"#),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 1);

    let response = parse_events(
        &request,
        &[
            ("content_block_start", tool_start),
            ("content_block_delta", tool_args),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.stop_reason, StopReason::MaxTokens);
    assert_eq!(response.tool_calls.len(), 1);
}

#[tokio::test]
async fn handles_error_events_with_retryability() {
    let request = base_request();
    let error = parse_events(
        &request,
        &[(
            "error",
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Overloaded");
    assert_eq!(error.error_type.as_deref(), Some("overloaded_error"));
    assert_eq!(error.retryable, Some(true));
    assert!(is_retryable(&error));

    let error = parse_events(
        &request,
        &[(
            "error",
            r#"{"error":{"type":"invalid_request_error","message":"bad request"}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "bad request");
    assert_eq!(error.error_type.as_deref(), Some("invalid_request_error"));
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));

    let error = parse_events(&request, &[("error", r#"{"type":"error"}"#)])
        .await
        .unwrap_err();
    assert_eq!(error.message, "Anthropic stream error");
    assert_eq!(error.error_type, None);
    assert_eq!(error.retryable, None);
    assert!(is_retryable(&error));
}

#[tokio::test]
async fn dispatches_by_data_type_when_sse_event_name_is_missing() {
    let request = base_request();
    let events = [
        (
            "",
            r#"{"type":"message_start","message":{"usage":{"input_tokens":2,"output_tokens":0}}}"#,
        ),
        (
            "",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
        ),
        (
            "",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
        ),
        ("", r#"{"type":"message_stop"}"#),
    ];
    let response = parse_events(&request, &events).await.unwrap();
    assert_eq!(response.text, "ok");
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 2);
    assert_eq!(usage.output_tokens, 1);
}

#[tokio::test]
async fn rejects_invalid_json_events_and_pre_cancelled_token() {
    let request = base_request();
    let error = parse_events(&request, &[("message_start", "not json")])
        .await
        .unwrap_err();
    assert_eq!(error.message, "Anthropic stream contained invalid JSON");
    assert_eq!(error.retryable, Some(false));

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
