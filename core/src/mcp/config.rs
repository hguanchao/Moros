//! MCP server 配置解析（对应原 `mcp/config.ts`）。
//!
//! `parse_mcp_servers` 逐条容错解析 `[mcp_servers]` 表；`resolve_mcp_environment`
//! 解析 env/headers 中的 `${ENV}` 与整串 `!command`；`validate_mcp_server_draft`
//! 复用同一套规则校验设置页草稿。

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

use super::types::{McpServerConfig, McpServerType};
use crate::config::{ConfigSkip, SecretError, SecretResolverOptions, resolve_secret};

const ENTRY_FIELDS: &[&str] = &[
    "type", "command", "args", "url", "headers", "env", "timeout", "disabled",
];

/// 设置页写回 `config.toml` 的 MCP server 草稿（字段名与 TOML 一致）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerDraft {
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub server_type: Option<McpServerType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

/// `parse_mcp_servers` 的结果：通过校验的 server 与被跳过条目的诊断。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMcpServers {
    pub servers: Vec<McpServerConfig>,
    pub skipped: Vec<ConfigSkip>,
}

/// 解析完成的 env / headers。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedMcpEnvironment {
    pub env: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
}

/// 解析 env / headers 值的失败类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpEnvironmentError {
    /// 整串 `!command` / `${ENV}` 由 `resolve_secret` 报出的错误。
    Secret(SecretError),
    /// 值内嵌 `${ENV}` 时变量未定义。
    MissingEnv(String),
}

impl fmt::Display for McpEnvironmentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Secret(error) => error.fmt(formatter),
            Self::MissingEnv(name) => write!(formatter, "Environment variable {name} is not set"),
        }
    }
}

impl Error for McpEnvironmentError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Secret(error) => Some(error),
            Self::MissingEnv(_) => None,
        }
    }
}

fn is_valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn push_skip(skipped: &mut Vec<ConfigSkip>, name: &str, reason: impl Into<String>) {
    skipped.push(ConfigSkip {
        path: format!("mcp_servers.{name}"),
        reason: reason.into(),
    });
}

struct ParsedEntry {
    server_type: Option<McpServerType>,
    command: Option<String>,
    args: Option<Vec<String>>,
    url: Option<String>,
    headers: Option<BTreeMap<String, String>>,
    env: Option<BTreeMap<String, String>>,
    timeout: Option<u64>,
    disabled: Option<bool>,
}

fn parse_server_type(value: &Value) -> Result<McpServerType, String> {
    match value.as_str() {
        Some("stdio") => Ok(McpServerType::Stdio),
        Some("http") => Ok(McpServerType::Http),
        Some("sse") => Ok(McpServerType::Sse),
        _ => Err("type must be stdio, http, or sse at type".to_string()),
    }
}

fn parse_http_url(value: &str) -> Result<(), String> {
    let url = Url::parse(value).map_err(|_| "invalid URL at url".to_string())?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(())
    } else {
        Err("url must use http or https at url".to_string())
    }
}

fn parse_string_map(value: &Value, field: &str) -> Result<BTreeMap<String, String>, String> {
    let Some(object) = value.as_object() else {
        return Err(format!("{field} must be a record of strings at {field}"));
    };
    let mut result = BTreeMap::new();
    for (key, child) in object {
        let Some(text) = child.as_str() else {
            return Err(format!("expected string at {field}.{key}"));
        };
        result.insert(key.clone(), text.to_string());
    }
    Ok(result)
}

