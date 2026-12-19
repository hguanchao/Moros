use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use moros_core::events::ImageMediaType as EventsImageMediaType;
use moros_core::llm::types::RetryOptions;
use moros_core::llm::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, ImageMediaType, JsonObject,
    LlmClientOptions, ModelRequest, ModelResponse, ModelTool, ModelUsage, ProviderApi, ProxyMode,
    ReasoningEffort, RetryLimits, StopReason, UserContent, parse_json_object,
};
use serde_json::{Value, json};

fn object(value: &str) -> JsonObject {
    parse_json_object(value, "invalid json").unwrap()
}

#[test]
fn enums_serialize_to_contract_strings_and_share_existing_types() {
    assert_eq!(serde_json::to_value(ReasoningEffort::Off).unwrap(), "off");
    assert_eq!(
        serde_json::to_value(ReasoningEffort::Minimal).unwrap(),
        "minimal"
    );
    assert_eq!(
        serde_json::to_value(ReasoningEffort::Xhigh).unwrap(),
        "xhigh"
    );
    assert_eq!(serde_json::to_value(ReasoningEffort::Max).unwrap(), "max");
    assert_eq!(
        serde_json::from_value::<ReasoningEffort>(json!("high")).unwrap(),
        ReasoningEffort::High
    );

    assert_eq!(
        serde_json::to_value(ProviderApi::AnthropicMessages).unwrap(),
        "anthropic-messages"
    );
    assert_eq!(
        serde_json::to_value(ProviderApi::ChatCompletions).unwrap(),
        "chat-completions"
    );
    assert_eq!(
        serde_json::to_value(ProviderApi::Responses).unwrap(),
        "responses"
    );
    assert_eq!(
        serde_json::to_value(ProviderApi::GoogleGenerativeAi).unwrap(),
        "google-generative-ai"
    );

    assert_eq!(serde_json::to_value(ProxyMode::System).unwrap(), "system");
    assert_eq!(serde_json::to_value(ProxyMode::Direct).unwrap(), "direct");
    assert_eq!(serde_json::to_value(ProxyMode::Manual).unwrap(), "manual");

    assert_eq!(
        serde_json::to_value(ImageMediaType::Png).unwrap(),
        "image/png"
    );
    assert_eq!(
        serde_json::to_value(ImageMediaType::Jpeg).unwrap(),
        "image/jpeg"
    );
    assert_eq!(
        serde_json::to_value(ImageMediaType::Webp).unwrap(),
        "image/webp"
    );
    assert_eq!(
        serde_json::to_value(ImageMediaType::Gif).unwrap(),
        "image/gif"
    );
    assert_eq!(ImageMediaType::Png, EventsImageMediaType::Png);
}

#[test]
fn canonical_messages_serialize_with_role_and_type_tags() {
    let system = CanonicalMessage::System {
        content: "be concise".to_string(),
    };
    assert_eq!(
        serde_json::to_value(&system).unwrap(),
        json!({"role": "system", "content": "be concise"})
    );

    let user_text = CanonicalMessage::User {
        content: UserContent::Text("hello".to_string()),
    };
    assert_eq!(
        serde_json::to_value(&user_text).unwrap(),
        json!({"role": "user", "content": "hello"})
    );

    let user_parts = CanonicalMessage::User {
        content: UserContent::Parts(vec![
            CanonicalPart::Text {
                text: "look".to_string(),
            },
            CanonicalPart::Image {
                media_type: ImageMediaType::Png,
                data: "AAAA".to_string(),
            },
        ]),
    };
    assert_eq!(
        serde_json::to_value(&user_parts).unwrap(),
        json!({
            "role": "user",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image", "mediaType": "image/png", "data": "AAAA"}
            ]
        })
    );

    let tool_call = CanonicalToolCall {
        id: "call_1".to_string(),
        name: "read".to_string(),
        arguments: object(r#"{"path": "a.txt"}"#),
        item_id: Some("fc_1".to_string()),
    };
    let assistant = CanonicalMessage::Assistant {
        content: String::new(),
        tool_calls: Some(vec![tool_call.clone()]),
    };
    assert_eq!(
        serde_json::to_value(&assistant).unwrap(),
        json!({
            "role": "assistant",
            "content": "",
            "toolCalls": [{
                "id": "call_1",
                "name": "read",
                "arguments": {"path": "a.txt"},
                "itemId": "fc_1"
            }]
        })
    );

    let assistant_without_calls = CanonicalMessage::Assistant {
        content: "done".to_string(),
        tool_calls: None,
    };
    assert_eq!(
        serde_json::to_value(&assistant_without_calls).unwrap(),
        json!({"role": "assistant", "content": "done"})
    );

    let tool = CanonicalMessage::Tool {
        tool_call_id: "call_1".to_string(),
        content: "ok".to_string(),
        is_error: Some(false),
    };
    assert_eq!(
        serde_json::to_value(&tool).unwrap(),
        json!({"role": "tool", "toolCallId": "call_1", "content": "ok", "isError": false})
    );

    let tool_without_flag = CanonicalMessage::Tool {
        tool_call_id: "call_2".to_string(),
        content: "done".to_string(),
        is_error: None,
    };
    assert_eq!(
        serde_json::to_value(&tool_without_flag).unwrap(),
        json!({"role": "tool", "toolCallId": "call_2", "content": "done"})
    );

    let messages = vec![
        system,
        user_text,
        user_parts,
        assistant,
        assistant_without_calls,
        tool,
        tool_without_flag,
    ];
    let serialized = serde_json::to_value(&messages).unwrap();
    let round_trip: Vec<CanonicalMessage> = serde_json::from_value(serialized).unwrap();
    assert_eq!(round_trip, messages);
}

