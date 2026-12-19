//! Anthropic Messages 协议适配器。

use std::collections::BTreeMap;

use reqwest::header::{HeaderMap, HeaderName};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::shared::{
    image_media_type_mime, insert_header, number_at, parse_tool_call, stream_headers,
};
use crate::llm::json::{JsonObject, object_at, parse_json_object, string_at};
use crate::llm::protocol::{ProtocolAdapter, StreamCallbacks};
use crate::llm::retry::ProviderError;
use crate::llm::sse::{SseChunkSource, SseOptions, SseStream};
use crate::llm::types::{
    CanonicalMessage, CanonicalPart, ModelRequest, ModelResponse, ModelUsage, ProviderApi,
    ReasoningEffort, StopReason, UserContent,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AnthropicMessagesAdapter;

pub const ANTHROPIC_MESSAGES_ADAPTER: AnthropicMessagesAdapter = AnthropicMessagesAdapter;

impl ProtocolAdapter for AnthropicMessagesAdapter {
    fn id(&self) -> ProviderApi {
        ProviderApi::AnthropicMessages
    }

    fn endpoint(&self, base_url: &str, _request: &ModelRequest) -> String {
        let base = base_url.trim_end_matches('/');
        if base.ends_with("/messages") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        }
    }

    fn headers(&self, request: &ModelRequest) -> Result<HeaderMap, ProviderError> {
        let mut headers = stream_headers(request)?;
        insert_header(
            &mut headers,
            HeaderName::from_static("x-api-key"),
            &request.api_key,
        )?;
        insert_header(
            &mut headers,
            HeaderName::from_static("anthropic-version"),
            "2023-06-01",
        )?;
        Ok(headers)
    }

    fn body(&self, request: &ModelRequest) -> JsonObject {
        let system = request
            .messages
            .iter()
            .filter_map(|message| match message {
                CanonicalMessage::System { content } => Some(content.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");

        let mut body = JsonObject::new();
        body.insert("model".into(), Value::String(request.model.clone()));
        body.insert("max_tokens".into(), Value::from(request.max_tokens));
        body.insert(
            "messages".into(),
            Value::Array(messages_to_values(&request.messages)),
        );
        body.insert("stream".into(), Value::Bool(true));
        if !system.is_empty() {
            body.insert("system".into(), Value::String(system));
        }
        if let Some(tools) = &request.tools
            && !tools.is_empty()
        {
            let tools = tools
                .iter()
                .map(|tool| {
                    let mut object = JsonObject::new();
                    object.insert("name".into(), Value::String(tool.name.clone()));
                    object.insert(
                        "description".into(),
                        Value::String(tool.description.clone()),
                    );
                    object.insert(
                        "input_schema".into(),
                        Value::Object(tool.parameters.clone()),
                    );
                    Value::Object(object)
                })
                .collect();
            body.insert("tools".into(), Value::Array(tools));
        }
        if let Some(effort) = request.reasoning_effort
            && let Some(budget_tokens) = reasoning_budget(effort, request.max_tokens)
        {
            let mut thinking = JsonObject::new();
            thinking.insert("type".into(), Value::String("enabled".into()));
            thinking.insert("budget_tokens".into(), Value::from(budget_tokens));
            body.insert("thinking".into(), Value::Object(thinking));
        }
        body
    }

    async fn parse<'a, S>(
        &'a self,
        source: S,
        request: &'a ModelRequest,
        mut callbacks: StreamCallbacks<'a>,
        cancel: Option<&'a CancellationToken>,
    ) -> Result<ModelResponse, ProviderError>
    where
        S: SseChunkSource + Send + 'a,
    {
        let mut stream = SseStream::new(
            source,
            SseOptions {
                idle_timeout_ms: request
                    .stream_idle_timeout_sec
                    .map_or(0, |seconds| seconds.saturating_mul(1_000)),
                cancel: cancel.cloned(),
            },
        );
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut usage = UsageState::default();
        let mut stop_reason = StopReason::EndTurn;
        let mut completed = false;
        let mut tools: BTreeMap<u32, ToolAccumulator> = BTreeMap::new();

        while let Some(message) = stream.next_message().await? {
            let data = parse_json_object(&message.data, "Anthropic stream contained invalid JSON")?;
            let event_type = string_at(&data, "type")
                .filter(|value| !value.is_empty())
                .or(message.event.as_deref());
            match event_type {
                Some("message_start") => {
                    let event_usage =
                        object_at(&data, "message").and_then(|message| object_at(message, "usage"));
                    apply_usage(event_usage, &mut usage);
                }
                Some("content_block_start") => {
                    if let Some(block) = object_at(&data, "content_block") {
                        match string_at(block, "type") {
                            Some("tool_use") => {
                                tools.insert(
                                    block_index(&data),
                                    ToolAccumulator {
                                        id: string_at(block, "id").unwrap_or("").to_string(),
                                        name: string_at(block, "name").unwrap_or("").to_string(),
                                        json: String::new(),
                                    },
                                );
                            }
                            Some("text") => {
                                if let Some(initial) =
                                    string_at(block, "text").filter(|value| !value.is_empty())
                                {
                                    text.push_str(initial);
                                    callbacks.text(initial);
                                }
                            }
                            Some("thinking") => {
                                if let Some(initial) =
                                    string_at(block, "thinking").filter(|value| !value.is_empty())
                                {
                                    reasoning.push_str(initial);
                                    callbacks.reasoning(initial);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some("content_block_delta") => {
                    if let Some(delta) = object_at(&data, "delta") {
                        match string_at(delta, "type") {
                            Some("thinking_delta") => {
                                if let Some(thinking) =
                                    string_at(delta, "thinking").filter(|value| !value.is_empty())
                                {
                                    reasoning.push_str(thinking);
                                    callbacks.reasoning(thinking);
                                }
                            }
                            Some("text_delta") => {
                                if let Some(piece) =
                                    string_at(delta, "text").filter(|value| !value.is_empty())
                                {
                                    text.push_str(piece);
                                    callbacks.text(piece);
                                }
                            }
                            Some("input_json_delta") => {
                                if let Some(tool) = tools.get_mut(&block_index(&data))
                                    && let Some(piece) = string_at(delta, "partial_json")
                                {
                                    tool.json.push_str(piece);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some("message_delta") => {
                    if let Some(delta) = object_at(&data, "delta")
                        && let Some(reason) =
                            string_at(delta, "stop_reason").filter(|value| !value.is_empty())
                    {
                        stop_reason = map_stop_reason(reason, object_at(delta, "stop_details"))?;
                    }
                    apply_usage(object_at(&data, "usage"), &mut usage);
                }
                Some("message_stop") => {
                    completed = true;
                    break;
                }
                Some("error") => {
                    let error = object_at(&data, "error");
                    let error_message = error
                        .and_then(|value| string_at(value, "message"))
                        .unwrap_or("Anthropic stream error");
                    let mut provider_error = ProviderError::new(error_message);
                    if let Some(error_type) = error.and_then(|value| string_at(value, "type")) {
                        provider_error = provider_error.with_error_type(error_type.to_string());
                        if let Some(retryable) = error_retryable(error_type) {
                            provider_error = provider_error.with_retryable(retryable);
                        }
                    }
                    return Err(provider_error);
                }
                _ => {}
            }
        }

        if !completed {
            return Err(
                ProviderError::new("Anthropic stream ended before message_stop")
                    .with_retryable(true),
            );
        }

        let tool_calls = tools
            .into_values()
            .map(|accumulator| {
                parse_tool_call(accumulator.id, accumulator.name, &accumulator.json, None)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !tool_calls.is_empty() && stop_reason == StopReason::EndTurn {
            stop_reason = StopReason::ToolUse;
        }
        Ok(ModelResponse {
            text,
            reasoning: (!reasoning.is_empty()).then_some(reasoning),
            tool_calls,
            usage: usage.into_usage(),
            stop_reason,
        })
    }
}

#[derive(Default)]
struct ToolAccumulator {
    id: String,
    name: String,
    json: String,
}

#[derive(Default)]
struct UsageState {
    saw_usage: bool,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
}

impl UsageState {
    fn into_usage(self) -> Option<ModelUsage> {
        if !self.saw_usage {
            return None;
        }
        Some(ModelUsage {
            input_tokens: self
                .input_tokens
                .saturating_add(self.cache_read_tokens)
                .saturating_add(self.cache_write_tokens),
            output_tokens: self.output_tokens,
            cache_read_tokens: (self.cache_read_tokens > 0).then_some(self.cache_read_tokens),
            cache_write_tokens: (self.cache_write_tokens > 0).then_some(self.cache_write_tokens),
        })
    }
}

fn apply_usage(value: Option<&JsonObject>, state: &mut UsageState) {
    let Some(value) = value else {
        return;
    };
    state.saw_usage = true;
    if let Some(number) = finite_count_at(value, "input_tokens") {
        state.input_tokens = number;
    }
    if let Some(number) = finite_count_at(value, "output_tokens") {
        state.output_tokens = number;
    }
    if let Some(number) = finite_count_at(value, "cache_read_input_tokens") {
        state.cache_read_tokens = number;
    }
    if let Some(number) = finite_count_at(value, "cache_creation_input_tokens") {
        state.cache_write_tokens = number;
    }
}

fn finite_count_at(value: &JsonObject, key: &str) -> Option<u64> {
    let number = value.get(key)?.as_f64()?;
    if !number.is_finite() {
        return None;
    }
    Some(if number <= 0.0 { 0 } else { number as u64 })
}

fn block_index(data: &JsonObject) -> u32 {
    let index = number_at(data, "index");
    if index <= 0.0 {
        0
    } else if index >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        index as u32
    }
}

fn map_stop_reason(
    reason: &str,
    stop_details: Option<&JsonObject>,
) -> Result<StopReason, ProviderError> {
    match reason {
        "end_turn" | "pause_turn" | "stop_sequence" => Ok(StopReason::EndTurn),
        "max_tokens" | "model_context_window_exceeded" => Ok(StopReason::MaxTokens),
        "tool_use" => Ok(StopReason::ToolUse),
        "refusal" => {
            let message = stop_details
                .and_then(|details| string_at(details, "explanation"))
                .filter(|value| !value.is_empty())
                .unwrap_or("The model refused to complete the request");
            Err(ProviderError::new(message).with_retryable(false))
        }
        "sensitive" => {
            Err(ProviderError::new("Provider stopped with: sensitive").with_retryable(false))
        }
        other => {
            Err(ProviderError::new(format!("Unhandled stop reason: {other}")).with_retryable(false))
        }
    }
}

fn error_retryable(error_type: &str) -> Option<bool> {
    match error_type {
        "rate_limit_error" | "api_error" | "overloaded_error" | "timeout_error"
        | "network_error" => Some(true),
        "invalid_request_error"
        | "authentication_error"
        | "billing_error"
        | "permission_error"
        | "not_found_error"
        | "request_too_large" => Some(false),
        _ => None,
    }
}

fn messages_to_values(messages: &[CanonicalMessage]) -> Vec<Value> {
    let mut converted = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        match &messages[index] {
            CanonicalMessage::System { .. } => {
                index += 1;
            }
            CanonicalMessage::Tool { .. } => {
                let mut blocks = Vec::new();
                while let Some(CanonicalMessage::Tool {
                    tool_call_id,
                    content,
                    is_error,
                }) = messages.get(index)
                {
                    blocks.push(json!({
                        "type": "tool_result",
                        "tool_use_id": tool_call_id,
                        "content": content,
                        "is_error": is_error.unwrap_or(false),
                    }));
                    index += 1;
                }
                converted.push(json!({"role": "user", "content": blocks}));
            }
            CanonicalMessage::Assistant {
                content,
                tool_calls,
            } => {
                let mut blocks = Vec::new();
                if !content.is_empty() {
                    blocks.push(json!({"type": "text", "text": content}));
                }
                if let Some(tool_calls) = tool_calls {
                    for call in tool_calls {
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": call.id,
                            "name": call.name,
                            "input": Value::Object(call.arguments.clone()),
                        }));
                    }
                }
                if !blocks.is_empty() {
                    converted.push(json!({"role": "assistant", "content": blocks}));
                }
                index += 1;
            }
            CanonicalMessage::User { content } => {
                let blocks = match content {
                    UserContent::Text(text) => vec![json!({"type": "text", "text": text})],
                    UserContent::Parts(parts) => parts.iter().map(part_to_value).collect(),
                };
                converted.push(json!({"role": "user", "content": blocks}));
                index += 1;
            }
        }
    }
    converted
}

fn part_to_value(part: &CanonicalPart) -> Value {
    match part {
        CanonicalPart::Text { text } => json!({"type": "text", "text": text}),
        CanonicalPart::Image { media_type, data } => json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": image_media_type_mime(*media_type),
                "data": data,
            },
        }),
    }
}

fn reasoning_budget(effort: ReasoningEffort, max_tokens: u64) -> Option<u64> {
    if max_tokens <= 1024 {
        return None;
    }
    let percent: u128 = match effort {
        ReasoningEffort::Minimal => 5,
        ReasoningEffort::Low => 10,
        ReasoningEffort::Medium => 20,
        ReasoningEffort::High => 35,
        ReasoningEffort::Xhigh => 45,
        ReasoningEffort::Max => 50,
        ReasoningEffort::Off => return None,
    };
    let planned = (u128::from(max_tokens) * percent / 100).min(u128::from(u64::MAX)) as u64;
    Some(planned.clamp(1024, max_tokens - 1))
}
