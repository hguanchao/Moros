//! Chat Completions 协议适配器。

use std::collections::BTreeMap;

use reqwest::header::{AUTHORIZATION, HeaderMap};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::shared::{
    count_at, image_media_type_mime, insert_header, merge_usage, number_at, parse_tool_call,
    serialize_json_object, stream_headers,
};
use crate::llm::json::{JsonObject, object_at, parse_json_object, string_at};
use crate::llm::protocol::{ProtocolAdapter, StreamCallbacks};
use crate::llm::retry::ProviderError;
use crate::llm::sse::{SseChunkSource, SseOptions, SseStream};
use crate::llm::types::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, ModelRequest, ModelResponse, ModelTool,
    ModelUsage, ProviderApi, ReasoningEffort, StopReason, UserContent,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatCompletionsAdapter;

pub const CHAT_COMPLETIONS_ADAPTER: ChatCompletionsAdapter = ChatCompletionsAdapter;

impl ProtocolAdapter for ChatCompletionsAdapter {
    fn id(&self) -> ProviderApi {
        ProviderApi::ChatCompletions
    }

    fn endpoint(&self, base_url: &str, _request: &ModelRequest) -> String {
        let base = base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        }
    }

    fn headers(&self, request: &ModelRequest) -> Result<HeaderMap, ProviderError> {
        let mut headers = stream_headers(request)?;
        if !request.api_key.is_empty() {
            let authorization = format!("Bearer {}", request.api_key);
            insert_header(&mut headers, AUTHORIZATION, &authorization)?;
        }
        Ok(headers)
    }

    fn body(&self, request: &ModelRequest) -> JsonObject {
        let mut body = JsonObject::new();
        body.insert("model".into(), Value::String(request.model.clone()));
        body.insert(
            "max_completion_tokens".into(),
            Value::from(request.max_tokens),
        );
        body.insert("max_tokens".into(), Value::from(request.max_tokens));
        body.insert(
            "messages".into(),
            Value::Array(request.messages.iter().map(message_to_value).collect()),
        );
        body.insert("stream".into(), Value::Bool(true));
        let mut stream_options = JsonObject::new();
        stream_options.insert("include_usage".into(), Value::Bool(true));
        body.insert("stream_options".into(), Value::Object(stream_options));
        if let Some(tools) = &request.tools
            && !tools.is_empty()
        {
            body.insert(
                "tools".into(),
                Value::Array(tools.iter().map(tool_to_value).collect()),
            );
        }
        let effort = request.reasoning_effort.and_then(map_reasoning_effort);
        if let Some(effort) = effort {
            body.insert("reasoning_effort".into(), Value::String(effort.to_string()));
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
        let mut usage = None;
        let mut stop_reason = StopReason::EndTurn;
        let mut saw_done = false;
        let mut saw_finish_reason = false;
        let mut tools: BTreeMap<u32, ToolAccumulator> = BTreeMap::new();

        while let Some(message) = stream.next_message().await? {
            if message.data == "[DONE]" {
                saw_done = true;
                break;
            }
            let data = parse_json_object(
                &message.data,
                "Chat Completions stream contained invalid JSON",
            )?;
            usage = merge_usage(usage, parse_usage(object_at(&data, "usage")));
            let choice = first_choice(&data);

            if let Some(delta) = choice.and_then(|choice| object_at(choice, "delta")) {
                if let Some(piece) = first_non_empty_string(
                    delta,
                    &["reasoning_content", "reasoning", "reasoning_text"],
                ) {
                    reasoning.push_str(piece);
                    callbacks.reasoning(piece);
                }
                if let Some(piece) = string_at(delta, "content").filter(|piece| !piece.is_empty()) {
                    text.push_str(piece);
                    callbacks.text(piece);
                }
                if let Some(Value::Array(calls)) = delta.get("tool_calls") {
                    for call in calls.iter().filter_map(Value::as_object) {
                        let accumulator = tools.entry(tool_index(call)).or_default();
                        if let Some(id) = string_at(call, "id")
                            && !id.is_empty()
                            && accumulator.id.is_empty()
                        {
                            accumulator.id = id.to_string();
                        }
                        if let Some(function) = object_at(call, "function") {
                            if let Some(name) = string_at(function, "name")
                                && !name.is_empty()
                                && accumulator.name.is_empty()
                            {
                                accumulator.name = name.to_string();
                            }
                            if let Some(arguments) = string_at(function, "arguments") {
                                accumulator.arguments.push_str(arguments);
                            }
                        }
                    }
                }
            }

            if let Some(choice) = choice
                && let Some(reason) =
                    string_at(choice, "finish_reason").filter(|reason| !reason.is_empty())
            {
                saw_finish_reason = true;
                stop_reason = map_finish_reason(reason)?;
            }
        }

        if !saw_done && !saw_finish_reason {
            return Err(ProviderError::new(
                "Chat Completions stream ended before a completion marker",
            )
            .with_retryable(true));
        }

        let tool_calls = tools
            .into_values()
            .map(|accumulator| {
                parse_tool_call(
                    accumulator.id,
                    accumulator.name,
                    &accumulator.arguments,
                    None,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !tool_calls.is_empty() && stop_reason == StopReason::EndTurn {
            stop_reason = StopReason::ToolUse;
        }
        Ok(ModelResponse {
            text,
            reasoning: (!reasoning.is_empty()).then_some(reasoning),
            tool_calls,
            usage,
            stop_reason,
        })
    }
}

#[derive(Default)]
struct ToolAccumulator {
    id: String,
    name: String,
    arguments: String,
}

fn message_to_value(message: &CanonicalMessage) -> Value {
    match message {
        CanonicalMessage::System { content } => {
            json!({"role": "system", "content": content})
        }
        CanonicalMessage::Tool {
            tool_call_id,
            content,
            ..
        } => json!({
            "role": "tool",
            "tool_call_id": tool_call_id,
            "content": content,
        }),
        CanonicalMessage::Assistant {
            content,
            tool_calls,
        } => {
            let mut object = JsonObject::new();
            object.insert("role".into(), Value::String("assistant".into()));
            object.insert(
                "content".into(),
                if content.is_empty() {
                    Value::Null
                } else {
                    Value::String(content.clone())
                },
            );
            if let Some(tool_calls) = tool_calls
                && !tool_calls.is_empty()
            {
                object.insert(
                    "tool_calls".into(),
                    Value::Array(tool_calls.iter().map(tool_call_to_value).collect()),
                );
            }
            Value::Object(object)
        }
        CanonicalMessage::User { content } => match content {
            UserContent::Text(text) => json!({"role": "user", "content": text}),
            UserContent::Parts(parts) => json!({
                "role": "user",
                "content": parts.iter().map(part_to_value).collect::<Vec<_>>(),
            }),
        },
    }
}

fn part_to_value(part: &CanonicalPart) -> Value {
    match part {
        CanonicalPart::Text { text } => json!({"type": "text", "text": text}),
        CanonicalPart::Image { media_type, data } => json!({
            "type": "image_url",
            "image_url": {
                "url": format!(
                    "data:{};base64,{data}",
                    image_media_type_mime(*media_type)
                ),
            },
        }),
    }
}

fn tool_call_to_value(call: &CanonicalToolCall) -> Value {
    let mut function = JsonObject::new();
    function.insert("name".into(), Value::String(call.name.clone()));
    function.insert(
        "arguments".into(),
        Value::String(serialize_json_object(&call.arguments)),
    );
    let mut entry = JsonObject::new();
    entry.insert("id".into(), Value::String(call.id.clone()));
    entry.insert("type".into(), Value::String("function".into()));
    entry.insert("function".into(), Value::Object(function));
    Value::Object(entry)
}

fn tool_to_value(tool: &ModelTool) -> Value {
    let mut function = JsonObject::new();
    function.insert("name".into(), Value::String(tool.name.clone()));
    function.insert(
        "description".into(),
        Value::String(tool.description.clone()),
    );
    function.insert("parameters".into(), Value::Object(tool.parameters.clone()));
    let mut entry = JsonObject::new();
    entry.insert("type".into(), Value::String("function".into()));
    entry.insert("function".into(), Value::Object(function));
    Value::Object(entry)
}

fn map_reasoning_effort(effort: ReasoningEffort) -> Option<&'static str> {
    match effort {
        ReasoningEffort::Minimal => Some("low"),
        ReasoningEffort::Low => Some("low"),
        ReasoningEffort::Medium => Some("medium"),
        ReasoningEffort::High => Some("high"),
        ReasoningEffort::Xhigh => Some("xhigh"),
        ReasoningEffort::Max => Some("xhigh"),
        ReasoningEffort::Off => None,
    }
}

fn first_choice(data: &JsonObject) -> Option<&JsonObject> {
    match data.get("choices") {
        Some(Value::Array(choices)) => choices.first().and_then(Value::as_object),
        _ => None,
    }
}

fn first_non_empty_string<'a>(object: &'a JsonObject, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| string_at(object, key).filter(|value| !value.is_empty()))
}

