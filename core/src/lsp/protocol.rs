//! LSP 基础协议：数据类型、stdio `Content-Length` 分帧、JSON-RPC 序列化、URI 与结果解析。
//!
//! 对应原 `packages/core/src/lsp/protocol.ts`。本模块只做纯协议转换，不包含进程管理、
//! 请求状态或配置加载；后续 `lsp/client` 直接复用 [`LspMessageReader`] 与 [`serialize_lsp_message`]。

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

/// 单条消息/缓冲区默认上限：16 MiB（对齐 TS `new LspMessageReader()`）。
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// LSP 0-based 行列位置（模型侧工具入参为 1-based，调用 client 前减 1）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspPosition {
    pub line: u64,
    pub character: u64,
}

/// LSP 文本范围。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspRange {
    pub start: LspPosition,
    pub end: LspPosition,
}

/// LSP 位置结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspLocation {
    pub uri: String,
    pub range: LspRange,
}

/// 诊断码：LSP 允许字符串或数字。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LspDiagnosticCode {
    String(String),
    Number(Number),
}

impl fmt::Display for LspDiagnosticCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(value) => formatter.write_str(value),
            Self::Number(value) => write!(formatter, "{value}"),
        }
    }
}

/// LSP 诊断项（`severity` 保留原始数字以复刻 TS 对任意数字的查表行为）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspDiagnostic {
    pub range: LspRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<LspDiagnosticCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub message: String,
}

/// LSP 文本编辑。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspTextEdit {
    pub range: LspRange,
    pub new_text: String,
}

/// `textDocument` 标识。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspTextDocumentIdentifier {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
}

/// `documentChanges` 中的一项（无 `textDocument` 的创建/重命名/删除项由调用方过滤）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspDocumentChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_document: Option<LspTextDocumentIdentifier>,
    #[serde(default)]
    pub edits: Vec<LspTextEdit>,
}

/// LSP 跨文件编辑预览。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspWorkspaceEdit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<BTreeMap<String, Vec<LspTextEdit>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_changes: Option<Vec<LspDocumentChange>>,
}

/// `initialize` 响应中本宿主关心的部分。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LspInitializeResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Map<String, Value>>,
}

/// LSP 分帧/协议解析错误；Display 文案对齐 TS 的 `LspProtocolError`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspProtocolError {
    BufferExceeded,
    MissingContentLength,
    InvalidContentLength,
    InvalidJson(String),
}

impl fmt::Display for LspProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BufferExceeded => formatter.write_str("LSP message buffer exceeded limit"),
            Self::MissingContentLength => {
                formatter.write_str("LSP message is missing Content-Length")
            }
            Self::InvalidContentLength => formatter.write_str("Invalid LSP Content-Length"),
            Self::InvalidJson(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for LspProtocolError {}

/// stdio `Content-Length` 流式读取器；同一 chunk 可产出多条消息。
#[derive(Debug, Clone)]
pub struct LspMessageReader {
    max_bytes: usize,
    buffer: Vec<u8>,
}

impl Default for LspMessageReader {
    fn default() -> Self {
        Self::new()
    }
}

impl LspMessageReader {
    /// 使用默认 16 MiB 上限创建读取器。
    pub fn new() -> Self {
        Self::with_max_bytes(DEFAULT_MAX_MESSAGE_BYTES)
    }

    /// 自定义缓冲/单条消息上限（字节）。
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            buffer: Vec::new(),
        }
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// 追加一块 stdout 数据并回调其中所有完整 JSON 消息。
    pub fn push<F>(
        &mut self,
        chunk: impl AsRef<[u8]>,
        mut on_message: F,
    ) -> Result<(), LspProtocolError>
    where
        F: FnMut(Value),
    {
        self.buffer.extend_from_slice(chunk.as_ref());
        if self.buffer.len() > self.max_bytes {
            return Err(LspProtocolError::BufferExceeded);
        }

        let mut consumed = 0usize;
        let result = loop {
            let remaining = &self.buffer[consumed..];
            let Some(header_end) = find_header_end(remaining) else {
                break Ok(());
            };
            let length = match parse_content_length(&remaining[..header_end], self.max_bytes) {
                Ok(length) => length,
                Err(error) => break Err(error),
            };
            let body_start = match consumed
                .checked_add(header_end)
                .and_then(|value| value.checked_add(4))
            {
                Some(value) => value,
                None => break Err(LspProtocolError::InvalidContentLength),
            };
            let Some(message_end) = body_start.checked_add(length) else {
                break Err(LspProtocolError::InvalidContentLength);
            };
            if self.buffer.len() < message_end {
                break Ok(());
            }
            let parsed = {
                let payload = &self.buffer[body_start..message_end];
                let text = String::from_utf8_lossy(payload);
                serde_json::from_str::<Value>(&text)
            };
            // 先消费当前帧再解析校验结果：坏 JSON 帧不会留在缓冲里阻塞后续帧（对齐 TS）。
            consumed = message_end;
            match parsed {
                Ok(value) => on_message(value),
                Err(error) => break Err(LspProtocolError::InvalidJson(error.to_string())),
            }
        };
        if consumed > 0 {
            self.buffer.drain(..consumed);
        }
        result
    }
}

