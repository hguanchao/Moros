use std::error::Error;
use std::fs;
use std::path::Path;

use moros_core::config::{
    AppConfig, ApprovalPolicy, ConfigKeyConflict, ConfigLoaderError, ConfigLoaderOptions,
    ConfigSkip, WorkStepDetail, load_config,
};

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn options(home: &Path, project_root: Option<&Path>) -> ConfigLoaderOptions {
    ConfigLoaderOptions {
        home_dir: home.to_path_buf(),
        project_root: project_root.map(Path::to_path_buf),
    }
}

const LOCAL_PROVIDERS: &str = r#"{
  "providers": {
    "local": {
      "api": "chat-completions",
      "baseUrl": "http://localhost:11434/v1",
      "apiKey": "",
      "models": [
        { "id": "qwen2.5", "maxTokens": 8192, "reasoning": false, "input": ["text"] }
      ]
    }
  }
}"#;

#[tokio::test]
async fn missing_files_yield_defaults_without_skips() {
    let home = tempfile::tempdir().unwrap();
    let loaded = load_config(&options(home.path(), None)).await.unwrap();

    assert_eq!(loaded.config, AppConfig::default());
    assert!(loaded.providers.providers.is_empty());
    assert!(loaded.skipped.is_empty());
}

#[tokio::test]
async fn missing_project_file_is_treated_as_empty() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();

    let loaded = load_config(&options(home.path(), Some(project.path())))
        .await
        .unwrap();

    assert_eq!(loaded.config, AppConfig::default());
    assert!(loaded.providers.providers.is_empty());
    assert!(loaded.skipped.is_empty());
}

#[tokio::test]
async fn loads_providers_and_normalizes_global_config() {
    let home = tempfile::tempdir().unwrap();
    let moros_dir = home.path().join(".moros");
    write_file(&moros_dir.join("providers.json"), LOCAL_PROVIDERS);
    write_file(
        &moros_dir.join("config.toml"),
        r#"provider = "local"
model = "qwen2.5"
approval = "yolo"

[ui]
font_size = 16
work_step_detail = "full"

[memory]
enabled = true
window_messages = 12

[compaction]
compact_at = 0.8

[unknown_group]
flag = true
"#,
    );

    let loaded = load_config(&options(home.path(), None)).await.unwrap();

    assert_eq!(loaded.config.provider.as_deref(), Some("local"));
    assert_eq!(loaded.config.model.as_deref(), Some("qwen2.5"));
    assert_eq!(loaded.config.approval, ApprovalPolicy::Yolo);
    assert_eq!(loaded.config.ui.font_size, 16);
    assert_eq!(loaded.config.ui.work_step_detail, WorkStepDetail::Full);
    assert!(loaded.config.memory.enabled);
    assert_eq!(loaded.config.memory.window_messages, 12);
    assert_eq!(loaded.config.compaction.compact_at, 0.8);

    let provider = loaded.providers.providers.get("local").unwrap();
    assert_eq!(provider.models.len(), 1);
    assert_eq!(provider.models[0].id, "qwen2.5");

    assert_eq!(
        loaded.skipped,
        [ConfigSkip {
            path: "unknown_group".to_string(),
            reason: "Unknown config key (stripped)".to_string(),
        }]
    );
}

