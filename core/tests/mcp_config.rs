//! `mcp::config` 的公开行为测试（对应原 `mcp/config.test.ts` 的配置解析/环境变量/草稿校验用例）。

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use moros_core::config::{ConfigSkip, SecretResolverOptions};
use moros_core::mcp::{
    McpServerConfig, McpServerDraft, McpServerType, ParsedMcpServers, parse_mcp_servers,
    resolve_mcp_environment, validate_mcp_server_draft,
};

fn parse(value: Value) -> ParsedMcpServers {
    parse_mcp_servers(Some(&value))
}

fn reason_for<'a>(parsed: &'a ParsedMcpServers, path: &str) -> &'a str {
    parsed
        .skipped
        .iter()
        .find(|skip| skip.path == path)
        .map(|skip| skip.reason.as_str())
        .unwrap_or_else(|| panic!("missing skip for {path}: {:?}", parsed.skipped))
}

#[test]
fn parses_stdio_server_and_infers_type() {
    let parsed = parse(json!({
        "filesystem": {
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem", "."],
            "env": { "ROOT": "${MCP_ROOT}" },
            "timeout": 30
        }
    }));

    assert_eq!(parsed.skipped, Vec::new());
    assert_eq!(parsed.servers.len(), 1);
    let server = &parsed.servers[0];
    assert_eq!(server.name, "filesystem");
    assert_eq!(server.server_type, McpServerType::Stdio);
    assert_eq!(server.command.as_deref(), Some("npx"));
    assert_eq!(
        server.args,
        ["-y", "@modelcontextprotocol/server-filesystem", "."]
    );
    assert_eq!(server.url, None);
    assert!(server.headers.is_empty());
    assert_eq!(
        server.env.get("ROOT").map(String::as_str),
        Some("${MCP_ROOT}")
    );
    assert_eq!(server.timeout_seconds, Some(30));
    assert!(!server.disabled);
    assert_eq!(
        serde_json::to_value(server).unwrap(),
        json!({
            "name": "filesystem",
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem", "."],
            "headers": {},
            "env": { "ROOT": "${MCP_ROOT}" },
            "timeoutSeconds": 30,
            "disabled": false
        })
    );
}

#[test]
fn infers_http_from_url_and_preserves_headers() {
    let parsed = parse(json!({
        "docs": {
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer ${DOCS_TOKEN}" }
        }
    }));

    assert_eq!(parsed.skipped, Vec::new());
    assert_eq!(parsed.servers.len(), 1);
    let server = &parsed.servers[0];
    assert_eq!(server.name, "docs");
    assert_eq!(server.server_type, McpServerType::Http);
    assert_eq!(server.command, None);
    assert_eq!(server.url.as_deref(), Some("https://example.com/mcp"));
    assert_eq!(
        server.headers.get("Authorization").map(String::as_str),
        Some("Bearer ${DOCS_TOKEN}")
    );
    assert_eq!(
        serde_json::to_value(server).unwrap(),
        json!({
            "name": "docs",
            "type": "http",
            "args": [],
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer ${DOCS_TOKEN}" },
            "env": {},
            "disabled": false
        })
    );
}

#[test]
fn keeps_explicit_sse_type_for_connection_stage() {
    let parsed = parse(json!({
        "legacy": { "type": "sse", "url": "https://example.com/sse" }
    }));

    assert_eq!(parsed.skipped, Vec::new());
    assert_eq!(parsed.servers.len(), 1);
    assert_eq!(parsed.servers[0].server_type, McpServerType::Sse);
    assert_eq!(
        parsed.servers[0].url.as_deref(),
        Some("https://example.com/sse")
    );
}

#[test]
fn rejects_command_and_url_together_or_neither() {
    let parsed = parse(json!({
        "both": { "command": "node", "url": "https://example.com/mcp" },
        "neither": { "args": [] }
    }));

    assert!(parsed.servers.is_empty());
    let skipped: Vec<_> = parsed
        .skipped
        .iter()
        .map(|skip| (skip.path.as_str(), skip.reason.as_str()))
        .collect();
    assert_eq!(
        skipped,
        [
            ("mcp_servers.both", "cannot set both command and url"),
            ("mcp_servers.neither", "needs either command or url"),
        ]
    );
}

