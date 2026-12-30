use super::*;

fn serve_models_once(body: &str) -> (String, std::thread::JoinHandle<String>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut raw = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let read = stream.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&buffer[..read]);
            if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let request = String::from_utf8_lossy(&raw).to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).unwrap();
        stream.flush().unwrap();
        request
    });
    (format!("http://{address}/v1"), handle)
}

#[test]
fn workspace_target_serializes_to_contract_shape() {
    assert_eq!(
        serde_json::to_value(WorkspaceTarget::Tasks).unwrap(),
        serde_json::json!({ "kind": "tasks" })
    );
}

#[tokio::test]
async fn initialize_returns_tasks_snapshot_and_filters_task_root_from_recent() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let task_root = create_task_workspace(&documents).await.unwrap();
    let other_root = temp.path().join("other-project");
    std::fs::create_dir_all(&other_root).unwrap();
    let other_root = other_root.to_string_lossy().into_owned();
    std::fs::write(
        user_data.join("desktop-state.json"),
        serde_json::to_vec(&serde_json::json!({
            "recentProjects": [
                { "root": task_root, "name": "Moros", "lastOpenedAt": "2026-12-22T00:00:00.000Z" },
                { "root": other_root, "name": "other-project", "lastOpenedAt": "2026-12-21T00:00:00.000Z" }
            ],
            "sidebarWidth": 301,
            "panelWidth": 333,
            "pinnedSessionIds": ["session-1"]
        }))
        .unwrap(),
    )
    .unwrap();

    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    let snapshot = host.initialize().await.unwrap();

    assert_eq!(snapshot.version, VERSION);
    assert_eq!(snapshot.platform, platform_name());
    assert_eq!(snapshot.task_root, task_root);
    assert_eq!(snapshot.sidebar_width, 301);
    assert_eq!(snapshot.panel_width, 333);
    assert_eq!(snapshot.pinned_session_ids, vec!["session-1".to_owned()]);
    assert_eq!(snapshot.recent_projects.len(), 1);
    assert_eq!(snapshot.recent_projects[0].root, other_root);

    let project = snapshot.project.as_ref().unwrap();
    assert_eq!(project.root, task_root);
    assert_eq!(project.roots, vec![task_root.clone()]);
    assert_eq!(project.name, "Moros");
    assert_eq!(project.target, WorkspaceTarget::Tasks);
    assert_eq!(project.recent_projects.len(), 1);
    assert!(!project.trust.required);
    assert_eq!(project.trust.decision, Some(true));
    assert!(project.models.providers.is_empty());
    assert!(project.skills.is_empty());
    assert!(project.mcp.is_empty());
    assert_eq!(
        project.config,
        Some(ProjectConfigView {
            provider: None,
            model: None,
            reasoning_effort: ReasoningEffort::Off,
            approval: ApprovalPolicy::Ask,
        })
    );

    let value = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(value["taskRoot"], task_root);
    assert_eq!(
        value["recentProjects"][0]["lastOpenedAt"],
        "2026-12-21T00:00:00.000Z"
    );
    assert_eq!(
        value["project"]["target"],
        serde_json::json!({ "kind": "tasks" })
    );
    assert_eq!(
        value["project"]["trust"]["skillDirectories"],
        serde_json::json!([])
    );
    assert_eq!(value["project"]["config"]["reasoningEffort"], "off");
    assert_eq!(value["project"]["config"]["approval"], "ask");
}

#[tokio::test]
async fn user_instructions_returns_empty_snapshot_and_preserves_oversized_status() {
    const MAX_BYTES: usize = 32 * 1024;
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    })
    .await
    .unwrap();
    let path = home.join(".moros").join("AGENTS.md");

    let initial = host.user_instructions().await.unwrap();
    assert_eq!(initial.content, "");
    assert_eq!(initial.revision, None);
    assert!(!initial.oversized);
    assert_eq!(initial.max_bytes, MAX_BYTES);
    assert!(!path.exists());

    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "使用中文回答。\n").unwrap();
    let loaded = host.user_instructions().await.unwrap();
    let revision = loaded.revision.clone().unwrap();
    assert_eq!(loaded.content, "使用中文回答。\n");
    assert_eq!(revision.len(), 64);
    assert!(
        revision
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    );
    assert!(!loaded.oversized);
    assert_eq!(loaded.max_bytes, MAX_BYTES);
    assert_eq!(
        serde_json::to_value(&loaded).unwrap(),
        serde_json::json!({
            "content": "使用中文回答。\n",
            "revision": revision,
            "oversized": false,
            "maxBytes": MAX_BYTES
        })
    );

    std::fs::write(&path, "x".repeat(MAX_BYTES + 1)).unwrap();
    let oversized = host.user_instructions().await.unwrap();
    assert_eq!(oversized.content, "");
    assert_eq!(oversized.revision, None);
    assert!(oversized.oversized);
    assert_eq!(oversized.max_bytes, MAX_BYTES);

    std::fs::write(&path, [0xff]).unwrap();
    let error = host.user_instructions().await.unwrap_err();
    assert_eq!(error.code, None);
    assert_eq!(error.message, "个性化指令文件不是有效的 UTF-8 文本");
}

#[tokio::test]
async fn user_instructions_save_enforces_revision_and_ipc_input_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    })
    .await
    .unwrap();
    let path = home.join(".moros").join("AGENTS.md");

    let initial = host
        .user_instructions_save("中文规则\n", None)
        .await
        .unwrap();
    let first_revision = initial.revision.clone().unwrap();
    assert_eq!(initial.content, "中文规则\n");
    assert_eq!(first_revision.len(), 64);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "中文规则\n");

    let updated = host
        .user_instructions_save("更新规则\n", Some(&first_revision))
        .await
        .unwrap();
    let latest_revision = updated.revision.clone().unwrap();
    assert_eq!(updated.content, "更新规则\n");
    assert_ne!(latest_revision, first_revision);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

    for expected_revision in [Some(first_revision.as_str()), None] {
        let conflict = host
            .user_instructions_save("stale", expected_revision)
            .await
            .unwrap_err();
        assert_eq!(conflict.code.as_deref(), Some("user-instructions-conflict"));
        assert_eq!(
            conflict.message,
            "个性化指令文件已在其他位置修改，请重新加载后再保存"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");
    }

    let too_large_bytes = "中".repeat(11_000);
    let too_large = host
        .user_instructions_save(&too_large_bytes, Some(&latest_revision))
        .await
        .unwrap_err();
    assert_eq!(too_large.code, None);
    assert_eq!(too_large.message, "个性化指令不能超过 32 KiB");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

    let too_many_units = "x".repeat(40_001);
    let too_long = host
        .user_instructions_save(&too_many_units, Some(&latest_revision))
        .await
        .unwrap_err();
    assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
    assert_eq!(too_long.message, "content must be at most 40000 characters");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "更新规则\n");

    for invalid_revision in [
        "abc".to_owned(),
        "A".repeat(64),
        "a".repeat(63),
        "a".repeat(65),
    ] {
        let error = host
            .user_instructions_save("rules", Some(&invalid_revision))
            .await
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert_eq!(
            error.message,
            "expectedRevision must be a 64-character lowercase hex string"
        );
    }

    let oversized_existing = "x".repeat(32 * 1024 + 1);
    std::fs::write(&path, &oversized_existing).unwrap();
    let existing = host.user_instructions_save("new", None).await.unwrap_err();
    assert_eq!(existing.code, None);
    assert_eq!(
        existing.message,
        "现有个性化指令超过 32 KiB，请在外部缩减后重新载入"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), oversized_existing);
}

#[tokio::test]
async fn workspace_defaults_merges_project_config_with_trust_and_resolves_targets() {
    const PROVIDERS: &str = r#"{
  "providers": {
"fake": {
  "api": "chat-completions",
  "baseUrl": "https://fake.test/v1",
  "apiKey": "secret-key",
  "models": [
    { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"], "contextWindow": 8000 },
    {
      "id": "fake-model-2",
      "name": "Fake Two",
      "maxTokens": 2000,
      "reasoning": true,
      "reasoningEfforts": ["minimal", "high"],
      "input": ["text", "image"],
      "capabilities": ["structured-output"],
      "contextWindow": 16000
    }
  ]
}
  }
}"#;
    const PROJECT_CONFIG: &str = "provider = \"fake\"\nmodel = \"fake-model-2\"\napproval = \"auto\"\nreasoning_effort = \"high\"\n";

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    let trusted_project = temp.path().join("trusted-project");
    let untrusted_project = temp.path().join("untrusted-project");
    for project in [&trusted_project, &untrusted_project] {
        std::fs::create_dir_all(project.join(".moros")).unwrap();
        std::fs::write(project.join(".moros/project.toml"), PROJECT_CONFIG).unwrap();
    }
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(home.join(".moros/providers.json"), PROVIDERS).unwrap();
    let trusted_key =
        serde_json::to_string(&normalize_project_root(&trusted_project).to_string_lossy()).unwrap();
    std::fs::write(
        home.join(".moros/config.toml"),
        format!(
            "provider = \"fake\"\nmodel = \"fake-model\"\napproval = \"yolo\"\n\n[trusts]\n{trusted_key} = true\n"
        ),
    )
    .unwrap();
    let task_root = create_task_workspace(&documents).await.unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let trusted = host
        .workspace_defaults(WorkspaceTarget::Project {
            root: trusted_project.to_string_lossy().into_owned(),
            roots: None,
        })
        .await
        .unwrap();
    assert_eq!(
        trusted,
        ProjectConfigView {
            provider: Some("fake".to_owned()),
            model: Some("fake-model-2".to_owned()),
            reasoning_effort: ReasoningEffort::High,
            approval: ApprovalPolicy::Auto,
        }
    );
    assert_eq!(
        serde_json::to_value(&trusted).unwrap(),
        serde_json::json!({
            "provider": "fake",
            "model": "fake-model-2",
            "reasoningEffort": "high",
            "approval": "auto"
        })
    );

    let untrusted = host
        .workspace_defaults(WorkspaceTarget::Project {
            root: untrusted_project.to_string_lossy().into_owned(),
            roots: None,
        })
        .await
        .unwrap();
    assert_eq!(
        untrusted,
        ProjectConfigView {
            provider: Some("fake".to_owned()),
            model: Some("fake-model".to_owned()),
            reasoning_effort: ReasoningEffort::Off,
            approval: ApprovalPolicy::Yolo,
        }
    );
    assert_eq!(
        host.workspace_defaults(WorkspaceTarget::Tasks)
            .await
            .unwrap(),
        untrusted
    );

    let missing = host
        .workspace_defaults(WorkspaceTarget::Project {
            root: temp
                .path()
                .join("missing-project")
                .to_string_lossy()
                .into_owned(),
            roots: None,
        })
        .await
        .unwrap_err();
    assert_eq!(missing.code.as_deref(), Some("invalid-project"));
    assert_eq!(missing.message, "The project folder is not accessible");

    let task_as_project = host
        .workspace_defaults(WorkspaceTarget::Project {
            root: task_root,
            roots: None,
        })
        .await
        .unwrap_err();
    assert_eq!(task_as_project.code.as_deref(), Some("invalid-project"));
    assert_eq!(
        task_as_project.message,
        "The tasks workspace cannot be selected as a project"
    );
}

