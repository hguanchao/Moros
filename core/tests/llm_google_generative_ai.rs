use std::collections::{BTreeMap, VecDeque};

use moros_core::llm::adapter::google_generative_ai::GOOGLE_GENERATIVE_AI_ADAPTER;
use moros_core::llm::protocol::{ProtocolAdapter, StreamCallbacks};
use moros_core::llm::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, ImageMediaType, JsonObject, ModelRequest,
    ModelResponse, ModelTool, ProviderApi, ProviderError, ReasoningEffort, SseChunkSource,
    StopReason, UserContent, google_base_url, google_model_id, is_retryable,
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
        model: "models/gemini-2.5-flash".to_string(),
        api: ProviderApi::GoogleGenerativeAi,
        base_url: "https://generativelanguage.googleapis.com/v1beta".to_string(),
        proxy_mode: None,
        http_proxy: None,
        api_key: "test".to_string(),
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

fn sse_data(events: &[&str]) -> Vec<u8> {
    let mut body = String::new();
    for data in events {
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
    GOOGLE_GENERATIVE_AI_ADAPTER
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
        MemorySource::from_body(sse_data(events)),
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
fn normalizes_endpoint_and_headers() {
    let request = base_request();
    for (base, expected) in [
        (
            "https://generativelanguage.googleapis.com/v1beta",
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
        ),
        (
            "https://generativelanguage.googleapis.com",
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
        ),
        (
            "https://generativelanguage.googleapis.com/v1beta/models",
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
        ),
        (
            "https://generativelanguage.googleapis.com/v1beta/models/",
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
        ),
        (
            "https://proxy.example/models",
            "https://proxy.example/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
        ),
    ] {
        assert_eq!(
            GOOGLE_GENERATIVE_AI_ADAPTER.endpoint(base, &request),
            expected
        );
    }
    assert_eq!(
        google_base_url("  https://proxy.example/  "),
        "https://proxy.example/v1beta"
    );
    assert_eq!(
        google_model_id("  models/gemini-2.5-pro "),
        "models/gemini-2.5-pro"
    );
    assert_eq!(google_model_id("gemini-2.5-pro"), "models/gemini-2.5-pro");
    assert_eq!(google_model_id("models/models/x"), "models/models/x");

    let mut request = base_request();
    request.model = "  gemini-2.5-flash  ".to_string();
    assert_eq!(
        GOOGLE_GENERATIVE_AI_ADAPTER
            .endpoint("https://generativelanguage.googleapis.com/v1beta", &request),
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
    );

    let mut request = base_request();
    request.headers = Some(BTreeMap::from([
        ("x-goog-api-key".to_string(), "old".to_string()),
        ("x-custom".to_string(), "yes".to_string()),
    ]));
    let headers = GOOGLE_GENERATIVE_AI_ADAPTER.headers(&request).unwrap();
    assert_eq!(headers.get("content-type").unwrap(), "application/json");
    assert_eq!(headers.get("accept").unwrap(), "text/event-stream");
    assert_eq!(headers.get("x-goog-api-key").unwrap(), "test");
    assert_eq!(headers.get("x-custom").unwrap(), "yes");

    request.api_key = String::new();
    let headers = GOOGLE_GENERATIVE_AI_ADAPTER.headers(&request).unwrap();
    assert_eq!(headers.get("x-goog-api-key").unwrap(), "old");

    request.api_key = "bad\nkey".to_string();
    let error = GOOGLE_GENERATIVE_AI_ADAPTER.headers(&request).unwrap_err();
    assert!(error.message.contains("Invalid request header"));
    assert_eq!(error.retryable, Some(false));
}

#[test]
fn builds_body_with_system_contents_tools_and_grouped_tool_results() {
    let mut request = base_request();
    let mut call_1_args = JsonObject::new();
    call_1_args.insert("command".into(), Value::String("ls".into()));
    let mut tool_parameters = JsonObject::new();
    tool_parameters.insert("type".into(), Value::String("object".into()));
    request.messages = vec![
        CanonicalMessage::System {
            content: "sys1".to_string(),
        },
        CanonicalMessage::User {
            content: UserContent::Text("hi".to_string()),
        },
        CanonicalMessage::System {
            content: "sys2".to_string(),
        },
        CanonicalMessage::Assistant {
            content: "answer".to_string(),
            tool_calls: Some(vec![
                CanonicalToolCall {
                    id: "call_1".to_string(),
                    name: "bash".to_string(),
                    arguments: call_1_args,
                    item_id: None,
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
            content: "fail".to_string(),
            is_error: Some(true),
        },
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
        CanonicalMessage::Tool {
            tool_call_id: "call_missing".to_string(),
            content: "boom".to_string(),
            is_error: Some(true),
        },
        CanonicalMessage::Assistant {
            content: String::new(),
            tool_calls: None,
        },
        CanonicalMessage::User {
            content: UserContent::Parts(Vec::new()),
        },
    ];
    request.tools = Some(vec![ModelTool {
        name: "bash".to_string(),
        description: "Run a command".to_string(),
        parameters: tool_parameters,
    }]);

    let body = GOOGLE_GENERATIVE_AI_ADAPTER.body(&request);
    assert_eq!(
        body["systemInstruction"],
        json!({"parts": [{"text": "sys1\n\nsys2"}]})
    );
    assert_eq!(body["generationConfig"], json!({"maxOutputTokens": 4096}));
    let contents = body["contents"].as_array().unwrap();
    assert_eq!(contents.len(), 5);
    assert_eq!(
        contents[0],
        json!({"role": "user", "parts": [{"text": "hi"}]})
    );
    assert_eq!(
        contents[1],
        json!({
            "role": "model",
            "parts": [
                {"text": "answer"},
                {"functionCall": {"id": "call_1", "name": "bash", "args": {"command": "ls"}}},
                {"functionCall": {"id": "call_2", "name": "read", "args": {}}},
            ],
        })
    );
    assert_eq!(
        contents[2],
        json!({
            "role": "user",
            "parts": [
                {"functionResponse": {"name": "bash", "id": "call_1", "response": {"output": "ok"}}},
                {"functionResponse": {"name": "read", "id": "call_2", "response": {"error": "fail"}}},
            ],
        })
    );
    assert_eq!(
        contents[3],
        json!({
            "role": "user",
            "parts": [
                {"text": "look"},
                {"inlineData": {"mimeType": "image/jpeg", "data": "AAAA"}},
            ],
        })
    );
    assert_eq!(
        contents[4],
        json!({
            "role": "user",
            "parts": [
                {"functionResponse": {"id": "call_missing", "response": {"error": "boom"}}},
            ],
        })
    );
    assert_eq!(
        body["tools"],
        json!([{
            "functionDeclarations": [{
                "name": "bash",
                "description": "Run a command",
                "parameters": {"type": "object"},
            }],
        }])
    );

    request.tools = Some(Vec::new());
    let body = GOOGLE_GENERATIVE_AI_ADAPTER.body(&request);
    assert!(body.get("tools").is_none());

    let mut request = base_request();
    request.messages = vec![CanonicalMessage::User {
        content: UserContent::Text("hi".to_string()),
    }];
    let body = GOOGLE_GENERATIVE_AI_ADAPTER.body(&request);
    assert!(body.get("systemInstruction").is_none());
}

#[test]
fn thinking_config_uses_level_for_gemini_3_and_newer_models() {
    for (model, effort, expected_level) in [
        ("gemini-3-flash-preview", ReasoningEffort::Max, "XHIGH"),
        (
            "models/gemini-3.1-pro-preview",
            ReasoningEffort::Minimal,
            "MINIMAL",
        ),
        ("vendor-gemini-3.8-flash", ReasoningEffort::Xhigh, "XHIGH"),
        ("gemini-4-argon", ReasoningEffort::Medium, "MEDIUM"),
        ("gemini-live-4-preview", ReasoningEffort::Low, "LOW"),
        ("gemini-flash-latest", ReasoningEffort::High, "HIGH"),
        ("gemini-flash-lite-latest", ReasoningEffort::Low, "LOW"),
        ("gemma-4-26b", ReasoningEffort::Minimal, "MINIMAL"),
        ("gemma4-it", ReasoningEffort::High, "HIGH"),
    ] {
        let mut request = base_request();
        request.model = model.to_string();
        request.reasoning_effort = Some(effort);
        let body = GOOGLE_GENERATIVE_AI_ADAPTER.body(&request);
        assert_eq!(
            body["generationConfig"]["thinkingConfig"],
            json!({"includeThoughts": true, "thinkingLevel": expected_level}),
            "model: {model}, effort: {effort:?}"
        );
    }

    let mut request = base_request();
    request.model = "gemini-3-ultra".to_string();
    request.reasoning_effort = Some(ReasoningEffort::Low);
    let body = GOOGLE_GENERATIVE_AI_ADAPTER.body(&request);
    assert_eq!(
        body["generationConfig"]["thinkingConfig"],
        json!({"includeThoughts": true, "thinkingBudget": -1})
    );
}

#[test]
fn thinking_config_uses_budgets_and_omits_when_off() {
    let cases = [
        ("gemini-2.5-flash-lite", ReasoningEffort::Minimal, 512),
        ("gemini-2.5-flash-lite", ReasoningEffort::Low, 2048),
        ("gemini-2.5-flash-lite", ReasoningEffort::Medium, 8192),
        ("gemini-2.5-flash-lite", ReasoningEffort::High, 24576),
        ("gemini-2.5-flash", ReasoningEffort::Minimal, 128),
        ("gemini-2.5-flash", ReasoningEffort::Low, 2048),
        ("gemini-2.5-flash", ReasoningEffort::Medium, 8192),
        ("gemini-2.5-flash", ReasoningEffort::High, 24576),
        ("gemini-2.5-flash", ReasoningEffort::Xhigh, 24576),
        ("gemini-2.5-flash", ReasoningEffort::Max, 24576),
        ("gemini-2.5-pro", ReasoningEffort::Minimal, 128),
        ("gemini-2.5-pro", ReasoningEffort::High, 32768),
        ("gemini-2.5-pro", ReasoningEffort::Max, 32768),
        ("gemini-2.0-flash", ReasoningEffort::High, -1),
    ];
    for (model, effort, expected) in cases {
        let mut request = base_request();
        request.model = model.to_string();
        request.reasoning_effort = Some(effort);
        let body = GOOGLE_GENERATIVE_AI_ADAPTER.body(&request);
        assert_eq!(
            body["generationConfig"]["thinkingConfig"],
            json!({"includeThoughts": true, "thinkingBudget": expected}),
            "model: {model}, effort: {effort:?}"
        );
    }

    for effort in [None, Some(ReasoningEffort::Off)] {
        let mut request = base_request();
        request.reasoning_effort = effort;
        let body = GOOGLE_GENERATIVE_AI_ADAPTER.body(&request);
        assert!(body["generationConfig"].get("thinkingConfig").is_none());
    }
}

#[tokio::test]
async fn parses_text_reasoning_tools_usage_and_callbacks() {
    let request = base_request();
    let events = [
        r#"{"candidates":[{"content":{"parts":[{"text":"thinking","thought":true},{"text":""},{"text":" Start","thought":true}]}}]}"#,
        r#"{"candidates":[{"content":{"parts":[{"text":"Hello"}]}}],"usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":2,"thoughtsTokenCount":1,"cachedContentTokenCount":3}}"#,
        r#"{"candidates":[{"content":{"parts":[{"functionCall":{"id":"call_1","name":"bash","args":{"command":"ls"}}},{"functionCall":{"id":"call_2","name":"read"}}]}}]}"#,
        r#"{"candidates":[{"content":{"parts":[{"functionCall":{"id":"call_3","name":"ls"}}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":4,"thoughtsTokenCount":1,"cachedContentTokenCount":0}}"#,
        r#"{"usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":4,"thoughtsTokenCount":1}}"#,
    ];
    let (response, texts, reasoning) = parse_events_capture(&request, &events).await.unwrap();
    assert_eq!(response.text, "Hello");
    assert_eq!(response.reasoning.as_deref(), Some("thinking Start"));
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(texts, vec!["Hello"]);
    assert_eq!(reasoning, vec!["thinking", " Start"]);
    assert_eq!(response.tool_calls.len(), 3);
    assert_eq!(response.tool_calls[0].id, "call_1");
    assert_eq!(response.tool_calls[0].name, "bash");
    assert_eq!(
        response.tool_calls[0].arguments,
        object(json!({"command": "ls"}))
    );
    assert_eq!(response.tool_calls[1].id, "call_2");
    assert_eq!(response.tool_calls[1].name, "read");
    assert_eq!(response.tool_calls[1].arguments, object(json!({})));
    assert_eq!(response.tool_calls[2].id, "call_3");
    assert_eq!(response.tool_calls[2].name, "ls");
    assert_eq!(response.tool_calls[2].arguments, object(json!({})));
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 5);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, Some(3));
    assert_eq!(usage.cache_write_tokens, None);
}

#[tokio::test]
async fn generates_unique_tool_ids_for_missing_and_duplicate_ids() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"bash","args":{"command":"a"}}},{"functionCall":{"name":"bash","args":{"command":"b"}}},{"functionCall":{"id":"call_x","name":"read","args":{}}},{"functionCall":{"id":"call_x","name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#],
    )
    .await
    .unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.tool_calls.len(), 4);
    let ids: Vec<&str> = response
        .tool_calls
        .iter()
        .map(|call| call.id.as_str())
        .collect();
    assert_eq!(ids, vec!["bash_0", "bash_1", "call_x", "read_3"]);
    assert_eq!(response.tool_calls[0].name, "bash");
    assert_eq!(
        response.tool_calls[0].arguments,
        object(json!({"command": "a"}))
    );
    assert_eq!(response.tool_calls[1].name, "bash");
    assert_eq!(
        response.tool_calls[1].arguments,
        object(json!({"command": "b"}))
    );
    assert_eq!(response.tool_calls[3].name, "read");
    assert_eq!(
        response.tool_calls[3].arguments,
        object(json!({"path": "b"}))
    );
}

