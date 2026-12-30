use std::collections::BTreeMap;
use std::error::Error;
use std::fs;

use serde_json::{Value, json};
use tempfile::TempDir;

use moros_core::config::schema::ModelConfig;
use moros_core::config::{
    ProviderApi, ProviderDraft, SecretSource, SettingEdit, SettingsError, SettingsPatch,
    UiSettingsPatch, delete_provider, parse_provider_draft, parse_settings_patch, read_settings,
    rename_provider, reveal_provider_secret, upsert_provider, write_settings,
};

fn home() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn moros_dir(home: &TempDir) -> std::path::PathBuf {
    home.path().join(".moros")
}

fn read_text(path: &std::path::Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn parse_patch(value: Value) -> SettingsPatch {
    parse_settings_patch(&value).unwrap()
}

fn parse_draft(value: Value) -> ProviderDraft {
    parse_provider_draft(&value).unwrap()
}

fn provider_fields() -> Value {
    json!({
        "api": "chat-completions",
        "baseUrl": "https://provider.example/v1",
        "apiKey": "${MOROS_TEST_PROVIDER_KEY}",
        "headers": { "x-fixture": "retained" },
        "timeoutMs": 120_000,
        "models": [{
            "id": "last-model",
            "maxTokens": 8192,
            "reasoning": false,
            "input": ["text"]
        }]
    })
}

#[tokio::test]
async fn read_settings_returns_defaults_and_paths_when_files_missing() {
    let dir = home();
    let snapshot = read_settings(dir.path()).await.unwrap();

    assert!(snapshot.config.provider.is_none());
    assert!(snapshot.config.model.is_none());
    assert!(snapshot.config.shell_path.is_none());
    assert!(snapshot.providers.is_empty());
    assert!(snapshot.skipped.is_empty());
    assert_eq!(snapshot.config.ui.language, Default::default());
    assert_eq!(
        snapshot.config_path,
        dir.path()
            .join(".moros")
            .join("config.toml")
            .to_string_lossy()
    );
    assert_eq!(
        snapshot.providers_path,
        dir.path()
            .join(".moros")
            .join("providers.json")
            .to_string_lossy()
    );

    let serialized = serde_json::to_value(&snapshot).unwrap();
    let object = serialized.as_object().unwrap();
    assert_eq!(
        object.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "config",
            "providers",
            "skipped",
            "configPath",
            "providersPath"
        ]
    );
    assert_eq!(object["config"]["reasoningEffort"], "off");
    assert_eq!(object["config"]["approval"], "ask");
    assert_eq!(object["config"]["ui"]["theme"], "auto");
    assert!(object["config"].get("provider").is_none());
    assert!(object["config"].get("shellPath").is_none());
}

