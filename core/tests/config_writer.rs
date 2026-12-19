use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use moros_core::config::{
    CompactionSettingsPatch, ConfigWriterError, GlobalConfigPatch, LimitsSettingsPatch,
    McpServersPatch, MemorySettingsPatch, RetrySettingsPatch, SettingEdit, SettingsPatch,
    TrustsPatch, UiSettingsPatch, update_global_config, update_global_mcp_servers,
    update_global_settings, update_global_trusts,
};
use moros_core::mcp::{McpServerDraft, McpServerType};

fn setup(content: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let config_path = home.path().join(".moros").join("config.toml");
    if let Some(content) = content {
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, content).unwrap();
    }
    (home, config_path)
}

fn set<T>(value: T) -> Option<SettingEdit<T>> {
    Some(SettingEdit::Set(value))
}

fn delete<T>() -> Option<SettingEdit<T>> {
    Some(SettingEdit::Delete)
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn draft_stdio(command: &str) -> McpServerDraft {
    McpServerDraft {
        server_type: Some(McpServerType::Stdio),
        command: Some(command.to_string()),
        ..Default::default()
    }
}

#[tokio::test]
async fn config_updates_existing_and_inserts_missing_before_first_table() {
    let (home, path) = setup(Some(
        "# top\nprovider = \"old\" # c\n\n[ui]\nfontSize = 14\n",
    ));
    let patch = GlobalConfigPatch {
        provider: Some("new".to_string()),
        model: Some("m".to_string()),
        reasoning_effort: Some("high".to_string()),
    };

    update_global_config(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        r#"# top
provider = "new"

model = "m"
reasoning_effort = "high"
[ui]
fontSize = 14
"#
    );
}

#[tokio::test]
async fn config_replaces_alias_spelling_with_canonical_key() {
    let (home, path) = setup(Some(
        "# top\nreasoningEffort = \"low\" # keep\n\n[ui]\nfontSize = 14\n",
    ));
    let patch = GlobalConfigPatch {
        reasoning_effort: Some("high".to_string()),
        ..Default::default()
    };

    update_global_config(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "# top\nreasoning_effort = \"high\"\n\n[ui]\nfontSize = 14\n"
    );
}

#[tokio::test]
async fn config_creates_file_when_missing() {
    let (home, path) = setup(None);
    let patch = GlobalConfigPatch {
        provider: Some("local".to_string()),
        model: Some("main".to_string()),
        reasoning_effort: None,
    };

    update_global_config(&patch, home.path()).await.unwrap();

    assert_eq!(read(&path), "provider = \"local\"\nmodel = \"main\"\n");
}

#[tokio::test]
async fn config_ignores_multiline_strings_and_table_scope() {
    let (home, path) = setup(Some(
        "desc = \"\"\"\nprovider = \"fake\"\n\"\"\"\nprovider = \"real\"\n\n[ui]\nprovider = \"in-table\"\n",
    ));
    let patch = GlobalConfigPatch {
        provider: Some("next".to_string()),
        ..Default::default()
    };

    update_global_config(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "desc = \"\"\"\nprovider = \"fake\"\n\"\"\"\nprovider = \"next\"\n\n[ui]\nprovider = \"in-table\"\n"
    );
}

#[tokio::test]
async fn config_empty_patch_does_not_touch_file() {
    let (home, path) = setup(Some("provider = \"local\"\n"));

    update_global_config(&GlobalConfigPatch::default(), home.path())
        .await
        .unwrap();

    assert_eq!(read(&path), "provider = \"local\"\n");

    let (missing_home, missing_path) = setup(None);
    update_global_config(&GlobalConfigPatch::default(), missing_home.path())
        .await
        .unwrap();
    assert!(!missing_path.exists());
}

#[tokio::test]
async fn config_duplicate_key_conflict_reports_path_and_key() {
    let (home, path) = setup(Some(
        "reasoning_effort = \"low\"\nreasoningEffort = \"high\"\n",
    ));
    let before = read(&path);
    let patch = GlobalConfigPatch {
        reasoning_effort: Some("max".to_string()),
        ..Default::default()
    };

    let error = update_global_config(&patch, home.path()).await.unwrap_err();

    let expected = format!(
        "Conflicting config keys in {}: reasoningEffort appears more than once",
        path.display()
    );
    assert!(matches!(&error, ConfigWriterError::Conflict(message) if message == &expected));
    assert_eq!(error.to_string(), expected);
    assert!(error.source().is_none());
    assert_eq!(read(&path), before);
}

#[tokio::test]
async fn config_does_not_conflict_for_duplicates_in_table_scope() {
    let (home, path) = setup(Some("[ui]\nprovider = \"a\"\nprovider = \"b\"\n"));
    let patch = GlobalConfigPatch {
        provider: Some("c".to_string()),
        ..Default::default()
    };

    update_global_config(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "provider = \"c\"\n[ui]\nprovider = \"a\"\nprovider = \"b\"\n"
    );
}

#[tokio::test]
async fn unreadable_config_reports_read_error() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join(".moros").join("config.toml");
    fs::create_dir_all(&path).unwrap();
    let patch = GlobalConfigPatch {
        provider: Some("local".to_string()),
        ..Default::default()
    };

    let error = update_global_config(&patch, home.path()).await.unwrap_err();

    assert!(matches!(
        &error,
        ConfigWriterError::CannotReadConfig { path: error_path, .. } if error_path == &path
    ));
    assert_eq!(
        error.to_string(),
        format!("Cannot read configuration file {}", path.display())
    );
    assert!(error.source().is_some());
}