#[tokio::test]
async fn update_settings_validates_patch_model_reference_and_invalidates_config_cache() {
    const PROVIDERS: &str = r#"{
  "providers": {
"fake": {
  "api": "chat-completions",
  "baseUrl": "https://fake.test/v1",
  "apiKey": "secret-key",
  "models": [
    { "id": "fake-model", "maxTokens": 1000, "reasoning": false, "input": ["text"] },
    { "id": "fake-model-2", "maxTokens": 2000, "reasoning": true, "input": ["text"] }
  ]
}
  }
}"#;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(home.join(".moros").join("providers.json"), PROVIDERS).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home,
    })
    .await
    .unwrap();

    let before = host.config_summary().await.unwrap();
    assert_eq!(before.provider, None);
    assert_eq!(before.reasoning_effort, ReasoningEffort::Off);

    for (patch, code, message) in [
        (
            serde_json::json!({ "bogus": 1 }),
            Some("invalid-request"),
            Some("Unrecognized key: \"bogus\""),
        ),
        (
            serde_json::json!({ "limits": { "maxParallelToolCalls": 0 } }),
            Some("invalid-request"),
            Some("Too small at limits.maxParallelToolCalls: expected number to be >=1"),
        ),
        (
            serde_json::json!({ "provider": "fake" }),
            None,
            Some("provider and model must be updated together"),
        ),
        (
            serde_json::json!({ "model": "fake-model" }),
            None,
            Some("provider and model must be updated together"),
        ),
        (
            serde_json::json!({ "provider": "missing", "model": "fake-model" }),
            None,
            Some("Unknown provider: missing"),
        ),
        (
            serde_json::json!({ "provider": "fake", "model": "missing" }),
            None,
            Some("Unknown model: fake/missing"),
        ),
    ] {
        let error = host.update_settings(&patch).await.unwrap_err();
        assert_eq!(error.code.as_deref(), code, "patch: {patch}");
        if let Some(message) = message {
            assert_eq!(error.message, message, "patch: {patch}");
        }
    }
    assert!(!config_path.exists());
    assert_eq!(host.config_summary().await.unwrap().provider, None);

    let updated = host
        .update_settings(&serde_json::json!({
            "provider": "fake",
            "model": "fake-model-2",
            "reasoningEffort": "high",
            "approval": "auto",
            "shellPath": null,
            "ui": {
                "theme": "dark",
                "language": "zh-CN",
                "notify": "bell",
                "fontSize": 16,
                "workStepDetail": "detailed"
            },
            "limits": {
                "maxTurns": 12,
                "spillThreshold": 4096,
                "streamIdleTimeoutSec": 45.5,
                "maxParallelToolCalls": 4
            },
            "retry": { "maxRetries": 3, "maxDelayMs": 1500 },
            "memory": {
                "enabled": true,
                "mode": "incremental",
                "windowMessages": 40,
                "maxInjectChars": 4096
            },
            "lsp": { "enabled": true, "requestTimeoutMs": 2000, "maxResults": 50 },
            "compaction": { "compactAt": 0.75, "keepRecent": 0.25, "summaryTimeoutSec": 30 }
        }))
        .await
        .unwrap();
    let value = serde_json::to_value(&updated).unwrap();
    assert_eq!(value["config"]["provider"], "fake");
    assert_eq!(value["config"]["model"], "fake-model-2");
    assert_eq!(value["config"]["reasoningEffort"], "high");
    assert_eq!(value["config"]["approval"], "auto");
    assert_eq!(value["config"]["ui"]["theme"], "dark");
    assert_eq!(value["config"]["ui"]["language"], "zh-CN");
    assert_eq!(value["config"]["ui"]["notify"], "bell");
    assert_eq!(value["config"]["ui"]["fontSize"], 16);
    assert_eq!(value["config"]["ui"]["workStepDetail"], "detailed");
    assert_eq!(value["config"]["limits"]["maxTurns"], 12);
    assert_eq!(value["config"]["limits"]["spillThreshold"], 4096);
    assert_eq!(value["config"]["limits"]["streamIdleTimeoutSec"], 45.5);
    assert_eq!(value["config"]["limits"]["maxParallelToolCalls"], 4);
    assert_eq!(value["config"]["retry"]["maxRetries"], 3);
    assert_eq!(value["config"]["retry"]["maxDelayMs"], 1500);
    assert_eq!(value["config"]["memory"]["windowMessages"], 40);
    assert_eq!(value["config"]["memory"]["maxInjectChars"], 4096);
    assert_eq!(value["config"]["lsp"]["requestTimeoutMs"], 2000);
    assert_eq!(value["config"]["lsp"]["maxResults"], 50);
    assert_eq!(value["config"]["compaction"]["compactAt"], 0.75);
    assert_eq!(value["config"]["compaction"]["keepRecent"], 0.25);
    assert_eq!(value["config"]["compaction"]["summaryTimeoutSec"], 30.0);
    let written = std::fs::read_to_string(&config_path).unwrap();
    assert!(written.contains("provider = \"fake\""));
    assert!(written.contains("model = \"fake-model-2\""));
    assert!(written.contains("reasoning_effort = \"high\""));
    assert!(written.contains("font_size = 16"));

    let after = host.config_summary().await.unwrap();
    assert_eq!(after.provider.as_deref(), Some("fake"));
    assert_eq!(after.model.as_deref(), Some("fake-model-2"));
    assert_eq!(after.reasoning_effort, ReasoningEffort::High);
    assert_eq!(after.approval, ApprovalPolicy::Auto);
    assert!(
        host.settings().await.unwrap().providers[0]
            .api_key
            .display
            .contains("***")
    );
}

#[tokio::test]
async fn upsert_provider_validates_name_and_draft_and_preserves_secret() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home,
    })
    .await
    .unwrap();

    let empty_name = host
        .upsert_provider("", &serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(empty_name.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty_name.message, "Provider name must not be empty");

    let long_name = "x".repeat(101);
    let long = host
        .upsert_provider(&long_name, &serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(long.code.as_deref(), Some("invalid-request"));
    assert_eq!(long.message, "Provider name must be at most 100 characters");

    let blank_name = host
        .upsert_provider("   ", &serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(blank_name.code, None);
    assert_eq!(blank_name.message, "Provider name must not be empty");

    for (draft, message) in [
        (
            serde_json::json!(null),
            Some("Invalid input: expected object"),
        ),
        (
            serde_json::json!({ "bogus": 1 }),
            Some("Unrecognized key: \"bogus\""),
        ),
        (
            serde_json::json!({ "baseUrl": "ftp://fixture.example/v1" }),
            Some("baseUrl must use HTTP or HTTPS"),
        ),
    ] {
        let error = host.upsert_provider("fixture", &draft).await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        if let Some(message) = message {
            assert_eq!(error.message, message, "draft: {draft}");
        }
    }

    let invalid_api = host
        .upsert_provider("fixture", &serde_json::json!({ "api": "unknown" }))
        .await
        .unwrap_err();
    assert_eq!(invalid_api.code.as_deref(), Some("invalid-request"));
    assert!(invalid_api.message.contains("Invalid option at api"));

    let missing_fields = host
        .upsert_provider("unconfigured", &serde_json::json!({ "models": [] }))
        .await
        .unwrap_err();
    assert_eq!(missing_fields.code, None);
    assert!(
        missing_fields
            .message
            .starts_with("Invalid provider unconfigured:")
    );
    assert!(!providers_path.exists());

    let created = host
        .upsert_provider(
            "fixture",
            &serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "https://fixture.example/v1",
                "apiKey": "secret-key",
                "headers": { "Authorization": "Bearer secret", "X-Normal": "visible" },
                "timeoutMs": 60_000,
                "models": [
                    { "id": "sample", "maxTokens": 1000, "reasoning": true, "input": ["text"] },
                    { "id": "second", "maxTokens": 2000, "reasoning": false, "input": ["text"] }
                ]
            }),
        )
        .await
        .unwrap();
    let provider = created
        .providers
        .iter()
        .find(|provider| provider.name == "fixture")
        .unwrap();
    assert_eq!(provider.api_key.display, "***");
    assert_eq!(provider.timeout_ms, 60_000);
    let headers = provider.headers.as_ref().unwrap();
    assert_eq!(
        headers.get("Authorization").map(String::as_str),
        Some("***")
    );
    assert_eq!(headers.get("X-Normal").map(String::as_str), Some("visible"));
    assert_eq!(
        provider
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["sample", "second"]
    );
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");
    assert_eq!(raw["providers"]["fixture"]["timeoutMs"], 60_000);

    let preserved = host
        .upsert_provider(
            "fixture",
            &serde_json::json!({ "apiKey": "***", "timeoutMs": 45_000 }),
        )
        .await
        .unwrap();
    let provider = preserved
        .providers
        .iter()
        .find(|provider| provider.name == "fixture")
        .unwrap();
    assert_eq!(provider.api_key.display, "***");
    assert_eq!(provider.timeout_ms, 45_000);
    assert_eq!(provider.models.len(), 2);
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");
    assert_eq!(
        raw["providers"]["fixture"]["headers"]["Authorization"],
        "Bearer secret"
    );

    host.update_settings(&serde_json::json!({
        "provider": "fixture",
        "model": "sample"
    }))
    .await
    .unwrap();
    let before = host.config_summary().await.unwrap();
    assert_eq!(before.provider.as_deref(), Some("fixture"));
    assert_eq!(before.model.as_deref(), Some("sample"));

    let cleared = host
        .upsert_provider(
            "fixture",
            &serde_json::json!({ "apiKey": "***", "models": [] }),
        )
        .await
        .unwrap();
    let provider = cleared
        .providers
        .iter()
        .find(|provider| provider.name == "fixture")
        .unwrap();
    assert_eq!(provider.api_key.display, "***");
    assert_eq!(provider.timeout_ms, 120_000);
    assert!(provider.models.is_empty());
    assert_eq!(cleared.config.provider, None);
    assert_eq!(cleared.config.model, None);
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(raw["providers"]["fixture"]["apiKey"], "secret-key");
    assert_eq!(raw["providers"]["fixture"]["timeoutMs"], 120_000);
    assert_eq!(raw["providers"]["fixture"]["models"], serde_json::json!([]));
    let after = host.config_summary().await.unwrap();
    assert_eq!(after.provider, None);
    assert_eq!(after.model, None);
    let catalog = host.list_models().await.unwrap();
    assert_eq!(catalog.providers.len(), 1);
    assert_eq!(catalog.providers[0].name, "fixture");
    assert!(catalog.providers[0].models.is_empty());
}