fn parse_entry(value: &Value) -> Result<ParsedEntry, String> {
    let Some(object) = value.as_object() else {
        return Err("expected an object".to_string());
    };
    let server_type = match object.get("type") {
        Some(value) => Some(parse_server_type(value)?),
        None => None,
    };
    let command = match object.get("command") {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(_) => return Err("command must be a non-empty string at command".to_string()),
        None => None,
    };
    let args = match object.get("args") {
        Some(Value::Array(items)) => {
            let mut args = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Some(text) = item.as_str() else {
                    return Err(format!("expected string at args.{index}"));
                };
                args.push(text.to_string());
            }
            Some(args)
        }
        Some(_) => return Err("args must be an array of strings at args".to_string()),
        None => None,
    };
    let url = match object.get("url") {
        Some(Value::String(text)) => {
            parse_http_url(text)?;
            Some(text.clone())
        }
        Some(_) => return Err("url must be a string at url".to_string()),
        None => None,
    };
    let headers = match object.get("headers") {
        Some(value) => Some(parse_string_map(value, "headers")?),
        None => None,
    };
    let env = match object.get("env") {
        Some(value) => Some(parse_string_map(value, "env")?),
        None => None,
    };
    let timeout = match object.get("timeout") {
        Some(value) => match value.as_u64() {
            Some(timeout) if timeout > 0 => Some(timeout),
            _ => return Err("timeout must be a positive integer at timeout".to_string()),
        },
        None => None,
    };
    let disabled = match object.get("disabled") {
        Some(Value::Bool(disabled)) => Some(*disabled),
        Some(_) => return Err("disabled must be a boolean at disabled".to_string()),
        None => None,
    };
    if let Some(key) = object
        .keys()
        .find(|key| !ENTRY_FIELDS.contains(&key.as_str()))
    {
        return Err(format!("Unrecognized key: \"{key}\""));
    }
    Ok(ParsedEntry {
        server_type,
        command,
        args,
        url,
        headers,
        env,
        timeout,
        disabled,
    })
}

/// 解析 `[mcp_servers]` 表，逐条容错。
///
/// `raw` 为 `None` 表示没有配置；传入 `Some(&Value::Null)` 或非对象值会返回一条
/// `expected a table of server entries` 诊断，与 TS 的 `undefined` / `null` 区分一致。
pub fn parse_mcp_servers(raw: Option<&Value>) -> ParsedMcpServers {
    let Some(raw) = raw else {
        return ParsedMcpServers {
            servers: Vec::new(),
            skipped: Vec::new(),
        };
    };
    let Some(entries) = raw.as_object() else {
        return ParsedMcpServers {
            servers: Vec::new(),
            skipped: vec![ConfigSkip {
                path: "mcp_servers".to_string(),
                reason: "expected a table of server entries".to_string(),
            }],
        };
    };

    let mut servers = Vec::new();
    let mut skipped = Vec::new();
    for (name, value) in entries {
        if !is_valid_server_name(name) {
            push_skip(
                &mut skipped,
                name,
                "server names may only contain letters, digits, - and _",
            );
            continue;
        }
        let entry = match parse_entry(value) {
            Ok(entry) => entry,
            Err(reason) => {
                push_skip(&mut skipped, name, reason);
                continue;
            }
        };
        if entry.command.is_some() && entry.url.is_some() {
            push_skip(&mut skipped, name, "cannot set both command and url");
            continue;
        }
        if entry.command.is_none() && entry.url.is_none() {
            push_skip(&mut skipped, name, "needs either command or url");
            continue;
        }
        let server_type = entry.server_type.unwrap_or(if entry.command.is_none() {
            McpServerType::Http
        } else {
            McpServerType::Stdio
        });
        let config = McpServerConfig {
            name: name.clone(),
            server_type,
            command: entry.command,
            args: entry.args.unwrap_or_default(),
            url: entry.url,
            headers: entry.headers.unwrap_or_default(),
            env: entry.env.unwrap_or_default(),
            timeout_seconds: entry.timeout,
            disabled: entry.disabled.unwrap_or(false),
        };
        if config.server_type == McpServerType::Stdio && config.command.is_none() {
            push_skip(&mut skipped, name, "a stdio server must set command");
            continue;
        }
        if config.server_type != McpServerType::Stdio && config.url.is_none() {
            push_skip(
                &mut skipped,
                name,
                format!("a {} server must set url", config.server_type),
            );
            continue;
        }
        servers.push(config);
    }
    ParsedMcpServers { servers, skipped }
}

