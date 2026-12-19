use std::collections::{BTreeMap, VecDeque};

use moros_core::llm::adapter::responses::RESPONSES_ADAPTER;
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
        model: "gpt-test".to_string(),
        api: ProviderApi::Responses,
        base_url: "https://api.openai.com/v1".to_string(),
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
    RESPONSES_ADAPTER
        .parse(source, request, callbacks, cancel)
        .await
}

async fn parse_body_capture(
    request: &ModelRequest,
    body: Vec<u8>,
) -> Result<(ModelResponse, Vec<String>, Vec<String>), ProviderError> {
    let mut texts = Vec::new();
    let mut reasoning = Vec::new();
    let response = parse_source_with_callbacks(
        request,
        MemorySource::from_body(body),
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
    parse_body_capture(request, sse_body(events))
        .await
        .map(|(response, _, _)| response)
}

fn object(value: Value) -> JsonObject {
    value.as_object().cloned().expect("object")
}

#[test]
fn builds_request_body_with_merged_system_instructions() {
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
    let body = RESPONSES_ADAPTER.body(&request);
    assert_eq!(body["model"], json!("gpt-test"));
    assert_eq!(body["max_output_tokens"], json!(4096));
    assert_eq!(body["stream"], json!(true));
    assert_eq!(body["instructions"], json!("first\n\nsecond"));
    assert_eq!(
        body["input"],
        json!([{
            "role": "user",
            "content": [{"type": "input_text", "text": "hi"}],
        }])
    );
    assert!(body.get("tools").is_none());
    assert!(body.get("reasoning").is_none());

    let mut request = base_request();
    request.messages = vec![
        CanonicalMessage::System {
            content: String::new(),
        },
        CanonicalMessage::User {
            content: UserContent::Text("hi".to_string()),
        },
    ];
    let body = RESPONSES_ADAPTER.body(&request);
    assert!(body.get("instructions").is_none());
}

#[test]
fn converts_messages_tools_images_and_replayed_function_calls() {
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
                    media_type: ImageMediaType::Png,
                    data: "AAAA".to_string(),
                },
            ]),
        },
        CanonicalMessage::Assistant {
            content: "answer".to_string(),
            tool_calls: Some(vec![
                CanonicalToolCall {
                    id: "call_1".to_string(),
                    name: "bash".to_string(),
                    arguments: call_arguments,
                    item_id: Some("fc_1".to_string()),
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
            is_error: Some(true),
        },
        CanonicalMessage::Assistant {
            content: String::new(),
            tool_calls: None,
        },
        CanonicalMessage::Assistant {
            content: String::new(),
            tool_calls: Some(vec![CanonicalToolCall {
                id: "call_3".to_string(),
                name: "ls".to_string(),
                arguments: JsonObject::new(),
                item_id: None,
            }]),
        },
        CanonicalMessage::User {
            content: UserContent::Parts(Vec::new()),
        },
    ];
    let mut parameters = JsonObject::new();
    parameters.insert("type".into(), Value::String("object".into()));
    request.tools = Some(vec![ModelTool {
        name: "bash".to_string(),
        description: "Run a command".to_string(),
        parameters,
    }]);

    let body = RESPONSES_ADAPTER.body(&request);
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 6);
    assert_eq!(
        input[0],
        json!({
            "role": "user",
            "content": [
                {"type": "input_text", "text": "look"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
            ],
        })
    );
    assert_eq!(
        input[1],
        json!({
            "role": "assistant",
            "content": [{"type": "output_text", "text": "answer"}],
        })
    );
    assert_eq!(
        input[2],
        json!({
            "type": "function_call",
            "id": "fc_1",
            "call_id": "call_1",
            "name": "bash",
            "arguments": "{\"command\":\"ls\"}",
            "status": "completed",
        })
    );
    assert_eq!(
        input[3],
        json!({
            "type": "function_call",
            "call_id": "call_2",
            "name": "read",
            "arguments": "{}",
            "status": "completed",
        })
    );
    assert_eq!(
        input[4],
        json!({
            "type": "function_call_output",
            "call_id": "call_1",
            "output": "ok",
        })
    );
    assert_eq!(
        input[5],
        json!({
            "type": "function_call",
            "call_id": "call_3",
            "name": "ls",
            "arguments": "{}",
            "status": "completed",
        })
    );
    assert_eq!(
        body["tools"],
        json!([{
            "type": "function",
            "name": "bash",
            "description": "Run a command",
            "parameters": {"type": "object"},
            "strict": false,
        }])
    );

    request.tools = Some(Vec::new());
    let body = RESPONSES_ADAPTER.body(&request);
    assert!(body.get("tools").is_none());
}

#[test]
fn maps_reasoning_effort_and_endpoint_variants() {
    let request = base_request();
    for (effort, expected) in [
        (ReasoningEffort::Minimal, Some("low")),
        (ReasoningEffort::Low, Some("low")),
        (ReasoningEffort::Medium, Some("medium")),
        (ReasoningEffort::High, Some("high")),
        (ReasoningEffort::Xhigh, Some("xhigh")),
        (ReasoningEffort::Max, Some("xhigh")),
        (ReasoningEffort::Off, None),
    ] {
        let mut request = request.clone();
        request.reasoning_effort = Some(effort);
        let body = RESPONSES_ADAPTER.body(&request);
        match expected {
            Some(expected) => assert_eq!(body["reasoning"], json!({"effort": expected})),
            None => assert!(body.get("reasoning").is_none()),
        }
    }

    let request = base_request();
    for (base, expected) in [
        (
            "https://api.openai.com",
            "https://api.openai.com/v1/responses",
        ),
        (
            "https://api.openai.com/",
            "https://api.openai.com/v1/responses",
        ),
        (
            "https://api.openai.com/v1",
            "https://api.openai.com/v1/responses",
        ),
        (
            "https://api.openai.com/v1/",
            "https://api.openai.com/v1/responses",
        ),
        (
            "https://api.openai.com/v1/responses",
            "https://api.openai.com/v1/responses",
        ),
        (
            "https://api.openai.com/v1/responses/",
            "https://api.openai.com/v1/responses",
        ),
        (
            "https://gateway.example/v3",
            "https://gateway.example/v3/v1/responses",
        ),
    ] {
        assert_eq!(RESPONSES_ADAPTER.endpoint(base, &request), expected);
    }
}

#[test]
fn builds_headers_with_optional_bearer_and_rejects_invalid_values() {
    let mut request = base_request();
    request.headers = Some(BTreeMap::from([(
        "authorization".to_string(),
        "Bearer old".to_string(),
    )]));
    let headers = RESPONSES_ADAPTER.headers(&request).unwrap();
    assert_eq!(headers.get("content-type").unwrap(), "application/json");
    assert_eq!(headers.get("accept").unwrap(), "text/event-stream");
    assert_eq!(headers.get("authorization").unwrap(), "Bearer secret-key");

    request.api_key = String::new();
    let headers = RESPONSES_ADAPTER.headers(&request).unwrap();
    assert_eq!(headers.get("authorization").unwrap(), "Bearer old");

    request.api_key = "bad\nkey".to_string();
    let error = RESPONSES_ADAPTER.headers(&request).unwrap_err();
    assert!(error.message.contains("Invalid request header"));
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn parses_text_refusal_reasoning_usage_and_callbacks() {
    let request = base_request();
    let events = [
        (
            "response.created",
            r#"{"type":"response.created","response":{"id":"resp_1"}}"#,
        ),
        (
            "response.reasoning_summary_part.done",
            r#"{"type":"response.reasoning_summary_part.done","output_index":0}"#,
        ),
        (
            "response.reasoning_summary_text.delta",
            r#"{"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"First"}"#,
        ),
        (
            "response.reasoning_summary_part.done",
            r#"{"type":"response.reasoning_summary_part.done","output_index":0}"#,
        ),
        (
            "response.reasoning_text.delta",
            r#"{"type":"response.reasoning_text.delta","output_index":0,"delta":"Second"}"#,
        ),
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","output_index":1,"delta":"Hello"}"#,
        ),
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","output_index":1,"delta":""}"#,
        ),
        (
            "response.refusal.delta",
            r#"{"type":"response.refusal.delta","output_index":1,"delta":" no"}"#,
        ),
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","output_index":1,"delta":" world"}"#,
        ),
        (
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":100,"output_tokens":5,"input_tokens_details":{"cached_tokens":40,"cache_write_tokens":10}}}}"#,
        ),
    ];
    let (response, texts, reasoning) = parse_body_capture(&request, sse_body(&events))
        .await
        .unwrap();
    assert_eq!(response.text, "Hello no world");
    assert_eq!(response.reasoning.as_deref(), Some("First\n\nSecond"));
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert!(response.tool_calls.is_empty());
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 100);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, Some(40));
    assert_eq!(usage.cache_write_tokens, Some(10));
    assert_eq!(texts, vec!["Hello", " no", " world"]);
    assert_eq!(reasoning, vec!["First", "\n\n", "Second"]);
}