#[tokio::test]
async fn write_settings_parses_patch_and_round_trips_ui_and_top_level() {
    let dir = home();
    let patch = parse_patch(json!({
        "reasoningEffort": "high",
        "approval": "auto",
        "clientIdentity": "claude-code",
        "proxyMode": "manual",
        "httpProxy": "http://127.0.0.1:7890",
        "ui": {
            "theme": "dark",
            "language": "en",
            "notify": "off",
            "fontSize": 16,
            "workStepDetail": "full",
            "collapseTiming": "never",
            "collapsedReplies": "last",
            "codeWorkspace": false,
            "codeThemeLight": "one-light",
            "codeThemeDark": "one-dark",
            "codeLineNumbers": false,
            "codeWrap": false,
            "codeFontSize": 16,
            "bogus": "stripped"
        },
        "limits": { "maxTurns": 12, "streamIdleTimeoutSec": 1.5 }
    }));

    let snapshot = write_settings(dir.path(), &patch).await.unwrap();
    let config_json = serde_json::to_value(&snapshot.config).unwrap();
    assert_eq!(config_json["reasoningEffort"], "high");
    assert_eq!(config_json["approval"], "auto");
    assert_eq!(config_json["clientIdentity"], "claude-code");
    assert_eq!(config_json["proxyMode"], "manual");
    assert_eq!(config_json["httpProxy"], "http://127.0.0.1:7890");
    assert_eq!(config_json["ui"]["theme"], "dark");
    assert_eq!(config_json["ui"]["language"], "en");
    assert_eq!(config_json["ui"]["notify"], "off");
    assert_eq!(config_json["ui"]["fontSize"], 16);
    assert_eq!(config_json["ui"]["workStepDetail"], "full");
    assert_eq!(config_json["ui"]["collapseTiming"], "never");
    assert_eq!(config_json["ui"]["collapsedReplies"], "last");
    assert_eq!(config_json["ui"]["codeWorkspace"], false);
    assert_eq!(config_json["ui"]["codeThemeLight"], "one-light");
    assert_eq!(config_json["ui"]["codeThemeDark"], "one-dark");
    assert_eq!(config_json["ui"]["codeLineNumbers"], false);
    assert_eq!(config_json["ui"]["codeWrap"], false);
    assert_eq!(config_json["ui"]["codeFontSize"], 16);
    assert_eq!(config_json["limits"]["maxTurns"], 12);
    assert_eq!(config_json["limits"]["streamIdleTimeoutSec"], 1.5);
    assert_eq!(
        snapshot.config.http_proxy.as_deref(),
        Some("http://127.0.0.1:7890")
    );
    assert_eq!(snapshot.config.ui.font_size, 16);
    assert_eq!(snapshot.config.limits.max_turns, 12);
    assert_eq!(snapshot.config.limits.stream_idle_timeout_sec, 1.5);
    assert!(snapshot.skipped.is_empty());

    let reread = read_settings(dir.path()).await.unwrap();
    assert_eq!(reread.config.ui, snapshot.config.ui);
    assert_eq!(
        reread.config.reasoning_effort,
        snapshot.config.reasoning_effort
    );

    let text = read_text(&moros_dir(&dir).join("config.toml"));
    assert!(text.contains("reasoning_effort = \"high\""));
    assert!(text.contains("[ui]"));
    assert!(text.contains("work_step_detail = \"full\""));
    assert!(text.contains("collapse_timing = \"never\""));
    assert!(text.contains("collapsed_replies = \"last\""));
    assert!(text.contains("code_workspace = false"));
    assert!(text.contains("code_theme_light = \"one-light\""));
    assert!(text.contains("code_theme_dark = \"one-dark\""));
    assert!(text.contains("code_line_numbers = false"));
    assert!(text.contains("code_wrap = false"));
    assert!(text.contains("code_font_size = 16"));
    assert!(!text.contains("bogus"));
}

#[test]
fn parse_settings_patch_enforces_strict_top_level_and_ranges() {
    let unknown = parse_settings_patch(&json!({ "bogus": 1 })).unwrap_err();
    assert!(unknown.contains("Unrecognized key"));

    let empty_provider = parse_settings_patch(&json!({ "provider": "" })).unwrap_err();
    assert!(empty_provider.contains("provider"));
    assert_eq!(
        parse_patch(json!({ "provider": " " })),
        SettingsPatch {
            provider: Some(SettingEdit::Set(" ".to_string())),
            ..SettingsPatch::default()
        }
    );

    assert!(parse_settings_patch(&json!({ "provider": null })).is_err());
    assert!(parse_settings_patch(&json!({ "model": null })).is_err());
    assert!(parse_settings_patch(&json!({ "ui": null })).is_err());
    assert!(parse_settings_patch(&json!({ "ui": { "theme": "blue" } })).is_err());
    assert!(parse_settings_patch(&json!({ "limits": { "maxTurns": 2.5 } })).is_err());
    assert!(parse_settings_patch(&json!({ "limits": { "maxTurns": -1 } })).is_err());
    assert!(parse_settings_patch(&json!({ "limits": { "maxParallelToolCalls": 0 } })).is_err());
    assert!(parse_settings_patch(&json!({ "limits": { "maxParallelToolCalls": 33 } })).is_err());
    assert!(parse_settings_patch(&json!({ "limits": { "streamIdleTimeoutSec": -0.5 } })).is_err());
    assert!(parse_settings_patch(&json!({ "memory": { "windowMessages": 0 } })).is_err());
    assert!(parse_settings_patch(&json!({ "memory": { "windowMessages": 501 } })).is_err());
    assert!(parse_settings_patch(&json!({ "memory": { "maxInjectChars": 511 } })).is_err());
    assert!(parse_settings_patch(&json!({ "memory": { "maxInjectChars": 25_001 } })).is_err());
    assert!(parse_settings_patch(&json!({ "memory": { "mode": "off" } })).is_ok());
    assert!(parse_settings_patch(&json!({ "memory": { "mode": "never" } })).is_err());
    assert!(parse_settings_patch(&json!({ "lsp": { "requestTimeoutMs": 199 } })).is_err());
    assert!(parse_settings_patch(&json!({ "lsp": { "requestTimeoutMs": 30_001 } })).is_err());
    assert!(parse_settings_patch(&json!({ "lsp": { "maxResults": 501 } })).is_err());
    assert!(parse_settings_patch(&json!({ "compaction": { "compactAt": 1.1 } })).is_err());
    assert!(parse_settings_patch(&json!({ "compaction": { "keepRecent": -0.1 } })).is_err());
    assert!(parse_settings_patch(&json!({ "ui": { "fontSize": 11 } })).is_err());
    assert!(parse_settings_patch(&json!({ "ui": { "fontSize": 21 } })).is_err());
    assert!(parse_settings_patch(&json!({ "ui": { "language": "fr" } })).is_err());
    assert!(parse_settings_patch(&json!({ "httpProxy": "ftp://example.com" })).is_err());
    assert!(parse_settings_patch(&json!({ "httpProxy": "not a url" })).is_err());
    assert!(parse_settings_patch(&json!({ "httpProxy": 123 })).is_err());

    // JS 数值整数与带小数点的整数值等价；嵌套未知键被静默剥离。
    let patch = parse_patch(json!({
        "shellPath": null,
        "httpProxy": null,
        "limits": { "maxTurns": 2.0, "unknown": 1 },
        "ui": { "fontSize": 14.0, "extra": true }
    }));
    assert_eq!(patch.shell_path, Some(SettingEdit::Delete));
    assert_eq!(patch.http_proxy, Some(SettingEdit::Delete));
    assert_eq!(
        patch.limits.as_ref().unwrap().max_turns,
        Some(SettingEdit::Set(2))
    );
    assert_eq!(
        patch.ui.as_ref().unwrap().font_size,
        Some(SettingEdit::Set(14))
    );
}

