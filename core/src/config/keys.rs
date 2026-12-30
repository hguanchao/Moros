//! 配置键归一化（对应原 `config/keys.ts`）。
//!
//! 递归把 snake_case 别名归一成 camelCase；同一层同时出现两种拼写视为配置错误。
//! `mcpServers` 的值不递归归一化：server 名与条目字段由 MCP 解析器单独校验，避免把用户
//! 起的名字误当配置键。

use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use serde_json::{Map, Value};

/// 同一位置同时出现两种拼写（如 `reasoning_effort` 与 `reasoningEffort`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigKeyConflict {
    /// 冲突位置（canonical key 路径，如 `limits.maxTurns` 或 `items[0].maxTurns`）。
    pub path: String,
    /// 先出现的原始键名。
    pub previous: String,
    /// 后出现的原始键名。
    pub current: String,
}

impl fmt::Display for ConfigKeyConflict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Conflicting config keys at {}: {} and {}",
            self.path, self.previous, self.current
        )
    }
}

impl Error for ConfigKeyConflict {}

fn canonical_key(key: &str) -> &str {
    match key {
        "reasoning_effort" => "reasoningEffort",
        "client_identity" => "clientIdentity",
        "shell_path" => "shellPath",
        "proxy_mode" => "proxyMode",
        "http_proxy" => "httpProxy",
        "max_turns" => "maxTurns",
        "spill_threshold" => "spillThreshold",
        "stream_idle_timeout_sec" => "streamIdleTimeoutSec",
        "review_timeout_sec" => "reviewTimeoutSec",
        "max_parallel_tool_calls" => "maxParallelToolCalls",
        "max_retries" => "maxRetries",
        "max_delay_ms" => "maxDelayMs",
        "memory_enabled" => "memoryEnabled",
        "memory_mode" => "memoryMode",
        "window_messages" => "windowMessages",
        "max_inject_chars" => "maxInjectChars",
        "request_timeout_ms" => "requestTimeoutMs",
        "max_results" => "maxResults",
        "compact_at" => "compactAt",
        "keep_recent" => "keepRecent",
        "summary_timeout_sec" => "summaryTimeoutSec",
        "compact_model" => "compactModel",
        "review_model" => "reviewModel",
        "font_size" => "fontSize",
        "work_step_detail" => "workStepDetail",
        "collapse_timing" => "collapseTiming",
        "collapsed_replies" => "collapsedReplies",
        "code_workspace" => "codeWorkspace",
        "code_theme_light" => "codeThemeLight",
        "code_theme_dark" => "codeThemeDark",
        "code_line_numbers" => "codeLineNumbers",
        "code_wrap" => "codeWrap",
        "code_font_size" => "codeFontSize",
        "mcp_servers" => "mcpServers",
        other => other,
    }
}

/// 递归归一化配置键；数组逐元素递归，非对象/数组原样返回。
pub fn normalize_config_keys(value: Value) -> Result<Value, ConfigKeyConflict> {
    normalize_value(value, "")
}

fn normalize_value(value: Value, path: &str) -> Result<Value, ConfigKeyConflict> {
    match value {
        Value::Array(items) => {
            let mut normalized = Vec::with_capacity(items.len());
            for (index, item) in items.into_iter().enumerate() {
                let item_path = format!("{path}[{index}]");
                normalized.push(normalize_value(item, &item_path)?);
            }
            Ok(Value::Array(normalized))
        }
        Value::Object(object) => {
            let mut result = Map::new();
            let mut original_by_canonical: HashMap<String, String> = HashMap::new();
            for (key, child) in object {
                let canonical = canonical_key(&key);
                if let Some(previous) = original_by_canonical.get(canonical) {
                    let location = if path.is_empty() {
                        canonical.to_string()
                    } else {
                        format!("{path}.{canonical}")
                    };
                    return Err(ConfigKeyConflict {
                        path: location,
                        previous: previous.clone(),
                        current: key,
                    });
                }
                original_by_canonical.insert(canonical.to_string(), key.clone());
                // MCP server 名与条目字段由 MCP 解析器单独校验，不递归改写。
                if canonical == "mcpServers" {
                    result.insert(canonical.to_string(), child);
                    continue;
                }
                let next_path = if path.is_empty() {
                    canonical.to_string()
                } else {
                    format!("{path}.{canonical}")
                };
                result.insert(canonical.to_string(), normalize_value(child, &next_path)?);
            }
            Ok(Value::Object(result))
        }
        other => Ok(other),
    }
}