#[tokio::test]
async fn parses_tool_calls_by_output_index_and_authoritative_done_events() {
    let request = base_request();
    let events = [
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":2,"item":{"type":"function_call","id":"fc_2","call_id":"call_2","name":"bash","arguments":""}}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","output_index":2,"delta":"{\"command\":"}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","output_index":2,"delta":"\"ls\"}"}"#,
        ),
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"fc_0","call_id":"call_0","name":"read","arguments":""}}"#,
        ),
        (
            "response.function_call_arguments.done",
            r#"{"type":"response.function_call_arguments.done","output_index":0,"arguments":"{}"}"#,
        ),
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"write","arguments":"{\"path\":\"a\"}"}}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"path\":\"wrong\"}"}"#,
        ),
        (
            "response.function_call_arguments.done",
            r#"{"type":"response.function_call_arguments.done","output_index":1,"arguments":"{\"path\":\"b\"}"}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","output_index":99,"delta":"ignored"}"#,
        ),
        (
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed","output":[],"usage":{"input_tokens":5,"output_tokens":2}}}"#,
        ),
    ];
    let response = parse_events(&request, &events).await.unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 3);
    assert_eq!(response.tool_calls[0].id, "call_0");
    assert_eq!(response.tool_calls[0].name, "read");
    assert_eq!(response.tool_calls[0].arguments, object(json!({})));
    assert_eq!(response.tool_calls[0].item_id.as_deref(), Some("fc_0"));
    assert_eq!(response.tool_calls[1].id, "call_1");
    assert_eq!(response.tool_calls[1].name, "write");
    assert_eq!(
        response.tool_calls[1].arguments,
        object(json!({"path": "b"}))
    );
    assert_eq!(response.tool_calls[1].item_id.as_deref(), Some("fc_1"));
    assert_eq!(response.tool_calls[2].id, "call_2");
    assert_eq!(response.tool_calls[2].name, "bash");
    assert_eq!(
        response.tool_calls[2].arguments,
        object(json!({"command": "ls"}))
    );
    assert_eq!(response.tool_calls[2].item_id.as_deref(), Some("fc_2"));
}

