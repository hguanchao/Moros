//! `config::schema` 的公开行为测试（对应原 `config-models.test.ts` / `provider-models.test.ts`
//! / `mcp/config.test.ts` 的 schema 部分）。

use serde_json::{Value, json};

use moros_core::config::{
    AppConfig, ApprovalPolicy, ClientIdentity, CodeThemeDark, CodeThemeLight, CollapseTiming,
    CollapsedReplies, CompactionConfig, ConfigSkip, LimitsConfig, LspConfig, MemoryConfig,
    ModelCapability, ModelCost, ModelInputType, ModelReasoningEffort, ProviderApi, ProvidersFile,
    ProxyMode, ReasoningEffort, RetryConfig, UiConfig, UiLanguage, WorkStepDetail,
    normalize_config_keys, parse_config, parse_config_with_mcp_servers, parse_model,
    parse_provider, parse_providers_file,
};
use moros_core::mcp::McpServerType;

#[test]
fn config_defaults_match_schema() {
    let parsed = parse_config(&json!({})).unwrap();

    assert!(parsed.skipped.is_empty());
    let config = parsed.config;
    assert_eq!(config, AppConfig::default());
    assert_eq!(config.provider, None);
    assert_eq!(config.model, None);
    assert_eq!(config.compact_model, None);
    assert_eq!(config.review_model, None);
    assert_eq!(config.reasoning_effort, ReasoningEffort::Off);
    assert_eq!(config.approval, ApprovalPolicy::Ask);
    assert_eq!(config.client_identity, ClientIdentity::Default);
    assert_eq!(config.shell_path, None);
    assert_eq!(config.proxy_mode, ProxyMode::System);
    assert_eq!(config.http_proxy, None);
    assert_eq!(config.limits, LimitsConfig::default());
    assert_eq!(config.memory, MemoryConfig::default());
    assert_eq!(config.lsp, LspConfig::default());
    assert_eq!(config.retry, RetryConfig::default());
    assert_eq!(config.compaction, CompactionConfig::default());
    assert_eq!(config.ui, UiConfig::default());
    assert!(config.trusts.is_none());
    assert!(config.mcp_servers.is_empty());
    assert_eq!(
        serde_json::to_value(&config.ui).unwrap(),
        json!({
            "theme": "auto",
            "language": "auto",
            "notify": "auto",
            "fontSize": 14,
            "workStepDetail": "standard",
            "collapseTiming": "afterAnswer",
            "collapsedReplies": "all",
            "codeWorkspace": true,
            "codeThemeLight": "github-light",
            "codeThemeDark": "github-dark",
            "codeLineNumbers": true,
            "codeWrap": true,
            "codeFontSize": 12
        })
    );
    assert_eq!(
        serde_json::to_value(&config.limits).unwrap(),
        json!({
            "maxTurns": 0,
            "spillThreshold": 32768,
            "streamIdleTimeoutSec": 0.0,
            "reviewTimeoutSec": 90,
            "maxParallelToolCalls": 4
        })
    );
}

#[test]
fn accepts_compact_and_review_models_and_normalized_aliases() {
    let parsed = parse_config(&json!({
        "provider": "local",
        "model": "main",
        "compactModel": "cheap",
        "reviewModel": "guard"
    }))
    .unwrap();
    assert!(parsed.skipped.is_empty());
    assert_eq!(parsed.config.compact_model.as_deref(), Some("cheap"));
    assert_eq!(parsed.config.review_model.as_deref(), Some("guard"));

    let normalized = normalize_config_keys(json!({
        "limits": { "review_timeout_sec": 120 },
        "ui": { "work_step_detail": "detailed", "font_size": 16 }
    }))
    .unwrap();
    let parsed = parse_config(&normalized).unwrap();
    assert!(parsed.skipped.is_empty());
    assert_eq!(parsed.config.limits.review_timeout_sec, 120);
    assert_eq!(parsed.config.limits.spill_threshold, 32768);
    assert_eq!(parsed.config.ui.work_step_detail, WorkStepDetail::Detailed);
    assert_eq!(parsed.config.ui.font_size, 16);
    assert_eq!(parsed.config.ui.language, UiLanguage::Auto);
}

