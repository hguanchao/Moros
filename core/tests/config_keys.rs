//! `config::keys` 的公开行为测试（对应原 `config-models.test.ts` / `mcp/config.test.ts` 的键归一化用例）。

use serde_json::json;

use moros_core::config::{ConfigKeyConflict, normalize_config_keys};

fn normalize(value: serde_json::Value) -> serde_json::Value {
    normalize_config_keys(value).unwrap()
}

#[test]
fn normalizes_top_level_snake_case_aliases() {
    assert_eq!(
        normalize(json!({ "compact_model": "a", "review_model": "b" })),
        json!({ "compactModel": "a", "reviewModel": "b" })
    );
}

#[test]
fn normalizes_nested_group_aliases() {
    assert_eq!(
        normalize(json!({
            "limits": { "review_timeout_sec": 120 },
            "ui": { "work_step_detail": "detailed", "font_size": 16 }
        })),
        json!({
            "limits": { "reviewTimeoutSec": 120 },
            "ui": { "workStepDetail": "detailed", "fontSize": 16 }
        })
    );
}

#[test]
fn normalizes_mcp_servers_key_without_rewriting_server_entries() {
    assert_eq!(
        normalize(json!({
            "mcp_servers": { "shell_path": { "command": "node", "work_step_detail": "kept" } }
        })),
        json!({
            "mcpServers": { "shell_path": { "command": "node", "work_step_detail": "kept" } }
        })
    );
}

#[test]
fn recurses_into_arrays() {
    assert_eq!(
        normalize(json!({ "items": [{ "max_turns": 3 }, "plain", null, [1]] })),
        json!({ "items": [{ "maxTurns": 3 }, "plain", null, [1]] })
    );
}

#[test]
fn leaves_primitives_and_unknown_keys_untouched() {
    assert_eq!(normalize(json!(null)), json!(null));
    assert_eq!(normalize(json!("text")), json!("text"));
    assert_eq!(
        normalize(json!({ "custom_key": 1 })),
        json!({ "custom_key": 1 })
    );
}

#[test]
fn rejects_snake_and_camel_spelling_at_same_location() {
    let error = normalize_config_keys(json!({
        "limits": { "maxTurns": 1, "max_turns": 2 }
    }))
    .unwrap_err();

    assert_eq!(
        error,
        ConfigKeyConflict {
            path: "limits.maxTurns".into(),
            previous: "maxTurns".into(),
            current: "max_turns".into(),
        }
    );
    assert_eq!(
        error.to_string(),
        "Conflicting config keys at limits.maxTurns: maxTurns and max_turns"
    );
}

#[test]
fn conflict_path_includes_array_index() {
    let error = normalize_config_keys(json!({ "items": [{ "fontSize": 12, "font_size": 14 }] }))
        .unwrap_err();

    assert_eq!(error.path, "items[0].fontSize");
    assert_eq!(
        error.to_string(),
        "Conflicting config keys at items[0].fontSize: fontSize and font_size"
    );
}

#[test]
fn rejects_conflict_inside_mcp_server_names_before_stopping_recursion() {
    // 顶层 mcp_servers 与 mcpServers 同时出现仍要报冲突。
    let error = normalize_config_keys(json!({
        "mcpServers": {},
        "mcp_servers": {}
    }))
    .unwrap_err();

    assert_eq!(error.path, "mcpServers");
}