/// 校验并规范化一个 server 草稿；非法时返回可直接展示给使用者的错误文案。
pub fn validate_mcp_server_draft(
    name: &str,
    draft: &McpServerDraft,
) -> Result<McpServerConfig, String> {
    if !is_valid_server_name(name) {
        return Err("server 名称只能包含字母、数字、- 和 _".to_string());
    }
    let value = serde_json::to_value(draft).map_err(|error| error.to_string())?;
    let mut entries = Map::new();
    entries.insert(name.to_string(), value);
    let parsed = parse_mcp_servers(Some(&Value::Object(entries)));
    if parsed.skipped.is_empty() && parsed.servers.len() == 1 {
        let mut servers = parsed.servers;
        if let Some(server) = servers.pop() {
            return Ok(server);
        }
    }
    Err(parsed
        .skipped
        .first()
        .map(|skip| skip.reason.clone())
        .unwrap_or_else(|| "server 配置无效".to_string()))
}

/// 解析一个 server 的 env / headers 里的 `${ENV}` 与整串 `!command`。
pub async fn resolve_mcp_environment(
    config: &McpServerConfig,
    options: &SecretResolverOptions<'_>,
) -> Result<ResolvedMcpEnvironment, McpEnvironmentError> {
    let mut env = BTreeMap::new();
    for (key, value) in &config.env {
        env.insert(key.clone(), resolve_config_value(value, options).await?);
    }
    let mut headers = BTreeMap::new();
    for (key, value) in &config.headers {
        headers.insert(key.clone(), resolve_config_value(value, options).await?);
    }
    Ok(ResolvedMcpEnvironment { env, headers })
}

async fn resolve_config_value(
    value: &str,
    options: &SecretResolverOptions<'_>,
) -> Result<String, McpEnvironmentError> {
    if value.starts_with('!') {
        return resolve_secret(value, options)
            .await
            .map_err(McpEnvironmentError::Secret);
    }
    replace_embedded_env(value, options)
}

/// 单次扫描替换所有合法的 `${NAME}`；不匹配的片段原样保留，与 JS 正则 `replace` 一致。
fn replace_embedded_env(
    value: &str,
    options: &SecretResolverOptions<'_>,
) -> Result<String, McpEnvironmentError> {
    let bytes = value.as_bytes();
    let mut result = String::with_capacity(value.len());
    let mut cursor = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'$' && bytes.get(index + 1) == Some(&b'{') {
            let name_start = index + 2;
            if let Some(name_end) = env_placeholder_end(bytes, name_start) {
                result.push_str(&value[cursor..index]);
                let name = &value[name_start..name_end];
                result.push_str(&lookup_env(name, options)?);
                index = name_end + 1;
                cursor = index;
                continue;
            }
        }
        index += 1;
    }
    if cursor == 0 {
        return Ok(value.to_string());
    }
    result.push_str(&value[cursor..]);
    Ok(result)
}

/// 从 `start` 开始匹配 `[A-Za-z_][A-Za-z0-9_]*`，成功时返回 `}` 的字节下标。
fn env_placeholder_end(bytes: &[u8], start: usize) -> Option<usize> {
    let first = *bytes.get(start)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut index = start + 1;
    while let Some(&byte) = bytes.get(index) {
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            index += 1;
        } else if byte == b'}' {
            return Some(index);
        } else {
            return None;
        }
    }
    None
}

fn lookup_env(
    name: &str,
    options: &SecretResolverOptions<'_>,
) -> Result<String, McpEnvironmentError> {
    let resolved = match options.env {
        Some(env) => env.get(name).cloned(),
        None => std::env::var(name).ok(),
    };
    resolved.ok_or_else(|| McpEnvironmentError::MissingEnv(name.to_string()))
}