#[test]
fn strips_legacy_compaction_model_as_unknown_key() {
    let parsed = parse_config(&json!({ "compaction": { "model": "x" } })).unwrap();

    assert_eq!(
        parsed.skipped,
        [ConfigSkip {
            path: "compaction.model".to_string(),
            reason: "Unknown config key (stripped)".to_string(),
        }]
    );
    assert_eq!(parsed.config.compaction.compact_at, 0.8);
}

#[test]
fn strips_deleted_ui_keys_in_source_order() {
    let parsed = parse_config(&json!({
        "ui": {
            "workStepDetail": "full",
            "llmTitle": true,
            "collapseTiming": "never",
            "collapsedReplies": "none",
            "codeWorkspace": false,
            "codeThemeLight": "one-light",
            "codeThemeDark": "one-dark",
            "codeLineNumbers": false,
            "codeWrap": false,
            "codeFontSize": 16
        }
    }))
    .unwrap();

    assert_eq!(parsed.config.ui.work_step_detail, WorkStepDetail::Full);
    assert_eq!(parsed.config.ui.collapse_timing, CollapseTiming::Never);
    assert_eq!(parsed.config.ui.collapsed_replies, CollapsedReplies::None);
    assert!(!parsed.config.ui.code_workspace);
    assert_eq!(parsed.config.ui.code_theme_light, CodeThemeLight::OneLight);
    assert_eq!(parsed.config.ui.code_theme_dark, CodeThemeDark::OneDark);
    assert!(!parsed.config.ui.code_line_numbers);
    assert!(!parsed.config.ui.code_wrap);
    assert_eq!(parsed.config.ui.code_font_size, 16);
    assert_eq!(
        serde_json::to_value(&parsed.config.ui).unwrap(),
        json!({
            "theme": "auto",
            "language": "auto",
            "notify": "auto",
            "fontSize": 14,
            "workStepDetail": "full",
            "collapseTiming": "never",
            "collapsedReplies": "none",
            "codeWorkspace": false,
            "codeThemeLight": "one-light",
            "codeThemeDark": "one-dark",
            "codeLineNumbers": false,
            "codeWrap": false,
            "codeFontSize": 16
        })
    );
    let paths: Vec<_> = parsed
        .skipped
        .iter()
        .map(|skip| skip.path.as_str())
        .collect();
    assert_eq!(paths, ["ui.llmTitle"]);
    assert!(
        parsed
            .skipped
            .iter()
            .all(|skip| skip.reason == "Unknown config key (stripped)")
    );
}

#[test]
fn strips_unknown_top_level_and_group_keys_and_keeps_trusts() {
    let parsed = parse_config(&json!({
        "unknownKey": 1,
        "limits": { "maxTurns": 8, "bogus": true },
        "trusts": { "E:\\proj": true },
        "httpProxy": "https://proxy.example:8080"
    }))
    .unwrap();

    assert_eq!(parsed.config.limits.max_turns, 8);
    assert_eq!(parsed.config.limits.spill_threshold, 32768);
    assert_eq!(
        parsed.config.http_proxy.as_deref(),
        Some("https://proxy.example:8080")
    );
    assert_eq!(
        parsed
            .config
            .trusts
            .as_ref()
            .and_then(|trusts| trusts.get("E:\\proj")),
        Some(&true)
    );
    let skipped: Vec<_> = parsed
        .skipped
        .iter()
        .map(|skip| (skip.path.as_str(), skip.reason.as_str()))
        .collect();
    assert_eq!(
        skipped,
        [
            ("unknownKey", "Unknown config key (stripped)"),
            ("limits.bogus", "Unknown config key (stripped)"),
        ]
    );
}

#[test]
fn validates_http_proxy_protocol_and_url_format() {
    assert_eq!(
        parse_config(&json!({ "httpProxy": "ftp://example.com/proxy" })).unwrap_err(),
        "httpProxy must use HTTP or HTTPS"
    );
    assert!(parse_config(&json!({ "httpProxy": "not a url" })).is_err());
    assert!(parse_config(&json!({ "httpProxy": null })).is_err());
    let parsed = parse_config(&json!({ "httpProxy": "http://127.0.0.1:7890" })).unwrap();
    assert_eq!(
        parsed.config.http_proxy.as_deref(),
        Some("http://127.0.0.1:7890")
    );
}

