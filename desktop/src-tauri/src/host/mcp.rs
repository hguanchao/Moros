//! 设置页 MCP server 草稿 DTO、边界校验与表单详情映射。

use std::collections::BTreeMap;

use moros_core::mcp::{McpServerConfig, McpServerDraft, McpServerType};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::RpcError;

const MAX_NAME_UTF16_UNITS: usize = 64;
const MAX_COMMAND_UTF16_UNITS: usize = 4096;
const MAX_ARGS: usize = 64;
const MAX_ARG_UTF16_UNITS: usize = 4096;
const MAX_PAIRS: usize = 64;
const MAX_PAIR_KEY_UTF16_UNITS: usize = 256;
const MAX_PAIR_VALUE_UTF16_UNITS: usize = 8192;

/// 设置页提交的 MCP server 草稿；与 TS `McpServerDraftInput` 判别联合及 `.strict()` 对齐。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum McpServerDraftInput {
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env: Option<BTreeMap<String, String>>,
    },
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<BTreeMap<String, String>>,
    },
    Sse {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<BTreeMap<String, String>>,
    },
}

impl McpServerDraftInput {
    /// 转换为 Core 写盘草稿；`timeout` / `disabled` 等高级项不在此暴露。
    pub fn to_core_draft(&self) -> McpServerDraft {
        match self {
            Self::Stdio { command, args, env } => McpServerDraft {
                server_type: Some(McpServerType::Stdio),
                command: Some(command.clone()),
                args: args.clone(),
                env: env.clone(),
                ..Default::default()
            },
            Self::Http { url, headers } => McpServerDraft {
                server_type: Some(McpServerType::Http),
                url: Some(url.clone()),
                headers: headers.clone(),
                ..Default::default()
            },
            Self::Sse { url, headers } => McpServerDraft {
                server_type: Some(McpServerType::Sse),
                url: Some(url.clone()),
                headers: headers.clone(),
                ..Default::default()
            },
        }
    }
}

/// 保存成功后回填表单的 MCP server 详情；只含表单字段，不含 `timeout` / `disabled`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum McpServerDetail {
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Http {
        name: String,
        url: String,
        headers: BTreeMap<String, String>,
    },
    Sse {
        name: String,
        url: String,
        headers: BTreeMap<String, String>,
    },
}

impl McpServerDetail {
    pub fn from_config(config: McpServerConfig) -> Self {
        match config.server_type {
            McpServerType::Stdio => Self::Stdio {
                name: config.name,
                command: config.command.unwrap_or_default(),
                args: config.args,
                env: config.env,
            },
            McpServerType::Http => Self::Http {
                name: config.name,
                url: config.url.unwrap_or_default(),
                headers: config.headers,
            },
            McpServerType::Sse => Self::Sse {
                name: config.name,
                url: config.url.unwrap_or_default(),
                headers: config.headers,
            },
        }
    }
}

/// 校验 MCP server 名称：1–64 个 UTF-16 单元，仅允许字母、数字、`-` 与 `_`。
pub fn validate_server_name(name: &str) -> Result<(), RpcError> {
    validate_utf16_len(name, 1, MAX_NAME_UTF16_UNITS, "MCP server name")?;
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(RpcError::invalid_request(
            "MCP server name may only contain letters, digits, - and _",
        ));
    }
    Ok(())
}