fn find_header_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_content_length(header: &[u8], max_bytes: usize) -> Result<usize, LspProtocolError> {
    let header_text = String::from_utf8_lossy(header);
    for line in header_text.split("\r\n") {
        let Some((name, raw_value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("content-length") {
            continue;
        }
        let value = raw_value.trim();
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(LspProtocolError::InvalidContentLength);
        }
        let Ok(length) = value.parse::<u64>() else {
            return Err(LspProtocolError::InvalidContentLength);
        };
        if length > MAX_SAFE_INTEGER {
            return Err(LspProtocolError::InvalidContentLength);
        }
        let Ok(length) = usize::try_from(length) else {
            return Err(LspProtocolError::InvalidContentLength);
        };
        if length > max_bytes {
            return Err(LspProtocolError::InvalidContentLength);
        }
        return Ok(length);
    }
    Err(LspProtocolError::MissingContentLength)
}

/// 序列化一条 LSP JSON-RPC 报文；`Content-Type` 固定为 UTF-8。
pub fn serialize_lsp_message(message: &Value) -> String {
    let body = serde_json::to_string(message).expect("serializing a JSON value cannot fail");
    format!(
        "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{body}",
        body.len()
    )
}

/// 把本地路径转换成与 Node `pathToFileURL(path).href` 一致的 `file:` URI。
pub fn to_lsp_uri(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = absolute.to_string_lossy();
    if cfg!(windows) {
        let mut normalized = raw.as_ref().to_owned();
        if let Some(rest) = normalized.strip_prefix(r"\\?\UNC\") {
            normalized = format!(r"\\{rest}");
        } else if let Some(rest) = normalized.strip_prefix(r"\\?\") {
            normalized = rest.to_owned();
        }
        normalized = normalized.replace('\\', "/");
        if let Some(unc) = normalized.strip_prefix("//") {
            if let Some((host, rest)) = unc.split_once('/') {
                return format!("file://{host}{}", encode_uri_path(&format!("/{rest}")));
            }
            return format!("file://{unc}");
        }
        let encoded = encode_uri_path(&normalized);
        if encoded.starts_with('/') {
            format!("file://{encoded}")
        } else {
            format!("file:///{encoded}")
        }
    } else {
        let encoded = encode_uri_path(raw.as_ref());
        if encoded.starts_with('/') {
            format!("file://{encoded}")
        } else {
            format!("file:///{encoded}")
        }
    }
}

fn encode_uri_path(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    encoded
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// 从 `file:` URI 还原本地路径；非 `file:` 或非法 URI 返回 `None`。
pub fn from_lsp_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:")?;
    let (authority, raw_path) = match rest.strip_prefix("//") {
        Some(after) => match after.find('/') {
            Some(index) => (&after[..index], &after[index..]),
            None => (after, ""),
        },
        None => ("", rest),
    };
    if authority.contains('@') || authority.contains(':') {
        return None;
    }
    let raw_path = raw_path.split(['?', '#']).next().unwrap_or_default();
    let lower = raw_path.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") {
        return None;
    }
    let decoded = percent_decode(raw_path)?;
    if decoded.contains('\0') {
        return None;
    }
    let host_is_local = authority.is_empty() || authority.eq_ignore_ascii_case("localhost");
    if cfg!(windows) {
        if !host_is_local {
            let host = percent_decode(authority)?;
            if host.is_empty() || host.contains(['/', '\\', '\0']) {
                return None;
            }
            let path = decoded.replace('/', "\\");
            let path = path.trim_start_matches('\\');
            return Some(PathBuf::from(format!(r"\\{host}\{path}")));
        }
        let path = decoded.strip_prefix('/').unwrap_or(decoded.as_str());
        if path.is_empty() {
            return None;
        }
        let bytes = path.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && matches!(bytes[1], b':' | b'|') {
            let drive = bytes[0] as char;
            let remaining = path[2..].trim_start_matches(['/', '\\']).replace('/', "\\");
            return Some(PathBuf::from(format!("{drive}:\\{remaining}")));
        }
        if !decoded.starts_with('/') {
            return None;
        }
        return Some(PathBuf::from(decoded.replace('/', "\\")));
    }
    if !host_is_local || !decoded.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(decoded))
}

