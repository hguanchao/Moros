//! MCP 配置：`mcp_servers` 表解析、草稿校验与环境变量解析。

pub mod config;
pub mod types;

pub use config::{
    McpEnvironmentError, McpServerDraft, ParsedMcpServers, ResolvedMcpEnvironment,
    parse_mcp_servers, resolve_mcp_environment, validate_mcp_server_draft,
};
pub use types::{McpServerConfig, McpServerType};