#[test]
fn rejects_out_of_range_values_and_accepts_boundaries() {
    let invalid = [
        (
            json!({ "limits": { "reviewTimeoutSec": 0 } }),
            "limits.reviewTimeoutSec",
        ),
        (
            json!({ "limits": { "reviewTimeoutSec": 601 } }),
            "limits.reviewTimeoutSec",
        ),
        (
            json!({ "limits": { "maxParallelToolCalls": 33 } }),
            "limits.maxParallelToolCalls",
        ),
        (
            json!({ "limits": { "streamIdleTimeoutSec": -0.1 } }),
            "limits.streamIdleTimeoutSec",
        ),
        (
            json!({ "memory": { "windowMessages": 0 } }),
            "memory.windowMessages",
        ),
        (
            json!({ "memory": { "maxInjectChars": 511 } }),
            "memory.maxInjectChars",
        ),
        (
            json!({ "lsp": { "requestTimeoutMs": 199 } }),
            "lsp.requestTimeoutMs",
        ),
        (json!({ "lsp": { "maxResults": 501 } }), "lsp.maxResults"),
        (
            json!({ "compaction": { "compactAt": 1.1 } }),
            "compaction.compactAt",
        ),
        (
            json!({ "compaction": { "keepRecent": -0.1 } }),
            "compaction.keepRecent",
        ),
        (
            json!({ "compaction": { "summaryTimeoutSec": -1 } }),
            "compaction.summaryTimeoutSec",
        ),
        (json!({ "ui": { "fontSize": 11 } }), "ui.fontSize"),
    ];
    for (value, field) in invalid {
        let error = parse_config(&value).unwrap_err();
        assert!(error.contains(field), "{value} -> {error}");
    }
    assert!(parse_config(&json!({ "limits": { "reviewTimeoutSec": 1.5 } })).is_err());

    let parsed = parse_config(&json!({
        "limits": {
            "reviewTimeoutSec": 600,
            "maxParallelToolCalls": 32,
            "streamIdleTimeoutSec": 0.5
        },
        "memory": { "windowMessages": 1, "maxInjectChars": 25000 },
        "lsp": { "requestTimeoutMs": 30000, "maxResults": 500 },
        "compaction": { "compactAt": 1.0, "keepRecent": 0.0, "summaryTimeoutSec": 0.5 },
        "ui": { "fontSize": 20, "language": "en" }
    }))
    .unwrap();
    assert_eq!(parsed.config.limits.stream_idle_timeout_sec, 0.5);
    assert_eq!(parsed.config.memory.max_inject_chars, 25_000);
    assert_eq!(parsed.config.compaction.compact_at, 1.0);
    assert_eq!(parsed.config.ui.language, UiLanguage::En);
}

#[test]
fn rejects_invalid_types_wrong_enums_and_explicit_nulls() {
    for value in [
        json!({ "approval": "never" }),
        json!({ "provider": null }),
        json!({ "limits": null }),
        json!({ "ui": { "language": "fr" } }),
        json!({ "trusts": { "a": "yes" } }),
        json!({ "trusts": null }),
    ] {
        assert!(parse_config(&value).is_err(), "{value}");
    }
}

#[test]
fn parses_mcp_servers_through_parse_config() {
    let parsed = parse_config(&json!({
        "unknown": 1,
        "mcpServers": {
            "filesystem": {
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-filesystem", "."],
                "env": { "ROOT": "${MCP_ROOT}" },
                "timeout": 30
            },
            "bad": { "command": "node", "url": "https://example.com/mcp" }
        }
    }))
    .unwrap();

    assert_eq!(parsed.config.mcp_servers.len(), 1);
    let server = &parsed.config.mcp_servers[0];
    assert_eq!(server.name, "filesystem");
    assert_eq!(server.server_type, McpServerType::Stdio);
    assert_eq!(server.timeout_seconds, Some(30));
    assert_eq!(
        parsed
            .skipped
            .iter()
            .map(|skip| skip.path.as_str())
            .collect::<Vec<_>>(),
        ["unknown", "mcp_servers.bad"]
    );
    assert_eq!(parsed.skipped[1].reason, "cannot set both command and url");

    let explicit = parse_config_with_mcp_servers(
        &json!({ "model": "main" }),
        Some(&json!({ "docs": { "url": "https://example.com/mcp" } })),
    )
    .unwrap();
    assert_eq!(explicit.config.mcp_servers.len(), 1);
    assert_eq!(explicit.config.mcp_servers[0].name, "docs");

    let fallback = parse_config_with_mcp_servers(
        &json!({ "mcpServers": { "included": { "command": "node" } } }),
        None,
    )
    .unwrap();
    assert_eq!(fallback.config.mcp_servers.len(), 1);
    assert_eq!(fallback.config.mcp_servers[0].name, "included");

    let overridden = parse_config_with_mcp_servers(
        &json!({ "mcpServers": { "ignored": { "command": "node" } } }),
        Some(&json!({})),
    )
    .unwrap();
    assert!(overridden.config.mcp_servers.is_empty());
    assert!(overridden.skipped.is_empty());
}