#[test]
fn tool_call_arguments_preserve_order_and_item_id_is_optional() {
    let call: CanonicalToolCall = serde_json::from_value(
        json!({"id": "call_1", "name": "edit", "arguments": {"b": 2, "a": 1}}),
    )
    .unwrap();
    assert!(call.item_id.is_none());
    let keys: Vec<&str> = call.arguments.keys().map(String::as_str).collect();
    assert_eq!(keys, vec!["b", "a"]);
    let serialized = serde_json::to_value(&call).unwrap();
    assert!(serialized.get("itemId").is_none());
}

#[test]
fn model_request_round_trips_and_omits_optional_fields() {
    let full = ModelRequest {
        provider: "anthropic".to_string(),
        model: "claude".to_string(),
        api: ProviderApi::AnthropicMessages,
        base_url: "https://api.example.com".to_string(),
        proxy_mode: Some(ProxyMode::Direct),
        http_proxy: Some("http://127.0.0.1:8080".to_string()),
        api_key: "sk-test".to_string(),
        headers: Some(BTreeMap::from([
            ("x-a".to_string(), "1".to_string()),
            ("x-b".to_string(), "2".to_string()),
        ])),
        timeout_ms: Some(120_000),
        stream_idle_timeout_sec: Some(30),
        max_tokens: 4_096,
        reasoning_effort: Some(ReasoningEffort::High),
        messages: vec![CanonicalMessage::User {
            content: UserContent::Text("hi".to_string()),
        }],
        tools: Some(vec![ModelTool {
            name: "read".to_string(),
            description: "Read a file".to_string(),
            parameters: object(r#"{"type": "object"}"#),
        }]),
    };
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(value["provider"], "anthropic");
    assert_eq!(value["model"], "claude");
    assert_eq!(value["api"], "anthropic-messages");
    assert_eq!(value["baseUrl"], "https://api.example.com");
    assert_eq!(value["proxyMode"], "direct");
    assert_eq!(value["httpProxy"], "http://127.0.0.1:8080");
    assert_eq!(value["apiKey"], "sk-test");
    assert_eq!(value["headers"]["x-a"], "1");
    assert_eq!(value["headers"]["x-b"], "2");
    assert_eq!(value["timeoutMs"], 120_000);
    assert_eq!(value["streamIdleTimeoutSec"], 30);
    assert_eq!(value["maxTokens"], 4_096);
    assert_eq!(value["reasoningEffort"], "high");
    assert_eq!(value["messages"][0]["content"], "hi");
    assert_eq!(value["tools"][0]["name"], "read");
    assert_eq!(value["tools"][0]["description"], "Read a file");
    assert_eq!(value["tools"][0]["parameters"]["type"], "object");

    let round_trip: ModelRequest = serde_json::from_value(value).unwrap();
    assert_eq!(round_trip, full);

    let minimal = ModelRequest {
        provider: "local".to_string(),
        model: "m".to_string(),
        api: ProviderApi::GoogleGenerativeAi,
        base_url: "http://localhost:11434".to_string(),
        proxy_mode: None,
        http_proxy: None,
        api_key: String::new(),
        headers: None,
        timeout_ms: None,
        stream_idle_timeout_sec: None,
        max_tokens: 128,
        reasoning_effort: None,
        messages: vec![],
        tools: None,
    };
    let minimal_value = serde_json::to_value(&minimal).unwrap();
    let fields = minimal_value.as_object().unwrap();
    for key in [
        "proxyMode",
        "httpProxy",
        "headers",
        "timeoutMs",
        "streamIdleTimeoutSec",
        "reasoningEffort",
        "tools",
    ] {
        assert!(!fields.contains_key(key), "{key} should be omitted");
    }
    assert_eq!(fields.len(), 7);
    assert_eq!(minimal_value["api"], "google-generative-ai");
    assert_eq!(minimal_value["messages"], json!([]));

    let minimal_round_trip: ModelRequest = serde_json::from_value(minimal_value).unwrap();
    assert_eq!(minimal_round_trip, minimal);
}

#[test]
fn model_response_and_usage_round_trip_with_stop_reasons() {
    let response = ModelResponse {
        text: "answer".to_string(),
        reasoning: Some("thinking".to_string()),
        tool_calls: vec![CanonicalToolCall {
            id: "call_1".to_string(),
            name: "read".to_string(),
            arguments: object("{}"),
            item_id: None,
        }],
        usage: Some(ModelUsage {
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: Some(3),
            cache_write_tokens: None,
        }),
        stop_reason: StopReason::ToolUse,
    };
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["text"], "answer");
    assert_eq!(value["reasoning"], "thinking");
    assert_eq!(value["toolCalls"][0]["id"], "call_1");
    assert_eq!(value["usage"]["inputTokens"], 10);
    assert_eq!(value["usage"]["outputTokens"], 20);
    assert_eq!(value["usage"]["cacheReadTokens"], 3);
    assert!(value["usage"].get("cacheWriteTokens").is_none());
    assert_eq!(value["stopReason"], "tool_use");
    let round_trip: ModelResponse = serde_json::from_value(value).unwrap();
    assert_eq!(round_trip, response);

    let minimal = ModelResponse {
        text: String::new(),
        reasoning: None,
        tool_calls: vec![],
        usage: None,
        stop_reason: StopReason::EndTurn,
    };
    let minimal_value = serde_json::to_value(&minimal).unwrap();
    let fields = minimal_value.as_object().unwrap();
    assert!(!fields.contains_key("reasoning"));
    assert!(!fields.contains_key("usage"));
    assert_eq!(minimal_value["toolCalls"], json!([]));
    assert_eq!(minimal_value["stopReason"], "end_turn");

    for (reason, expected) in [
        (StopReason::EndTurn, "end_turn"),
        (StopReason::ToolUse, "tool_use"),
        (StopReason::MaxTokens, "max_tokens"),
        (StopReason::Error, "error"),
    ] {
        assert_eq!(serde_json::to_value(reason).unwrap(), expected);
    }
}