#[tokio::test]
async fn rejects_malformed_tool_arguments_and_invalid_json() {
    let request = base_request();
    let error = parse_events(
        &request,
        &[r#"{"candidates":[{"content":{"parts":[{"functionCall":{"id":"call_1","name":"bad","args":"not-object"}}]},"finishReason":"STOP"}]}"#],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Malformed arguments for tool bad");
    assert_eq!(error.retryable, Some(false));

    let error = parse_events(&request, &["not json"]).await.unwrap_err();
    assert_eq!(error.message, "Google stream contained invalid JSON");
    assert_eq!(error.retryable, Some(false));
}

#[tokio::test]
async fn maps_finish_reasons_and_requires_finish_reason() {
    let request = base_request();
    for (reason, expected) in [
        ("STOP", StopReason::EndTurn),
        ("MAX_TOKENS", StopReason::MaxTokens),
        ("CONTINUATION", StopReason::MaxTokens),
        ("SAFETY", StopReason::Error),
        ("RECITATION", StopReason::Error),
        ("BLOCKLIST", StopReason::Error),
        ("PROHIBITED_CONTENT", StopReason::Error),
        ("SPII", StopReason::Error),
        ("MALFORMED_FUNCTION_CALL", StopReason::Error),
        ("UNEXPECTED_TOOL_CALL", StopReason::Error),
        ("MISSING_THOUGHT_SIGNATURE", StopReason::Error),
        ("OTHER", StopReason::Error),
        ("FINISH_REASON_UNSPECIFIED", StopReason::Error),
        ("SOMETHING_NEW", StopReason::Error),
    ] {
        let data = format!(
            r#"{{"candidates":[{{"content":{{"parts":[{{"text":"x"}}]}},"finishReason":"{reason}"}}]}}"#
        );
        let response = parse_events(&request, &[data.as_str()]).await.unwrap();
        assert_eq!(response.stop_reason, expected, "finishReason: {reason}");
    }

    let response = parse_events(
        &request,
        &[r#"{"candidates":[{"content":{"parts":[{"functionCall":{"id":"call_1","name":"bash","args":{}}}]},"finishReason":"SAFETY"}]}"#],
    )
    .await
    .unwrap();
    assert_eq!(response.stop_reason, StopReason::Error);
    assert_eq!(response.tool_calls.len(), 1);

    let error = parse_events(
        &request,
        &[r#"{"candidates":[{"content":{"parts":[{"text":"half"}]}}]}"#],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Google stream ended before a finish reason");
    assert_eq!(error.retryable, Some(true));
    assert!(is_retryable(&error));

    let error = parse_events(
        &request,
        &[r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"bash","args":{}}}]}}]}"#],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Google stream ended before a finish reason");
    assert_eq!(error.retryable, Some(true));

    let response = parse_events(
        &request,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]}"#,
            r#"{"usageMetadata":{"promptTokenCount":2,"candidatesTokenCount":1}}"#,
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "done");
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 2);
    assert_eq!(usage.output_tokens, 1);
}