fn parse_position(value: &Value) -> Option<LspPosition> {
    let object = value.as_object()?;
    let line = object.get("line")?.as_u64()?;
    let character = object.get("character")?.as_u64()?;
    Some(LspPosition { line, character })
}

fn parse_range(value: &Value) -> Option<LspRange> {
    let object = value.as_object()?;
    let start = parse_position(object.get("start")?)?;
    let end = parse_position(object.get("end")?)?;
    Some(LspRange { start, end })
}

fn parse_location_entry(entry: &Value) -> Option<LspLocation> {
    let object = entry.as_object()?;
    if let Some(uri) = object.get("uri").and_then(Value::as_str)
        && object.get("range").is_some_and(Value::is_object)
    {
        let range = parse_range(object.get("range")?)?;
        return Some(LspLocation {
            uri: uri.to_owned(),
            range,
        });
    }
    let target_uri = object.get("targetUri")?.as_str()?;
    let range = object
        .get("targetSelectionRange")
        .and_then(parse_range)
        .or_else(|| object.get("targetRange").and_then(parse_range))?;
    Some(LspLocation {
        uri: target_uri.to_owned(),
        range,
    })
}

/// 解析 `textDocument/definition|references` 响应：支持 `Location`/`LocationLink` 数组与单个对象。
pub fn parse_locations(result: &Value) -> Vec<LspLocation> {
    let entries: Vec<&Value> = match result {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![result],
        _ => return Vec::new(),
    };
    let mut locations = Vec::with_capacity(entries.len());
    for entry in entries {
        if let Some(location) = parse_location_entry(entry) {
            locations.push(location);
        }
    }
    locations
}