#[tokio::test]
async fn delete_provider_validates_name_and_clears_stale_default() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let config_path = home.join(".moros").join("config.toml");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home,
    })
    .await
    .unwrap();

    for (name, model) in [("other", "other-model"), ("fixture", "sample")] {
        host.upsert_provider(
            name,
            &serde_json::json!({
                "api": "chat-completions",
                "baseUrl": format!("https://{name}.example/v1"),
                "apiKey": format!("{name}-key"),
                "models": [
                    { "id": model, "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                ]
            }),
        )
        .await
        .unwrap();
    }
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        raw["providers"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["other", "fixture"]
    );
    host.update_settings(&serde_json::json!({
        "provider": "fixture",
        "model": "sample"
    }))
    .await
    .unwrap();
    assert_eq!(
        host.config_summary().await.unwrap().provider.as_deref(),
        Some("fixture")
    );

    let empty_name = host.delete_provider("").await.unwrap_err();
    assert_eq!(empty_name.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty_name.message, "Provider name must not be empty");

    let long_name = host.delete_provider(&"x".repeat(101)).await.unwrap_err();
    assert_eq!(long_name.code.as_deref(), Some("invalid-request"));
    assert_eq!(
        long_name.message,
        "Provider name must be at most 100 characters"
    );

    let blank_name = host.delete_provider("   ").await.unwrap_err();
    assert_eq!(blank_name.code, None);
    assert_eq!(blank_name.message, "Unknown provider:    ");

    for unknown in ["missing", "fixture "] {
        let error = host.delete_provider(unknown).await.unwrap_err();
        assert_eq!(error.code, None);
        assert_eq!(error.message, format!("Unknown provider: {unknown}"));
    }
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        raw["providers"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["other", "fixture"]
    );

    let deleted = host.delete_provider("fixture").await.unwrap();
    assert_eq!(deleted.providers.len(), 1);
    assert_eq!(deleted.providers[0].name, "other");
    assert_eq!(deleted.providers[0].api_key.display, "***");
    assert_eq!(deleted.providers[0].models[0].id, "other-model");
    assert_eq!(deleted.config.provider, None);
    assert_eq!(deleted.config.model, None);
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        raw["providers"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["other"]
    );
    assert!(raw["providers"].get("fixture").is_none());
    let written = std::fs::read_to_string(&config_path).unwrap_or_default();
    assert!(!written.contains("provider ="));
    assert!(!written.contains("model ="));

    let summary = host.config_summary().await.unwrap();
    assert_eq!(summary.provider, None);
    assert_eq!(summary.model, None);
    let catalog = host.list_models().await.unwrap();
    assert_eq!(catalog.providers.len(), 1);
    assert_eq!(catalog.providers[0].name, "other");
    assert_eq!(catalog.providers[0].models[0].id, "other-model");

    let again = host.delete_provider("fixture").await.unwrap_err();
    assert_eq!(again.code, None);
    assert_eq!(again.message, "Unknown provider: fixture");
}

#[tokio::test]
async fn rename_provider_validates_and_migrates_active_provider() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let config_path = home.join(".moros").join("config.toml");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home,
    })
    .await
    .unwrap();

    host.upsert_provider(
        "other",
        &serde_json::json!({
            "api": "chat-completions",
            "baseUrl": "https://other.example/v1",
            "apiKey": "other-key",
            "models": [
                { "id": "other-model", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
            ]
        }),
    )
    .await
    .unwrap();
    host.upsert_provider(
        "fixture",
        &serde_json::json!({
            "api": "chat-completions",
            "baseUrl": "https://fixture.example/v1",
            "apiKey": "fixture-key",
            "headers": { "Authorization": "Bearer secret", "X-Normal": "visible" },
            "timeoutMs": 60_000,
            "models": [
                { "id": "fixture-model", "maxTokens": 2000, "reasoning": true, "input": ["text"] }
            ]
        }),
    )
    .await
    .unwrap();
    host.update_settings(&serde_json::json!({
        "provider": "fixture",
        "model": "fixture-model"
    }))
    .await
    .unwrap();
    assert_eq!(
        host.config_summary().await.unwrap().provider.as_deref(),
        Some("fixture")
    );

    let empty_from = host.rename_provider("", "x").await.unwrap_err();
    assert_eq!(empty_from.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty_from.message, "Provider name must not be empty");

    let empty_to = host.rename_provider("fixture", "").await.unwrap_err();
    assert_eq!(empty_to.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty_to.message, "Provider name must not be empty");

    let long_from = host
        .rename_provider(&"x".repeat(101), "x")
        .await
        .unwrap_err();
    assert_eq!(long_from.code.as_deref(), Some("invalid-request"));
    assert_eq!(
        long_from.message,
        "Provider name must be at most 100 characters"
    );

    let long_to = host
        .rename_provider("fixture", &"x".repeat(101))
        .await
        .unwrap_err();
    assert_eq!(long_to.code.as_deref(), Some("invalid-request"));
    assert_eq!(
        long_to.message,
        "Provider name must be at most 100 characters"
    );

    let blank_to = host.rename_provider("fixture", "   ").await.unwrap_err();
    assert_eq!(blank_to.code, None);
    assert_eq!(blank_to.message, "Provider name must not be empty");

    let unknown = host.rename_provider("missing", "x").await.unwrap_err();
    assert_eq!(unknown.code, None);
    assert_eq!(unknown.message, "Unknown provider: missing");

    let conflict = host
        .rename_provider("fixture", " other ")
        .await
        .unwrap_err();
    assert_eq!(conflict.code, None);
    assert_eq!(conflict.message, "Provider other already exists");

    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        raw["providers"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["other", "fixture"]
    );
    assert_eq!(raw["providers"]["fixture"]["apiKey"], "fixture-key");
    let summary = host.config_summary().await.unwrap();
    assert_eq!(summary.provider.as_deref(), Some("fixture"));
    assert_eq!(summary.model.as_deref(), Some("fixture-model"));

    let renamed = host.rename_provider("fixture", "  alpha  ").await.unwrap();
    assert_eq!(
        renamed
            .providers
            .iter()
            .map(|provider| provider.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "other"]
    );
    assert_eq!(renamed.config.provider.as_deref(), Some("alpha"));
    assert_eq!(renamed.config.model.as_deref(), Some("fixture-model"));
    let provider = renamed
        .providers
        .iter()
        .find(|provider| provider.name == "alpha")
        .unwrap();
    assert_eq!(provider.api_key.display, "***");
    assert_eq!(provider.timeout_ms, 60_000);
    assert_eq!(
        provider
            .headers
            .as_ref()
            .and_then(|headers| headers.get("Authorization"))
            .map(String::as_str),
        Some("***")
    );
    assert_eq!(
        provider
            .headers
            .as_ref()
            .and_then(|headers| headers.get("X-Normal"))
            .map(String::as_str),
        Some("visible")
    );
    assert_eq!(provider.models.len(), 1);
    assert_eq!(provider.models[0].id, "fixture-model");

    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        raw["providers"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["other", "alpha"]
    );
    assert!(raw["providers"].get("fixture").is_none());
    assert_eq!(raw["providers"]["alpha"]["apiKey"], "fixture-key");
    assert_eq!(raw["providers"]["alpha"]["timeoutMs"], 60_000);
    assert_eq!(
        raw["providers"]["alpha"]["headers"]["Authorization"],
        "Bearer secret"
    );
    assert_eq!(raw["providers"]["alpha"]["headers"]["X-Normal"], "visible");
    assert_eq!(
        raw["providers"]["alpha"]["models"][0]["id"],
        "fixture-model"
    );
    let written = std::fs::read_to_string(&config_path).unwrap_or_default();
    assert!(written.contains("provider = \"alpha\""));
    assert!(written.contains("model = \"fixture-model\""));
    assert!(!written.contains("provider = \"fixture\""));

    let summary = host.config_summary().await.unwrap();
    assert_eq!(summary.provider.as_deref(), Some("alpha"));
    assert_eq!(summary.model.as_deref(), Some("fixture-model"));
    let catalog = host.list_models().await.unwrap();
    assert_eq!(
        catalog
            .providers
            .iter()
            .map(|provider| provider.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "other"]
    );
    assert_eq!(catalog.providers[0].models[0].id, "fixture-model");

    let conflict = host.rename_provider("other", " alpha ").await.unwrap_err();
    assert_eq!(conflict.code, None);
    assert_eq!(conflict.message, "Provider alpha already exists");

    let same_name = host.rename_provider("other", " other ").await.unwrap();
    assert_eq!(
        same_name
            .providers
            .iter()
            .map(|provider| provider.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "other"]
    );
    assert_eq!(same_name.config.provider.as_deref(), Some("alpha"));
    assert_eq!(same_name.config.model.as_deref(), Some("fixture-model"));
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        raw["providers"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["alpha", "other"]
    );
    assert_eq!(raw["providers"]["other"]["apiKey"], "other-key");
    assert_eq!(raw["providers"]["other"]["models"][0]["id"], "other-model");
}