#[tokio::test]
async fn write_settings_deletes_nullable_fields_and_rejects_invalid_typed_patch() {
    let dir = home();
    let initial = parse_patch(json!({
        "shellPath": "/bin/zsh",
        "httpProxy": "https://proxy.example"
    }));
    write_settings(dir.path(), &initial).await.unwrap();
    assert!(read_text(&moros_dir(&dir).join("config.toml")).contains("shell_path = \"/bin/zsh\""));

    let cleared = parse_patch(json!({ "shellPath": null, "httpProxy": null }));
    assert_eq!(cleared.shell_path, Some(SettingEdit::Delete));
    let snapshot = write_settings(dir.path(), &cleared).await.unwrap();
    assert!(snapshot.config.shell_path.is_none());
    assert!(snapshot.config.http_proxy.is_none());
    let text = read_text(&moros_dir(&dir).join("config.toml"));
    assert!(!text.contains("shell_path"));
    assert!(!text.contains("http_proxy"));

    let dir2 = home();
    let invalid = SettingsPatch {
        provider: Some(SettingEdit::Delete),
        ui: Some(UiSettingsPatch {
            theme: Some(SettingEdit::Set("purple".to_string())),
            ..UiSettingsPatch::default()
        }),
        ..SettingsPatch::default()
    };
    let error = write_settings(dir2.path(), &invalid).await.unwrap_err();
    assert!(matches!(error, SettingsError::Validation(_)));
    assert!(!moros_dir(&dir2).join("config.toml").exists());

    let invalid_range = SettingsPatch {
        ui: Some(UiSettingsPatch {
            font_size: Some(SettingEdit::Set(99)),
            ..UiSettingsPatch::default()
        }),
        ..SettingsPatch::default()
    };
    assert!(matches!(
        write_settings(dir2.path(), &invalid_range).await,
        Err(SettingsError::Validation(_))
    ));
}

