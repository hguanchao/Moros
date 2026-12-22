//! MCP 传输接缝（对应原 `mcp/transport.ts`）。
//!
//! 传输层只负责「报文从哪来、往哪去」：stdio 是进程管道，Streamable HTTP 是请求/响应。
//! 请求与回音的配对、超时、取消都归 `McpClient`，传输层不认方法名。

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::json_rpc::{JsonRpcMessage, McpError};

/// 传输层异步方法的 boxed future。
pub type TransportFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 传输层上报给客户端的事件。
#[derive(Debug, Clone)]
pub enum TransportEvent {
    /// 收到的一条已校验 JSON-RPC 报文。
    Message(JsonRpcMessage),
    /// 非致命的解析/管道/网络错误；连接不一定因此关闭。
    Error(String),
    /// 连接已关闭；只会触发一次。
    Closed,
}

/// MCP 传输接缝。
pub trait McpTransport: Send + Sync {
    /// 建立连接；起不来时返回错误。收到的报文与关闭事件通过 `events` 上报。
    fn start(
        &self,
        events: UnboundedSender<TransportEvent>,
    ) -> TransportFuture<'_, Result<(), McpError>>;

    /// initialize 协商完成后告知实际协议版本；HTTP 传输用它补后续请求头。
    fn set_protocol_version(&self, _version: &str) {}

    /// 发一条报文；连接已关闭时返回错误。
    fn send(
        &self,
        message: Value,
        signal: Option<CancellationToken>,
    ) -> TransportFuture<'_, Result<(), McpError>>;

    /// 关闭连接并释放子进程/网络资源；可重复调用。
    fn close(&self) -> TransportFuture<'_, ()>;
}
