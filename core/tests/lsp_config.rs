use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use moros_core::lsp::{
    LspConfigFile, LspConfigOptions, LspServerConfig, default_lsp_servers, language_id_for_file,
    load_lsp_config, lsp_config_paths, merge_servers, parse_lsp_config_file,
    parse_lsp_server_config,
};
use serde_json::{Value, json};
use tempfile::tempdir;

fn write_json(path: &Path, value: &Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn write_raw(path: &Path, contents: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn server_ids(config: &LspConfigFile) -> Vec<&str> {
    config
        .servers
        .iter()
        .map(|server| server.id.as_str())
        .collect()
}

#[tokio::test]
async fn load_merges_user_and_trusted_project_over_defaults() {
    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let user_path = home.join(".moros").join("lsp.json");
    let project_path = project.join(".moros").join("lsp.json");

    write_json(
        &user_path,
        &json!({
            "servers": [
                {
                    "id": "user",
                    "languageIds": ["typescript"],
                    "extensions": [".ts"],
                    "command": "user-lsp",
                    "args": ["--stdio"]
                },
                {
                    "id": "rust",
                    "languageIds": ["rust"],
                    "extensions": [".rs"],
                    "command": "custom-rust-analyzer",
                    "args": ["--log"]
                }
            ]
        }),
    );
    write_json(
        &project_path,
        &json!({
            "servers": [
                {
                    "id": "project",
                    "languageIds": ["typescript"],
                    "extensions": [".ts"],
                    "command": "project-lsp"
                }
            ]
        }),
    );

    let seen = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let seen_hook = Arc::clone(&seen);
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warning_hook = Arc::clone(&warnings);
    let options = LspConfigOptions::new(&home, &project)
        .with_is_trusted(move |root| {
            let seen_hook = Arc::clone(&seen_hook);
            let root = root.to_path_buf();
            async move {
                seen_hook.lock().unwrap().push(root);
                Ok(true)
            }
        })
        .with_on_warning(move |message| warning_hook.lock().unwrap().push(message));

    let config = load_lsp_config(&options).await;

    assert_eq!(
        seen.lock().unwrap().as_slice(),
        std::slice::from_ref(&project)
    );
    assert!(warnings.lock().unwrap().is_empty());
    assert!(config.enabled);
    assert!(config.defaults);
    assert_eq!(
        server_ids(&config),
        vec![
            "typescript",
            "python",
            "rust",
            "go",
            "clangd",
            "user",
            "project"
        ]
    );

    let rust = &config.servers[2];
    assert_eq!(rust.command, "custom-rust-analyzer");
    assert_eq!(rust.args, vec!["--log"]);
    assert_eq!(rust.language_ids, vec!["rust"]);
    assert_eq!(rust.extensions, vec![".rs"]);

    let project_server = config.servers.last().unwrap();
    assert_eq!(project_server.command, "project-lsp");
    assert!(project_server.args.is_empty());
    assert!(project_server.initialization_options.is_none());
    assert!(project_server.settings.is_none());

    let user_server = &config.servers[5];
    assert_eq!(user_server.command, "user-lsp");
    assert_eq!(user_server.args, vec!["--stdio"]);

    assert_eq!(config.servers[0].command, "typescript-language-server");
    assert_eq!(config.servers[0].args, vec!["--stdio"]);
    assert_eq!(config.servers[1].command, "pyright-langserver");
    assert_eq!(config.servers[1].args, vec!["--stdio"]);
}

#[tokio::test]
async fn untrusted_or_failed_trust_skips_project_config() {
    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let user_path = home.join(".moros").join("lsp.json");
    let project_path = project.join(".moros").join("lsp.json");

    write_json(
        &user_path,
        &json!({
            "defaults": false,
            "servers": [{"id": "user", "command": "user-lsp"}]
        }),
    );
    write_raw(&project_path, "{not valid json");

    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warning_hook = Arc::clone(&warnings);
    let options = LspConfigOptions::new(&home, &project)
        .with_is_trusted(|_| async { Ok(false) })
        .with_on_warning(move |message| warning_hook.lock().unwrap().push(message));

    let config = load_lsp_config(&options).await;
    assert_eq!(server_ids(&config), vec!["user"]);
    assert!(warnings.lock().unwrap().is_empty());

    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    write_json(
        &home.join(".moros").join("lsp.json"),
        &json!({
            "defaults": false,
            "servers": [{"id": "user", "command": "user-lsp"}]
        }),
    );
    write_json(
        &project.join(".moros").join("lsp.json"),
        &json!({
            "defaults": false,
            "servers": [{"id": "project", "command": "project-lsp"}]
        }),
    );

    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warning_hook = Arc::clone(&warnings);
    let options = LspConfigOptions::new(&home, &project)
        .with_is_trusted(|_| async { Err::<bool, String>("boom".to_owned()) })
        .with_on_warning(move |message| warning_hook.lock().unwrap().push(message));

    let config = load_lsp_config(&options).await;
    assert_eq!(server_ids(&config), vec!["user"]);
    assert_eq!(
        warnings.lock().unwrap().as_slice(),
        &["Could not verify workspace trust for LSP config: boom".to_owned()]
    );
}

#[tokio::test]
async fn empty_missing_and_disabled_configs() {
    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warning_hook = Arc::clone(&warnings);
    let options = LspConfigOptions::new(&home, &project)
        .with_on_warning(move |message| warning_hook.lock().unwrap().push(message));
    let config = load_lsp_config(&options).await;
    assert_eq!(
        config,
        LspConfigFile {
            enabled: true,
            defaults: true,
            servers: Vec::new(),
        }
    );
    assert!(warnings.lock().unwrap().is_empty());

    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    write_json(
        &home.join(".moros").join("lsp.json"),
        &json!({
            "enabled": false,
            "defaults": false,
            "servers": [{"id": "user", "command": "user-lsp"}]
        }),
    );
    let config = load_lsp_config(&LspConfigOptions::new(&home, &project)).await;
    assert!(!config.enabled);
    assert!(!config.defaults);
    assert_eq!(
        config.servers,
        vec![LspServerConfig {
            id: "user".to_owned(),
            language_ids: Vec::new(),
            extensions: Vec::new(),
            command: "user-lsp".to_owned(),
            args: Vec::new(),
            initialization_options: None,
            settings: None,
        }]
    );

    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    write_json(
        &home.join(".moros").join("lsp.json"),
        &json!({
            "enabled": true,
            "defaults": true,
            "servers": [{"id": "user", "command": "user-lsp"}]
        }),
    );
    write_json(
        &project.join(".moros").join("lsp.json"),
        &json!({
            "enabled": false,
            "defaults": false,
            "servers": [{"id": "project", "command": "project-lsp"}]
        }),
    );
    let options = LspConfigOptions::new(&home, &project).with_is_trusted(|_| async { Ok(true) });
    let config = load_lsp_config(&options).await;
    assert!(!config.enabled);
    assert!(!config.defaults);
    assert_eq!(server_ids(&config), vec!["user", "project"]);

    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    write_json(
        &project.join(".moros").join("lsp.json"),
        &json!({"servers": [{"id": "custom", "command": "custom-lsp"}]}),
    );
    let options = LspConfigOptions::new(&home, &project).with_is_trusted(|_| async { Ok(true) });
    let config = load_lsp_config(&options).await;
    assert!(config.enabled);
    assert!(config.defaults);
    assert_eq!(
        server_ids(&config),
        vec!["typescript", "python", "rust", "go", "clangd", "custom"]
    );
}

#[tokio::test]
async fn invalid_or_unreadable_configs_warn_and_skip() {
    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let user_path = home.join(".moros").join("lsp.json");
    let project_path = project.join(".moros").join("lsp.json");
    write_raw(&user_path, [0xff, 0xfe, 0xfd]);
    write_json(
        &project_path,
        &json!({
            "defaults": false,
            "servers": [{"id": "project", "command": "project-lsp"}]
        }),
    );
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warning_hook = Arc::clone(&warnings);
    let options = LspConfigOptions::new(&home, &project)
        .with_is_trusted(|_| async { Ok(true) })
        .with_on_warning(move |message| warning_hook.lock().unwrap().push(message));
    let config = load_lsp_config(&options).await;
    assert_eq!(server_ids(&config), vec!["project"]);
    assert!(!config.defaults);
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].starts_with(&format!(
                "Could not read LSP config {}: ",
                user_path.display()
            )),
            "unexpected warning: {}",
            warnings[0]
        );
    }

    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let user_path = home.join(".moros").join("lsp.json");
    let project_path = project.join(".moros").join("lsp.json");
    write_raw(&user_path, "{not valid json");
    write_raw(&project_path, r#"{"servers":[{"id":"p"}]}"#);
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warning_hook = Arc::clone(&warnings);
    let options = LspConfigOptions::new(&home, &project)
        .with_is_trusted(|_| async { Ok(true) })
        .with_on_warning(move |message| warning_hook.lock().unwrap().push(message));
    let config = load_lsp_config(&options).await;
    assert_eq!(config, LspConfigFile::default());
    {
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings[0].starts_with(&format!("Invalid LSP config {}: ", user_path.display())),
            "unexpected warning: {}",
            warnings[0]
        );
        assert_eq!(
            warnings[1],
            format!(
                "Invalid LSP config {}: servers[0]: command is required",
                project_path.display()
            )
        );
    }

    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let project_path = project.join(".moros").join("lsp.json");
    write_json(
        &home.join(".moros").join("lsp.json"),
        &json!({
            "defaults": false,
            "servers": [{"id": "user", "command": "user-lsp"}]
        }),
    );
    write_json(&project_path, &json!({"extra": true}));
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let warning_hook = Arc::clone(&warnings);
    let options = LspConfigOptions::new(&home, &project)
        .with_is_trusted(|_| async { Ok(true) })
        .with_on_warning(move |message| warning_hook.lock().unwrap().push(message));
    let config = load_lsp_config(&options).await;
    assert_eq!(server_ids(&config), vec!["user"]);
    assert_eq!(
        warnings.lock().unwrap().as_slice(),
        &[format!(
            "Invalid LSP config {}: Unrecognized key: \"extra\"",
            project_path.display()
        )]
    );
}