#[test]
fn parse_provider_draft_applies_timeout_default_and_strict_top_level() {
    let draft = parse_draft(json!({
        "api": "chat-completions",
        "baseUrl": "https://provider.example/v1",
        "headers": { "x-test": "1" },
        "models": [{
            "id": "m",
            "maxTokens": 1024,
            "reasoning": true,
            "unknownModelField": "stripped"
        }]
    }));
    assert_eq!(draft.api, Some(ProviderApi::ChatCompletions));
    assert_eq!(draft.timeout_ms, Some(120_000));
    assert_eq!(draft.api_key, None);
    let saved_model = &draft.models.as_ref().unwrap()[0];
    assert_eq!(
        serde_json::to_value(&saved_model.input).unwrap(),
        json!(["text"])
    );
    let model_json = serde_json::to_value(saved_model).unwrap();
    assert!(model_json.get("unknownModelField").is_none());

    let explicit = parse_draft(json!({
        "api": "responses",
        "baseUrl": "https://provider.example/v1",
        "timeoutMs": 120000.0
    }));
    assert_eq!(explicit.timeout_ms, Some(120_000));
    assert!(explicit.models.is_none());

    assert!(parse_provider_draft(&json!({ "bogus": 1 })).is_err());
    assert!(parse_provider_draft(&json!({ "api": null })).is_err());
    assert!(parse_provider_draft(&json!({ "timeoutMs": 0 })).is_err());
    assert!(parse_provider_draft(&json!({ "timeoutMs": 1.5 })).is_err());
    assert!(
        parse_provider_draft(&json!({
            "api": "chat-completions",
            "baseUrl": "ftp://provider.example/v1"
        }))
        .is_err()
    );
    assert!(
        parse_provider_draft(&json!({
            "api": "chat-completions",
            "baseUrl": "https://provider.example/v1",
            "headers": { "x": 1 }
        }))
        .is_err()
    );
    assert!(
        parse_provider_draft(&json!({
            "api": "chat-completions",
            "baseUrl": "https://provider.example/v1",
            "models": [{ "id": "", "maxTokens": 1, "reasoning": false, "input": ["text"] }]
        }))
        .is_err()
    );
}

#[tokio::test]
async fn read_settings_masks_literal_env_command_and_sensitive_headers() {
    let dir = home();
    fs::create_dir_all(moros_dir(&dir)).unwrap();
    fs::write(
        moros_dir(&dir).join("providers.json"),
        r#"{
  "providers": {
    "literal": {
      "api": "chat-completions",
      "baseUrl": "https://a.example/v1",
      "apiKey": "sk-very-secret",
      "headers": {
        "X-Api-Key": "v",
        "api_key": "v",
        "authorization": "v",
        "Cookie": "v",
        "x-secret": "v",
        "my-token-header": "v",
        "passWord": "v",
        "normal": "v",
        "apiXkey": "v",
        "api\nkey": "v"
      },
      "models": []
    },
    "env": {
      "api": "responses",
      "baseUrl": "https://b.example/v1",
      "apiKey": "${MOROS_KEY}",
      "models": []
    },
    "command": {
      "api": "anthropic-messages",
      "baseUrl": "https://c.example/v1",
      "apiKey": "!printf token",
      "models": []
    },
    "empty": {
      "api": "google-generative-ai",
      "baseUrl": "https://d.example/v1",
      "models": []
    },
    "broken": {
      "api": "chat-completions",
      "baseUrl": "ftp://bad",
      "models": []
    }
  }
}
"#,
    )
    .unwrap();

    let snapshot = read_settings(dir.path()).await.unwrap();
    let literal = snapshot
        .providers
        .iter()
        .find(|provider| provider.name == "literal")
        .unwrap();
    assert_eq!(literal.api_key.source, SecretSource::Literal);
    assert_eq!(literal.api_key.display, "***");
    let headers = literal.headers.as_ref().unwrap();
    assert_eq!(headers.get("X-Api-Key").map(String::as_str), Some("***"));
    assert_eq!(headers.get("api_key").map(String::as_str), Some("***"));
    assert_eq!(
        headers.get("authorization").map(String::as_str),
        Some("***")
    );
    assert_eq!(headers.get("Cookie").map(String::as_str), Some("***"));
    assert_eq!(headers.get("x-secret").map(String::as_str), Some("***"));
    assert_eq!(
        headers.get("my-token-header").map(String::as_str),
        Some("***")
    );
    assert_eq!(headers.get("passWord").map(String::as_str), Some("***"));
    assert_eq!(headers.get("apiXkey").map(String::as_str), Some("***"));
    assert_eq!(headers.get("normal").map(String::as_str), Some("v"));
    assert_eq!(headers.get("api\nkey").map(String::as_str), Some("v"));

    let env = snapshot
        .providers
        .iter()
        .find(|provider| provider.name == "env")
        .unwrap();
    assert_eq!(env.api_key.source, SecretSource::Env);
    assert_eq!(env.api_key.display, "${MOROS_KEY}");
    let command = snapshot
        .providers
        .iter()
        .find(|provider| provider.name == "command")
        .unwrap();
    assert_eq!(command.api_key.source, SecretSource::Command);
    assert_eq!(command.api_key.display, "!printf token");
    let empty = snapshot
        .providers
        .iter()
        .find(|provider| provider.name == "empty")
        .unwrap();
    assert_eq!(empty.api_key.source, SecretSource::Empty);
    assert_eq!(empty.api_key.display, "");

    assert!(
        snapshot
            .skipped
            .iter()
            .any(|skip| skip.path == "providers.broken")
    );
    let serialized = serde_json::to_string(&snapshot).unwrap();
    assert!(!serialized.contains("sk-very-secret"));
    assert!(!serialized.contains("\"apiKey\":\"sk-very-secret\""));
}