#[tokio::test]
async fn rejects_malformed_tool_arguments() {
    let request = base_request();
    let error = parse_events(
        &request,
        &[
            (
                "response.output_item.added",
                r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"bad","arguments":""}}"#,
            ),
            (
                "response.function_call_arguments.delta",
                r#"{"type":"response.function_call_arguments.delta","output_index":0,"delta":"{"}"#,
            ),
            (
                "response.completed",
                r#"{"type":"response.completed","response":{"status":"completed","output":[]}}"#,
            ),
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Malformed arguments for tool bad");
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn backfills_text_reasoning_and_tool_calls_from_terminal_output() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"Think"},{"type":"summary_text","text":"More"}]},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Final "},{"type":"output_text","text":"answer"}]},{"type":"function_call","id":"fc_9","call_id":"call_9","name":"bash","arguments":"{\"command\":\"pwd\"}"}],"usage":{"input_tokens":7,"output_tokens":3}}}"#,
        )],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "Final answer");
    assert_eq!(response.reasoning.as_deref(), Some("Think\n\nMore"));
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 7);
    assert_eq!(usage.output_tokens, 3);
    assert_eq!(response.tool_calls.len(), 1);
    assert_eq!(response.tool_calls[0].id, "call_9");
    assert_eq!(response.tool_calls[0].name, "bash");
    assert_eq!(
        response.tool_calls[0].arguments,
        object(json!({"command": "pwd"}))
    );
    assert_eq!(response.tool_calls[0].item_id.as_deref(), Some("fc_9"));

    let response = parse_events(
        &request,
        &[
            (
                "response.output_text.delta",
                r#"{"type":"response.output_text.delta","delta":"Partial"}"#,
            ),
            (
                "response.output_item.added",
                r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"bash","arguments":""}}"#,
            ),
            (
                "response.function_call_arguments.delta",
                r#"{"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"old\":"}"#,
            ),
            (
                "response.completed",
                r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Full answer"}]},{"type":"function_call","id":"fc_1","call_id":"call_1","name":"bash","arguments":"{\"command\":\"ls\"}"}]}}"#,
            ),
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "Partial");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 1);
    assert_eq!(response.tool_calls[0].id, "call_1");
    assert_eq!(
        response.tool_calls[0].arguments,
        object(json!({"command": "ls"}))
    );
    assert_eq!(response.tool_calls[0].item_id.as_deref(), Some("fc_1"));
}