/// 解析诊断响应：支持数组或 pull 报告 `{ items: [...] }`。
pub fn parse_diagnostics(result: &Value) -> Vec<LspDiagnostic> {
    let items = match result {
        Value::Array(items) => items.as_slice(),
        Value::Object(object) => match object.get("items") {
            Some(Value::Array(items)) => items.as_slice(),
            _ => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    let mut diagnostics = Vec::with_capacity(items.len());
    for entry in items {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(message) = object.get("message").and_then(Value::as_str) else {
            continue;
        };
        let Some(range) = object.get("range").and_then(parse_range) else {
            continue;
        };
        let severity = object.get("severity").and_then(Value::as_f64);
        let code = match object.get("code") {
            Some(Value::String(value)) => Some(LspDiagnosticCode::String(value.clone())),
            Some(Value::Number(value)) => Some(LspDiagnosticCode::Number(value.clone())),
            _ => None,
        };
        let source = object
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_owned);
        diagnostics.push(LspDiagnostic {
            range,
            severity,
            code,
            source,
            message: message.to_owned(),
        });
    }
    diagnostics
}

fn parse_text_edit(value: &Value) -> Option<LspTextEdit> {
    let object = value.as_object()?;
    let range = object.get("range").and_then(parse_range)?;
    let new_text = object.get("newText")?.as_str()?.to_owned();
    Some(LspTextEdit { range, new_text })
}

/// 解析 `textDocument/rename` 响应（`changes` 与 `documentChanges`）。
pub fn parse_workspace_edit(result: &Value) -> LspWorkspaceEdit {
    let Some(object) = result.as_object() else {
        return LspWorkspaceEdit::default();
    };

    let mut changes = BTreeMap::new();
    if let Some(Value::Object(raw_changes)) = object.get("changes") {
        for (uri, raw_edits) in raw_changes {
            let Some(raw_edits) = raw_edits.as_array() else {
                continue;
            };
            let edits: Vec<LspTextEdit> = raw_edits.iter().filter_map(parse_text_edit).collect();
            if !edits.is_empty() {
                changes.insert(uri.clone(), edits);
            }
        }
    }

    let mut document_changes = Vec::new();
    if let Some(Value::Array(raw_document_changes)) = object.get("documentChanges") {
        for raw_change in raw_document_changes {
            let Some(change) = raw_change.as_object() else {
                continue;
            };
            let Some(raw_edits) = change.get("edits").and_then(Value::as_array) else {
                continue;
            };
            let edits: Vec<LspTextEdit> = raw_edits.iter().filter_map(parse_text_edit).collect();
            if edits.is_empty() {
                continue;
            }
            let text_document = change
                .get("textDocument")
                .and_then(Value::as_object)
                .and_then(|document| {
                    let uri = document.get("uri")?.as_str()?.to_owned();
                    let version = document.get("version").and_then(Value::as_i64);
                    Some(LspTextDocumentIdentifier { uri, version })
                });
            document_changes.push(LspDocumentChange {
                text_document,
                edits,
            });
        }
    }

    LspWorkspaceEdit {
        changes: (!changes.is_empty()).then_some(changes),
        document_changes: (!document_changes.is_empty()).then_some(document_changes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame(body: &str) -> Vec<u8> {
        let mut bytes = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        bytes.extend_from_slice(body.as_bytes());
        bytes
    }

    fn position(line: u64, character: u64) -> LspPosition {
        LspPosition { line, character }
    }

    fn range(start_line: u64, start_character: u64) -> LspRange {
        LspRange {
            start: position(start_line, start_character),
            end: position(start_line, start_character + 1),
        }
    }

    fn location(uri: &str, line: u64, character: u64) -> LspLocation {
        LspLocation {
            uri: uri.to_owned(),
            range: range(line, character),
        }
    }

    #[test]
    fn serialize_message_uses_fixed_headers_and_utf8_byte_length() {
        let message = json!({
            "jsonrpc": "2.0",
            "method": "x",
            "params": {"s": "é"}
        });
        let body = serde_json::to_string(&message).unwrap();
        let serialized = serialize_lsp_message(&message);
        assert_eq!(
            serialized,
            format!(
                "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{body}",
                body.len()
            )
        );
        assert!(serialized.ends_with(&body));
        assert_ne!(body.len(), body.chars().count());

        let chinese = json!({"text": "你好"});
        let body = serde_json::to_string(&chinese).unwrap();
        let serialized = serialize_lsp_message(&chinese);
        assert!(serialized.starts_with(&format!(
            "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n",
            body.len()
        )));
    }

    #[test]
    fn reader_reads_single_and_multiple_messages() {
        let mut reader = LspMessageReader::new();
        let mut messages = Vec::new();
        reader
            .push(frame(r#"{"id":1,"result":{"ok":true}}"#), |message| {
                messages.push(message)
            })
            .unwrap();
        assert_eq!(messages, [json!({"id": 1, "result": {"ok": true}})]);

        let mut reader = LspMessageReader::new();
        let mut messages = Vec::new();
        let mut chunk = frame(r#"{"id":1,"result":[1,2]}"#);
        chunk.extend_from_slice(&frame(r#"{"id":2,"result":null}"#));
        chunk.extend_from_slice(&frame("{}"));
        reader
            .push(chunk, |message| messages.push(message))
            .unwrap();
        assert_eq!(
            messages,
            [
                json!({"id": 1, "result": [1, 2]}),
                json!({"id": 2, "result": null}),
                json!({})
            ]
        );
    }

    #[test]
    fn reader_reassembles_split_headers_bodies_and_utf8() {
        let body = r#"{"text":"你好é🙂"}"#;
        let frame = frame(body);
        let expected = json!({"text": "你好é🙂"});

        let mut reader = LspMessageReader::new();
        let mut messages = Vec::new();
        for byte in &frame {
            reader
                .push([*byte], |message| messages.push(message))
                .unwrap();
        }
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0], expected);

        for cut in 0..=frame.len() {
            let mut reader = LspMessageReader::new();
            let mut messages = Vec::new();
            reader
                .push(&frame[..cut], |message| messages.push(message))
                .unwrap();
            reader
                .push(&frame[cut..], |message| messages.push(message))
                .unwrap();
            assert_eq!(messages.len(), 1, "cut={cut}");
            assert_eq!(messages[0], expected, "cut={cut}");
        }

        // 字符串 chunk 与 Buffer 等价。
        let mut reader = LspMessageReader::new();
        let mut messages = Vec::new();
        let text = String::from_utf8(frame).unwrap();
        reader.push(text, |message| messages.push(message)).unwrap();
        assert_eq!(messages, [expected]);
    }

    #[test]
    fn reader_handles_headers_and_protocol_errors() {
        let body = r#"{"ok":1}"#;
        let mut reader = LspMessageReader::new();
        let mut messages = Vec::new();
        let chunk = format!(
            "content-length : {}\r\nContent-Type: application/json\r\nX-Content-Length: 2\r\n\r\n{body}",
            body.len()
        );
        reader
            .push(chunk, |message| messages.push(message))
            .unwrap();
        assert_eq!(messages, [json!({"ok": 1})]);

        let missing = LspMessageReader::new()
            .push(b"X-Test: 1\r\n\r\n{}".as_slice(), |_| {})
            .unwrap_err();
        assert_eq!(missing, LspProtocolError::MissingContentLength);
        assert_eq!(missing.to_string(), "LSP message is missing Content-Length");

        for header in [
            "Content-Length: abc",
            "Content-Length: -1",
            "Content-Length: 1.5",
            "Content-Length: 12abc",
            "Content-Length: ",
            "Content-Length: 9007199254740992",
        ] {
            let error = LspMessageReader::new()
                .push(format!("{header}\r\n\r\n").as_bytes(), |_| {})
                .unwrap_err();
            assert_eq!(error, LspProtocolError::InvalidContentLength, "{header}");
            assert_eq!(error.to_string(), "Invalid LSP Content-Length");
        }

        let head = format!("Content-Length: {}\r\n\r\n", body.len());
        let exceeded = LspMessageReader::with_max_bytes(100)
            .push(
                format!("Content-Length: 101\r\n\r\n{body}").as_bytes(),
                |_| {},
            )
            .unwrap_err();
        assert_eq!(exceeded, LspProtocolError::InvalidContentLength);

        let total = head.len() + body.len();
        let mut exact = LspMessageReader::with_max_bytes(total);
        let mut received = Vec::new();
        exact
            .push(head.as_bytes(), |message| received.push(message))
            .unwrap();
        exact
            .push(body.as_bytes(), |message| received.push(message))
            .unwrap();
        assert_eq!(received, [json!({"ok": 1})]);
        let mut too_small = LspMessageReader::with_max_bytes(total - 1);
        too_small.push(head.as_bytes(), |_| {}).unwrap();
        let too_small = too_small.push(body.as_bytes(), |_| {}).unwrap_err();
        assert_eq!(too_small, LspProtocolError::BufferExceeded);
        assert_eq!(too_small.to_string(), "LSP message buffer exceeded limit");

        let mut reader = LspMessageReader::new();
        let mut messages = Vec::new();
        let mut chunk = frame(r#"{"id":1}"#);
        chunk.extend_from_slice(b"Content-Length: 3\r\n\r\nbad");
        let error = reader
            .push(chunk, |message| messages.push(message))
            .unwrap_err();
        assert!(matches!(error, LspProtocolError::InvalidJson(_)));
        assert!(!error.to_string().is_empty());
        assert_eq!(messages, [json!({"id": 1})]);

        // 坏 JSON 帧已从缓冲移除，后续合法帧仍可解析。
        let mut next = Vec::new();
        reader
            .push(frame(r#"{"id":2}"#), |message| next.push(message))
            .unwrap();
        assert_eq!(next, [json!({"id": 2})]);
    }

    #[test]
    fn parse_locations_supports_locations_links_and_single_payload() {
        assert!(parse_locations(&Value::Null).is_empty());
        assert!(parse_locations(&json!("bad")).is_empty());
        assert!(parse_locations(&json!([])).is_empty());

        let result = json!([
            {"uri": "file:///a.ts", "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 3}}},
            {"targetUri": "file:///b.ts", "targetRange": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}},
            {
                "targetUri": "file:///c.ts",
                "targetRange": {"start": {"line": 9, "character": 9}, "end": {"line": 9, "character": 10}},
                "targetSelectionRange": {"start": {"line": 2, "character": 3}, "end": {"line": 2, "character": 4}}
            },
            {"uri": "file:///bad-range.ts", "range": {"start": {"line": -1, "character": 0}, "end": {"line": 0, "character": 0}}},
            {"uri": "file:///float.ts", "range": {"start": {"line": 1.5, "character": 0}, "end": {"line": 2, "character": 0}}},
            {"uri": "file:///missing-range.ts"},
            {"targetUri": "file:///no-range.ts"},
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}},
            null,
            []
        ]);
        assert_eq!(
            parse_locations(&result),
            [
                location("file:///a.ts", 1, 2),
                location("file:///b.ts", 0, 0),
                location("file:///c.ts", 2, 3)
            ]
        );

        let single_location = json!({
            "uri": "file:///single.ts",
            "range": {"start": {"line": 3, "character": 4}, "end": {"line": 3, "character": 5}}
        });
        assert_eq!(
            parse_locations(&single_location),
            [location("file:///single.ts", 3, 4)]
        );
        let single_link = json!({
            "targetUri": "file:///single-link.ts",
            "targetSelectionRange": {"start": {"line": 5, "character": 6}, "end": {"line": 5, "character": 7}}
        });
        assert_eq!(
            parse_locations(&single_link),
            [location("file:///single-link.ts", 5, 6)]
        );
    }

    #[test]
    fn parse_diagnostics_handles_array_items_report_and_fields() {
        assert!(parse_diagnostics(&Value::Null).is_empty());
        assert!(parse_diagnostics(&json!({"items": "bad"})).is_empty());
        assert!(parse_diagnostics(&json!({})).is_empty());

        let entries = json!([
            {
                "range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}},
                "severity": 2,
                "code": "TS2322",
                "source": "ts",
                "message": "type mismatch"
            },
            {
                "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}},
                "severity": 5,
                "code": 7,
                "message": "numeric code"
            },
            {
                "range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 1}},
                "source": 123,
                "message": "bad source"
            },
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}},
            {"message": "missing range"},
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}},
            {"range": {"start": {"line": -1, "character": 0}, "end": {"line": 0, "character": 1}}, "message": "bad coord"}
        ]);
        let expected = vec![
            LspDiagnostic {
                range: range(0, 1),
                severity: Some(2.0),
                code: Some(LspDiagnosticCode::String("TS2322".to_owned())),
                source: Some("ts".to_owned()),
                message: "type mismatch".to_owned(),
            },
            LspDiagnostic {
                range: range(1, 0),
                severity: Some(5.0),
                code: Some(LspDiagnosticCode::Number(Number::from(7))),
                source: None,
                message: "numeric code".to_owned(),
            },
            LspDiagnostic {
                range: range(2, 0),
                severity: None,
                code: None,
                source: None,
                message: "bad source".to_owned(),
            },
        ];
        assert_eq!(parse_diagnostics(&entries), expected);
        assert_eq!(
            parse_diagnostics(&json!({"kind": "full", "items": entries})),
            expected
        );
    }

    #[test]
    fn parse_workspace_edit_collects_changes_and_document_changes() {
        let edit_range =
            json!({"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}});
        let result = json!({
            "changes": {
                "file:///b.ts": [
                    {"range": edit_range, "newText": "B"},
                    {"range": edit_range},
                    "bad"
                ],
                "file:///a.ts": [{"range": edit_range, "newText": "A"}],
                "file:///empty.ts": [{"range": edit_range, "newText": 1}],
                "file:///not-array.ts": {"range": edit_range, "newText": "X"}
            },
            "documentChanges": [
                "bad",
                {"edits": []},
                {"textDocument": {"uri": "file:///skip.ts"}, "edits": [{"range": edit_range}]},
                {
                    "textDocument": {"uri": "file:///doc.ts", "version": 3},
                    "edits": [{"range": edit_range, "newText": "doc"}]
                },
                {
                    "textDocument": {"uri": 1, "version": 3},
                    "edits": [{"range": edit_range, "newText": "no-uri"}]
                },
                {
                    "textDocument": {"uri": "file:///version.ts", "version": 3.5},
                    "edits": [{"range": edit_range, "newText": "float-version"}]
                },
                {
                    "textDocument": {"uri": "file:///create.ts"},
                    "kind": "create"
                }
            ]
        });
        let edit = parse_workspace_edit(&result);
        let changes = edit.changes.expect("changes");
        assert_eq!(
            changes.keys().collect::<Vec<_>>(),
            ["file:///a.ts", "file:///b.ts"]
        );
        assert_eq!(
            changes["file:///b.ts"],
            [LspTextEdit {
                range: range(0, 1),
                new_text: "B".to_owned()
            }]
        );
        assert_eq!(
            changes["file:///a.ts"],
            [LspTextEdit {
                range: range(0, 1),
                new_text: "A".to_owned()
            }]
        );

        let document_changes = edit.document_changes.expect("documentChanges");
        assert_eq!(document_changes.len(), 3);
        assert_eq!(
            document_changes[0],
            LspDocumentChange {
                text_document: Some(LspTextDocumentIdentifier {
                    uri: "file:///doc.ts".to_owned(),
                    version: Some(3),
                }),
                edits: vec![LspTextEdit {
                    range: range(0, 1),
                    new_text: "doc".to_owned()
                }],
            }
        );
        assert_eq!(
            document_changes[1],
            LspDocumentChange {
                text_document: None,
                edits: vec![LspTextEdit {
                    range: range(0, 1),
                    new_text: "no-uri".to_owned()
                }],
            }
        );
        assert_eq!(
            document_changes[2],
            LspDocumentChange {
                text_document: Some(LspTextDocumentIdentifier {
                    uri: "file:///version.ts".to_owned(),
                    version: None,
                }),
                edits: vec![LspTextEdit {
                    range: range(0, 1),
                    new_text: "float-version".to_owned()
                }],
            }
        );

        assert_eq!(
            parse_workspace_edit(&json!(null)),
            LspWorkspaceEdit::default()
        );
        assert_eq!(
            parse_workspace_edit(&json!([])),
            LspWorkspaceEdit::default()
        );
        assert_eq!(
            parse_workspace_edit(&json!({"changes": {}, "documentChanges": []})),
            LspWorkspaceEdit::default()
        );
    }

    #[test]
    fn initialize_result_and_error_display_and_default_limit() {
        let parsed: LspInitializeResult =
            serde_json::from_value(json!({"capabilities": {"diagnosticProvider": true}})).unwrap();
        assert_eq!(
            parsed
                .capabilities
                .as_ref()
                .unwrap()
                .get("diagnosticProvider"),
            Some(&json!(true))
        );
        let empty: LspInitializeResult = serde_json::from_value(json!({})).unwrap();
        assert!(empty.capabilities.is_none());
        assert_eq!(
            serde_json::to_value(LspInitializeResult::default()).unwrap(),
            json!({})
        );

        assert_eq!(
            LspProtocolError::BufferExceeded.to_string(),
            "LSP message buffer exceeded limit"
        );
        assert_eq!(
            LspProtocolError::MissingContentLength.to_string(),
            "LSP message is missing Content-Length"
        );
        assert_eq!(
            LspProtocolError::InvalidContentLength.to_string(),
            "Invalid LSP Content-Length"
        );
        assert_eq!(
            LspProtocolError::InvalidJson("bad json".to_owned()).to_string(),
            "bad json"
        );
        assert_eq!(DEFAULT_MAX_MESSAGE_BYTES, 16 * 1024 * 1024);
        assert_eq!(LspMessageReader::new().max_bytes(), 16 * 1024 * 1024);
        assert_eq!(LspMessageReader::default().max_bytes(), 16 * 1024 * 1024);
        assert_eq!(LspMessageReader::with_max_bytes(42).max_bytes(), 42);
        assert_eq!(
            format!("{:?}", LspProtocolError::InvalidContentLength),
            "InvalidContentLength"
        );
    }
}