#[tokio::test]
async fn reveal_provider_secret_validates_and_returns_raw_expression() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let providers_path = home.join(".moros").join("providers.json");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home,
    })
    .await
    .unwrap();

    let missing = host.reveal_provider_secret("missing").await.unwrap_err();
    assert_eq!(missing.code, None);
    assert_eq!(missing.message, "Unknown provider: missing");

    for (name, api_key) in [
        ("fixture", "${MOROS_TEST_KEY}"),
        ("literal", "sk-literal-secret"),
        ("command", "!printf token"),
        ("blank", ""),
    ] {
        host.upsert_provider(
            name,
            &serde_json::json!({
                "api": "chat-completions",
                "baseUrl": format!("https://{name}.example/v1"),
                "apiKey": api_key,
                "models": [
                    { "id": "sample", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
                ]
            }),
        )
        .await
        .unwrap();
    }

    let empty_name = host.reveal_provider_secret("").await.unwrap_err();
    assert_eq!(empty_name.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty_name.message, "Provider name must not be empty");

    let long_name = host
        .reveal_provider_secret(&"x".repeat(101))
        .await
        .unwrap_err();
    assert_eq!(long_name.code.as_deref(), Some("invalid-request"));
    assert_eq!(
        long_name.message,
        "Provider name must be at most 100 characters"
    );

    let blank_name = host.reveal_provider_secret("   ").await.unwrap_err();
    assert_eq!(blank_name.code, None);
    assert_eq!(blank_name.message, "Unknown provider:    ");

    let raw_before = std::fs::read_to_string(&providers_path).unwrap();
    assert_eq!(
        host.reveal_provider_secret("fixture").await.unwrap(),
        "${MOROS_TEST_KEY}"
    );
    assert_eq!(
        host.reveal_provider_secret("literal").await.unwrap(),
        "sk-literal-secret"
    );
    assert_eq!(
        host.reveal_provider_secret("command").await.unwrap(),
        "!printf token"
    );
    assert_eq!(host.reveal_provider_secret("blank").await.unwrap(), "");
    assert_eq!(
        std::fs::read_to_string(&providers_path).unwrap(),
        raw_before
    );
}

#[tokio::test]
async fn lookup_model_metadata_validates_id_and_reads_cache_and_bundled_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let cache_path = home.join("model-catalog.json");
    let cache_contents = serde_json::json!({
        "fetchedAt": now_ms,
        "catalog": {
            "desktop-cache-only": { "name": "From Desktop Cache", "contextWindow": 4096 }
        }
    })
    .to_string();
    std::fs::write(&cache_path, &cache_contents).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home,
    })
    .await
    .unwrap();

    let empty = host.lookup_model_metadata("").await.unwrap_err();
    assert_eq!(empty.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty.message, "Model ID must not be empty");

    let long = host
        .lookup_model_metadata(&"x".repeat(201))
        .await
        .unwrap_err();
    assert_eq!(long.code.as_deref(), Some("invalid-request"));
    assert_eq!(long.message, "Model ID must be at most 200 characters");

    let cached = host
        .lookup_model_metadata("desktop-cache-only")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&cached).unwrap(),
        serde_json::json!({ "name": "From Desktop Cache", "contextWindow": 4096 })
    );
    let prefixed = host
        .lookup_model_metadata("auto/desktop-cache-only")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prefixed, cached);
    let bundled = host
        .lookup_model_metadata("glm-4.7")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&bundled).unwrap(),
        serde_json::json!({
            "name": "GLM-4.7",
            "contextWindow": 202752,
            "maxTokens": 16384,
            "input": ["text"],
            "reasoningEfforts": ["medium"]
        })
    );
    assert!(
        host.lookup_model_metadata("unknown-model")
            .await
            .unwrap()
            .is_none()
    );
    assert!(host.lookup_model_metadata("   ").await.unwrap().is_none());
    assert!(
        host.lookup_model_metadata(&"x".repeat(200))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        std::fs::read_to_string(&cache_path).unwrap(),
        cache_contents
    );
}

#[tokio::test]
async fn discover_models_validates_input_and_uses_direct_or_saved_key() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home.clone(),
    })
    .await
    .unwrap();
    host.upsert_provider(
        "fixture",
        &serde_json::json!({
            "api": "chat-completions",
            "baseUrl": "https://fixture.example/v1",
            "apiKey": "saved-key",
            "models": [
                { "id": "fixture-model", "maxTokens": 1000, "reasoning": false, "input": ["text"] }
            ]
        }),
    )
    .await
    .unwrap();

    let not_object = host
        .discover_models(&serde_json::json!(null))
        .await
        .unwrap_err();
    assert_eq!(not_object.code.as_deref(), Some("invalid-request"));
    assert_eq!(not_object.message, "Invalid input: expected object");

    let unknown_key = host
        .discover_models(&serde_json::json!({
            "api": "chat-completions",
            "baseUrl": "http://127.0.0.1:1/v1",
            "timeoutMs": 1000
        }))
        .await
        .unwrap_err();
    assert_eq!(unknown_key.code.as_deref(), Some("invalid-request"));
    assert_eq!(unknown_key.message, "Unrecognized key: \"timeoutMs\"");

    let missing_api = host
        .discover_models(&serde_json::json!({ "baseUrl": "http://127.0.0.1:1/v1" }))
        .await
        .unwrap_err();
    assert_eq!(missing_api.code.as_deref(), Some("invalid-request"));
    assert_eq!(missing_api.message, "Invalid input: expected string at api");

    for (case, expected) in [
        (
            serde_json::json!({
                "api": "openai",
                "baseUrl": "http://127.0.0.1:1/v1"
            }),
            "Invalid option at api",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": ""
            }),
            "Base URL must not be empty",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "x".repeat(4097)
            }),
            "Base URL must be at most 4096 characters",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "apiKey": 7
            }),
            "Invalid input: expected string at apiKey",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "apiKey": "k".repeat(8193)
            }),
            "API key must be at most 8192 characters",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "providerName": ""
            }),
            "Provider name must not be empty",
        ),
        (
            serde_json::json!({
                "api": "chat-completions",
                "baseUrl": "http://127.0.0.1:1/v1",
                "providerName": "p".repeat(101)
            }),
            "Provider name must be at most 100 characters",
        ),
    ] {
        let error = host.discover_models(&case).await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert_eq!(error.message, expected);
    }

    let missing_key = host
        .discover_models(&serde_json::json!({
            "api": "chat-completions",
            "baseUrl": "http://127.0.0.1:1/v1"
        }))
        .await
        .unwrap_err();
    assert_eq!(missing_key.code, None);
    assert_eq!(missing_key.message, "请先填写 API Key");

    let unknown_provider = host
        .discover_models(&serde_json::json!({
            "api": "chat-completions",
            "baseUrl": "http://127.0.0.1:1/v1",
            "apiKey": "   ",
            "providerName": "missing"
        }))
        .await
        .unwrap_err();
    assert_eq!(unknown_provider.code, None);
    assert_eq!(unknown_provider.message, "Unknown provider: missing");

    let bad_scheme = host
        .discover_models(&serde_json::json!({
            "api": "chat-completions",
            "baseUrl": "ftp://example/v1",
            "apiKey": "k"
        }))
        .await
        .unwrap_err();
    assert_eq!(bad_scheme.code, None);
    assert_eq!(bad_scheme.message, "Base URL 必须是 HTTP 或 HTTPS 地址");

    let providers_path = home.join(".moros").join("providers.json");
    let raw_before = std::fs::read_to_string(&providers_path).unwrap();

    let (base_url, handle) = serve_models_once(
        r#"{"data":[{"id":"model-a","name":"Model A","context_window":64000,"reasoning":true}]}"#,
    );
    let direct = host
        .discover_models(&serde_json::json!({
            "api": "chat-completions",
            "baseUrl": base_url,
            "apiKey": "  sk-direct  "
        }))
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&direct).unwrap(),
        serde_json::json!([{
            "id": "model-a",
            "name": "Model A",
            "contextWindow": 64000,
            "reasoning": true
        }])
    );
    let captured = handle.join().unwrap();
    assert!(captured.starts_with("GET /v1/models "));
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-direct")
    );

    let (base_url, handle) = serve_models_once(r#"{"data":[{"id":"saved-model"}]}"#);
    let saved = host
        .discover_models(&serde_json::json!({
            "api": "chat-completions",
            "baseUrl": base_url,
            "providerName": "fixture"
        }))
        .await
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].id, "saved-model");
    let captured = handle.join().unwrap();
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer saved-key")
    );
    assert_eq!(
        std::fs::read_to_string(&providers_path).unwrap(),
        raw_before
    );
    assert!(!home.join(".moros").join("config.toml").exists());
}

#[tokio::test]
async fn settings_returns_default_snapshot_with_paths() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    })
    .await
    .unwrap();

    let snapshot = host.settings().await.unwrap();
    assert!(snapshot.providers.is_empty());
    assert!(snapshot.skipped.is_empty());
    assert_eq!(snapshot.config.reasoning_effort, ReasoningEffort::Off);
    assert_eq!(snapshot.config.ui.font_size, 14);
    assert_eq!(
        snapshot.config_path,
        home.join(".moros").join("config.toml").to_string_lossy()
    );
    assert_eq!(
        snapshot.providers_path,
        home.join(".moros").join("providers.json").to_string_lossy()
    );
    let value = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "config",
            "providers",
            "skipped",
            "configPath",
            "providersPath"
        ]
    );
    assert_eq!(value["config"]["ui"]["fontSize"], 14);
    assert_eq!(value["config"]["ui"]["theme"], "auto");
}

#[tokio::test]
async fn settings_returns_core_redacted_provider_snapshot() {
    use moros_core::config::SecretSource;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
            "providers": {
                "literal": {
                    "api": "chat-completions",
                    "baseUrl": "https://a.example/v1",
                    "apiKey": "sk-very-secret",
                    "headers": { "Authorization": "Bearer secret", "X-Normal": "visible" },
                    "models": []
                }
            }
        }"#,
    )
    .unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: temp.path().join("user-data"),
        documents_dir: temp.path().join("documents"),
        home_dir: home,
    })
    .await
    .unwrap();

    let snapshot = host.settings().await.unwrap();
    assert_eq!(snapshot.providers.len(), 1);
    let provider = &snapshot.providers[0];
    assert_eq!(provider.name, "literal");
    assert_eq!(provider.api_key.display, "***");
    assert_eq!(provider.api_key.source, SecretSource::Literal);
    let headers = provider.headers.as_ref().unwrap();
    assert_eq!(
        headers.get("Authorization").map(String::as_str),
        Some("***")
    );
    assert_eq!(headers.get("X-Normal").map(String::as_str), Some("visible"));
}