#[tokio::test]
async fn trusts_creates_section_with_quoted_keys_and_blank_separator() {
    let (home, path) = setup(Some("provider = \"local\"\n"));
    let patch = TrustsPatch {
        set: vec![("/p".to_string(), true), ("/q".to_string(), false)],
        remove: Vec::new(),
    };

    update_global_trusts(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "provider = \"local\"\n\n[trusts]\n\"/p\" = true\n\"/q\" = false\n"
    );
}

#[tokio::test]
async fn trusts_creates_file_and_section_when_missing() {
    let (home, path) = setup(None);
    let patch = TrustsPatch {
        set: vec![("/p".to_string(), true)],
        remove: Vec::new(),
    };

    update_global_trusts(&patch, home.path()).await.unwrap();

    assert_eq!(read(&path), "[trusts]\n\"/p\" = true\n");
}

#[tokio::test]
async fn trusts_updates_existing_entries_and_keeps_comments_and_other_tables() {
    let (home, path) = setup(Some(
        "provider = \"local\"\n\n[trusts]\n# comment\n\"/a\" = false\nbare = true\n\"/remove\" = true\n\n[limits]\nmaxTurns = 5\n",
    ));
    let patch = TrustsPatch {
        set: vec![
            ("/a".to_string(), true),
            ("/new".to_string(), true),
            ("/remove".to_string(), false),
        ],
        remove: vec!["/remove".to_string()],
    };

    update_global_trusts(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "provider = \"local\"\n\n[trusts]\n# comment\n\"/a\" = true\nbare = true\n\n\"/new\" = true\n\"/remove\" = false\n[limits]\nmaxTurns = 5\n"
    );
}

#[tokio::test]
async fn trusts_remove_deletes_lines_and_preserves_section_layout() {
    let (home, path) = setup(Some(
        "[trusts]\n# comment\n\"/a\" = false\n\"/remove\" = true\nbare = false\n\n[limits]\nmaxTurns = 5\n",
    ));
    let patch = TrustsPatch {
        set: Vec::new(),
        remove: vec!["/remove".to_string()],
    };

    update_global_trusts(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "[trusts]\n# comment\n\"/a\" = false\nbare = false\n\n[limits]\nmaxTurns = 5\n"
    );
}

