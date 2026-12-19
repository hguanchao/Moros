//! Google Gemini（Generative Language API）协议适配器。

use reqwest::header::{HeaderMap, HeaderName};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::shared::{
    count_at, image_media_type_mime, insert_header, merge_usage, parse_tool_call, stream_headers,
};
use crate::llm::google_endpoint::{google_base_url, google_model_id};
use crate::llm::json::{JsonObject, object_at, parse_json_object, string_at};
use crate::llm::protocol::{ProtocolAdapter, StreamCallbacks};
use crate::llm::retry::ProviderError;
use crate::llm::sse::{SseChunkSource, SseOptions, SseStream};
use crate::llm::types::{
    CanonicalMessage, CanonicalPart, ModelRequest, ModelResponse, ModelUsage, ProviderApi,
    ReasoningEffort, StopReason, UserContent,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GoogleGenerativeAiAdapter;

pub const GOOGLE_GENERATIVE_AI_ADAPTER: GoogleGenerativeAiAdapter = GoogleGenerativeAiAdapter;

impl ProtocolAdapter for GoogleGenerativeAiAdapter {
    fn id(&self) -> ProviderApi {
        ProviderApi::GoogleGenerativeAi
    }

    fn endpoint(&self, base_url: &str, request: &ModelRequest) -> String {
        format!(
            "{}/{}:streamGenerateContent?alt=sse",
            google_base_url(base_url),
            google_model_id(&request.model)
        )
    }

    fn headers(&self, request: &ModelRequest) -> Result<HeaderMap, ProviderError> {
        let mut headers = stream_headers(request)?;
        if !request.api_key.is_empty() {
            insert_header(
                &mut headers,
                HeaderName::from_static("x-goog-api-key"),
                &request.api_key,
            )?;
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
        body.insert(
            "contents".into(),
            Value::Array(contents_to_values(&request.messages)),
        );

        let mut generation_config = JsonObject::new();
        generation_config.insert("maxOutputTokens".into(), Value::from(request.max_tokens));
        if let Some(thinking) = thinking_config(request.reasoning_effort, &request.model) {
            generation_config.insert("thinkingConfig".into(), Value::Object(thinking));
        }
        body.insert("generationConfig".into(), Value::Object(generation_config));

        if !system.is_empty() {
            let mut part = JsonObject::new();
            part.insert("text".into(), Value::String(system));
            let mut instruction = JsonObject::new();
            instruction.insert("parts".into(), Value::Array(vec![Value::Object(part)]));
            body.insert("systemInstruction".into(), Value::Object(instruction));
        }

        if let Some(tools) = &request.tools
            && !tools.is_empty()
        {
            let declarations = tools
                .iter()
                .map(|tool| {
                    let mut declaration = JsonObject::new();
                    declaration.insert("name".into(), Value::String(tool.name.clone()));
                    declaration.insert(
                        "description".into(),
                        Value::String(tool.description.clone()),
                    );
                    declaration.insert("parameters".into(), Value::Object(tool.parameters.clone()));
                    Value::Object(declaration)
                })
                .collect();
            let mut group = JsonObject::new();
            group.insert("functionDeclarations".into(), Value::Array(declarations));
            body.insert("tools".into(), Value::Array(vec![Value::Object(group)]));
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
        let mut usage: Option<ModelUsage> = None;
        let mut stop_reason = StopReason::EndTurn;
        let mut received_finish_reason = false;
        let mut tools: Vec<ToolAccumulator> = Vec::new();

        while let Some(message) = stream.next_message().await? {
            let data = parse_json_object(&message.data, "Google stream contained invalid JSON")?;
            let error = object_at(&data, "error");
            if error.is_some() || string_at(&data, "message").is_some() {
                let error_message = error
                    .and_then(|value| string_at(value, "message"))
                    .or_else(|| string_at(&data, "message"))
                    .unwrap_or("Google stream error");
                let status = error
                    .and_then(|value| string_at(value, "status"))
                    .filter(|value| !value.is_empty());
                let mut provider_error = ProviderError::new(error_message);
                if let Some(status) = status {
                    provider_error = provider_error.with_error_type(status.to_string());
                    if let Some(retryable) = google_error_retryable(status) {
                        provider_error = provider_error.with_retryable(retryable);
                    }
                }
                return Err(provider_error);
            }
            if let Some(feedback) = object_at(&data, "promptFeedback")
                && let Some(block_reason) =
                    string_at(feedback, "blockReason").filter(|value| !value.is_empty())
            {
                return Err(
                    ProviderError::new(format!("Google prompt blocked: {block_reason}"))
                        .with_error_type(block_reason.to_string())
                        .with_retryable(false),
                );
            }
            usage = merge_usage(usage, parse_usage(object_at(&data, "usageMetadata")));
            let Some(candidate) = first_candidate(&data) else {
                continue;
            };
            if let Some(content) = object_at(candidate, "content")
                && let Some(Value::Array(parts)) = content.get("parts")
            {
                for part in parts.iter().filter_map(Value::as_object) {
                    if let Some(piece) = string_at(part, "text").filter(|value| !value.is_empty()) {
                        if part.get("thought") == Some(&Value::Bool(true)) {
                            reasoning.push_str(piece);
                            callbacks.reasoning(piece);
                        } else {
                            text.push_str(piece);
                            callbacks.text(piece);
                        }
                    }
                    if let Some(call) = object_at(part, "functionCall") {
                        let name = string_at(call, "name").unwrap_or("");
                        let provided_id = string_at(call, "id").filter(|value| !value.is_empty());
                        let id = match provided_id {
                            Some(id) if !tools.iter().any(|tool| tool.id == id) => id.to_string(),
                            _ => unique_tool_id(name, &tools),
                        };
                        let json = match call.get("args") {
                            Some(args) => {
                                serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string())
                            }
                            None => "{}".to_string(),
                        };
                        tools.push(ToolAccumulator {
                            id,
                            name: name.to_string(),
                            json,
                        });
                    }
                }
            }
            if let Some(finish_reason) =
                string_at(candidate, "finishReason").filter(|value| !value.is_empty())
            {
                received_finish_reason = true;
                stop_reason = map_finish_reason(finish_reason);
            }
        }

        if !received_finish_reason {
            return Err(
                ProviderError::new("Google stream ended before a finish reason")
                    .with_retryable(true),
            );
        }
        if stop_reason == StopReason::EndTurn && !tools.is_empty() {
            stop_reason = StopReason::ToolUse;
        }
        let tool_calls = tools
            .into_iter()
            .map(|tool| parse_tool_call(tool.id, tool.name, &tool.json, None))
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

struct ToolAccumulator {
    id: String,
    name: String,
    json: String,
}

fn contents_to_values(messages: &[CanonicalMessage]) -> Vec<Value> {
    let mut contents = Vec::new();
    let mut tool_names: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut index = 0;
    while index < messages.len() {
        match &messages[index] {
            CanonicalMessage::System { .. } => {
                index += 1;
            }
            CanonicalMessage::Assistant {
                content,
                tool_calls,
            } => {
                let mut parts = Vec::new();
                if !content.is_empty() {
                    parts.push(json!({"text": content}));
                }
                if let Some(tool_calls) = tool_calls {
                    for call in tool_calls {
                        if !call.name.is_empty() {
                            tool_names.insert(call.id.clone(), call.name.clone());
                        }
                        let mut function_call = JsonObject::new();
                        function_call.insert("id".into(), Value::String(call.id.clone()));
                        function_call.insert("name".into(), Value::String(call.name.clone()));
                        function_call.insert("args".into(), Value::Object(call.arguments.clone()));
                        parts.push(json!({"functionCall": Value::Object(function_call)}));
                    }
                }
                if !parts.is_empty() {
                    contents.push(json!({"role": "model", "parts": parts}));
                }
                index += 1;
            }
            CanonicalMessage::Tool { .. } => {
                let mut parts = Vec::new();
                while let Some(CanonicalMessage::Tool {
                    tool_call_id,
                    content,
                    is_error,
                }) = messages.get(index)
                {
                    let mut function_response = JsonObject::new();
                    if let Some(name) = tool_names.get(tool_call_id).filter(|name| !name.is_empty())
                    {
                        function_response.insert("name".into(), Value::String(name.clone()));
                    }
                    function_response.insert("id".into(), Value::String(tool_call_id.clone()));
                    let mut response = JsonObject::new();
                    match is_error {
                        Some(true) => {
                            response.insert("error".into(), Value::String(content.clone()));
                        }
                        _ => {
                            response.insert("output".into(), Value::String(content.clone()));
                        }
                    }
                    function_response.insert("response".into(), Value::Object(response));
                    parts.push(json!({"functionResponse": Value::Object(function_response)}));
                    index += 1;
                }
                contents.push(json!({"role": "user", "parts": parts}));
            }
            CanonicalMessage::User { content } => {
                let parts: Vec<Value> = match content {
                    UserContent::Text(text) => vec![json!({"text": text})],
                    UserContent::Parts(parts) => parts.iter().map(part_to_value).collect(),
                };
                if !parts.is_empty() {
                    contents.push(json!({"role": "user", "parts": parts}));
                }
                index += 1;
            }
        }
    }
    contents
}

fn part_to_value(part: &CanonicalPart) -> Value {
    match part {
        CanonicalPart::Text { text } => json!({"text": text}),
        CanonicalPart::Image { media_type, data } => {
            let mut inline = JsonObject::new();
            inline.insert(
                "mimeType".into(),
                Value::String(image_media_type_mime(*media_type).to_string()),
            );
            inline.insert("data".into(), Value::String(data.clone()));
            json!({"inlineData": Value::Object(inline)})
        }
    }
}

fn thinking_config(effort: Option<ReasoningEffort>, model: &str) -> Option<JsonObject> {
    let effort = effort?;
    if effort == ReasoningEffort::Off {
        return None;
    }
    let raw = model.trim().to_ascii_lowercase();
    let normalized = raw.strip_prefix("models/").unwrap_or(&raw);
    let mut config = JsonObject::new();
    config.insert("includeThoughts".into(), Value::Bool(true));
    if uses_thinking_level(normalized) {
        config.insert(
            "thinkingLevel".into(),
            Value::String(thinking_level(effort).to_string()),
        );
    } else {
        config.insert(
            "thinkingBudget".into(),
            Value::from(thinking_budget(effort, normalized)),
        );
    }
    Some(config)
}

fn uses_thinking_level(model: &str) -> bool {
    matches_gemini_3_pro_or_flash(model)
        || gemini_major_version(model).is_some_and(|major| major >= 4)
        || model == "gemini-flash-latest"
        || model == "gemini-flash-lite-latest"
        || model.contains("gemma4")
        || model.contains("gemma-4")
}

fn gemini_major_version(model: &str) -> Option<u32> {
    let bytes = model.as_bytes();
    let mut search = 0;
    while let Some(offset) = model[search..].find("gemini") {
        let position = search + offset;
        let mut cursor = position + "gemini".len();
        if model[cursor..].starts_with("-live") {
            cursor += "-live".len();
        }
        if model[cursor..].starts_with('-') {
            cursor += 1;
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor > start {
                return model[start..cursor].parse().ok();
            }
        }
        search = position + "gemini".len();
        if search >= model.len() {
            break;
        }
    }
    None
}

fn matches_gemini_3_pro_or_flash(model: &str) -> bool {
    let needle = "gemini-3";
    let mut search = 0;
    while let Some(offset) = model[search..].find(needle) {
        let position = search + offset;
        let mut rest = &model[position + needle.len()..];
        if let Some(after_dot) = rest.strip_prefix('.') {
            let digits = after_dot
                .bytes()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if digits > 0 {
                rest = &after_dot[digits..];
            } else {
                search = position + needle.len();
                continue;
            }
        }
        if rest.starts_with("-pro") || rest.starts_with("-flash") {
            return true;
        }
        search = position + needle.len();
    }
    false
}

fn thinking_level(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Minimal => "MINIMAL",
        ReasoningEffort::Low => "LOW",
        ReasoningEffort::Medium => "MEDIUM",
        ReasoningEffort::High => "HIGH",
        ReasoningEffort::Xhigh | ReasoningEffort::Max => "XHIGH",
        ReasoningEffort::Off => "MINIMAL",
    }
}

fn thinking_budget(effort: ReasoningEffort, model: &str) -> i64 {
    let (minimal, low, medium, high) = if model.contains("2.5-flash-lite") {
        (512, 2048, 8192, 24576)
    } else if model.contains("2.5-flash") {
        (128, 2048, 8192, 24576)
    } else if model.contains("2.5-pro") {
        (128, 2048, 8192, 32768)
    } else {
        return -1;
    };
    match effort {
        ReasoningEffort::Minimal => minimal,
        ReasoningEffort::Low => low,
        ReasoningEffort::Medium => medium,
        ReasoningEffort::High | ReasoningEffort::Xhigh | ReasoningEffort::Max => high,
        ReasoningEffort::Off => 0,
    }
}

fn first_candidate(data: &JsonObject) -> Option<&JsonObject> {
    let Value::Array(candidates) = data.get("candidates")? else {
        return None;
    };
    candidates.first()?.as_object()
}

fn unique_tool_id(name: &str, tools: &[ToolAccumulator]) -> String {
    let mut index = tools.len();
    loop {
        let candidate = format!("{name}_{index}");
        if !tools.iter().any(|tool| tool.id == candidate) {
            return candidate;
        }
        index += 1;
    }
}

fn map_finish_reason(reason: &str) -> StopReason {
    match reason {
        "STOP" => StopReason::EndTurn,
        "MAX_TOKENS" | "CONTINUATION" => StopReason::MaxTokens,
        _ => StopReason::Error,
    }
}

fn parse_usage(value: Option<&JsonObject>) -> Option<ModelUsage> {
    let usage = value?;
    let cache_read = count_at(usage, "cachedContentTokenCount");
    Some(ModelUsage {
        input_tokens: count_at(usage, "promptTokenCount"),
        output_tokens: count_at(usage, "candidatesTokenCount")
            .saturating_add(count_at(usage, "thoughtsTokenCount")),
        cache_read_tokens: (cache_read > 0).then_some(cache_read),
        cache_write_tokens: None,
    })
}

fn google_error_retryable(status: &str) -> Option<bool> {
    match status.to_ascii_uppercase().as_str() {
        "UNAVAILABLE" | "RESOURCE_EXHAUSTED" | "DEADLINE_EXCEEDED" | "ABORTED" | "INTERNAL" => {
            Some(true)
        }
        "INVALID_ARGUMENT"
        | "FAILED_PRECONDITION"
        | "OUT_OF_RANGE"
        | "UNAUTHENTICATED"
        | "PERMISSION_DENIED"
        | "NOT_FOUND"
        | "ALREADY_EXISTS"
        | "UNIMPLEMENTED"
        | "CANCELLED" => Some(false),
        _ => None,
    }
}