#[tokio::test]
async fn restore_archived_session_pushes_meta_and_sessions_changed() {
    use moros_core::session::CreateSessionOptions;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let task_root = create_task_workspace(&documents).await.unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    let mut session = manager
        .create(
            &task_root,
            CreateSessionOptions {
                mode: None,
                title: Some("Restore Me".to_owned()),
                id: Some("push-restore".to_owned()),
                forked_from: None,
                workspace_root: None,
                roots: None,
            },
        )
        .await
        .unwrap();
    manager.archive(&mut session, true).await.unwrap();

    let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&messages);
    let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
    let host = AppHost::open_with_push(
        AppHostOptions {
            user_data_dir: user_data,
            documents_dir: documents,
            home_dir: home,
        },
        push,
    )
    .await
    .unwrap();

    host.restore_archived_session("push-restore").await.unwrap();
    {
        let captured = messages.lock().unwrap();
        assert_eq!(captured.len(), 2);
        match &captured[0] {
            PushMessage::SessionUpdated { meta } => {
                assert_eq!(meta.id, "push-restore");
                assert_eq!(meta.title, "Restore Me");
                assert!(!meta.archived);
            }
            other => panic!("unexpected first push: {other:?}"),
        }
        assert_eq!(captured[1], PushMessage::SessionsChanged);
    }

    let error = host
        .restore_archived_session("push-restore")
        .await
        .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("session-not-archived"));
    assert_eq!(messages.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn delete_archived_session_unpins_pushes_and_rejects_non_archived() {
    use moros_core::session::CreateSessionOptions;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let state_path = user_data.join("desktop-state.json");
    std::fs::write(
        &state_path,
        r#"{
            "pinnedSessionIds": ["delete-me", "keep"],
            "window": { "x": 1, "y": 2, "width": 800, "height": 600 }
        }"#,
    )
    .unwrap();

    let task_root = create_task_workspace(&documents).await.unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    let mut archived = manager
        .create(
            &task_root,
            CreateSessionOptions {
                mode: None,
                title: Some("Delete Me".to_owned()),
                id: Some("delete-me".to_owned()),
                forked_from: None,
                workspace_root: None,
                roots: None,
            },
        )
        .await
        .unwrap();
    manager.archive(&mut archived, true).await.unwrap();
    manager
        .create(
            &task_root,
            CreateSessionOptions {
                mode: None,
                title: Some("Active".to_owned()),
                id: Some("active-1".to_owned()),
                forked_from: None,
                workspace_root: None,
                roots: None,
            },
        )
        .await
        .unwrap();

    let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&messages);
    let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
    let host = AppHost::open_with_push(
        AppHostOptions {
            user_data_dir: user_data.clone(),
            documents_dir: documents,
            home_dir: home,
        },
        push,
    )
    .await
    .unwrap();

    host.delete_archived_session("delete-me").await.unwrap();
    {
        let captured = messages.lock().unwrap();
        assert_eq!(
            *captured,
            vec![
                PushMessage::SessionsChanged,
                PushMessage::SessionPins {
                    ids: vec!["keep".to_owned()],
                },
            ]
        );
    }
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["keep"]));
    assert_eq!(stored["window"]["width"], 800);
    let archived_page = host
        .list_archived_sessions(ArchivedSessionsQuery::default())
        .await
        .unwrap();
    assert!(archived_page.items.is_empty());

    let error = host.delete_archived_session("active-1").await.unwrap_err();
    assert_eq!(error.code.as_deref(), Some("session-not-archived"));
    assert_eq!(messages.lock().unwrap().len(), 2);
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["keep"]));
}

#[tokio::test]
async fn pin_session_validates_full_id_rejects_archived_and_pushes() {
    use moros_core::session::CreateSessionOptions;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let task_root = create_task_workspace(&documents).await.unwrap();
    let manager = SessionManager::new(home.join(".moros"));
    for (id, title) in [
        ("pin-one", "Pin One"),
        ("pin-two", "Pin Two"),
        ("archived-pin", "Archived Pin"),
    ] {
        let mut session = manager
            .create(
                &task_root,
                CreateSessionOptions {
                    mode: None,
                    title: Some(title.to_owned()),
                    id: Some(id.to_owned()),
                    forked_from: None,
                    workspace_root: None,
                    roots: None,
                },
            )
            .await
            .unwrap();
        if id == "archived-pin" {
            manager.archive(&mut session, true).await.unwrap();
        }
    }

    let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&messages);
    let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
    let host = AppHost::open_with_push(
        AppHostOptions {
            user_data_dir: user_data.clone(),
            documents_dir: documents,
            home_dir: home,
        },
        push,
    )
    .await
    .unwrap();

    let error = host.pin_session("pin-o", true).await.unwrap_err();
    assert_eq!(error.message, "A full session ID is required");
    assert!(messages.lock().unwrap().is_empty());

    assert_eq!(
        host.pin_session("pin-one", true).await.unwrap(),
        vec!["pin-one"]
    );
    assert_eq!(
        host.pin_session("pin-two", true).await.unwrap(),
        vec!["pin-two", "pin-one"]
    );
    assert_eq!(
        host.pin_session("pin-one", true).await.unwrap(),
        vec!["pin-one", "pin-two"]
    );
    assert_eq!(
        host.pin_session("pin-two", false).await.unwrap(),
        vec!["pin-one"]
    );
    {
        let captured = messages.lock().unwrap();
        assert_eq!(captured.len(), 4);
        assert_eq!(
            captured.last(),
            Some(&PushMessage::SessionPins {
                ids: vec!["pin-one".to_owned()],
            })
        );
    }
    let stored: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["pin-one"]));

    let error = host.pin_session("archived-pin", true).await.unwrap_err();
    assert_eq!(error.code.as_deref(), Some("session-archived"));
    let error = host.pin_session("does-not-exist", true).await.unwrap_err();
    assert_eq!(error.code, None);
    assert_eq!(messages.lock().unwrap().len(), 4);
    let stored: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["pinnedSessionIds"], serde_json::json!(["pin-one"]));
}

#[tokio::test]
async fn set_sidebar_width_pushes_clamps_and_persists() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        user_data.join("desktop-state.json"),
        r#"{ "window": { "x": 1, "y": 2, "width": 800, "height": 600 }, "panelWidth": 420 }"#,
    )
    .unwrap();

    let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&messages);
    let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
    let host = AppHost::open_with_push(
        AppHostOptions {
            user_data_dir: user_data.clone(),
            documents_dir: documents,
            home_dir: home,
        },
        push,
    )
    .await
    .unwrap();

    assert_eq!(host.set_sidebar_width(350.6).unwrap(), 351);
    assert_eq!(host.set_sidebar_width(9999.0).unwrap(), 360);
    assert_eq!(host.set_sidebar_width(-5.0).unwrap(), 240);
    assert_eq!(host.set_sidebar_width(f64::NAN).unwrap(), 240);
    {
        let captured = messages.lock().unwrap();
        assert_eq!(
            captured.as_slice(),
            &[
                PushMessage::SidebarWidth { width: 351 },
                PushMessage::SidebarWidth { width: 360 },
                PushMessage::SidebarWidth { width: 240 },
                PushMessage::SidebarWidth { width: 240 },
            ]
        );
    }
    let stored: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["sidebarWidth"], 240);
    assert_eq!(stored["panelWidth"], 420);
    assert_eq!(stored["window"]["width"], 800);

    let snapshot = host.initialize().await.unwrap();
    assert_eq!(snapshot.sidebar_width, 240);
    assert_eq!(snapshot.panel_width, 420);
}

#[tokio::test]
async fn set_panel_width_pushes_clamps_and_persists() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        user_data.join("desktop-state.json"),
        r#"{ "window": { "x": 1, "y": 2, "width": 800, "height": 600 }, "sidebarWidth": 300 }"#,
    )
    .unwrap();

    let messages: Arc<Mutex<Vec<PushMessage>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&messages);
    let push: PushSink = Arc::new(move |message| captured.lock().unwrap().push(message));
    let host = AppHost::open_with_push(
        AppHostOptions {
            user_data_dir: user_data.clone(),
            documents_dir: documents,
            home_dir: home,
        },
        push,
    )
    .await
    .unwrap();

    assert_eq!(host.set_panel_width(420.4).unwrap(), 420);
    assert_eq!(host.set_panel_width(9999.0).unwrap(), 720);
    assert_eq!(host.set_panel_width(-5.0).unwrap(), 320);
    assert_eq!(host.set_panel_width(f64::NAN).unwrap(), 320);
    {
        let captured = messages.lock().unwrap();
        assert_eq!(
            captured.as_slice(),
            &[
                PushMessage::PanelWidth { width: 420 },
                PushMessage::PanelWidth { width: 720 },
                PushMessage::PanelWidth { width: 320 },
                PushMessage::PanelWidth { width: 320 },
            ]
        );
    }
    let stored: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(user_data.join("desktop-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["panelWidth"], 320);
    assert_eq!(stored["sidebarWidth"], 300);
    assert_eq!(stored["window"]["width"], 800);

    let snapshot = host.initialize().await.unwrap();
    assert_eq!(snapshot.panel_width, 320);
    assert_eq!(snapshot.sidebar_width, 300);
}

#[tokio::test]
async fn list_models_returns_redacted_catalog_with_selected_default() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
            "providers": {
                "fake": {
                    "api": "chat-completions",
                    "baseUrl": "https://provider.example/v1",
                    "apiKey": "secret-key",
                    "models": [
                        { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"], "contextWindow": 8000 },
                        {
                            "id": "fake-model-2",
                            "name": "Fake Two",
                            "maxTokens": 2000,
                            "reasoning": true,
                            "reasoningEfforts": ["minimal", "high"],
                            "input": ["text", "image"],
                            "capabilities": ["structured-output"],
                            "contextWindow": 16000
                        }
                    ]
                }
            }
        }"#,
    )
    .unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        "provider = \"fake\"\nmodel = \"fake-model\"\n",
    )
    .unwrap();

    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    let catalog = host.list_models().await.unwrap();

    assert_eq!(catalog.providers.len(), 1);
    assert_eq!(catalog.providers[0].name, "fake");
    assert_eq!(catalog.providers[0].models.len(), 2);
    assert_eq!(catalog.providers[0].models[0].id, "fake-model");
    assert_eq!(catalog.providers[0].models[0].max_tokens, 1000);
    assert_eq!(catalog.providers[0].models[0].context_window, Some(8000));
    assert_eq!(
        catalog.providers[0].models[1].name.as_deref(),
        Some("Fake Two")
    );
    let selected = catalog.selected.as_ref().unwrap();
    assert_eq!(selected.provider, "fake");
    assert_eq!(selected.model, "fake-model");

    let value = serde_json::to_value(&catalog).unwrap();
    assert_eq!(value["providers"][0]["name"], "fake");
    assert_eq!(value["providers"][0]["models"][0]["maxTokens"], 1000);
    assert_eq!(value["providers"][0]["models"][1]["contextWindow"], 16000);
    assert_eq!(
        value["providers"][0]["models"][1]["reasoningEfforts"],
        serde_json::json!(["minimal", "high"])
    );
    assert_eq!(value["selected"]["provider"], "fake");
    assert_eq!(value["selected"]["model"], "fake-model");
    assert!(value["providers"][0]["models"][0].get("name").is_none());
    let serialized = value.to_string();
    assert!(!serialized.contains("apiKey"));
    assert!(!serialized.contains("baseUrl"));
    assert!(!serialized.contains("secret-key"));
    assert!(!serialized.contains("cost"));
}