#[test]
fn rejects_non_table_mcp_servers_value() {
    let parsed = parse_config(&json!({ "mcpServers": null })).unwrap();
    assert!(parsed.config.mcp_servers.is_empty());
    assert_eq!(
        parsed.skipped,
        [ConfigSkip {
            path: "mcp_servers".to_string(),
            reason: "expected a table of server entries".to_string(),
        }]
    );
}

#[test]
fn parses_model_inputs_capabilities_and_reasoning_efforts() {
    let model = parse_model(&json!({
        "id": "vision",
        "maxTokens": 8192,
        "reasoning": true,
        "reasoningEfforts": ["minimal", "high"],
        "input": ["text", "image", "video", "pdf"],
        "capabilities": ["structured-output", "web-search", "mid-conversation-system"],
        "unexpected": "stripped"
    }))
    .unwrap();

    assert_eq!(
        model.input,
        [
            ModelInputType::Text,
            ModelInputType::Image,
            ModelInputType::Video,
            ModelInputType::Pdf
        ]
    );
    assert_eq!(
        model.capabilities,
        Some(vec![
            ModelCapability::StructuredOutput,
            ModelCapability::WebSearch,
            ModelCapability::MidConversationSystem
        ])
    );
    assert_eq!(
        model.reasoning_efforts,
        Some(vec![
            ModelReasoningEffort::Minimal,
            ModelReasoningEffort::High
        ])
    );
    let value = serde_json::to_value(&model).unwrap();
    assert!(value.get("unexpected").is_none());
    assert_eq!(value["input"], json!(["text", "image", "video", "pdf"]));
    assert_eq!(
        value["capabilities"],
        json!(["structured-output", "web-search", "mid-conversation-system"])
    );
}

#[test]
fn model_defaults_omit_absent_optional_fields() {
    let model = parse_model(&json!({
        "id": "text-only",
        "maxTokens": 8192,
        "reasoning": false
    }))
    .unwrap();

    assert_eq!(model.input, [ModelInputType::Text]);
    assert_eq!(model.capabilities, None);
    assert_eq!(model.reasoning_efforts, None);
    let value = serde_json::to_value(&model).unwrap();
    assert_eq!(
        value,
        json!({
            "id": "text-only",
            "maxTokens": 8192,
            "reasoning": false,
            "input": ["text"]
        })
    );
    assert!(value.get("capabilities").is_none());
    assert!(value.get("reasoningEfforts").is_none());
    assert!(value.get("cost").is_none());

    let empty_input = parse_model(&json!({
        "id": "empty",
        "maxTokens": 1,
        "reasoning": false,
        "input": []
    }))
    .unwrap();
    assert!(empty_input.input.is_empty());
}

#[test]
fn model_supports_legacy_reasoning_effort_and_cost() {
    let model = parse_model(&json!({
        "id": "legacy",
        "name": "Legacy",
        "maxTokens": 8192,
        "reasoning": true,
        "reasoningEffort": "high",
        "contextWindow": 128000,
        "cost": { "input": 1.5, "output": 2, "cacheRead": 0.5 }
    }))
    .unwrap();

    assert_eq!(model.name.as_deref(), Some("Legacy"));
    assert_eq!(model.reasoning_effort, Some(ReasoningEffort::High));
    assert_eq!(model.context_window, Some(128_000));
    assert_eq!(
        model.cost,
        Some(ModelCost {
            input: 1.5,
            output: 2.0,
            cache_read: Some(0.5),
            cache_write: None,
        })
    );
}