#[tokio::test]
async fn trusts_preserves_existing_quoted_spelling_and_json_escapes() {
    let (home, path) = setup(Some("[trusts]\n\"C:\\\\Projects\\\\old\" = false\n"));
    let patch = TrustsPatch {
        set: vec![
            (r"C:\Projects\old".to_string(), true),
            (r"C:\Projects\new".to_string(), false),
        ],
        remove: Vec::new(),
    };

    update_global_trusts(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "[trusts]\n\"C:\\\\Projects\\\\old\" = true\n\n\"C:\\\\Projects\\\\new\" = false\n"
    );
}

#[tokio::test]
async fn trusts_remove_only_still_rewrites_and_normalizes_missing_file() {
    let (home, path) = setup(None);
    let patch = TrustsPatch {
        set: Vec::new(),
        remove: vec!["/missing".to_string()],
    };

    update_global_trusts(&patch, home.path()).await.unwrap();

    assert_eq!(read(&path), "\n");
}

#[tokio::test]
async fn trusts_empty_patch_does_not_create_file() {
    let (home, path) = setup(None);

    update_global_trusts(&TrustsPatch::default(), home.path())
        .await
        .unwrap();

    assert!(!path.exists());
}

#[tokio::test]
async fn settings_updates_scalars_and_sections_preserving_comments() {
    let (home, path) = setup(Some(
        "# comment\nprovider = \"old\"\nreasoningEffort = \"low\"\napproval = \"ask\"\n\n[limits]\n# keep\nmaxTurns = 4\n\n[ui]\nfontSize = 12\ntheme = \"dark\"\n",
    ));
    let patch = SettingsPatch {
        provider: set("next".to_string()),
        reasoning_effort: set("high".to_string()),
        shell_path: set(r"C:\sh".to_string()),
        approval: delete(),
        limits: Some(LimitsSettingsPatch {
            max_turns: set(8),
            spill_threshold: None,
            stream_idle_timeout_sec: set(90.5),
            max_parallel_tool_calls: set(4),
        }),
        memory: Some(MemorySettingsPatch {
            enabled: set(true),
            window_messages: set(20),
            ..Default::default()
        }),
        ui: Some(UiSettingsPatch {
            theme: set("light".to_string()),
            notify: set("bell".to_string()),
            font_size: delete(),
            ..Default::default()
        }),
        ..Default::default()
    };

    update_global_settings(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        r#"# comment
provider = "next"
reasoning_effort = "high"

shell_path = "C:\\sh"
[limits]
# keep
max_turns = 8

stream_idle_timeout_sec = 90.5
max_parallel_tool_calls = 4
[ui]
theme = "light"

notify = "bell"
[memory]
enabled = true
window_messages = 20
"#
    );
}