#[tokio::test]
async fn config_summary_returns_redacted_effective_config() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("providers.json"),
        r#"{
            "providers": {
                "fake": {
                    "api": "chat-completions",
                    "baseUrl": "https://provider.example/v1",
                    "apiKey": "secret-key",
                    "models": [
                        { "id": "fake-model", "maxTokens": 1000, "reasoning": true, "input": ["text"] }
                    ]
                }
            }
        }"#,
    )
    .unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"provider = "fake"
model = "fake-model"
reasoning_effort = "high"
approval = "auto"
shell_path = "/bin/zsh"
http_proxy = "http://127.0.0.1:7890"
unknown_top = 1

[mcp_servers.one]
command = "node"
args = ["secret-server.mjs"]
"#,
    )
    .unwrap();

    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    let summary = host.config_summary().await.unwrap();

    assert_eq!(summary.provider.as_deref(), Some("fake"));
    assert_eq!(summary.model.as_deref(), Some("fake-model"));
    assert_eq!(summary.approval, ApprovalPolicy::Auto);
    assert_eq!(summary.reasoning_effort, ReasoningEffort::High);
    assert_eq!(summary.shell_path.as_deref(), Some("/bin/zsh"));
    assert_eq!(summary.http_proxy.as_deref(), Some("http://127.0.0.1:7890"));
    assert_eq!(summary.providers, ["fake"]);
    assert_eq!(summary.mcp_servers.len(), 1);
    assert_eq!(summary.mcp_servers[0].name, "one");
    assert!(summary.mcp_servers[0].enabled);
    let skipped_paths: Vec<_> = summary
        .skipped
        .iter()
        .map(|skip| skip.path.as_str())
        .collect();
    assert_eq!(skipped_paths, ["unknown_top"]);

    let value = serde_json::to_value(&summary).unwrap();
    assert_eq!(value["reasoningEffort"], "high");
    assert_eq!(value["approval"], "auto");
    assert_eq!(value["shellPath"], "/bin/zsh");
    assert_eq!(value["httpProxy"], "http://127.0.0.1:7890");
    assert_eq!(value["mcpServers"][0]["type"], "stdio");
    assert_eq!(value["mcpServers"][0]["enabled"], true);
    assert_eq!(value["skipped"][0]["path"], "unknown_top");
    let serialized = value.to_string();
    assert!(!serialized.contains("apiKey"));
    assert!(!serialized.contains("baseUrl"));
    assert!(!serialized.contains("secret-key"));
    assert!(!serialized.contains("secret-server.mjs"));
}

#[tokio::test]
async fn list_skills_returns_sorted_user_summaries_without_bodies() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros/skills/user-beta")).unwrap();
    std::fs::create_dir_all(home.join(".agents/skills/agent-alpha")).unwrap();
    std::fs::write(
        home.join(".moros/skills/user-beta/SKILL.md"),
        "---\nname: user-beta\ndescription: Beta desc\n---\nBODY-SECRET\n",
    )
    .unwrap();
    std::fs::write(
        home.join(".agents/skills/agent-alpha/SKILL.md"),
        "---\nname: agent-alpha\ndescription: Alpha desc\n---\nalpha body\n",
    )
    .unwrap();

    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    let skills = host.list_skills().await.unwrap();

    assert_eq!(skills.len(), 2);
    assert_eq!(skills[0].name, "agent-alpha");
    assert_eq!(skills[0].description, "Alpha desc");
    assert_eq!(skills[0].scope, moros_core::skills::SkillScope::User);
    assert!(skills[0].path.ends_with("SKILL.md"));
    assert_eq!(skills[1].name, "user-beta");
    assert_eq!(skills[1].description, "Beta desc");
    assert_eq!(skills[1].scope, moros_core::skills::SkillScope::User);

    let value = serde_json::to_value(&skills).unwrap();
    assert_eq!(value[0]["name"], "agent-alpha");
    assert_eq!(value[0]["scope"], "user");
    assert!(value[0]["path"].as_str().unwrap().ends_with("SKILL.md"));
    assert!(!value.to_string().contains("BODY-SECRET"));
}

#[tokio::test]
async fn mcp_status_returns_initialized_manager_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
    )
    .unwrap();

    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    host.initialize().await.unwrap();
    let statuses = host.mcp_status().await;

    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "disabled");
    assert_eq!(
        statuses[0].status,
        moros_core::mcp::McpConnectionStatus::Disabled
    );
    let value = serde_json::to_value(&statuses).unwrap();
    assert_eq!(value[0]["name"], "disabled");
    assert_eq!(value[0]["status"], "disabled");
    assert!(value[0]["detail"].is_string());
    assert!(!value.to_string().contains("secret-server.mjs"));
}

#[tokio::test]
async fn reconnect_mcp_validates_name_and_maps_missing_config() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    for error in [
        host.reconnect_mcp("").await.unwrap_err(),
        host.reconnect_mcp(&"a".repeat(201)).await.unwrap_err(),
    ] {
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert!(!error.message.is_empty());
    }
    let error = host.reconnect_mcp("ghost").await.unwrap_err();
    assert_eq!(error.message, "No MCP servers are configured");
    assert_eq!(error.code, None);
}

#[tokio::test]
async fn reconnect_mcp_returns_disabled_message_and_maps_unknown_server() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    host.initialize().await.unwrap();

    let message = host.reconnect_mcp("disabled").await.unwrap();
    assert_eq!(message, "disabled is disabled in config.toml");
    let error = host.reconnect_mcp("missing").await.unwrap_err();
    assert_eq!(error.message, "Unknown MCP server: missing");
    assert_eq!(error.code, None);
    let statuses = host.mcp_status().await;
    assert_eq!(statuses.len(), 1);
    assert_eq!(
        statuses[0].status,
        moros_core::mcp::McpConnectionStatus::Disabled
    );
}

#[tokio::test]
async fn mcp_health_returns_one_line_per_server_and_empty_without_config() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    std::fs::write(
        home.join(".moros").join("config.toml"),
        r#"[mcp_servers.disabled]
command = "node"
args = ["secret-server.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    host.initialize().await.unwrap();
    let lines = host.mcp_health().await;

    assert_eq!(lines, vec!["disabled: disabled"]);
    let value = serde_json::to_value(&lines).unwrap();
    assert_eq!(value, serde_json::json!(["disabled: disabled"]));
    assert!(!value.to_string().contains("secret-server.mjs"));

    let empty = tempfile::tempdir().unwrap();
    let empty_user_data = empty.path().join("user-data");
    let empty_documents = empty.path().join("documents");
    let empty_home = empty.path().join("home");
    std::fs::create_dir_all(&empty_user_data).unwrap();
    std::fs::create_dir_all(&empty_documents).unwrap();
    std::fs::create_dir_all(&empty_home).unwrap();
    let empty_host = AppHost::open(AppHostOptions {
        user_data_dir: empty_user_data,
        documents_dir: empty_documents,
        home_dir: empty_home,
    })
    .await
    .unwrap();
    assert!(empty_host.mcp_health().await.is_empty());
}

#[tokio::test]
async fn upsert_mcp_server_writes_config_and_returns_form_detail() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    std::fs::write(
        &config_path,
        r#"[mcp_servers.fixture]
# keep me
command = "node"
args = ["secret-server.mjs"]
timeout = 30
disabled = true
"#,
    )
    .unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    host.initialize().await.unwrap();

    let detail = host
        .upsert_mcp_server(
            "docs",
            McpServerDraftInput::Http {
                url: "http://127.0.0.1:1/mcp".to_owned(),
                headers: Some(std::collections::BTreeMap::from([(
                    "X-Test".to_owned(),
                    "1".to_owned(),
                )])),
            },
        )
        .await
        .unwrap();
    let value = serde_json::to_value(&detail).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "type": "http",
            "name": "docs",
            "url": "http://127.0.0.1:1/mcp",
            "headers": { "X-Test": "1" }
        })
    );
    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(text.contains("# keep me"));
    assert!(text.contains("timeout = 30"));
    assert!(text.contains("disabled = true"));
    assert!(text.contains("[mcp_servers.docs]"));
    assert!(text.contains("url = \"http://127.0.0.1:1/mcp\""));
    assert!(!value.to_string().contains("disabled"));
    assert!(!value.to_string().contains("timeout"));
}

#[tokio::test]
async fn upsert_mcp_server_rejects_invalid_input_without_writing() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home.clone(),
    })
    .await
    .unwrap();

    let errors = [
        host.upsert_mcp_server(
            "bad name",
            McpServerDraftInput::Stdio {
                command: "node".to_owned(),
                args: None,
                env: None,
            },
        )
        .await
        .unwrap_err(),
        host.upsert_mcp_server(
            "docs",
            McpServerDraftInput::Stdio {
                command: String::new(),
                args: None,
                env: None,
            },
        )
        .await
        .unwrap_err(),
        host.upsert_mcp_server(
            "docs",
            McpServerDraftInput::Http {
                url: "ftp://example.com/mcp".to_owned(),
                headers: None,
            },
        )
        .await
        .unwrap_err(),
        host.upsert_mcp_server(
            "docs",
            McpServerDraftInput::Http {
                url: "https://example.com/mcp".to_owned(),
                headers: Some(std::collections::BTreeMap::from_iter(
                    (0..=64).map(|index| (format!("K{index}"), "V".to_owned())),
                )),
            },
        )
        .await
        .unwrap_err(),
    ];
    for error in errors {
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert!(!error.message.is_empty());
    }
    assert!(!home.join(".moros").join("config.toml").exists());
}

#[tokio::test]
async fn remove_mcp_server_deletes_table_and_preserves_remaining_server() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    std::fs::write(
        &config_path,
        r#"[mcp_servers.first]
# keep first
command = "node"
args = ["first.mjs"]
timeout = 30
disabled = true

[mcp_servers.second]
command = "node"
args = ["second.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    host.initialize().await.unwrap();
    assert_eq!(host.mcp_status().await.len(), 2);

    host.remove_mcp_server("second").await.unwrap();
    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(text.contains("[mcp_servers.first]"));
    assert!(text.contains("# keep first"));
    assert!(text.contains("timeout = 30"));
    assert!(text.contains("disabled = true"));
    assert!(!text.contains("[mcp_servers.second]"));
    assert!(!text.contains("second.mjs"));
    let statuses = host.mcp_status().await;
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "first");

    host.remove_mcp_server("missing").await.unwrap();
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), text);
    assert_eq!(host.mcp_status().await.len(), 1);

    host.remove_mcp_server("first").await.unwrap();
    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(!text.contains("[mcp_servers.first]"));
    assert!(!text.contains("first.mjs"));
    assert!(host.mcp_status().await.is_empty());
}