#[tokio::test]
async fn public_reexports_paths_language_and_serde() {
    let servers = default_lsp_servers();
    assert_eq!(servers.len(), 5);
    assert_eq!(moros_core::lsp::config::default_lsp_servers(), servers);
    assert_eq!(
        language_id_for_file(Path::new("src/app.ts")),
        Some("typescript")
    );
    assert_eq!(
        moros_core::lsp::config::language_id_for_file(Path::new("src/app.PY")),
        Some("python")
    );

    let parsed = parse_lsp_server_config(&json!({"id": "x", "command": "cmd"})).unwrap();
    assert_eq!(
        moros_core::lsp::config::parse_lsp_server_config(&json!({"id": "x", "command": "cmd"}))
            .unwrap(),
        parsed
    );

    let file = parse_lsp_config_file(&json!({
        "enabled": true,
        "defaults": false,
        "servers": [{
            "id": "x",
            "languageIds": ["typescript"],
            "extensions": [".ts"],
            "command": "cmd",
            "args": ["--stdio"],
            "initializationOptions": {"strict": true}
        }]
    }))
    .unwrap();
    assert_eq!(
        moros_core::lsp::config::parse_lsp_config_file(&json!({
            "enabled": true,
            "defaults": false,
            "servers": [{
                "id": "x",
                "languageIds": ["typescript"],
                "extensions": [".ts"],
                "command": "cmd",
                "args": ["--stdio"],
                "initializationOptions": {"strict": true}
            }]
        }))
        .unwrap(),
        file
    );
    let text = serde_json::to_string(&file).unwrap();
    assert!(text.contains("\"languageIds\""));
    assert!(text.contains("\"initializationOptions\""));
    assert!(!text.contains("\"settings\""));
    let round_trip: LspConfigFile = serde_json::from_str(&text).unwrap();
    assert_eq!(round_trip, file);

    let mut override_rust = servers[2].clone();
    override_rust.command = "custom-rust".to_owned();
    override_rust.args = vec!["--log".to_owned()];
    let merged = merge_servers(&servers, std::slice::from_ref(&override_rust));
    assert_eq!(merged.len(), 5);
    assert_eq!(merged[2].id, "rust");
    assert_eq!(merged[2].command, "custom-rust");
    assert_eq!(
        moros_core::lsp::config::merge_servers(&servers, std::slice::from_ref(&override_rust)),
        merged
    );

    let root = tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let expected_paths = [
        home.join(".moros").join("lsp.json"),
        project.join(".moros").join("lsp.json"),
    ];
    assert_eq!(lsp_config_paths(&home, &project), expected_paths);
    assert_eq!(
        moros_core::lsp::config::lsp_config_paths(&home, &project),
        expected_paths
    );

    write_json(
        &expected_paths[1],
        &json!({
            "defaults": false,
            "servers": [{
                "id": "project",
                "command": "project-lsp",
                "args": ["--stdio"]
            }]
        }),
    );
    let options = LspConfigOptions::new(&home, &project);
    let config = moros_core::lsp::config::load_lsp_config(&options).await;
    assert_eq!(server_ids(&config), vec!["project"]);
    assert_eq!(config.servers[0].args, vec!["--stdio"]);
    assert_eq!(load_lsp_config(&options).await, config);
    assert!(
        serde_json::to_value(&config)
            .unwrap()
            .get("servers")
            .unwrap()
            .is_array()
    );
}
