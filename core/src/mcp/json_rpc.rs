//! JSON-RPC 2.0 消息校验与错误类型（对应原 `mcp/json-rpc.ts`）。
//!
//! stdio 与 Streamable HTTP 在报文层没有区别；这里只做结构收窄与错误定义，不关心
//! 报文从哪里来。协议校验宁可严格：结构不对的报文如果被放行，后面会在更难定位的
//! 字段上出错。

use std::fmt;

use serde_json::{Map, Value, json};

/// JSON-RPC 标准错误码。
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// MCP 客户端与传输层共用的错误类型。
#[derive(Debug, Clone, PartialEq)]
pub enum McpError {
    /// server 返回的 JSON-RPC 错误；`message`/`code` 直接来自对端。
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    /// 连接已关闭：进程退出、HTTP 流结束或用户主动关闭。
    ConnectionClosed(String),
    /// 请求超过时限。
    Timeout { timeout_ms: u64 },
    /// 请求被调用方取消。
    Aborted(String),
    /// HTTP 非成功状态；`body` 是截断后的响应片段。
    Http {
        status: u16,
        message: String,
        body: String,
    },
    /// 对端报文不符合协议结构。
    Protocol(String),
    /// 传输层启动、读写或请求失败。
    Transport(String),
}

impl McpError {
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::Protocol(message.into())
    }

    pub fn connection_closed() -> Self {
        Self::ConnectionClosed("MCP connection closed".to_string())
    }

    pub fn aborted() -> Self {
        Self::Aborted("MCP request aborted".to_string())
    }

    /// 是否为 JSON-RPC `methodNotFound` 错误（调用方据此降级）。
    pub fn is_method_not_found(&self) -> bool {
        matches!(self, Self::Rpc { code, .. } if *code == METHOD_NOT_FOUND)
    }
}

impl fmt::Display for McpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rpc { message, .. } => formatter.write_str(message),
            Self::ConnectionClosed(message) => formatter.write_str(message),
            Self::Timeout { timeout_ms } => {
                write!(formatter, "MCP request timed out after {timeout_ms}ms")
            }
            Self::Aborted(message) => formatter.write_str(message),
            Self::Http { message, body, .. } if !body.is_empty() => {
                write!(formatter, "{message}: {body}")
            }
            Self::Http { message, .. } | Self::Protocol(message) | Self::Transport(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for McpError {}

/// 一条解析并校验后的 JSON-RPC 报文。
#[derive(Debug, Clone, PartialEq)]
pub enum JsonRpcMessage {
    /// 带 `id` 的请求（客户端请求或服务端反向请求）。
    Request {
        id: Value,
        method: String,
        params: Option<Value>,
    },
    /// 不带 `id` 的通知。
    Notification {
        method: String,
        params: Option<Value>,
    },
    /// 对某个请求的响应；成功结果是 `Ok(result)`，失败是 `Err(error)`。
    Response {
        id: Value,
        outcome: Result<Value, JsonRpcError>,
    },
}

impl JsonRpcMessage {
    /// 发往 server 的请求对象。
    pub fn request(id: u64, method: &str, params: Option<Value>) -> Value {
        let mut message = Map::new();
        message.insert("jsonrpc".to_string(), Value::String("2.0".to_string()));
        message.insert("id".to_string(), Value::from(id));
        message.insert("method".to_string(), Value::String(method.to_string()));
        if let Some(params) = params {
            message.insert("params".to_string(), params);
        }
        Value::Object(message)
    }

    /// 发往 server 的通知对象。
    pub fn notification(method: &str, params: Option<Value>) -> Value {
        let mut message = Map::new();
        message.insert("jsonrpc".to_string(), Value::String("2.0".to_string()));
        message.insert("method".to_string(), Value::String(method.to_string()));
        if let Some(params) = params {
            message.insert("params".to_string(), params);
        }
        Value::Object(message)
    }

    /// 对服务端请求的成功响应对象（`id` 原样回显）。
    pub fn success_response(id: Value, result: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    }

    /// 对服务端请求的错误响应对象（`id` 原样回显）。
    pub fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message.into() },
        })
    }
}

