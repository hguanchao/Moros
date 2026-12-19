//! 协议适配器共用的请求构造与解析辅助函数。

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

use crate::events::ImageMediaType;
use crate::llm::json::{JsonObject, parse_json_object};
use crate::llm::retry::ProviderError;
use crate::llm::types::{CanonicalToolCall, ModelRequest, ModelUsage};

/// 复制请求自定义头，并强制设置 JSON 请求与 SSE 接受头。
pub fn stream_headers(request: &ModelRequest) -> Result<HeaderMap, ProviderError> {
    let mut headers = HeaderMap::new();
    if let Some(provided) = &request.headers {
        for (name, value) in provided {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| header_error(format!("Invalid request header {name}: {error}")))?;
            insert_header(&mut headers, header_name, value)?;
        }
    }
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    Ok(headers)
}

/// 校验并设置单个请求头。
pub fn insert_header(
    headers: &mut HeaderMap,
    name: HeaderName,
    value: &str,
) -> Result<(), ProviderError> {
    let parsed = HeaderValue::from_str(value).map_err(|error| {
        header_error(format!("Invalid request header {}: {error}", name.as_str()))
    })?;
    headers.insert(name, parsed);
    Ok(())
}

fn header_error(message: String) -> ProviderError {
    ProviderError::new(message).with_retryable(false)
}

/// 读取有限数值；缺失、非数字或非有限值返回 0（对齐原 `numberAt`）。
pub fn number_at(value: &JsonObject, key: &str) -> f64 {
    value
        .get(key)
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
        .unwrap_or(0.0)
}

/// 读取非负计数并转 `u64`；负数按 0、极大值饱和。
pub fn count_at(value: &JsonObject, key: &str) -> u64 {
    let number = number_at(value, key);
    if number <= 0.0 { 0 } else { number as u64 }
}

/// 合并跨 chunk 的 usage：后到的非零 input/output 覆盖，缓存字段有值则覆盖。
pub fn merge_usage(previous: Option<ModelUsage>, next: Option<ModelUsage>) -> Option<ModelUsage> {
    match (previous, next) {
        (None, next) => next,
        (previous, None) => previous,
        (Some(previous), Some(next)) => Some(ModelUsage {
            input_tokens: if next.input_tokens != 0 {
                next.input_tokens
            } else {
                previous.input_tokens
            },
            output_tokens: if next.output_tokens != 0 {
                next.output_tokens
            } else {
                previous.output_tokens
            },
            cache_read_tokens: next.cache_read_tokens.or(previous.cache_read_tokens),
            cache_write_tokens: next.cache_write_tokens.or(previous.cache_write_tokens),
        }),
    }
}

/// 解析工具调用参数 JSON；空串按 `{}` 处理。
pub fn parse_tool_call(
    id: impl Into<String>,
    name: impl Into<String>,
    json: &str,
    item_id: Option<String>,
) -> Result<CanonicalToolCall, ProviderError> {
    let name = name.into();
    let raw = if json.is_empty() { "{}" } else { json };
    let arguments = parse_json_object(raw, &format!("Malformed arguments for tool {name}"))?;
    Ok(CanonicalToolCall {
        id: id.into(),
        name,
        arguments,
        item_id,
    })
}

/// 图片 MIME 字符串。
pub fn image_media_type_mime(media_type: ImageMediaType) -> &'static str {
    match media_type {
        ImageMediaType::Png => "image/png",
        ImageMediaType::Jpeg => "image/jpeg",
        ImageMediaType::Webp => "image/webp",
        ImageMediaType::Gif => "image/gif",
    }
}

/// 紧凑序列化 JSON 对象（用于 tool call arguments）。
pub fn serialize_json_object(value: &JsonObject) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
}