#[tokio::test]
async fn uses_output_item_done_fallbacks_when_terminal_output_is_absent() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[
            (
                "response.output_item.done",
                r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Item answer"}]}}"#,
            ),
            (
                "response.output_item.done",
                r#"{"type":"response.output_item.done","output_index":1,"item":{"type":"reasoning","summary":[{"type":"summary_text","text":"Item think"}]}}"#,
            ),
            (
                "response.output_item.done",
                r#"{"type":"response.output_item.done","output_index":2,"item":{"type":"function_call","id":"fc_2","call_id":"call_2","name":"read","arguments":"{}"}}"#,
            ),
            (
                "response.completed",
                r#"{"type":"response.completed","response":{"status":"completed"}}"#,
            ),
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "Item answer");
    assert_eq!(response.reasoning.as_deref(), Some("Item think"));
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 1);
    assert_eq!(response.tool_calls[0].id, "call_2");
    assert_eq!(response.tool_calls[0].name, "read");
    assert_eq!(response.tool_calls[0].arguments, object(json!({})));
    assert_eq!(response.tool_calls[0].item_id.as_deref(), Some("fc_2"));
}

#[tokio::test]
async fn maps_completed_and_incomplete_stop_reasons_and_content_filter() {
    let request = base_request();
    for events in [
        vec![(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed"}}"#,
        )],
        vec![(
            "response.completed",
            r#"{"type":"response.completed","response":{}}"#,
        )],
    ] {
        let response = parse_events(&request, &events).await.unwrap();
        assert_eq!(response.stop_reason, StopReason::EndTurn);
    }

    for reason in [
        Some("max_output_tokens"),
        Some("max_prompt_tokens"),
        Some("max_time_limit"),
        Some("some_future_reason"),
        None,
    ] {
        let data = match reason {
            Some(reason) => format!(
                r#"{{"type":"response.incomplete","response":{{"status":"incomplete","incomplete_details":{{"reason":"{reason}"}}}}}}"#
            ),
            None => {
                r#"{"type":"response.incomplete","response":{"status":"incomplete"}}"#.to_string()
            }
        };
        let response = parse_events(&request, &[("", data.as_str())])
            .await
            .unwrap();
        assert_eq!(
            response.stop_reason,
            StopReason::MaxTokens,
            "reason: {reason:?}"
        );
    }

    let response = parse_events(
        &request,
        &[(
            "response.incomplete",
            r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"function_call","id":"fc_1","call_id":"call_1","name":"bash","arguments":"{}"}]}}"#,
        )],
    )
    .await
    .unwrap();
    assert_eq!(response.stop_reason, StopReason::MaxTokens);
    assert_eq!(response.tool_calls.len(), 1);

    let response = parse_events(
        &request,
        &[(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"}}}"#,
        )],
    )
    .await
    .unwrap();
    assert_eq!(response.stop_reason, StopReason::MaxTokens);

    let error = parse_events(
        &request,
        &[(
            "response.incomplete",
            r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"content_filter"}}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Provider stopped with: content_filter");
    assert_eq!(error.error_type.as_deref(), Some("content_filter"));
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
}