#[tokio::test]
async fn settings_creates_missing_sections_in_declared_order() {
    let (home, path) = setup(Some("provider = \"x\"\n"));
    let patch = SettingsPatch {
        limits: Some(LimitsSettingsPatch {
            max_turns: set(5),
            ..Default::default()
        }),
        retry: Some(RetrySettingsPatch {
            max_retries: set(2),
            ..Default::default()
        }),
        compaction: Some(CompactionSettingsPatch {
            compact_at: set(0.5),
            ..Default::default()
        }),
        ui: Some(UiSettingsPatch {
            theme: set("light".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    update_global_settings(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "provider = \"x\"\n\n[limits]\nmax_turns = 5\n\n[retry]\nmax_retries = 2\n\n[compaction]\ncompact_at = 0.5\n\n[ui]\ntheme = \"light\"\n"
    );
}

#[tokio::test]
async fn settings_updates_first_duplicate_without_conflict() {
    let (home, path) = setup(Some("provider = \"one\"\nprovider = \"two\"\n"));
    let patch = SettingsPatch {
        provider: set("three".to_string()),
        ..Default::default()
    };

    update_global_settings(&patch, home.path()).await.unwrap();

    assert_eq!(read(&path), "provider = \"three\"\nprovider = \"two\"\n");
}

#[tokio::test]
async fn settings_deletes_existing_keys_and_skips_write_when_unchanged() {
    let (home, path) = setup(Some(
        "provider = \"x\"\napproval = \"ask\"\n[ui]\nfontSize = 12\ntheme = \"dark\"\n",
    ));
    let patch = SettingsPatch {
        provider: delete(),
        model: delete(),
        ui: Some(UiSettingsPatch {
            font_size: delete(),
            ..Default::default()
        }),
        ..Default::default()
    };

    update_global_settings(&patch, home.path()).await.unwrap();

    assert_eq!(read(&path), "approval = \"ask\"\n[ui]\ntheme = \"dark\"\n");

    let (unchanged_home, unchanged_path) = setup(Some("provider = \"x\"\n\n\n"));
    let delete_missing = SettingsPatch {
        model: delete(),
        ..Default::default()
    };
    update_global_settings(&delete_missing, unchanged_home.path())
        .await
        .unwrap();
    assert_eq!(read(&unchanged_path), "provider = \"x\"\n\n\n");
}

#[tokio::test]
async fn settings_recognizes_section_header_comment_and_formats_escaped_values() {
    let (home, path) = setup(Some("[ui] # keep\nfontSize=10\n"));
    let patch = SettingsPatch {
        shell_path: set("C:\\a\"b\n\t\u{7f}".to_string()),
        ui: Some(UiSettingsPatch {
            font_size: set(14),
            ..Default::default()
        }),
        ..Default::default()
    };

    update_global_settings(&patch, home.path()).await.unwrap();

    assert_eq!(
        read(&path),
        "shell_path = \"C:\\\\a\\\"b\\n\\t\\u007f\"\n[ui] # keep\nfont_size = 14\n"
    );
}

#[tokio::test]
async fn settings_empty_patch_still_reads_and_does_not_write_missing_file() {
    let (home, path) = setup(None);

    update_global_settings(&SettingsPatch::default(), home.path())
        .await
        .unwrap();
    assert!(!path.exists());

    let unreadable_home = tempfile::tempdir().unwrap();
    let unreadable_path = unreadable_home.path().join(".moros").join("config.toml");
    fs::create_dir_all(&unreadable_path).unwrap();
    let error = update_global_settings(&SettingsPatch::default(), unreadable_home.path())
        .await
        .unwrap_err();
    assert!(matches!(
        &error,
        ConfigWriterError::CannotReadConfig { path, .. } if path == &unreadable_path
    ));
    assert_eq!(
        error.to_string(),
        format!(
            "Cannot read configuration file {}",
            unreadable_path.display()
        )
    );
}

#[tokio::test]
async fn mcp_create_preserves_comments_and_formats_fields() {
    let (home, path) = setup(Some(
        "# 顶层注释\nprovider = \"local\"\n\n# 保留这段注释\n[limits]\nmaxTurns = 8\n",
    ));
    let patch = McpServersPatch {
        set: vec![(
            "files".to_string(),
            McpServerDraft {
                server_type: Some(McpServerType::Stdio),
                command: Some("npx".to_string()),
                args: Some(vec!["-y".to_string(), "mcp-server-files".to_string()]),
                env: Some(BTreeMap::from([("TOKEN".to_string(), "a=b".to_string())])),
                ..Default::default()
            },
        )],
        remove: Vec::new(),
    };

    update_global_mcp_servers(&patch, home.path())
        .await
        .unwrap();

    assert_eq!(
        read(&path),
        "# 顶层注释\nprovider = \"local\"\n\n# 保留这段注释\n[limits]\nmaxTurns = 8\n\n[mcp_servers.files]\ntype = \"stdio\"\ncommand = \"npx\"\nargs = [ \"-y\", \"mcp-server-files\" ]\nenv = { TOKEN = \"a=b\" }\n"
    );
}

#[tokio::test]
async fn mcp_update_existing_table_preserves_unknown_fields_and_comments() {
    let (home, path) = setup(Some(
        "[mcp_servers.docs]\n# 这是注释\ntype = \"stdio\"\ncommand = \"old\"\ntimeout = 30\n\n[trusts]\n",
    ));
    let patch = McpServersPatch {
        set: vec![("docs".to_string(), draft_stdio("new-cmd"))],
        remove: Vec::new(),
    };

    update_global_mcp_servers(&patch, home.path())
        .await
        .unwrap();

    assert_eq!(
        read(&path),
        "[mcp_servers.docs]\n# 这是注释\ntype = \"stdio\"\ncommand = \"new-cmd\"\ntimeout = 30\n\n[trusts]\n"
    );
}

#[tokio::test]
async fn mcp_appends_missing_fields_after_section_body() {
    let (home, path) = setup(Some(
        "[mcp_servers.docs]\ncommand = \"old\"\ntimeout = 30\n\n[trusts]\n",
    ));
    let patch = McpServersPatch {
        set: vec![(
            "docs".to_string(),
            McpServerDraft {
                command: Some("new".to_string()),
                args: Some(vec!["a".to_string(), "b".to_string()]),
                ..Default::default()
            },
        )],
        remove: Vec::new(),
    };

    update_global_mcp_servers(&patch, home.path())
        .await
        .unwrap();

    assert_eq!(
        read(&path),
        "[mcp_servers.docs]\ncommand = \"new\"\ntimeout = 30\n\nargs = [ \"a\", \"b\" ]\n[trusts]\n"
    );
}

#[tokio::test]
async fn mcp_remove_deletes_whole_table_and_keeps_following_tables() {
    let (home, path) = setup(Some(
        "[mcp_servers.a]\ntype = \"stdio\"\ncommand = \"a\"\n\n[mcp_servers.b]\ntype = \"stdio\"\ncommand = \"b\"\n\n[limits]\nmaxTurns = 8\n",
    ));
    let patch = McpServersPatch {
        set: Vec::new(),
        remove: vec!["a".to_string()],
    };

    update_global_mcp_servers(&patch, home.path())
        .await
        .unwrap();

    let output = read(&path);
    assert!(!output.contains("[mcp_servers.a]"));
    assert!(output.contains("command = \"b\""));
    assert!(output.contains("[limits]\nmaxTurns = 8"));
    assert_eq!(
        output,
        "[mcp_servers.b]\ntype = \"stdio\"\ncommand = \"b\"\n\n[limits]\nmaxTurns = 8\n"
    );
}

#[tokio::test]
async fn mcp_creates_section_with_empty_containers() {
    let (home, path) = setup(None);
    let patch = McpServersPatch {
        set: vec![(
            "x".to_string(),
            McpServerDraft {
                args: Some(Vec::new()),
                headers: Some(BTreeMap::new()),
                disabled: Some(false),
                ..Default::default()
            },
        )],
        remove: Vec::new(),
    };

    update_global_mcp_servers(&patch, home.path())
        .await
        .unwrap();

    assert_eq!(
        read(&path),
        "[mcp_servers.x]\nargs = []\nheaders = {}\ndisabled = false\n"
    );
}

#[tokio::test]
async fn mcp_empty_patch_does_not_read_or_write() {
    let (home, path) = setup(Some("provider = \"local\"\n"));

    update_global_mcp_servers(&McpServersPatch::default(), home.path())
        .await
        .unwrap();
    assert_eq!(read(&path), "provider = \"local\"\n");

    let (missing_home, missing_path) = setup(None);
    update_global_mcp_servers(&McpServersPatch::default(), missing_home.path())
        .await
        .unwrap();
    assert!(!missing_path.exists());
}
