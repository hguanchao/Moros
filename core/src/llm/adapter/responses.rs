//! OpenAI Responses 协议适配器。

use std::collections::BTreeMap;

use reqwest::header::{AUTHORIZATION, HeaderMap};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::shared::{
    count_at, image_media_type_mime, insert_header, number_at, parse_tool_call,
    serialize_json_object, stream_headers,
};
use crate::llm::json::{JsonObject, object_at, parse_json_object, string_at};
use crate::llm::protocol::{ProtocolAdapter, StreamCallbacks};
use crate::llm::retry::ProviderError;
use crate::llm::sse::{SseChunkSource, SseOptions, SseStream};
use crate::llm::types::{
    CanonicalMessage, CanonicalPart, ModelRequest, ModelResponse, ModelTool, ModelUsage,
    ProviderApi, ReasoningEffort, StopReason, UserContent,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResponsesAdapter;

pub const RESPONSES_ADAPTER: ResponsesAdapter = ResponsesAdapter;

impl ProtocolAdapter for ResponsesAdapter {
    fn id(&self) -> ProviderApi {
        ProviderApi::Responses
    }

    fn endpoint(&self, base_url: &str, _request: &ModelRequest) -> String {
        let base = base_url.trim_end_matches('/');
        if base.ends_with("/responses") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/responses")
        } else {
            format!("{base}/v1/responses")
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
        body.insert("max_output_tokens".into(), Value::from(request.max_tokens));
        body.insert("input".into(), Value::Array(input_items(&request.messages)));
        body.insert("stream".into(), Value::Bool(true));
        if !system.is_empty() {
            body.insert("instructions".into(), Value::String(system));
        }
        if let Some(tools) = &request.tools
            && !tools.is_empty()
        {
            body.insert(
                "tools".into(),
                Value::Array(tools.iter().map(tool_to_value).collect()),
            );
        }
        if let Some(effort) = request.reasoning_effort.and_then(map_reasoning_effort) {
            let mut reasoning = JsonObject::new();
            reasoning.insert("effort".into(), Value::String(effort.to_string()));
            body.insert("reasoning".into(), Value::Object(reasoning));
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
        let mut terminal = false;
        let mut tools: BTreeMap<u32, ToolAccumulator> = BTreeMap::new();

        while let Some(message) = stream.next_message().await? {
            let data = parse_json_object(&message.data, "Responses stream contained invalid JSON")?;
            let event_type = string_at(&data, "type")
                .filter(|value| !value.is_empty())
                .or_else(|| message.event.as_deref().filter(|value| !value.is_empty()));
            match event_type {
                Some("response.output_text.delta") | Some("response.refusal.delta") => {
                    if let Some(piece) = string_at(&data, "delta").filter(|value| !value.is_empty())
                    {
                        text.push_str(piece);
                        callbacks.text(piece);
                    }
                }
                Some("response.reasoning_summary_text.delta")
                | Some("response.reasoning_text.delta") => {
                    if let Some(piece) = string_at(&data, "delta").filter(|value| !value.is_empty())
                    {
                        reasoning.push_str(piece);
                        callbacks.reasoning(piece);
                    }
                }
                Some("response.reasoning_summary_part.done") => {
                    if !reasoning.is_empty() {
                        reasoning.push_str("\n\n");
                        callbacks.reasoning("\n\n");
                    }
                }
                Some("response.output_item.added") => {
                    if let Some(item) = object_at(&data, "item")
                        && string_at(item, "type") == Some("function_call")
                    {
                        apply_output_item_added(output_index(&data), item, &mut tools);
                    }
                }
                Some("response.output_item.done") => {
                    if let Some(item) = object_at(&data, "item") {
                        apply_output_item_done(
                            output_index(&data),
                            item,
                            &mut tools,
                            &mut text,
                            &mut reasoning,
                        );
                    }
                }
                Some("response.function_call_arguments.delta") => {
                    if let Some(piece) = string_at(&data, "delta").filter(|value| !value.is_empty())
                        && let Some(tool) = tools.get_mut(&output_index(&data))
                    {
                        tool.json.push_str(piece);
                    }
                }
                Some("response.function_call_arguments.done") => {
                    if let Some(arguments) = string_at(&data, "arguments")
                        && let Some(tool) = tools.get_mut(&output_index(&data))
                    {
                        tool.json.clear();
                        tool.json.push_str(arguments);
                    }
                }
                Some("response.completed") | Some("response.incomplete") => {
                    let event = event_type.unwrap_or("");
                    let (parsed_usage, parsed_stop_reason) =
                        process_terminal(event, &data, &mut tools, &mut text, &mut reasoning)?;
                    usage = parsed_usage;
                    stop_reason = parsed_stop_reason;
                    terminal = true;
                    break;
                }
                Some("response.failed") => {
                    return Err(failed_response_error(&data));
                }
                Some("error") => {
                    return Err(stream_error_event(&data));
                }
                _ => {}
            }
        }

        if !terminal {
            return Err(
                ProviderError::new("Responses stream ended before response.completed")
                    .with_retryable(true),
            );
        }
        let tool_calls = tools
            .into_values()
            .map(|accumulator| {
                parse_tool_call(
                    accumulator.id,
                    accumulator.name,
                    &accumulator.json,
                    accumulator.item_id,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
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
    json: String,
    item_id: Option<String>,
}

fn input_items(messages: &[CanonicalMessage]) -> Vec<Value> {
    let mut items = Vec::new();
    for message in messages {
        match message {
            CanonicalMessage::System { .. } => {}
            CanonicalMessage::Tool {
                tool_call_id,
                content,
                ..
            } => {
                items.push(json!({
                    "type": "function_call_output",
                    "call_id": tool_call_id,
                    "output": content,
                }));
            }
            CanonicalMessage::Assistant {
                content,
                tool_calls,
            } => {
                if !content.is_empty() {
                    items.push(json!({
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": content}],
                    }));
                }
                if let Some(tool_calls) = tool_calls {
                    for call in tool_calls {
                        let mut item = JsonObject::new();
                        item.insert("type".into(), Value::String("function_call".into()));
                        if let Some(item_id) = &call.item_id {
                            item.insert("id".into(), Value::String(item_id.clone()));
                        }
                        item.insert("call_id".into(), Value::String(call.id.clone()));
                        item.insert("name".into(), Value::String(call.name.clone()));
                        item.insert(
                            "arguments".into(),
                            Value::String(serialize_json_object(&call.arguments)),
                        );
                        item.insert("status".into(), Value::String("completed".into()));
                        items.push(Value::Object(item));
                    }
                }
            }
            CanonicalMessage::User { content } => match content {
                UserContent::Text(text) => {
                    items.push(json!({
                        "role": "user",
                        "content": [{"type": "input_text", "text": text}],
                    }));
                }
                UserContent::Parts(parts) => {
                    let content = parts.iter().map(part_to_value).collect::<Vec<_>>();
                    if !content.is_empty() {
                        items.push(json!({"role": "user", "content": content}));
                    }
                }
            },
        }
    }
    items
}

fn part_to_value(part: &CanonicalPart) -> Value {
    match part {
        CanonicalPart::Text { text } => json!({"type": "input_text", "text": text}),
        CanonicalPart::Image { media_type, data } => json!({
            "type": "input_image",
            "image_url": format!(
                "data:{};base64,{data}",
                image_media_type_mime(*media_type)
            ),
        }),
    }
}

fn tool_to_value(tool: &ModelTool) -> Value {
    json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "parameters": Value::Object(tool.parameters.clone()),
        "strict": false,
    })
}

fn map_reasoning_effort(effort: ReasoningEffort) -> Option<&'static str> {
    match effort {
        ReasoningEffort::Minimal | ReasoningEffort::Low => Some("low"),
        ReasoningEffort::Medium => Some("medium"),
        ReasoningEffort::High => Some("high"),
        ReasoningEffort::Xhigh | ReasoningEffort::Max => Some("xhigh"),
        ReasoningEffort::Off => None,
    }
}

fn output_index(data: &JsonObject) -> u32 {
    let index = number_at(data, "output_index");
    if index <= 0.0 {
        0
    } else if index >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        index as u32
    }
}

fn apply_output_item_added(
    index: u32,
    item: &JsonObject,
    tools: &mut BTreeMap<u32, ToolAccumulator>,
) {
    tools.insert(
        index,
        ToolAccumulator {
            id: string_at(item, "call_id").unwrap_or("").to_string(),
            name: string_at(item, "name").unwrap_or("").to_string(),
            json: string_at(item, "arguments").unwrap_or("").to_string(),
            item_id: string_at(item, "id")
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        },
    );
}

fn apply_output_item_done(
    preferred_index: u32,
    item: &JsonObject,
    tools: &mut BTreeMap<u32, ToolAccumulator>,
    text: &mut String,
    reasoning: &mut String,
) {
    match string_at(item, "type") {
        Some("function_call") => apply_function_call_item(tools, preferred_index, item),
        Some("message") => {
            if text.is_empty() {
                let piece = extract_message_text(item);
                if !piece.is_empty() {
                    *text = piece;
                }
            }
        }
        Some("reasoning") => {
            if reasoning.is_empty()
                && let Some(piece) = extract_reasoning_text(item)
            {
                *reasoning = piece;
            }
        }
        _ => {}
    }
}

fn apply_function_call_item(
    tools: &mut BTreeMap<u32, ToolAccumulator>,
    preferred_index: u32,
    item: &JsonObject,
) {
    let call_id = string_at(item, "call_id").filter(|value| !value.is_empty());
    let item_id = string_at(item, "id").filter(|value| !value.is_empty());
    let name = string_at(item, "name").unwrap_or("");
    let arguments = string_at(item, "arguments").unwrap_or("");
    let existing_key = tools
        .iter()
        .find_map(|(key, accumulator)| {
            let matches_call = call_id.is_some_and(|id| accumulator.id == id);
            let matches_item =
                call_id.is_none() && item_id.is_some() && accumulator.item_id.as_deref() == item_id;
            (matches_call || matches_item).then_some(*key)
        })
        .or_else(|| {
            tools
                .get(&preferred_index)
                .filter(|accumulator| accumulator.id.is_empty())
                .map(|_| preferred_index)
        });
    if let Some(key) = existing_key {
        if let Some(accumulator) = tools.get_mut(&key) {
            if let Some(call_id) = call_id
                && accumulator.id.is_empty()
            {
                accumulator.id = call_id.to_string();
            }
            if !name.is_empty() && accumulator.name.is_empty() {
                accumulator.name = name.to_string();
            }
            if !arguments.is_empty() {
                accumulator.json = arguments.to_string();
            }
            if let Some(item_id) = item_id
                && accumulator.item_id.as_deref() != Some(item_id)
            {
                accumulator.item_id = Some(item_id.to_string());
            }
        }
        return;
    }
    let index = free_tool_index(tools, preferred_index);
    tools.insert(
        index,
        ToolAccumulator {
            id: call_id.or(item_id).unwrap_or("").to_string(),
            name: name.to_string(),
            json: arguments.to_string(),
            item_id: item_id.map(str::to_string),
        },
    );
}

fn free_tool_index(tools: &BTreeMap<u32, ToolAccumulator>, preferred: u32) -> u32 {
    if !tools.contains_key(&preferred) {
        return preferred;
    }
    tools
        .keys()
        .next_back()
        .map_or(preferred, |last| last.saturating_add(1))
}

fn process_terminal(
    event_type: &str,
    data: &JsonObject,
    tools: &mut BTreeMap<u32, ToolAccumulator>,
    text: &mut String,
    reasoning: &mut String,
) -> Result<(Option<ModelUsage>, StopReason), ProviderError> {
    let response = object_at(data, "response");
    let usage = parse_usage(response.and_then(|value| object_at(value, "usage")));
    if let Some(response) = response {
        backfill_output(response, tools, text, reasoning);
        match string_at(response, "status") {
            Some("failed") => return Err(failed_response_error(data)),
            Some("cancelled") => {
                return Err(
                    ProviderError::new("Responses response cancelled").with_retryable(false)
                );
            }
            _ => {}
        }
    }

    let status = response.and_then(|value| string_at(value, "status"));
    let interrupted = event_type == "response.incomplete" || status == Some("incomplete");
    let stop_reason = if interrupted {
        let reason = response
            .and_then(|value| object_at(value, "incomplete_details"))
            .and_then(|details| string_at(details, "reason"))
            .unwrap_or("");
        if reason == "content_filter" {
            return Err(ProviderError::new("Provider stopped with: content_filter")
                .with_error_type("content_filter")
                .with_retryable(false));
        }
        StopReason::MaxTokens
    } else if !tools.is_empty() {
        StopReason::ToolUse
    } else {
        StopReason::EndTurn
    };
    Ok((usage, stop_reason))
}

fn backfill_output(
    response: &JsonObject,
    tools: &mut BTreeMap<u32, ToolAccumulator>,
    text: &mut String,
    reasoning: &mut String,
) {
    let Some(Value::Array(output)) = response.get("output") else {
        return;
    };
    let mut fallback_text = String::new();
    let mut fallback_reasoning = String::new();
    for (position, value) in output.iter().enumerate() {
        let Some(item) = value.as_object() else {
            continue;
        };
        match string_at(item, "type") {
            Some("function_call") => {
                let preferred = position.min(u32::MAX as usize) as u32;
                apply_function_call_item(tools, preferred, item);
            }
            Some("message") => {
                fallback_text.push_str(&extract_message_text(item));
            }
            Some("reasoning") => {
                if fallback_reasoning.is_empty()
                    && let Some(piece) = extract_reasoning_text(item)
                {
                    fallback_reasoning = piece;
                }
            }
            _ => {}
        }
    }
    if text.is_empty() && !fallback_text.is_empty() {
        *text = fallback_text;
    }
    if reasoning.is_empty() && !fallback_reasoning.is_empty() {
        *reasoning = fallback_reasoning;
    }
}

fn extract_message_text(item: &JsonObject) -> String {
    let mut output = String::new();
    let Some(Value::Array(parts)) = item.get("content") else {
        return output;
    };
    for part in parts.iter().filter_map(Value::as_object) {
        let piece = match string_at(part, "type") {
            Some("output_text") => string_at(part, "text"),
            Some("refusal") => string_at(part, "refusal"),
            _ => None,
        };
        if let Some(piece) = piece {
            output.push_str(piece);
        }
    }
    output
}

fn extract_reasoning_text(item: &JsonObject) -> Option<String> {
    let summary = join_text_parts(item, "summary");
    if !summary.is_empty() {
        return Some(summary);
    }
    let content = join_text_parts(item, "content");
    (!content.is_empty()).then_some(content)
}

fn join_text_parts(item: &JsonObject, key: &str) -> String {
    let Some(Value::Array(parts)) = item.get(key) else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|part| string_at(part, "text"))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn parse_usage(value: Option<&JsonObject>) -> Option<ModelUsage> {
    let usage = value?;
    let details = object_at(usage, "input_tokens_details");
    let cache_read = details.map_or(0, |value| count_at(value, "cached_tokens"));
    let cache_write = details.map_or(0, |value| count_at(value, "cache_write_tokens"));
    Some(ModelUsage {
        input_tokens: count_at(usage, "input_tokens"),
        output_tokens: count_at(usage, "output_tokens"),
        cache_read_tokens: (cache_read > 0).then_some(cache_read),
        cache_write_tokens: (cache_write > 0).then_some(cache_write),
    })
}

fn failed_response_error(data: &JsonObject) -> ProviderError {
    let response = object_at(data, "response");
    let error = response
        .and_then(|value| object_at(value, "error"))
        .or_else(|| object_at(data, "error"));
    let message = error
        .and_then(|value| string_at(value, "message"))
        .filter(|value| !value.is_empty())
        .or_else(|| {
            response
                .and_then(|value| object_at(value, "incomplete_details"))
                .and_then(|details| string_at(details, "reason"))
                .filter(|value| !value.is_empty())
        })
        .or_else(|| string_at(data, "message").filter(|value| !value.is_empty()))
        .unwrap_or("Responses stream error");
    let code = error
        .and_then(|value| string_at(value, "code"))
        .filter(|value| !value.is_empty());
    let error_type = error
        .and_then(|value| string_at(value, "type"))
        .filter(|value| !value.is_empty());
    build_stream_error(message, code, error_type)
}

fn stream_error_event(data: &JsonObject) -> ProviderError {
    let error = object_at(data, "error");
    let message = error
        .and_then(|value| string_at(value, "message"))
        .filter(|value| !value.is_empty())
        .or_else(|| string_at(data, "message").filter(|value| !value.is_empty()))
        .unwrap_or("Responses stream error");
    let code = error
        .and_then(|value| string_at(value, "code"))
        .filter(|value| !value.is_empty())
        .or_else(|| string_at(data, "code").filter(|value| !value.is_empty()));
    let error_type = error
        .and_then(|value| string_at(value, "type"))
        .filter(|value| !value.is_empty());
    build_stream_error(message, code, error_type)
}

fn build_stream_error(
    message: &str,
    code: Option<&str>,
    error_type: Option<&str>,
) -> ProviderError {
    let mut provider_error = ProviderError::new(message);
    if let Some(identifier) = code.or(error_type) {
        provider_error = provider_error.with_error_type(identifier.to_string());
    }
    if let Some(retryable) = error_retryable(code, error_type) {
        provider_error = provider_error.with_retryable(retryable);
    }
    provider_error
}

fn error_retryable(code: Option<&str>, error_type: Option<&str>) -> Option<bool> {
    for value in [code, error_type].into_iter().flatten() {
        match value {
            "rate_limit_exceeded"
            | "slow_down"
            | "server_error"
            | "server_is_overloaded"
            | "policy_capacity_unavailable"
            | "service_unavailable"
            | "api_error"
            | "overloaded_error"
            | "timeout_error"
            | "network_error" => return Some(true),
            "invalid_request_error"
            | "invalid_prompt"
            | "context_length_exceeded"
            | "insufficient_quota"
            | "quota_exceeded"
            | "bio_policy"
            | "cyber_policy"
            | "policy_violation"
            | "misalignment_policy_violation"
            | "content_filter"
            | "authentication_error"
            | "permission_error"
            | "permission_denied"
            | "not_found_error"
            | "model_not_found"
            | "request_too_large"
            | "unsupported_parameter"
            | "unsupported_value"
            | "unsupported_model"
            | "billing_error" => return Some(false),
            _ => {}
        }
    }
    None
}
