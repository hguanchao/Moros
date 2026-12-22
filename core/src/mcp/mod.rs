//! MCP：配置解析、JSON-RPC 客户端、stdio/Streamable HTTP 传输与项目管理器。

pub mod client;
pub mod config;
pub mod http;
pub mod json_rpc;
pub mod manager;
pub mod stdio;
pub mod transport;
pub mod types;

pub use client::{McpClient, McpClientOptions, McpRequestOptions};
pub use config::{
    McpEnvironmentError, McpServerDraft, ParsedMcpServers, ResolvedMcpEnvironment,
    parse_mcp_servers, resolve_mcp_environment, validate_mcp_server_draft,
};
pub use json_rpc::{JsonRpcMessage, McpError};
pub use manager::{McpManager, McpManagerOptions, STARTUP_SETTLE_MS};
pub use types::{
    McpCallResult, McpConnectionStatus, McpRoot, McpServerConfig, McpServerType, McpStatus,
    McpToolInfo,
};