#[test]
fn model_rejects_invalid_values() {
    for (value, needle) in [
        (
            json!({ "id": "", "maxTokens": 1, "reasoning": false }),
            "id",
        ),
        (
            json!({ "id": "x", "maxTokens": 0, "reasoning": false }),
            "maxTokens",
        ),
        (
            json!({ "id": "x", "maxTokens": 1, "reasoning": false, "contextWindow": 0 }),
            "contextWindow",
        ),
        (
            json!({ "id": "x", "maxTokens": 1, "reasoning": false, "input": ["audio"] }),
            "unknown variant",
        ),
        (
            json!({
                "id": "x",
                "maxTokens": 1,
                "reasoning": false,
                "cost": { "input": -1, "output": 1 }
            }),
            "cost.input",
        ),
        (
            json!({
                "id": "x",
                "maxTokens": 1,
                "reasoning": false,
                "cost": { "input": 1, "output": 1, "cacheRead": -1 }
            }),
            "cost.cacheRead",
        ),
        (
            json!({
                "id": "x",
                "maxTokens": 1,
                "reasoning": false,
                "capabilities": null
            }),
            "invalid type",
        ),
    ] {
        let error = parse_model(&value).unwrap_err();
        assert!(error.contains(needle), "{value} -> {error}");
    }
}

fn provider_json(models: Value) -> Value {
    json!({
        "api": "chat-completions",
        "baseUrl": "https://provider.example/v1",
        "apiKey": "${MOROS_TEST_PROVIDER_KEY}",
        "headers": { "x-fixture": "retained" },
        "timeoutMs": 120_000,
        "models": models
    })
}

fn last_model() -> Value {
    json!({
        "id": "last-model",
        "maxTokens": 8192,
        "reasoning": false,
        "input": ["text"]
    })
}

#[test]
fn provider_schema_accepts_empty_models_and_applies_defaults() {
    let provider = parse_provider(&provider_json(json!([]))).unwrap();
    assert_eq!(provider.api, ProviderApi::ChatCompletions);
    assert_eq!(provider.base_url, "https://provider.example/v1");
    assert_eq!(provider.api_key, "${MOROS_TEST_PROVIDER_KEY}");
    assert_eq!(
        provider
            .headers
            .as_ref()
            .and_then(|headers| headers.get("x-fixture"))
            .map(String::as_str),
        Some("retained")
    );
    assert_eq!(provider.timeout_ms, 120_000);
    assert!(provider.models.is_empty());
    assert_eq!(
        serde_json::to_value(&provider).unwrap(),
        provider_json(json!([]))
    );

    let minimal = parse_provider(&json!({
        "api": "responses",
        "baseUrl": "http://localhost:8080/v1",
        "models": []
    }))
    .unwrap();
    assert_eq!(minimal.api_key, "");
    assert_eq!(minimal.headers, None);
    assert_eq!(minimal.timeout_ms, 120_000);
    assert_eq!(
        serde_json::to_value(&minimal).unwrap(),
        json!({
            "api": "responses",
            "baseUrl": "http://localhost:8080/v1",
            "apiKey": "",
            "timeoutMs": 120000,
            "models": []
        })
    );
}

#[test]
fn provider_schema_rejects_bad_urls_timeouts_and_models_shape() {
    for value in [
        json!({ "api": "bad", "baseUrl": "https://x", "models": [] }),
        json!({ "api": "responses", "baseUrl": "not a url", "models": [] }),
        json!({ "api": "responses", "baseUrl": "ftp://x", "models": [] }),
        json!({ "api": "responses", "baseUrl": "https://x", "timeoutMs": 0, "models": [] }),
        json!({ "api": "responses", "baseUrl": "https://x" }),
        json!({ "api": "responses", "baseUrl": "https://x", "models": {} }),
    ] {
        assert!(parse_provider(&value).is_err(), "{value}");
    }
}