#[tokio::test]
async fn remove_mcp_server_validates_name_without_changing_config() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let original = r#"[mcp_servers.first]
command = "node"
disabled = true
"#;
    std::fs::write(&config_path, original).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let too_long = "a".repeat(65);
    for invalid in ["", "bad name", "服务器", too_long.as_str()] {
        let error = host.remove_mcp_server(invalid).await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert!(!error.message.is_empty());
    }
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
}

#[tokio::test]
async fn mcp_server_detail_returns_form_detail_without_advanced_fields() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let original = r#"[mcp_servers.runner]
command = "node"
args = ["runner.mjs"]
timeout = 30
disabled = true

[mcp_servers.runner.env]
TOKEN = "secret"

[mcp_servers.docs]
type = "http"
url = "https://example.com/mcp"
timeout = 15
disabled = true

[mcp_servers.docs.headers]
Authorization = "Bearer token"
"#;
    std::fs::write(&config_path, original).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let stdio = host.mcp_server_detail("runner").await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&stdio).unwrap(),
        serde_json::json!({
            "type": "stdio",
            "name": "runner",
            "command": "node",
            "args": ["runner.mjs"],
            "env": { "TOKEN": "secret" }
        })
    );
    let http = host.mcp_server_detail("docs").await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&http).unwrap(),
        serde_json::json!({
            "type": "http",
            "name": "docs",
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer token" }
        })
    );
    assert!(host.mcp_server_detail("missing").await.unwrap().is_none());
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
    assert!(host.mcp_status().await.is_empty());
}

#[tokio::test]
async fn mcp_server_detail_validates_name_and_maps_config_errors() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    std::fs::write(&config_path, "[mcp_servers.one]\ncommand = \"node\"\n").unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let too_long = "a".repeat(65);
    for invalid in ["", "bad name", "服务器", too_long.as_str()] {
        let error = host.mcp_server_detail(invalid).await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert!(!error.message.is_empty());
    }

    std::fs::write(&config_path, "not valid = [").unwrap();
    let error = host.mcp_server_detail("one").await.unwrap_err();
    assert_eq!(error.code, None);
    assert!(!error.message.is_empty());
    let invalid = host.mcp_server_detail("bad name").await.unwrap_err();
    assert_eq!(invalid.code.as_deref(), Some("invalid-request"));
    assert!(!invalid.message.is_empty());
}

#[tokio::test]
async fn reload_mcp_rereads_manual_config_and_replaces_manager() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    std::fs::write(
        &config_path,
        r#"[mcp_servers.first]
command = "node"
args = ["first.mjs"]
disabled = true
"#,
    )
    .unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    host.initialize().await.unwrap();
    assert_eq!(host.mcp_status().await[0].name, "first");

    let manual = r#"[mcp_servers.manual]
command = "node"
args = ["manual.mjs"]
disabled = true
"#;
    std::fs::write(&config_path, manual).unwrap();
    assert_eq!(host.mcp_status().await[0].name, "first");

    host.reload_mcp().await.unwrap();
    let statuses = host.mcp_status().await;
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "manual");
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), manual);

    let broken = "provider = [\n";
    std::fs::write(&config_path, broken).unwrap();
    host.reload_mcp().await.unwrap();
    assert!(host.mcp_status().await.is_empty());
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), broken);

    std::fs::write(&config_path, "").unwrap();
    host.reload_mcp().await.unwrap();
    assert!(host.mcp_status().await.is_empty());
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), "");
}

#[tokio::test]
async fn reload_mcp_maps_disposed_error_without_touching_config() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let original = r#"[mcp_servers.first]
command = "node"
disabled = true
"#;
    std::fs::write(&config_path, original).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();
    host.initialize().await.unwrap();

    host.service.dispose().await;
    let error = host.reload_mcp().await.unwrap_err();
    assert_eq!(error.code, None);
    assert_eq!(error.message, "Core is disposed");
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
}

fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(&[0, 0, 0, 13]);
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes
}

#[tokio::test]
async fn prepare_image_path_returns_preview_and_caches_image() {
    use base64::Engine as _;
    use moros_core::events::ImageMediaType;
    use moros_core::session::SessionImageInput;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let bytes = png_header(10, 20);
    let photo = temp.path().join("photo.png");
    std::fs::write(&photo, &bytes).unwrap();
    let preview = host.prepare_image_path(&photo).await.unwrap();
    let expected_data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    assert_eq!(preview.media_type, ImageMediaType::Png);
    assert_eq!(preview.width, 10);
    assert_eq!(preview.height, 20);
    assert_eq!(preview.bytes, bytes.len());
    assert_eq!(
        preview.data_url,
        format!("data:image/png;base64,{expected_data}")
    );
    let stored = host
        .prepared_images
        .lock()
        .unwrap()
        .take(&preview.id)
        .unwrap();
    assert_eq!(
        stored,
        SessionImageInput {
            media_type: ImageMediaType::Png,
            data: expected_data,
            width: 10,
            height: 20,
            source_url: None,
        }
    );

    let second = host.prepare_image_path(&photo).await.unwrap();
    assert_ne!(second.id, preview.id);
}

#[tokio::test]
async fn prepare_workspace_image_resolves_paths_and_caches_image() {
    use base64::Engine as _;
    use moros_core::events::ImageMediaType;
    use moros_core::session::SessionImageInput;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let bytes = png_header(10, 20);
    let photo = Path::new(host.task_root()).join("photo.png");
    std::fs::write(&photo, &bytes).unwrap();
    let expected_data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let expected_data_url = format!("data:image/png;base64,{expected_data}");

    for path in [
        "photo.png".to_owned(),
        "root:1/photo.png".to_owned(),
        photo.to_string_lossy().into_owned(),
    ] {
        let preview = host.prepare_workspace_image(&path).await.unwrap();
        assert_eq!(preview.media_type, ImageMediaType::Png);
        assert_eq!(preview.width, 10);
        assert_eq!(preview.height, 20);
        assert_eq!(preview.bytes, bytes.len());
        assert_eq!(preview.data_url, expected_data_url);
        assert_eq!(
            host.prepared_images
                .lock()
                .unwrap()
                .take(&preview.id)
                .unwrap(),
            SessionImageInput {
                media_type: ImageMediaType::Png,
                data: expected_data.clone(),
                width: 10,
                height: 20,
                source_url: None,
            }
        );
    }
}

#[tokio::test]
async fn prepare_workspace_image_rejects_invalid_and_outside_paths() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents.clone(),
        home_dir: home,
    })
    .await
    .unwrap();
    let task_root = Path::new(host.task_root());
    let outside = documents.join("outside.png");
    let bytes = png_header(10, 20);
    std::fs::write(&outside, &bytes).unwrap();
    std::fs::create_dir_all(task_root.join(".git")).unwrap();
    std::fs::write(task_root.join(".git").join("photo.png"), &bytes).unwrap();
    std::fs::write(task_root.join("corrupt.png"), b"not an image").unwrap();
    std::fs::write(task_root.join("wide.png"), png_header(2001, 10)).unwrap();

    let empty = host.prepare_workspace_image("").await.unwrap_err();
    assert_eq!(empty.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty.message, "Workspace image path must not be empty");

    let too_long = host
        .prepare_workspace_image(&"a".repeat(4097))
        .await
        .unwrap_err();
    assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
    assert_eq!(too_long.message, "Workspace image path is too long");

    let escaped = host
        .prepare_workspace_image("../outside.png")
        .await
        .unwrap_err();
    assert_eq!(escaped.code, None);
    assert_eq!(escaped.message, "Path escapes the project root");

    let outside_absolute = host
        .prepare_workspace_image(&outside.to_string_lossy())
        .await
        .unwrap_err();
    assert_eq!(outside_absolute.code, None);
    assert_eq!(outside_absolute.message, "Path escapes the project root");

    let unknown_root = host
        .prepare_workspace_image("root:2/photo.png")
        .await
        .unwrap_err();
    assert_eq!(unknown_root.code, None);
    assert_eq!(
        unknown_root.message,
        "Unknown workspace root in path: root:2/photo.png"
    );

    let protected = host
        .prepare_workspace_image(".git/photo.png")
        .await
        .unwrap_err();
    assert_eq!(protected.code, None);
    assert_eq!(
        protected.message,
        "Access to protected project metadata is not allowed"
    );

    let missing = host
        .prepare_workspace_image("missing.png")
        .await
        .unwrap_err();
    assert_eq!(missing.code, None);
    assert!(!missing.message.is_empty());

    let corrupt = host
        .prepare_workspace_image("corrupt.png")
        .await
        .unwrap_err();
    assert_eq!(corrupt.code, None);
    assert_eq!(
        corrupt.message,
        "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
    );

    let wide = host.prepare_workspace_image("wide.png").await.unwrap_err();
    assert_eq!(wide.code, None);
    assert_eq!(
        wide.message,
        "Image is 2001x10; the maximum is 2000x2000. Resize it before attaching."
    );
}

#[tokio::test]
async fn prepare_image_path_maps_core_image_errors() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let missing = host
        .prepare_image_path(&temp.path().join("missing.png"))
        .await
        .unwrap_err();
    assert_eq!(missing.code, None);
    assert!(missing.message.starts_with("Image file not found:"));

    let corrupt = temp.path().join("corrupt.png");
    std::fs::write(&corrupt, b"not an image").unwrap();
    let corrupt_error = host.prepare_image_path(&corrupt).await.unwrap_err();
    assert_eq!(corrupt_error.code, None);
    assert_eq!(
        corrupt_error.message,
        "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
    );

    let wide = temp.path().join("wide.png");
    std::fs::write(&wide, png_header(2001, 10)).unwrap();
    let wide_error = host.prepare_image_path(&wide).await.unwrap_err();
    assert_eq!(wide_error.code, None);
    assert_eq!(
        wide_error.message,
        "Image is 2001x10; the maximum is 2000x2000. Resize it before attaching."
    );
}

#[tokio::test]
async fn image_dialog_title_follows_ui_language_setting() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    std::fs::write(&config_path, "[ui]\nlanguage = \"en\"\n").unwrap();
    assert_eq!(host.image_dialog_title().await, "Attach image");

    std::fs::write(&config_path, "[ui]\nlanguage = \"zh-CN\"\n").unwrap();
    assert_eq!(host.image_dialog_title().await, "附加图片");

    std::fs::write(&config_path, "[ui]\nlanguage = \"auto\"\n").unwrap();
    let auto_title = host.image_dialog_title().await;
    assert!(auto_title == "Attach image" || auto_title == "附加图片");
}

