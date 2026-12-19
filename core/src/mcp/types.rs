//! MCP 配置与运行类型（对应原 `mcp/types.ts`）。
//!
//! 当前只落配置解析需要的 `McpServerType` / `McpServerConfig`；状态、工具信息与
//! 控制接口随阶段 2 的 MCP 传输与管理器一起迁移。

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// MCP 传输类型；`sse` 只保留在配置层，连接阶段再明确报不支持。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpServerType {
    Stdio,
    Http,
    Sse,
}

impl fmt::Display for McpServerType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        })
    }
}

/// 一个规范化后的 MCP server 配置；字段与 TS `McpServerConfig` 的 JSON 形状一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    pub name: String,
    #[serde(rename = "type")]
    pub server_type: McpServerType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
    #[serde(default)]
    pub disabled: bool,
}