#[test]
fn skips_only_invalid_entries() {
    let parsed = parse(json!({
        "bad name": { "command": "node" },
        "good": { "command": "node" },
        "unknown": { "command": "node", "cwd": "." },
        "wrong": { "command": "node", "timeout": 0 }
    }));

    assert_eq!(
        parsed
            .servers
            .iter()
            .map(|server| server.name.as_str())
            .collect::<Vec<_>>(),
        ["good"]
    );
    assert_eq!(parsed.skipped.len(), 3);
    assert_eq!(
        reason_for(&parsed, "mcp_servers.bad name"),
        "server names may only contain letters, digits, - and _"
    );
    assert_eq!(
        reason_for(&parsed, "mcp_servers.unknown"),
        "Unrecognized key: \"cwd\""
    );
    assert!(reason_for(&parsed, "mcp_servers.wrong").contains("timeout"));
}

#[test]
fn rejects_non_table_inputs_but_treats_missing_as_empty() {
    let missing = parse_mcp_servers(None);
    assert!(missing.servers.is_empty());
    assert!(missing.skipped.is_empty());

    for raw in [Value::Null, json!([]), json!("text"), json!(3)] {
        let parsed = parse_mcp_servers(Some(&raw));
        assert!(parsed.servers.is_empty());
        assert_eq!(
            parsed.skipped,
            [ConfigSkip {
                path: "mcp_servers".to_string(),
                reason: "expected a table of server entries".to_string(),
            }]
        );
    }
}

#[test]
fn validates_url_scheme_and_transport_requirements() {
    let parsed = parse(json!({
        "badurl": { "url": "not a url" },
        "ftp": { "url": "ftp://example.com/mcp" },
        "http_needs_url": { "type": "http", "command": "node" },
        "stdio_needs_command": { "type": "stdio", "url": "https://example.com/mcp" }
    }));

    assert!(parsed.servers.is_empty());
    assert_eq!(parsed.skipped.len(), 4);
    assert_eq!(
        reason_for(&parsed, "mcp_servers.badurl"),
        "invalid URL at url"
    );
    assert_eq!(
        reason_for(&parsed, "mcp_servers.ftp"),
        "url must use http or https at url"
    );
    assert_eq!(
        reason_for(&parsed, "mcp_servers.http_needs_url"),
        "a http server must set url"
    );
    assert_eq!(
        reason_for(&parsed, "mcp_servers.stdio_needs_command"),
        "a stdio server must set command"
    );
}

fn docs_server() -> McpServerConfig {
    McpServerConfig {
        name: "docs".to_string(),
        server_type: McpServerType::Http,
        command: None,
        args: Vec::new(),
        url: Some("https://example.com/mcp".to_string()),
        headers: BTreeMap::from([(
            "Authorization".to_string(),
            "Bearer ${DOCS_TOKEN}".to_string(),
        )]),
        env: BTreeMap::from([
            ("PLAIN".to_string(), "value".to_string()),
            ("FROM_ENV".to_string(), "${FROM_ENV}".to_string()),
        ]),
        timeout_seconds: None,
        disabled: false,
    }
}