#[tokio::test]
async fn upsert_provider_creates_new_provider_matching_ts_json_format() {
    let dir = home();
    let draft = parse_draft(provider_fields());
    let snapshot = upsert_provider(dir.path(), "fixture", &draft)
        .await
        .unwrap();

    assert!(snapshot.config.provider.is_none());
    assert_eq!(snapshot.providers.len(), 1);
    let view = &snapshot.providers[0];
    assert_eq!(view.name, "fixture");
    assert_eq!(view.api, ProviderApi::ChatCompletions);
    assert_eq!(view.base_url, "https://provider.example/v1");
    assert_eq!(view.timeout_ms, 120_000);
    assert_eq!(view.models.len(), 1);
    assert_eq!(view.api_key.source, SecretSource::Env);
    assert_eq!(view.api_key.display, "${MOROS_TEST_PROVIDER_KEY}");
    assert_eq!(
        view.headers
            .as_ref()
            .unwrap()
            .get("x-fixture")
            .map(String::as_str),
        Some("retained")
    );

    let persisted = read_text(&moros_dir(&dir).join("providers.json"));
    assert_eq!(
        persisted,
        r#"{
  "providers": {
    "fixture": {
      "api": "chat-completions",
      "baseUrl": "https://provider.example/v1",
      "headers": {
        "x-fixture": "retained"
      },
      "timeoutMs": 120000,
      "apiKey": "${MOROS_TEST_PROVIDER_KEY}",
      "models": [
        {
          "id": "last-model",
          "maxTokens": 8192,
          "reasoning": false,
          "input": [
            "text"
          ]
        }
      ]
    }
  }
}
"#
    );

    let serialized_view = serde_json::to_value(view).unwrap();
    assert_eq!(
        serialized_view
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "name",
            "api",
            "baseUrl",
            "timeoutMs",
            "models",
            "apiKey",
            "headers"
        ]
    );
}

#[tokio::test]
async fn upsert_provider_partial_update_preserves_api_key_and_resets_default_timeout() {
    let dir = home();
    let mut initial = provider_fields();
    initial["timeoutMs"] = json!(60_000);
    upsert_provider(dir.path(), "fixture", &parse_draft(initial))
        .await
        .unwrap();

    // 省略 timeoutMs 的草稿解析后包含默认 120000，合并会覆盖旧的 60000。
    let partial = parse_draft(json!({ "apiKey": "***" }));
    let snapshot = upsert_provider(dir.path(), "fixture", &partial)
        .await
        .unwrap();
    let view = &snapshot.providers[0];
    assert_eq!(view.timeout_ms, 120_000);
    assert_eq!(view.api_key.display, "${MOROS_TEST_PROVIDER_KEY}");
    assert_eq!(view.models.len(), 1);
    assert_eq!(
        reveal_provider_secret(dir.path(), "fixture").await.unwrap(),
        "${MOROS_TEST_PROVIDER_KEY}"
    );

    // 手工构造草稿 timeout_ms=None 同样按默认值 120000 处理。
    let typed = ProviderDraft {
        api_key: Some("plain-secret".to_string()),
        ..ProviderDraft::default()
    };
    let snapshot = upsert_provider(dir.path(), "fixture", &typed)
        .await
        .unwrap();
    let view = &snapshot.providers[0];
    assert_eq!(view.timeout_ms, 120_000);
    assert_eq!(view.api_key.display, "***");
    assert_eq!(view.api_key.source, SecretSource::Literal);
    assert_eq!(
        reveal_provider_secret(dir.path(), "fixture").await.unwrap(),
        "plain-secret"
    );
    assert_eq!(view.models.len(), 1);
}