#[tokio::test]
async fn project_overrides_global_with_deep_merge() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    write_file(
        &home.path().join(".moros").join("config.toml"),
        r#"provider = "global"
model = "global-model"

[limits]
max_turns = 4
review_timeout_sec = 120
maxParallelToolCalls = 2

[retry]
maxRetries = 5
maxDelayMs = 200

[trusts]
"/global" = true
"/both" = true
"#,
    );
    write_file(
        &project.path().join(".moros").join("project.toml"),
        r#"model = "project-model"

[limits]
maxTurns = 9
reviewTimeoutSec = 30

[retry]
max_retries = 2

[trusts]
"/project" = true
"/both" = false
"#,
    );

    let loaded = load_config(&options(home.path(), Some(project.path())))
        .await
        .unwrap();

    assert_eq!(loaded.config.provider.as_deref(), Some("global"));
    assert_eq!(loaded.config.model.as_deref(), Some("project-model"));
    assert_eq!(loaded.config.limits.max_turns, 9);
    assert_eq!(loaded.config.limits.review_timeout_sec, 30);
    assert_eq!(loaded.config.limits.max_parallel_tool_calls, 2);
    assert_eq!(loaded.config.retry.max_retries, 2);
    assert_eq!(loaded.config.retry.max_delay_ms, 200);
    assert_eq!(
        loaded
            .config
            .trusts
            .as_ref()
            .and_then(|trusts| trusts.get("/global")),
        Some(&true)
    );
    assert_eq!(
        loaded
            .config
            .trusts
            .as_ref()
            .and_then(|trusts| trusts.get("/both")),
        Some(&false)
    );
    assert_eq!(
        loaded
            .config
            .trusts
            .as_ref()
            .and_then(|trusts| trusts.get("/project")),
        Some(&true)
    );
    assert!(loaded.skipped.is_empty());
}

#[tokio::test]
async fn project_mcp_servers_are_ignored_and_reported() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    write_file(
        &home.path().join(".moros").join("config.toml"),
        r#"provider = "local"
model = "main"

[mcp_servers.global]
command = "node"
args = ["server.mjs"]
"#,
    );
    write_file(
        &project.path().join(".moros").join("project.toml"),
        r#"[mcp_servers.project]
command = "node"
"#,
    );

    let loaded = load_config(&options(home.path(), Some(project.path())))
        .await
        .unwrap();

    assert_eq!(loaded.config.mcp_servers.len(), 1);
    let server = &loaded.config.mcp_servers[0];
    assert_eq!(server.name, "global");
    assert_eq!(server.command.as_deref(), Some("node"));
    assert_eq!(server.args, vec!["server.mjs".to_string()]);
    assert_eq!(
        loaded.skipped,
        [ConfigSkip {
            path: "mcp_servers".to_string(),
            reason: "MCP servers are user-level only; a project config cannot add or replace them"
                .to_string(),
        }]
    );
}

#[tokio::test]
async fn skipped_order_is_providers_then_config_then_project_mcp() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    write_file(
        &home.path().join(".moros").join("providers.json"),
        r#"{
  "providers": {
    "bad": {
      "api": "chat-completions",
      "baseUrl": "ftp://provider.example/v1",
      "models": []
    },
    "good": {
      "api": "chat-completions",
      "baseUrl": "http://localhost:11434/v1",
      "models": []
    }
  }
}"#,
    );
    write_file(
        &home.path().join(".moros").join("config.toml"),
        r#"unknown_top = 1
[mcp_servers.user]
command = "node"
"#,
    );
    write_file(
        &project.path().join(".moros").join("project.toml"),
        r#"approval = "ask"
[mcp_servers.project]
command = "node"
"#,
    );

    let loaded = load_config(&options(home.path(), Some(project.path())))
        .await
        .unwrap();

    let paths: Vec<_> = loaded
        .skipped
        .iter()
        .map(|skip| skip.path.as_str())
        .collect();
    assert_eq!(paths, ["providers.bad", "unknown_top", "mcp_servers"]);
    assert_eq!(loaded.config.mcp_servers.len(), 1);
    assert_eq!(loaded.config.mcp_servers[0].name, "user");
    assert!(loaded.providers.providers.contains_key("good"));
    assert!(!loaded.providers.providers.contains_key("bad"));
}

#[tokio::test]
async fn corrupt_providers_json_reports_path_and_source() {
    let home = tempfile::tempdir().unwrap();
    let providers_path = home.path().join(".moros").join("providers.json");
    write_file(&providers_path, "{");

    let error = load_config(&options(home.path(), None)).await.unwrap_err();

    assert!(matches!(
        &error,
        ConfigLoaderError::CannotLoadProviders { path, .. } if path == &providers_path
    ));
    assert_eq!(
        error.to_string(),
        format!(
            "Cannot load configuration file {}",
            providers_path.display()
        )
    );
    assert!(error.source().is_some());
}