/// 校验设置页草稿的边界与 URL 协议；语义解析与写盘仍由 Core 兜底。
pub fn validate_draft_input(draft: &McpServerDraftInput) -> Result<(), RpcError> {
    match draft {
        McpServerDraftInput::Stdio { command, args, env } => {
            validate_utf16_len(command, 1, MAX_COMMAND_UTF16_UNITS, "MCP stdio command")?;
            if let Some(args) = args {
                if args.len() > MAX_ARGS {
                    return Err(RpcError::invalid_request(format!(
                        "too many MCP stdio arguments (max {MAX_ARGS})"
                    )));
                }
                for arg in args {
                    validate_utf16_len(arg, 0, MAX_ARG_UTF16_UNITS, "MCP stdio argument")?;
                }
            }
            if let Some(env) = env {
                validate_pairs(env, "env")?;
            }
        }
        McpServerDraftInput::Http { url, headers } | McpServerDraftInput::Sse { url, headers } => {
            let parsed =
                Url::parse(url).map_err(|_| RpcError::invalid_request("invalid MCP server URL"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(RpcError::invalid_request(
                    "MCP server URL must use http or https",
                ));
            }
            if let Some(headers) = headers {
                validate_pairs(headers, "headers")?;
            }
        }
    }
    Ok(())
}

fn validate_utf16_len(value: &str, min: usize, max: usize, label: &str) -> Result<(), RpcError> {
    let length = value.encode_utf16().count();
    if length < min || length > max {
        return Err(RpcError::invalid_request(format!(
            "{label} must be {min}-{max} characters"
        )));
    }
    Ok(())
}

fn validate_pairs(pairs: &BTreeMap<String, String>, field: &str) -> Result<(), RpcError> {
    if pairs.len() > MAX_PAIRS {
        return Err(RpcError::invalid_request(format!(
            "too many MCP {field} pairs (max {MAX_PAIRS})"
        )));
    }
    for (key, value) in pairs {
        validate_utf16_len(
            key,
            1,
            MAX_PAIR_KEY_UTF16_UNITS,
            &format!("MCP {field} key"),
        )?;
        if value.encode_utf16().count() > MAX_PAIR_VALUE_UTF16_UNITS {
            return Err(RpcError::invalid_request(format!(
                "MCP {field} value must be at most {MAX_PAIR_VALUE_UTF16_UNITS} characters"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_input_deserializes_strict_discriminated_forms() {
        let stdio: McpServerDraftInput = serde_json::from_value(serde_json::json!({
            "type": "stdio",
            "command": "node",
            "args": ["server.mjs"],
            "env": { "TOKEN": "secret" }
        }))
        .unwrap();
        assert_eq!(
            stdio,
            McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: Some(vec!["server.mjs".to_owned()]),
                env: Some(BTreeMap::from([("TOKEN".to_owned(), "secret".to_owned())])),
            }
        );
        let core = stdio.to_core_draft();
        assert_eq!(core.server_type, Some(McpServerType::Stdio));
        assert_eq!(core.command.as_deref(), Some("node"));
        assert_eq!(core.args, Some(vec!["server.mjs".to_owned()]));
        assert_eq!(core.timeout, None);
        assert_eq!(core.disabled, None);

        let http: McpServerDraftInput = serde_json::from_value(serde_json::json!({
            "type": "http",
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer token" }
        }))
        .unwrap();
        let core = http.to_core_draft();
        assert_eq!(core.server_type, Some(McpServerType::Http));
        assert_eq!(core.url.as_deref(), Some("https://example.com/mcp"));
        assert!(core.command.is_none());

        let sse: McpServerDraftInput = serde_json::from_value(serde_json::json!({
            "type": "sse",
            "url": "http://127.0.0.1:3000/sse"
        }))
        .unwrap();
        assert_eq!(sse.to_core_draft().server_type, Some(McpServerType::Sse));

        for invalid in [
            serde_json::json!({ "type": "stdio", "command": "node", "disabled": true }),
            serde_json::json!({ "type": "stdio", "command": "node", "url": "https://example.com" }),
            serde_json::json!({ "type": "http", "url": "https://example.com", "args": [] }),
            serde_json::json!({ "type": "ws", "url": "https://example.com" }),
        ] {
            assert!(serde_json::from_value::<McpServerDraftInput>(invalid).is_err());
        }
    }

    #[test]
    fn server_name_validation_matches_electron_bounds() {
        assert!(validate_server_name("docs").is_ok());
        assert!(validate_server_name("my_server-1").is_ok());

        for invalid in ["", "bad name", "服务器", "a/b", &"a".repeat(65)] {
            let error = validate_server_name(invalid).unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
        }
    }

    #[test]
    fn draft_input_validation_enforces_bounds_and_http_urls() {
        assert!(
            validate_draft_input(&McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: Some(vec!["a".repeat(MAX_ARG_UTF16_UNITS)]),
                env: Some(BTreeMap::from([(
                    "K".repeat(MAX_PAIR_KEY_UTF16_UNITS),
                    "V".repeat(MAX_PAIR_VALUE_UTF16_UNITS),
                )])),
            })
            .is_ok()
        );
        assert!(
            validate_draft_input(&McpServerDraftInput::Http {
                url: "https://example.com/mcp".to_owned(),
                headers: Some(BTreeMap::from([("X-Test".to_owned(), "1".to_owned())])),
            })
            .is_ok()
        );
        assert!(
            validate_draft_input(&McpServerDraftInput::Sse {
                url: "http://127.0.0.1:3000/sse".to_owned(),
                headers: None,
            })
            .is_ok()
        );

        let invalid_drafts = [
            McpServerDraftInput::Stdio {
                command: String::new(),
                args: None,
                env: None,
            },
            McpServerDraftInput::Stdio {
                command: "c".repeat(MAX_COMMAND_UTF16_UNITS + 1),
                args: None,
                env: None,
            },
            McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: Some(vec!["a".to_owned(); MAX_ARGS + 1]),
                env: None,
            },
            McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: Some(vec!["a".repeat(MAX_ARG_UTF16_UNITS + 1)]),
                env: None,
            },
            McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: None,
                env: Some(BTreeMap::from_iter(
                    (0..=MAX_PAIRS).map(|index| (format!("K{index}"), "V".to_owned())),
                )),
            },
            McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: None,
                env: Some(BTreeMap::from([(String::new(), "V".to_owned())])),
            },
            McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: None,
                env: Some(BTreeMap::from([(
                    "K".repeat(MAX_PAIR_KEY_UTF16_UNITS + 1),
                    "V".to_owned(),
                )])),
            },
            McpServerDraftInput::Http {
                url: "https://example.com/mcp".to_owned(),
                headers: Some(BTreeMap::from([(
                    "X-Test".to_owned(),
                    "V".repeat(MAX_PAIR_VALUE_UTF16_UNITS + 1),
                )])),
            },
            McpServerDraftInput::Http {
                url: "not a url".to_owned(),
                headers: None,
            },
            McpServerDraftInput::Http {
                url: "ftp://example.com/mcp".to_owned(),
                headers: None,
            },
            McpServerDraftInput::Sse {
                url: String::new(),
                headers: None,
            },
        ];
        for draft in invalid_drafts {
            let error = validate_draft_input(&draft).unwrap_err();
            assert_eq!(error.code.as_deref(), Some("invalid-request"));
            assert!(!error.message.is_empty());
        }
    }

    #[test]
    fn detail_mapping_returns_only_form_fields() {
        let stdio = McpServerConfig {
            name: "docs".to_owned(),
            server_type: McpServerType::Stdio,
            command: Some("node".to_owned()),
            args: vec!["server.mjs".to_owned()],
            url: None,
            headers: BTreeMap::new(),
            env: BTreeMap::from([("TOKEN".to_owned(), "secret".to_owned())]),
            timeout_seconds: Some(30),
            disabled: true,
        };
        let value = serde_json::to_value(McpServerDetail::from_config(stdio)).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "stdio",
                "name": "docs",
                "command": "node",
                "args": ["server.mjs"],
                "env": { "TOKEN": "secret" }
            })
        );

        let http = McpServerConfig {
            name: "web".to_owned(),
            server_type: McpServerType::Http,
            command: None,
            args: Vec::new(),
            url: Some("https://example.com/mcp".to_owned()),
            headers: BTreeMap::from([("Authorization".to_owned(), "Bearer token".to_owned())]),
            env: BTreeMap::new(),
            timeout_seconds: Some(10),
            disabled: false,
        };
        let value = serde_json::to_value(McpServerDetail::from_config(http)).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "http",
                "name": "web",
                "url": "https://example.com/mcp",
                "headers": { "Authorization": "Bearer token" }
            })
        );
    }
}