#[tokio::test]
async fn upsert_provider_handles_empty_and_omitted_models_list() {
    let dir = home();
    let mut initial = provider_fields();
    initial["models"] = json!([
        { "id": "last-model", "maxTokens": 8192, "reasoning": false, "input": ["text"] },
        { "id": "second-model", "maxTokens": 8192, "reasoning": false, "input": ["text"] }
    ]);
    upsert_provider(dir.path(), "fixture", &parse_draft(initial))
        .await
        .unwrap();

    let remaining = upsert_provider(
        dir.path(),
        "fixture",
        &parse_draft(json!({
            "models": [{ "id": "second-model", "maxTokens": 8192, "reasoning": false, "input": ["text"] }]
        })),
    )
    .await
    .unwrap();
    assert_eq!(remaining.providers[0].models.len(), 1);
    assert_eq!(remaining.providers[0].models[0].id, "second-model");

    let cleared = upsert_provider(dir.path(), "fixture", &parse_draft(json!({ "models": [] })))
        .await
        .unwrap();
    assert!(cleared.providers[0].models.is_empty());
    let persisted: Value =
        serde_json::from_str(&read_text(&moros_dir(&dir).join("providers.json"))).unwrap();
    assert_eq!(persisted["providers"]["fixture"]["models"], json!([]));

    // 省略 models 的字段更新保留已经清空的列表。
    let nonempty = upsert_provider(
        dir.path(),
        "fixture",
        &parse_draft(json!({ "timeoutMs": 60_000 })),
    )
    .await
    .unwrap();
    assert!(nonempty.providers[0].models.is_empty());
    assert_eq!(nonempty.providers[0].timeout_ms, 60_000);
    let empty = upsert_provider(
        dir.path(),
        "fixture",
        &parse_draft(json!({ "timeoutMs": 30_000 })),
    )
    .await
    .unwrap();
    assert!(empty.providers[0].models.is_empty());
    assert_eq!(empty.providers[0].timeout_ms, 30_000);
}

#[tokio::test]
async fn upsert_provider_preserves_unknown_fields_and_provider_order() {
    let dir = home();
    fs::create_dir_all(moros_dir(&dir)).unwrap();
    let providers_file = moros_dir(&dir).join("providers.json");
    fs::write(
        &providers_file,
        r#"{"providers":{"old":{"api":"chat-completions","baseUrl":"https://a.example/v1","apiKey":"k","timeoutMs":5000,"note":"keep","headers":{"z":"1","a":"2"},"models":[]}},"other":true}"#,
    )
    .unwrap();

    upsert_provider(
        dir.path(),
        "old",
        &parse_draft(json!({ "timeoutMs": 7000 })),
    )
    .await
    .unwrap();
    let text = read_text(&providers_file);
    let parsed: Value = serde_json::from_str(&text).unwrap();
    assert!(parsed.get("other").is_none());
    assert_eq!(parsed["providers"]["old"]["note"], "keep");
    assert_eq!(parsed["providers"]["old"]["timeoutMs"], 7000);
    assert_eq!(parsed["providers"]["old"]["apiKey"], "k");
    assert!(text.find("\"z\": \"1\"").unwrap() < text.find("\"a\": \"2\"").unwrap());

    upsert_provider(
        dir.path(),
        "new",
        &parse_draft(json!({
            "api": "chat-completions",
            "baseUrl": "https://b.example/v1",
            "models": []
        })),
    )
    .await
    .unwrap();
    let parsed: Value = serde_json::from_str(&read_text(&providers_file)).unwrap();
    let keys: Vec<&String> = parsed["providers"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["old", "new"]);
    assert_eq!(parsed["providers"]["new"]["timeoutMs"], 120_000);
    assert_eq!(parsed["providers"]["new"]["apiKey"], "");
}

