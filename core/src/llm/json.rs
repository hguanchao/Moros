//! 不可信 JSON 的安全收窄与属性读取。
//!
//! 对应原 `llm/json.ts`：严格解析、只接受普通对象，解析/形状错误统一转为
//! 不可重试的 [`ProviderError`]。

use serde_json::{Map, Value};

use super::retry::ProviderError;

/// JSON 普通对象（保留键顺序）。
pub type JsonObject = Map<String, Value>;

fn object_error(message: &str) -> ProviderError {
    ProviderError::new(message).with_retryable(false)
}

/// 解析 JSON 字符串，并要求顶层是非数组、非 null 的对象。
pub fn parse_json_object(raw: &str, message: &str) -> Result<JsonObject, ProviderError> {
    let value: Value = serde_json::from_str(raw).map_err(|_| object_error(message))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(object_error(message)),
    }
}

/// 将不可信 JSON 值收窄为普通对象，拒绝数组与 null。
pub fn as_object<'a>(value: &'a Value, message: &str) -> Result<&'a JsonObject, ProviderError> {
    value.as_object().ok_or_else(|| object_error(message))
}

/// 安全读取子对象属性；缺失、数组、null 或原始值均返回 `None`。
pub fn object_at<'a>(value: &'a JsonObject, key: &str) -> Option<&'a JsonObject> {
    value.get(key).and_then(Value::as_object)
}

/// 安全读取字符串属性；保留空字符串，非字符串返回 `None`。
pub fn string_at<'a>(value: &'a JsonObject, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}