fn tool_index(call: &JsonObject) -> u32 {
    let index = number_at(call, "index");
    if index <= 0.0 {
        0
    } else if index >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        index as u32
    }
}

fn parse_usage(value: Option<&JsonObject>) -> Option<ModelUsage> {
    let usage = value?;
    let details = object_at(usage, "prompt_tokens_details");
    let cache_read = first_positive([
        details.map_or(0.0, |value| number_at(value, "cached_tokens")),
        number_at(usage, "prompt_cache_hit_tokens"),
        number_at(usage, "cached_tokens"),
    ]);
    let cache_write = first_positive([
        details.map_or(0.0, |value| number_at(value, "cache_write_tokens")),
        number_at(usage, "prompt_cache_miss_tokens"),
    ]);
    Some(ModelUsage {
        input_tokens: count_at(usage, "prompt_tokens"),
        output_tokens: count_at(usage, "completion_tokens"),
        cache_read_tokens: (cache_read > 0.0).then_some(cache_read as u64),
        cache_write_tokens: (cache_write > 0.0).then_some(cache_write as u64),
    })
}

fn first_positive(values: impl IntoIterator<Item = f64>) -> f64 {
    values.into_iter().find(|value| *value > 0.0).unwrap_or(0.0)
}

fn map_finish_reason(reason: &str) -> Result<StopReason, ProviderError> {
    match reason {
        "stop" | "end" => Ok(StopReason::EndTurn),
        "length" => Ok(StopReason::MaxTokens),
        "tool_calls" | "function_call" => Ok(StopReason::ToolUse),
        "content_filter" => Err(
            ProviderError::new(format!("Provider finish_reason: {reason}")).with_retryable(false),
        ),
        "network_error" => Err(
            ProviderError::new(format!("Provider finish_reason: {reason}")).with_retryable(true),
        ),
        other => Err(
            ProviderError::new(format!("Provider finish_reason: {other}")).with_retryable(false),
        ),
    }
}