#[tokio::test]
async fn rename_provider_validates_and_updates_active_provider_reference() {
    let dir = home();
    let draft = parse_draft(provider_fields());
    upsert_provider(dir.path(), "fixture", &draft)
        .await
        .unwrap();
    upsert_provider(dir.path(), "other", &draft).await.unwrap();
    write_settings(
        dir.path(),
        &parse_patch(json!({ "provider": "fixture", "model": "last-model" })),
    )
    .await
    .unwrap();

    assert_eq!(
        rename_provider(dir.path(), "missing", "x")
            .await
            .unwrap_err()
            .to_string(),
        "Unknown provider: missing"
    );
    assert_eq!(
        rename_provider(dir.path(), "fixture", "  ")
            .await
            .unwrap_err()
            .to_string(),
        "Provider name must not be empty"
    );
    assert_eq!(
        rename_provider(dir.path(), "fixture", " other ")
            .await
            .unwrap_err()
            .to_string(),
        "Provider other already exists"
    );

    let snapshot = rename_provider(dir.path(), "fixture", "  renamed  ")
        .await
        .unwrap();
    assert_eq!(snapshot.config.provider.as_deref(), Some("renamed"));
    assert_eq!(snapshot.config.model.as_deref(), Some("last-model"));
    let names: Vec<&str> = snapshot
        .providers
        .iter()
        .map(|view| view.name.as_str())
        .collect();
    assert_eq!(names, ["other", "renamed"]);
    let renamed = snapshot
        .providers
        .iter()
        .find(|view| view.name == "renamed")
        .unwrap();
    assert_eq!(renamed.api_key.display, "${MOROS_TEST_PROVIDER_KEY}");
    assert_eq!(renamed.models.len(), 1);
    assert_eq!(
        reveal_provider_secret(dir.path(), "renamed").await.unwrap(),
        "${MOROS_TEST_PROVIDER_KEY}"
    );

    let config_text = read_text(&moros_dir(&dir).join("config.toml"));
    assert!(config_text.contains("provider = \"renamed\""));
    assert!(config_text.contains("model = \"last-model\""));

    // 新名裁剪后等于旧名时仍会先删后加，移动到 providers 对象末尾。
    let snapshot = rename_provider(dir.path(), "other", " other ")
        .await
        .unwrap();
    let names: Vec<&str> = snapshot
        .providers
        .iter()
        .map(|view| view.name.as_str())
        .collect();
    assert_eq!(names, ["other", "renamed"]);
    let parsed: Value =
        serde_json::from_str(&read_text(&moros_dir(&dir).join("providers.json"))).unwrap();
    let keys: Vec<&String> = parsed["providers"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["renamed", "other"]);

    let snapshot = rename_provider(dir.path(), "other", "other").await.unwrap();
    assert_eq!(snapshot.config.provider.as_deref(), Some("renamed"));
}

#[tokio::test]
async fn delete_and_upsert_clear_invalid_default_selection() {
    let dir = home();
    upsert_provider(dir.path(), "fixture", &parse_draft(provider_fields()))
        .await
        .unwrap();
    write_settings(
        dir.path(),
        &parse_patch(json!({ "provider": "fixture", "model": "last-model" })),
    )
    .await
    .unwrap();

    let snapshot = delete_provider(dir.path(), "fixture").await.unwrap();
    assert!(snapshot.providers.is_empty());
    assert!(snapshot.config.provider.is_none());
    assert!(snapshot.config.model.is_none());
    let config_text = read_text(&moros_dir(&dir).join("config.toml"));
    assert!(!config_text.contains("provider ="));
    assert!(!config_text.contains("model ="));

    assert_eq!(
        delete_provider(dir.path(), "fixture")
            .await
            .unwrap_err()
            .to_string(),
        "Unknown provider: fixture"
    );
    let providers_text = read_text(&moros_dir(&dir).join("providers.json"));
    assert_eq!(providers_text, "{\n  \"providers\": {}\n}\n");

    // 删除最后一个模型后，默认 provider/model 一并清理。
    upsert_provider(dir.path(), "fixture", &parse_draft(provider_fields()))
        .await
        .unwrap();
    write_settings(
        dir.path(),
        &parse_patch(json!({ "provider": "fixture", "model": "last-model" })),
    )
    .await
    .unwrap();
    let snapshot = upsert_provider(dir.path(), "fixture", &parse_draft(json!({ "models": [] })))
        .await
        .unwrap();
    assert!(snapshot.providers[0].models.is_empty());
    assert!(snapshot.config.provider.is_none());
    assert!(snapshot.config.model.is_none());

    // 默认引用仍有效时不会被清理。
    upsert_provider(dir.path(), "fixture", &parse_draft(provider_fields()))
        .await
        .unwrap();
    write_settings(
        dir.path(),
        &parse_patch(json!({ "provider": "fixture", "model": "last-model" })),
    )
    .await
    .unwrap();
    let snapshot = upsert_provider(
        dir.path(),
        "fixture",
        &parse_draft(json!({ "timeoutMs": 90_000 })),
    )
    .await
    .unwrap();
    assert_eq!(snapshot.config.provider.as_deref(), Some("fixture"));
    assert_eq!(snapshot.config.model.as_deref(), Some("last-model"));
}