#[tokio::test]
async fn resolves_embedded_environment_variables() {
    let env = HashMap::from([
        ("DOCS_TOKEN".to_string(), "secret".to_string()),
        ("FROM_ENV".to_string(), "resolved".to_string()),
    ]);
    let resolved = resolve_mcp_environment(
        &docs_server(),
        &SecretResolverOptions {
            env: Some(&env),
            cancel: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        resolved.headers.get("Authorization").map(String::as_str),
        Some("Bearer secret")
    );
    assert_eq!(resolved.env.get("PLAIN").map(String::as_str), Some("value"));
    assert_eq!(
        resolved.env.get("FROM_ENV").map(String::as_str),
        Some("resolved")
    );
}

#[tokio::test]
async fn reports_missing_embedded_variable() {
    let env = HashMap::from([("FROM_ENV".to_string(), "ok".to_string())]);
    let error = resolve_mcp_environment(
        &docs_server(),
        &SecretResolverOptions {
            env: Some(&env),
            cancel: None,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "Environment variable DOCS_TOKEN is not set"
    );
    assert!(error.to_string().contains("DOCS_TOKEN"));
}

#[tokio::test]
async fn resolves_command_values_and_allows_empty_embedded_variables() {
    let server = McpServerConfig {
        name: "values".to_string(),
        server_type: McpServerType::Http,
        command: None,
        args: Vec::new(),
        url: Some("https://example.com/mcp".to_string()),
        headers: BTreeMap::from([
            ("X-Token".to_string(), "!echo header-token".to_string()),
            ("X-Invalid".to_string(), "${BAD-NAME}-${PLAIN}".to_string()),
        ]),
        env: BTreeMap::from([
            ("EMPTY".to_string(), String::new()),
            ("VALUE".to_string(), "a${EMPTY}b${PLAIN}c".to_string()),
        ]),
        timeout_seconds: None,
        disabled: false,
    };
    let env = HashMap::from([
        ("EMPTY".to_string(), String::new()),
        ("PLAIN".to_string(), "ok".to_string()),
    ]);
    let resolved = resolve_mcp_environment(
        &server,
        &SecretResolverOptions {
            env: Some(&env),
            cancel: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        resolved.headers.get("X-Token").map(String::as_str),
        Some("header-token")
    );
    assert_eq!(
        resolved.headers.get("X-Invalid").map(String::as_str),
        Some("${BAD-NAME}-ok")
    );
    assert_eq!(resolved.env.get("VALUE").map(String::as_str), Some("abokc"));
}

#[test]
fn validates_draft_and_normalizes_defaults() {
    let draft = McpServerDraft {
        command: Some("npx".to_string()),
        args: Some(vec!["-y".to_string(), "docs-mcp".to_string()]),
        ..McpServerDraft::default()
    };
    let config = validate_mcp_server_draft("docs", &draft).unwrap();

    assert_eq!(
        config,
        McpServerConfig {
            name: "docs".to_string(),
            server_type: McpServerType::Stdio,
            command: Some("npx".to_string()),
            args: vec!["-y".to_string(), "docs-mcp".to_string()],
            url: None,
            headers: BTreeMap::new(),
            env: BTreeMap::new(),
            timeout_seconds: None,
            disabled: false,
        }
    );
}

#[test]
fn validates_draft_http_shape_and_rejects_invalid_drafts() {
    let draft = McpServerDraft {
        url: Some("https://example.com/mcp".to_string()),
        timeout: Some(45),
        disabled: Some(true),
        ..McpServerDraft::default()
    };
    let config = validate_mcp_server_draft("docs", &draft).unwrap();
    assert_eq!(config.server_type, McpServerType::Http);
    assert_eq!(config.timeout_seconds, Some(45));
    assert!(config.disabled);

    let bad_name = validate_mcp_server_draft(
        "bad.name",
        &McpServerDraft {
            command: Some("npx".to_string()),
            ..McpServerDraft::default()
        },
    )
    .unwrap_err();
    assert!(bad_name.contains("只能包含字母"));

    let both = validate_mcp_server_draft(
        "docs",
        &McpServerDraft {
            command: Some("npx".to_string()),
            url: Some("https://example.com/mcp".to_string()),
            ..McpServerDraft::default()
        },
    )
    .unwrap_err();
    assert_eq!(both, "cannot set both command and url");

    let missing_transport = validate_mcp_server_draft(
        "docs",
        &McpServerDraft {
            server_type: Some(McpServerType::Http),
            ..McpServerDraft::default()
        },
    )
    .unwrap_err();
    assert_eq!(missing_transport, "needs either command or url");
}

#[test]
fn draft_rejects_unknown_fields_and_non_http_urls() {
    let unknown =
        serde_json::from_str::<McpServerDraft>(r#"{"command":"node","cwd":"."}"#).unwrap_err();
    assert!(unknown.to_string().contains("unknown field"));

    let bad_url = validate_mcp_server_draft(
        "docs",
        &McpServerDraft {
            url: Some("ftp://example.com/mcp".to_string()),
            ..McpServerDraft::default()
        },
    )
    .unwrap_err();
    assert_eq!(bad_url, "url must use http or https at url");
}