/// server 返回的 JSON-RPC 错误对象。
#[derive(Debug, Clone, PartialEq)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

/// JSON-RPC id：字符串或有限数值。
pub fn is_json_rpc_id(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Number(_))
}

/// 校验并收窄一条从传输层读到的报文。
pub fn parse_json_rpc_message(value: Value) -> Result<JsonRpcMessage, McpError> {
    let Value::Object(mut object) = value else {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    }
    if let Some(method_value) = object.get("method") {
        let Some(method) = method_value.as_str() else {
            return Err(McpError::invalid_request("Invalid JSON-RPC message"));
        };
        let method = method.to_string();
        let params = object.get("params").cloned();
        if let Some(id) = object.get("id") {
            if !is_json_rpc_id(id) {
                return Err(McpError::invalid_request("Invalid JSON-RPC message"));
            }
            return Ok(JsonRpcMessage::Request {
                id: id.clone(),
                method,
                params,
            });
        }
        return Ok(JsonRpcMessage::Notification { method, params });
    }
    let Some(id) = object.get("id").cloned() else {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    };
    if !is_json_rpc_id(&id) {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    }
    let has_result = object.contains_key("result");
    let has_error = object.contains_key("error");
    if has_result && !has_error {
        let result = object.remove("result").unwrap_or(Value::Null);
        return Ok(JsonRpcMessage::Response {
            id,
            outcome: Ok(result),
        });
    }
    if has_result || !has_error {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    }
    let Some(Value::Object(error_object)) = object.remove("error") else {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    };
    let Some(code) = error_object.get("code").and_then(Value::as_i64) else {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    };
    let Some(message) = error_object.get("message").and_then(Value::as_str) else {
        return Err(McpError::invalid_request("Invalid JSON-RPC message"));
    };
    let error = JsonRpcError {
        code,
        message: message.to_string(),
        data: error_object.get("data").cloned(),
    };
    Ok(JsonRpcMessage::Response {
        id,
        outcome: Err(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_requests_notifications_and_responses() {
        let request = parse_json_rpc_message(json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {}
        }))
        .expect("request");
        assert_eq!(
            request,
            JsonRpcMessage::Request {
                id: json!(7),
                method: "tools/list".to_string(),
                params: Some(json!({})),
            }
        );
        let notification = parse_json_rpc_message(json!({
            "jsonrpc": "2.0", "method": "notifications/initialized"
        }))
        .expect("notification");
        assert_eq!(
            notification,
            JsonRpcMessage::Notification {
                method: "notifications/initialized".to_string(),
                params: None,
            }
        );
        let response = parse_json_rpc_message(json!({
            "jsonrpc": "2.0", "id": "a", "result": {"ok": true}
        }))
        .expect("response");
        assert_eq!(
            response,
            JsonRpcMessage::Response {
                id: json!("a"),
                outcome: Ok(json!({"ok": true})),
            }
        );
        let error = parse_json_rpc_message(json!({
            "jsonrpc": "2.0", "id": 1, "error": {"code": -32601, "message": "missing", "data": 1}
        }))
        .expect("error response");
        let JsonRpcMessage::Response {
            outcome: Err(error),
            ..
        } = error
        else {
            panic!("expected error response");
        };
        assert_eq!(error.code, -32601);
        assert_eq!(error.message, "missing");
        assert_eq!(error.data, Some(json!(1)));
    }

    #[test]
    fn rejects_malformed_messages() {
        for value in [
            json!(null),
            json!({"jsonrpc": "1.0", "id": 1, "method": "x"}),
            json!({"jsonrpc": "2.0", "id": true, "method": "x"}),
            json!({"jsonrpc": "2.0", "id": 1, "result": 1, "error": {"code": 1, "message": "x"}}),
            json!({"jsonrpc": "2.0", "id": 1, "error": {"code": "1", "message": "x"}}),
            json!({"jsonrpc": "2.0", "id": 1}),
        ] {
            assert!(parse_json_rpc_message(value).is_err());
        }
    }
}