#[test]
fn invalid_canonical_shapes_are_rejected() {
    let invalid_messages: [Value; 6] = [
        json!({"role": "user", "content": [{"type": "image", "mediaType": "image/bmp", "data": "AAAA"}]}),
        json!({"role": "unknown", "content": "x"}),
        json!({"role": "assistant"}),
        json!({"role": "tool", "content": "x"}),
        json!({"role": "user", "content": [{"type": "text"}]}),
        json!({"role": "user", "content": {"type": "text", "text": "x"}}),
    ];
    for value in invalid_messages {
        assert!(
            serde_json::from_value::<CanonicalMessage>(value).is_err(),
            "invalid canonical message should fail"
        );
    }
}

#[test]
fn client_options_and_retry_options_reexports_are_usable() {
    let options = LlmClientOptions {
        env: Some(HashMap::from([(
            "HTTPS_PROXY".to_string(),
            "http://127.0.0.1:8080".to_string(),
        )])),
        now: Some(Arc::new(|| 123)),
        random: Some(Arc::new(|| 0.25)),
        sleep: None,
        retry: RetryLimits {
            max_retries: Some(5),
            max_delay_ms: Some(1_000),
        },
    };
    assert_eq!(
        options.retry,
        RetryLimits {
            max_retries: Some(5),
            max_delay_ms: Some(1_000),
        }
    );
    assert_eq!(
        options
            .env
            .as_ref()
            .and_then(|env| env.get("HTTPS_PROXY"))
            .map(String::as_str),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!((options.now.as_ref().unwrap())(), 123);
    assert_eq!((options.random.as_ref().unwrap())(), 0.25);

    let defaults = LlmClientOptions::default();
    assert!(defaults.env.is_none() && defaults.now.is_none());
    assert_eq!(defaults.retry, RetryLimits::default());
    let retry = RetryOptions::default();
    assert_eq!(retry.max_retries, 3);
    assert_eq!(retry.max_delay_ms, 60_000);
    assert!(retry.cancel.is_none());
    assert!(retry.on_retry.is_none());
}