#[tokio::test]
async fn prepare_picked_file_returns_image_preview_or_file_and_whitelists() {
    use moros_core::events::ImageMediaType;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let photo = temp.path().join("photo.PNG");
    std::fs::write(&photo, png_header(10, 20)).unwrap();
    let first = host.prepare_picked_file(&photo).await.unwrap();
    let PickedAttachment::Image { image } = first else {
        panic!("PNG 扩展名应返回图片附件");
    };
    assert_eq!(image.media_type, ImageMediaType::Png);
    assert_eq!(image.width, 10);
    assert_eq!(image.height, 20);
    assert!(image.data_url.starts_with("data:image/png;base64,"));
    let PickedAttachment::Image { image: second } = host.prepare_picked_file(&photo).await.unwrap()
    else {
        panic!("重复选择应返回图片附件");
    };
    assert_ne!(second.id, image.id);

    let notes = temp.path().join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let picked = host.prepare_picked_file(&notes).await.unwrap();
    assert_eq!(
        picked,
        PickedAttachment::File {
            path: notes.to_string_lossy().into_owned(),
            name: "notes.txt".to_owned(),
        }
    );
    {
        let picked_files = host.picked_files.lock().unwrap();
        assert!(picked_files.contains(&notes));
        assert!(picked_files.contains(&temp.path().join("sub").join("..").join("notes.txt")));
    }

    let missing = temp.path().join("missing.txt");
    let picked_missing = host.prepare_picked_file(&missing).await.unwrap();
    assert_eq!(
        picked_missing,
        PickedAttachment::File {
            path: missing.to_string_lossy().into_owned(),
            name: "missing.txt".to_owned(),
        }
    );
    assert!(host.picked_files.lock().unwrap().contains(&missing));

    let folder = temp.path().join("docs");
    std::fs::create_dir_all(&folder).unwrap();
    let picked_folder = host.prepare_picked_file(&folder).await.unwrap();
    assert_eq!(
        picked_folder,
        PickedAttachment::Directory {
            path: folder.to_string_lossy().into_owned(),
            name: "docs".to_owned(),
        }
    );
    assert!(host.picked_files.lock().unwrap().contains(&folder));

    let corrupt = temp.path().join("corrupt.png");
    std::fs::write(&corrupt, b"not an image").unwrap();
    let error = host.prepare_picked_file(&corrupt).await.unwrap_err();
    assert_eq!(error.code, None);
    assert_eq!(
        error.message,
        "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
    );
}

#[tokio::test]
async fn file_dialog_title_follows_ui_language_setting() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(home.join(".moros")).unwrap();
    let config_path = home.join(".moros").join("config.toml");
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    std::fs::write(&config_path, "[ui]\nlanguage = \"en\"\n").unwrap();
    assert_eq!(host.file_dialog_title().await, "Add file");

    std::fs::write(&config_path, "[ui]\nlanguage = \"zh-CN\"\n").unwrap();
    assert_eq!(host.file_dialog_title().await, "添加文件");
}

#[tokio::test]
async fn read_picked_file_rejects_unpicked_and_enforces_path_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let unpicked = host
        .read_picked_file("C:/tmp/never-picked.txt")
        .await
        .unwrap_err();
    assert_eq!(unpicked.code, None);
    assert_eq!(unpicked.message, NOT_PICKED_FILE_MESSAGE);

    let empty = host.read_picked_file("").await.unwrap_err();
    assert_eq!(empty.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty.message, "Picked file path must not be empty");

    let too_long = host.read_picked_file(&"a".repeat(4097)).await.unwrap_err();
    assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
    assert_eq!(too_long.message, "Picked file path is too long");

    let at_limit = host.read_picked_file(&"a".repeat(4096)).await.unwrap_err();
    assert_eq!(at_limit.code, None);
    assert_eq!(at_limit.message, NOT_PICKED_FILE_MESSAGE);
}

#[tokio::test]
async fn read_picked_file_reads_text_and_degrades_binary_and_large_files() {
    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let notes = temp.path().join("notes.txt");
    let content = "hello 世界";
    std::fs::write(&notes, content).unwrap();
    host.prepare_picked_file(&notes).await.unwrap();
    let display = notes.to_string_lossy().into_owned();
    let result = host.read_picked_file(&display).await.unwrap();
    assert_eq!(result.path, display);
    assert_eq!(result.bytes, content.len() as u64);
    assert_eq!(result.text.as_deref(), Some(content));
    assert!(!result.binary);
    assert!(!result.truncated);
    assert!(result.mtime_ms > 0.0);

    let binary = temp.path().join("data.bin");
    std::fs::write(&binary, [0u8, 1, 2]).unwrap();
    host.prepare_picked_file(&binary).await.unwrap();
    let result = host
        .read_picked_file(&binary.to_string_lossy())
        .await
        .unwrap();
    assert_eq!(result.bytes, 3);
    assert_eq!(result.text, None);
    assert!(result.binary);
    assert!(!result.truncated);

    let large = temp.path().join("large.txt");
    let large_content = vec![b'a'; 1024 * 1024 + 5];
    std::fs::write(&large, &large_content).unwrap();
    host.prepare_picked_file(&large).await.unwrap();
    let result = host
        .read_picked_file(&large.to_string_lossy())
        .await
        .unwrap();
    assert_eq!(result.bytes, large_content.len() as u64);
    assert!(result.truncated);
    assert!(!result.binary);
    let text = result.text.unwrap();
    assert_eq!(text.len(), 1024 * 1024);
    assert!(text.bytes().all(|byte| byte == b'a'));

    let photo = temp.path().join("photo.png");
    std::fs::write(&photo, png_header(10, 20)).unwrap();
    host.prepare_picked_file(&photo).await.unwrap();
    let image_error = host
        .read_picked_file(&photo.to_string_lossy())
        .await
        .unwrap_err();
    assert_eq!(image_error.code, None);
    assert_eq!(image_error.message, NOT_PICKED_FILE_MESSAGE);

    let removed = temp.path().join("removed.txt");
    std::fs::write(&removed, "gone soon").unwrap();
    host.prepare_picked_file(&removed).await.unwrap();
    std::fs::remove_file(&removed).unwrap();
    let missing_error = host
        .read_picked_file(&removed.to_string_lossy())
        .await
        .unwrap_err();
    assert_eq!(missing_error.code, None);
    assert!(!missing_error.message.is_empty());
}

#[tokio::test]
async fn prepare_image_bytes_validates_and_caches_images() {
    use base64::Engine as _;
    use moros_core::events::ImageMediaType;
    use moros_core::session::SessionImageInput;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let bytes = png_header(10, 20);
    let expected_data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let expected_data_url = format!("data:image/png;base64,{expected_data}");
    for media_type in [Some("image/png"), None] {
        let preview = host.prepare_image_bytes(&bytes, media_type).unwrap();
        assert_eq!(preview.media_type, ImageMediaType::Png);
        assert_eq!(preview.width, 10);
        assert_eq!(preview.height, 20);
        assert_eq!(preview.bytes, bytes.len());
        assert_eq!(preview.data_url, expected_data_url);
        assert_eq!(
            host.prepared_images
                .lock()
                .unwrap()
                .take(&preview.id)
                .unwrap(),
            SessionImageInput {
                media_type: ImageMediaType::Png,
                data: expected_data.clone(),
                width: 10,
                height: 20,
                source_url: None,
            }
        );
    }

    let hundred = "a".repeat(100);
    for media_type in ["image/jpeg", "image/bmp", hundred.as_str()] {
        let error = host
            .prepare_image_bytes(&bytes, Some(media_type))
            .unwrap_err();
        assert_eq!(error.code, None);
        assert_eq!(
            error.message,
            format!("Unsupported image type: {media_type}")
        );
    }

    let too_long = host
        .prepare_image_bytes(&bytes, Some(&"a".repeat(101)))
        .unwrap_err();
    assert_eq!(too_long.code.as_deref(), Some("invalid-request"));
    assert_eq!(too_long.message, "Image media type is too long");
}

#[tokio::test]
async fn prepare_image_bytes_enforces_size_and_format_limits() {
    use moros_core::llm::MAX_IMAGE_BYTES;

    let temp = tempfile::tempdir().unwrap();
    let user_data = temp.path().join("user-data");
    let documents = temp.path().join("documents");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = AppHost::open(AppHostOptions {
        user_data_dir: user_data,
        documents_dir: documents,
        home_dir: home,
    })
    .await
    .unwrap();

    let empty = host
        .prepare_image_bytes(&[], Some("image/png"))
        .unwrap_err();
    assert_eq!(empty.code, None);
    assert_eq!(empty.message, "Image is empty");

    let empty_too_long = host
        .prepare_image_bytes(&[], Some(&"a".repeat(101)))
        .unwrap_err();
    assert_eq!(empty_too_long.code.as_deref(), Some("invalid-request"));
    assert_eq!(empty_too_long.message, "Image media type is too long");

    let corrupt = host
        .prepare_image_bytes(b"not an image", Some("image/png"))
        .unwrap_err();
    assert_eq!(corrupt.code, None);
    assert_eq!(
        corrupt.message,
        "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
    );

    let wide = host
        .prepare_image_bytes(&png_header(2001, 10), None)
        .unwrap_err();
    assert_eq!(wide.code, None);
    assert_eq!(
        wide.message,
        "Image is 2001x10; the maximum is 2000x2000. Resize it before attaching."
    );

    let over_request_budget = host
        .prepare_image_bytes(&vec![0u8; MAX_IMAGE_BYTES_PER_REQUEST + 1], None)
        .unwrap_err();
    assert_eq!(over_request_budget.code, None);
    assert_eq!(
        over_request_budget.message,
        "Image is too large; the maximum is 20.0 MB"
    );

    let mut over_single_image = png_header(10, 20);
    over_single_image.resize(MAX_IMAGE_BYTES + 1, 0);
    let single_error = host
        .prepare_image_bytes(&over_single_image, Some("image/png"))
        .unwrap_err();
    assert_eq!(single_error.code, None);
    assert_eq!(
        single_error.message,
        format!(
            "Image is {}; the maximum is {}. Recompress or resize it before attaching.",
            format_image_bytes(MAX_IMAGE_BYTES + 1),
            format_image_bytes(MAX_IMAGE_BYTES)
        )
    );
}