#[tokio::test]
async fn handles_stream_errors_and_prompt_block() {
    let request = base_request();
    for (status, expected_retryable) in [
        ("UNAVAILABLE", Some(true)),
        ("RESOURCE_EXHAUSTED", Some(true)),
        ("DEADLINE_EXCEEDED", Some(true)),
        ("INTERNAL", Some(true)),
        ("INVALID_ARGUMENT", Some(false)),
        ("PERMISSION_DENIED", Some(false)),
        ("UNAUTHENTICATED", Some(false)),
        ("CANCELLED", Some(false)),
        ("SOMETHING_UNKNOWN", None),
    ] {
        let data = format!(r#"{{"error":{{"code":500,"message":"failure","status":"{status}"}}}}"#);
        let error = parse_events(&request, &[data.as_str()]).await.unwrap_err();
        assert_eq!(error.message, "failure");
        assert_eq!(error.error_type.as_deref(), Some(status));
        assert_eq!(error.retryable, expected_retryable, "status: {status}");
        if let Some(retryable) = expected_retryable {
            assert_eq!(is_retryable(&error), retryable);
        }
    }

    let error = parse_events(&request, &[r#"{"error":{"status":"UNAVAILABLE"}}"#])
        .await
        .unwrap_err();
    assert_eq!(error.message, "Google stream error");
    assert_eq!(error.error_type.as_deref(), Some("UNAVAILABLE"));
    assert_eq!(error.retryable, Some(true));

    let error = parse_events(&request, &[r#"{"message":"top-level error"}"#])
        .await
        .unwrap_err();
    assert_eq!(error.message, "top-level error");
    assert_eq!(error.error_type, None);
    assert_eq!(error.retryable, None);
    assert!(is_retryable(&error));

    let error = parse_events(&request, &[r#"{"error":{}}"#])
        .await
        .unwrap_err();
    assert_eq!(error.message, "Google stream error");
    assert_eq!(error.error_type, None);
    assert_eq!(error.retryable, None);

    let error = parse_events(
        &request,
        &[r#"{"promptFeedback":{"blockReason":"SAFETY","safetyRatings":[{"category":"HARM_CATEGORY_DANGEROUS_CONTENT"}]}}"#],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Google prompt blocked: SAFETY");
    assert_eq!(error.error_type.as_deref(), Some("SAFETY"));
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
}

#[tokio::test]
async fn ignores_non_candidates_empty_parts_and_extra_candidates() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[
            r#"{"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":1}}"#,
            r#"{"candidates":[]}"#,
            r#"{"candidates":"bad"}"#,
            r#"{"candidates":[null]}"#,
            r#"{"contributors":[1]}"#,
            r#"{"promptFeedback":{}}"#,
            r#"{"candidates":[{"content":{"parts":[]}}]}"#,
            r#"{"candidates":[{"content":{"parts":["bad",{}, {"text":""}, {"text":"first"}]}},{"content":{"parts":[{"text":"second"}]},"finishReason":"SAFETY"}]}"#,
            r#"{"candidates":[{"finishReason":"STOP"}]}"#,
        ],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "first");
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 3);
    assert_eq!(usage.output_tokens, 1);
    assert_eq!(usage.cache_read_tokens, None);
}

#[tokio::test]
async fn rejects_invalid_json_and_pre_cancel_and_returns_no_usage_when_missing() {
    let request = base_request();
    let error = parse_events(&request, &["nope"]).await.unwrap_err();
    assert_eq!(error.message, "Google stream contained invalid JSON");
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

    let response = parse_events(
        &request,
        &[r#"{"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]}"#],
    )
    .await
    .unwrap();
    assert_eq!(response.text, "done");
    assert_eq!(response.reasoning, None);
    assert_eq!(response.usage, None);
    assert!(response.tool_calls.is_empty());
}

#[tokio::test]
async fn merges_usage_across_chunks() {
    let request = base_request();
    let response = parse_events(
        &request,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"a"}]}}],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":1,"thoughtsTokenCount":2,"cachedContentTokenCount":4}}"#,
            r#"{"candidates":[{"content":{"parts":[{"text":"b"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":0,"candidatesTokenCount":3,"thoughtsTokenCount":0,"cachedContentTokenCount":0}}"#,
        ],
    )
    .await
    .unwrap();
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 3);
    assert_eq!(usage.cache_read_tokens, Some(4));
}