#[tokio::test]
async fn upsert_provider_validates_name_and_draft_before_touching_files() {
    let dir = home();
    let valid = parse_draft(provider_fields());
    assert_eq!(
        upsert_provider(dir.path(), "   ", &valid)
            .await
            .unwrap_err()
            .to_string(),
        "Provider name must not be empty"
    );

    let invalid_draft = ProviderDraft {
        base_url: Some("ftp://bad".to_string()),
        ..ProviderDraft::default()
    };
    assert!(matches!(
        upsert_provider(dir.path(), "fixture", &invalid_draft).await,
        Err(SettingsError::Validation(_))
    ));
    assert!(!moros_dir(&dir).join("providers.json").exists());

    let missing_api = ProviderDraft {
        base_url: Some("https://provider.example/v1".to_string()),
        timeout_ms: Some(120_000),
        models: Some(Vec::<ModelConfig>::new()),
        ..ProviderDraft::default()
    };
    let error = upsert_provider(dir.path(), "fixture", &missing_api)
        .await
        .unwrap_err();
    assert!(error.to_string().starts_with("Invalid provider fixture: "));
    assert!(!moros_dir(&dir).join("providers.json").exists());
}

#[tokio::test]
async fn reveal_and_read_handle_missing_wrong_shape_and_corrupted_registry() {
    let dir = home();
    assert_eq!(
        reveal_provider_secret(dir.path(), "missing")
            .await
            .unwrap_err()
            .to_string(),
        "Unknown provider: missing"
    );

    fs::create_dir_all(moros_dir(&dir)).unwrap();
    let providers_file = moros_dir(&dir).join("providers.json");

    // 合法 JSON 但顶层不是对象：readProvidersJson 视为空表，upsert 可覆盖创建。
    fs::write(&providers_file, "42").unwrap();
    assert_eq!(
        reveal_provider_secret(dir.path(), "missing")
            .await
            .unwrap_err()
            .to_string(),
        "Unknown provider: missing"
    );
    upsert_provider(dir.path(), "fixture", &parse_draft(provider_fields()))
        .await
        .unwrap();
    let parsed: Value = serde_json::from_str(&read_text(&providers_file)).unwrap();
    assert!(parsed["providers"]["fixture"].is_object());

    // 语法损坏：readProvidersJson 抛带路径前缀的 "Cannot read provider registry" 并保留 cause。
    fs::write(&providers_file, "{bad json").unwrap();
    let error = reveal_provider_secret(dir.path(), "fixture")
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("Cannot read provider registry {}", providers_file.display())
    );
    assert!(matches!(
        error,
        SettingsError::CannotReadProviderRegistry { .. }
    ));
    assert!(error.source().is_some());

    let error = upsert_provider(dir.path(), "fixture", &parse_draft(provider_fields()))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SettingsError::CannotReadProviderRegistry { .. }
    ));

    let error = read_settings(dir.path()).await.unwrap_err();
    assert!(matches!(error, SettingsError::Loader(_)));
    assert_eq!(
        error.to_string(),
        format!(
            "Cannot load configuration file {}",
            providers_file.display()
        )
    );

    // 写入保持 2 空格缩进与结尾换行。
    let dir2 = home();
    let mut draft = provider_fields();
    draft["headers"] = json!({ "z-header": "1", "a-header": "2" });
    upsert_provider(dir2.path(), "fixture", &parse_draft(draft))
        .await
        .unwrap();
    let text = read_text(&moros_dir(&dir2).join("providers.json"));
    assert!(text.ends_with("}\n"));
    assert!(text.contains("\n  \"providers\": {\n"));
}

#[test]
fn public_types_and_reexports_are_usable() {
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), "Bearer x".to_string());
    let draft = ProviderDraft {
        api: Some(ProviderApi::ChatCompletions),
        base_url: Some("https://example.com/v1".to_string()),
        api_key: Some(String::new()),
        headers: Some(headers),
        timeout_ms: Some(120_000),
        models: Some(Vec::new()),
    };
    assert_eq!(draft.timeout_ms, Some(120_000));
    let value = serde_json::to_value(&draft).unwrap();
    assert_eq!(value["api"], "chat-completions");
    assert_eq!(value["baseUrl"], "https://example.com/v1");
}