#[tokio::test]
async fn unreadable_providers_path_reports_load_error() {
    let home = tempfile::tempdir().unwrap();
    let providers_path = home.path().join(".moros").join("providers.json");
    fs::create_dir_all(&providers_path).unwrap();

    let error = load_config(&options(home.path(), None)).await.unwrap_err();

    assert!(matches!(
        &error,
        ConfigLoaderError::CannotLoadProviders { path, .. } if path == &providers_path
    ));
    assert_eq!(
        error.to_string(),
        format!(
            "Cannot load configuration file {}",
            providers_path.display()
        )
    );
    assert!(error.source().is_some());
}

#[tokio::test]
async fn invalid_providers_shape_is_rejected_after_reading() {
    let home = tempfile::tempdir().unwrap();
    write_file(
        &home.path().join(".moros").join("providers.json"),
        r#"{"providers": []}"#,
    );

    let error = load_config(&options(home.path(), None)).await.unwrap_err();

    assert!(matches!(&error, ConfigLoaderError::Schema(_)));
    assert_eq!(
        error.to_string(),
        "providers.json must contain an object field `providers`"
    );
    assert!(error.source().is_none());
}

#[tokio::test]
async fn invalid_global_toml_reports_path_and_source() {
    let home = tempfile::tempdir().unwrap();
    let config_path = home.path().join(".moros").join("config.toml");
    write_file(&config_path, "provider = ");

    let error = load_config(&options(home.path(), None)).await.unwrap_err();

    assert!(matches!(
        &error,
        ConfigLoaderError::InvalidToml { path, .. } if path == &config_path
    ));
    assert_eq!(
        error.to_string(),
        format!("Invalid TOML configuration in {}", config_path.display())
    );
    assert!(error.source().is_some());
}

#[tokio::test]
async fn invalid_project_toml_reports_project_path() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().join(".moros").join("project.toml");
    write_file(&project_path, "[limits\nmaxTurns = 1");

    let error = load_config(&options(home.path(), Some(project.path())))
        .await
        .unwrap_err();

    assert!(matches!(
        &error,
        ConfigLoaderError::InvalidToml { path, .. } if path == &project_path
    ));
    assert_eq!(
        error.to_string(),
        format!("Invalid TOML configuration in {}", project_path.display())
    );
    assert!(error.source().is_some());
}

#[tokio::test]
async fn unreadable_config_path_reports_read_error() {
    let home = tempfile::tempdir().unwrap();
    let config_path = home.path().join(".moros").join("config.toml");
    fs::create_dir_all(&config_path).unwrap();

    let error = load_config(&options(home.path(), None)).await.unwrap_err();

    assert!(matches!(
        &error,
        ConfigLoaderError::CannotReadConfig { path, .. } if path == &config_path
    ));
    assert_eq!(
        error.to_string(),
        format!("Cannot read configuration file {}", config_path.display())
    );
    assert!(error.source().is_some());
}

#[tokio::test]
async fn key_conflicts_surface_during_loading() {
    let home = tempfile::tempdir().unwrap();
    write_file(
        &home.path().join(".moros").join("config.toml"),
        r#"reasoning_effort = "high"
reasoningEffort = "low"
"#,
    );

    let error = load_config(&options(home.path(), None)).await.unwrap_err();

    let ConfigLoaderError::ConfigKeyConflict(ConfigKeyConflict {
        path,
        previous,
        current,
    }) = &error
    else {
        panic!("expected key conflict, got {error:?}");
    };
    assert_eq!(path, "reasoningEffort");
    assert_eq!(previous, "reasoning_effort");
    assert_eq!(current, "reasoningEffort");
    assert_eq!(
        error.to_string(),
        "Conflicting config keys at reasoningEffort: reasoning_effort and reasoningEffort"
    );
    assert!(error.source().is_some());
}

#[tokio::test]
async fn schema_validation_errors_propagate() {
    let home = tempfile::tempdir().unwrap();
    write_file(
        &home.path().join(".moros").join("config.toml"),
        r#"approval = "never""#,
    );

    let error = load_config(&options(home.path(), None)).await.unwrap_err();

    assert!(matches!(&error, ConfigLoaderError::Schema(_)));
    assert!(!error.to_string().is_empty());
    assert!(error.source().is_none());
}