#[tokio::test]
async fn requires_terminal_event_rejects_invalid_json_and_handles_cancel_and_early_stop() {
    let request = base_request();
    let error = parse_events(
        &request,
        &[(
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","delta":"half"}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.message,
        "Responses stream ended before response.completed"
    );
    assert_eq!(error.retryable, Some(true));
    assert!(is_retryable(&error));

    let error = parse_events(&request, &[("", "not json")])
        .await
        .unwrap_err();
    assert_eq!(error.message, "Responses stream contained invalid JSON");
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

    let body = sse_body(&[
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","delta":"done"}"#,
        ),
        (
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed"}}"#,
        ),
        ("", "not json"),
    ]);
    let response = parse_body_capture(&request, body).await.unwrap().0;
    assert_eq!(response.text, "done");
}

#[tokio::test]
async fn classifies_failed_and_error_events() {
    let request = base_request();

    let error = parse_events(
        &request,
        &[(
            "response.failed",
            r#"{"type":"response.failed","response":{"status":"failed","error":{"code":"rate_limit_exceeded","message":"slow down"}}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "slow down");
    assert_eq!(error.error_type.as_deref(), Some("rate_limit_exceeded"));
    assert_eq!(error.retryable, Some(true));
    assert!(is_retryable(&error));

    let error = parse_events(
        &request,
        &[(
            "response.failed",
            r#"{"type":"response.failed","response":{"status":"failed","error":{"type":"invalid_request_error","code":"context_length_exceeded","message":"too long"}}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "too long");
    assert_eq!(error.error_type.as_deref(), Some("context_length_exceeded"));
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(
        &request,
        &[("response.failed", r#"{"type":"response.failed"}"#)],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Responses stream error");
    assert_eq!(error.error_type, None);
    assert_eq!(error.retryable, None);
    assert!(is_retryable(&error));

    let error = parse_events(
        &request,
        &[(
            "error",
            r#"{"type":"error","code":"server_is_overloaded","message":"busy"}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "busy");
    assert_eq!(error.error_type.as_deref(), Some("server_is_overloaded"));
    assert_eq!(error.retryable, Some(true));

    let error = parse_events(
        &request,
        &[(
            "error",
            r#"{"type":"error","error":{"type":"authentication_error","code":"invalid_api_key","message":"bad key"}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "bad key");
    assert_eq!(error.error_type.as_deref(), Some("invalid_api_key"));
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(
        &request,
        &[(
            "error",
            r#"{"type":"error","error":{"code":"future_error","message":"unknown"}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "unknown");
    assert_eq!(error.error_type.as_deref(), Some("future_error"));
    assert_eq!(error.retryable, None);
    assert!(is_retryable(&error));

    let error = parse_events(
        &request,
        &[(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"failed","error":{"code":"server_error","message":"boom"}}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "boom");
    assert_eq!(error.retryable, Some(true));

    let error = parse_events(
        &request,
        &[(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"cancelled"}}"#,
        )],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Responses response cancelled");
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn dispatches_by_data_type_with_sse_event_fallback() {
    let request = base_request();
    let response = parse_body_capture(
        &request,
        sse_body(&[
            (
                "wrong",
                r#"{"type":"response.output_text.delta","delta":"data"}"#,
            ),
            (
                "",
                r#"{"type":"response.output_text.delta","delta":" type"}"#,
            ),
            (
                "",
                r#"{"type":"response.completed","response":{"status":"completed"}}"#,
            ),
        ]),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(response.text, "data type");

    let response = parse_body_capture(
        &request,
        sse_body(&[
            ("response.output_text.delta", r#"{"delta":"fallback"}"#),
            ("response.completed", r#"{"response":{}}"#),
        ]),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(response.text, "fallback");
}

#[tokio::test]
async fn handles_missing_and_zero_usage() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed"}}"#,
        )],
    )
    .await
    .unwrap();
    assert_eq!(response.usage, None);

    let response = parse_events(
        &request,
        &[(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed","usage":{}}}"#,
        )],
    )
    .await
    .unwrap();
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 0);
    assert_eq!(usage.output_tokens, 0);
    assert_eq!(usage.cache_read_tokens, None);
    assert_eq!(usage.cache_write_tokens, None);
}
