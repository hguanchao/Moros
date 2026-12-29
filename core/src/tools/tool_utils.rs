//! 工具层通用小工具：参数收窄与 UTF-8 字节边界截断。
//!
//! 对应原 `tools/tool-utils.ts`。工具参数在执行前已由管线按 schema 校验，
//! 这里的 `as_tool_arguments` 只是工具实现内部对 `unknown` 的防御性兜底；
//! 所有按字节限长的输出/预览都通过 UTF-8 边界函数切分，避免产生 U+FFFD。

use std::path::{Component, Path};
use std::sync::OnceLock;

use serde_json::{Map, Value};

static EMPTY_TOOL_ARGUMENTS: OnceLock<Map<String, Value>> = OnceLock::new();

/// 将工具参数 JSON Schema 字面量收窄为对象 map。
///
/// 所有 Schema 均由静态 `json!` 对象字面量构造，非对象属于编码错误。
pub fn json_object(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .cloned()
        .expect("tool schema must be a JSON object")
}

/// 将不可信参数收窄为普通对象引用；非对象（数组/null/原始值）返回共享空对象。
///
/// 对象直接借用原 map，不 clone；调用方需要改写参数时应自行 clone 成新 `Map`。
pub fn as_tool_arguments(value: &Value) -> &Map<String, Value> {
    value
        .as_object()
        .unwrap_or_else(|| EMPTY_TOOL_ARGUMENTS.get_or_init(Map::new))
}

/// 工具参数类型名，用于与 Zod 风格一致的错误消息（`expected string, received number`）。
pub(crate) fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// JS `String.prototype.trim` 视为空白的字符（Unicode 空白 + BOM）。
pub(crate) fn is_js_whitespace(character: char) -> bool {
    character.is_whitespace() || character == '\u{feff}'
}

/// 取路径最后一段作为 basename（对齐 Node `path.basename` 的常见路径语义）。
pub(crate) fn basename(path: &Path) -> String {
    match path.components().next_back() {
        Some(Component::Normal(name)) => name.to_string_lossy().into_owned(),
        Some(Component::ParentDir) => "..".to_owned(),
        Some(Component::CurDir) => ".".to_owned(),
        _ => String::new(),
    }
}

/// 把 `end` 回退到 UTF-8 字符起始字节；续字节形如 `10xxxxxx`。
///
/// 用于截取 `buffer[..end]` 时避免切坏多字节字符；`end` 超出长度时 clamp 到末尾。
pub fn utf8_boundary_end(buffer: &[u8], end: usize) -> usize {
    let mut index = end.min(buffer.len());
    while index > 0 && index < buffer.len() && is_utf8_continuation(buffer[index]) {
        index -= 1;
    }
    index
}

/// 把 `start` 前进到 UTF-8 字符起始字节；保留尾部预算时用它跳过半个字符。
pub fn utf8_boundary_start(buffer: &[u8], start: usize) -> usize {
    let mut index = start.min(buffer.len());
    while index < buffer.len() && is_utf8_continuation(buffer[index]) {
        index += 1;
    }
    index
}

fn is_utf8_continuation(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

/// `truncate_utf8` 的返回结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TruncatedText {
    pub text: String,
    pub truncated: bool,
}

/// 按 UTF-8 字节预算截取文本前缀；返回值始终落在字符边界上。
///
/// 未超预算时原样返回并标记 `truncated = false`；超预算时舍弃被切到的整个
/// 多字节字符（结果可能略短于 `max_bytes`），并标记 `truncated = true`。
pub fn truncate_utf8(text: &str, max_bytes: usize) -> TruncatedText {
    let bytes = text.as_bytes();
    if bytes.len() <= max_bytes {
        return TruncatedText {
            text: text.to_owned(),
            truncated: false,
        };
    }
    let end = utf8_boundary_end(bytes, max_bytes);
    TruncatedText {
        text: text[..end].to_owned(),
        truncated: true,
    }
}