#[test]
fn strips_unknown_provider_and_model_fields() {
    let provider = parse_provider(&json!({
        "api": "responses",
        "baseUrl": "https://provider.example/v1",
        "extra": true,
        "models": [{
            "id": "m",
            "maxTokens": 10,
            "reasoning": false,
            "extraModel": 1
        }]
    }))
    .unwrap();

    let value = serde_json::to_value(&provider).unwrap();
    assert!(value.get("extra").is_none());
    assert!(value["models"][0].get("extraModel").is_none());
}

#[test]
fn parses_providers_file_keeps_empty_model_providers() {
    let provider = provider_json(json!([]));
    let parsed = parse_providers_file(&json!({
        "providers": { "fixture": provider }
    }))
    .unwrap();

    assert_eq!(parsed.skipped, Vec::new());
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        json!({
            "providers": { "providers": { "fixture": provider_json(json!([])) } },
            "skipped": []
        })
    );
}

#[test]
fn skips_provider_when_models_missing_or_all_invalid() {
    let mut missing_models = provider_json(json!([]));
    missing_models.as_object_mut().unwrap().remove("models");
    let mut non_array_models = provider_json(json!([]));
    non_array_models["models"] = json!({});

    for (provider, reason) in [
        (missing_models, "No valid models"),
        (non_array_models, "No valid models"),
        (
            provider_json(json!([{ "id": "invalid" }])),
            "All models invalid",
        ),
    ] {
        let parsed = parse_providers_file(&json!({
            "providers": { "fixture": provider }
        }))
        .unwrap();
        assert!(parsed.providers.providers.is_empty());
        assert_eq!(
            parsed.skipped,
            [ConfigSkip {
                path: "providers.fixture".to_string(),
                reason: reason.to_string(),
            }]
        );
    }
}

#[test]
fn keeps_valid_models_and_skips_invalid_or_duplicate_models() {
    let parsed = parse_providers_file(&json!({
        "providers": {
            "fixture": provider_json(json!([last_model(), { "id": "invalid" }]))
        }
    }))
    .unwrap();

    let provider = parsed.providers.providers.get("fixture").unwrap();
    assert_eq!(provider.models.len(), 1);
    assert_eq!(provider.models[0].id, "last-model");
    assert_eq!(parsed.skipped.len(), 1);
    assert_eq!(parsed.skipped[0].path, "providers.fixture.models[1]");
    assert!(!parsed.skipped[0].reason.is_empty());

    let parsed = parse_providers_file(&json!({
        "providers": {
            "fixture": provider_json(json!([last_model(), last_model()]))
        }
    }))
    .unwrap();
    let provider = parsed.providers.providers.get("fixture").unwrap();
    assert_eq!(provider.models.len(), 1);
    assert_eq!(
        parsed.skipped,
        [ConfigSkip {
            path: "providers.fixture.models[1]".to_string(),
            reason: "Duplicate model id: last-model".to_string(),
        }]
    );
}

#[test]
fn skips_only_invalid_provider_and_keeps_good_one() {
    let parsed = parse_providers_file(&json!({
        "providers": {
            "bad": {
                "api": "chat-completions",
                "baseUrl": "ftp://provider.example/v1",
                "models": []
            },
            "good": provider_json(json!([]))
        }
    }))
    .unwrap();

    assert_eq!(
        parsed
            .providers
            .providers
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["good"]
    );
    assert_eq!(parsed.skipped.len(), 1);
    assert_eq!(parsed.skipped[0].path, "providers.bad");
    assert!(parsed.skipped[0].reason.contains("baseUrl"));
}

#[test]
fn rejects_corrupt_providers_file_top_level() {
    for value in [
        json!({}),
        json!({ "providers": [] }),
        json!({ "providers": null }),
        json!(null),
        json!([]),
    ] {
        assert_eq!(
            parse_providers_file(&value).unwrap_err(),
            "providers.json must contain an object field `providers`"
        );
    }
}

#[test]
fn serializes_parsed_providers_file_like_typescript_shape() {
    let parsed = parse_providers_file(&json!({
        "providers": { "fixture": provider_json(json!([last_model()])) }
    }))
    .unwrap();
    assert_eq!(
        parsed.providers,
        ProvidersFile {
            providers: std::collections::BTreeMap::from([(
                "fixture".to_string(),
                parse_provider(&provider_json(json!([last_model()]))).unwrap(),
            )]),
        }
    );
}
