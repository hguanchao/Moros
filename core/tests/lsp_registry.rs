use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use moros_core::config::LspConfig;
use moros_core::lsp::LspManagerRegistry;
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

fn expect_error<T>(result: Result<T, String>) -> String {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}

fn write_json(path: &Path, value: &Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir_all(home.join(".moros")).unwrap();
        std::fs::create_dir_all(project.join(".moros")).unwrap();
        Self {
            _temp: temp,
            home,
            project,
        }
    }

    fn file_text(&self, relative: &str) -> String {
        self.project.join(relative).to_string_lossy().into_owned()
    }
}

#[tokio::test]
async fn caches_managers_by_key_handles_disabled_and_closes_all() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let registry = LspManagerRegistry::new(&home);
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    let config = LspConfig::default();

    let disabled = LspConfig {
        enabled: false,
        ..LspConfig::default()
    };
    assert!(registry.get_manager(&project_a, &disabled).is_none());

    let first = registry.get_manager(&project_a, &config).unwrap();
    let again = registry.get_manager(&project_a, &config).unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(first.max_results(), 100);

    let changed_max = LspConfig {
        max_results: 25,
        ..config.clone()
    };
    let by_max = registry.get_manager(&project_a, &changed_max).unwrap();
    assert!(!Arc::ptr_eq(&first, &by_max));
    assert_eq!(by_max.max_results(), 25);

    let changed_timeout = LspConfig {
        request_timeout_ms: 2_500,
        ..config.clone()
    };
    let by_timeout = registry.get_manager(&project_a, &changed_timeout).unwrap();
    assert!(!Arc::ptr_eq(&first, &by_timeout));

    let by_project = registry.get_manager(&project_b, &config).unwrap();
    assert!(!Arc::ptr_eq(&first, &by_project));

    registry.close_all().await;
    assert_eq!(
        expect_error(first.for_file("main.ts").await),
        "LSP manager is closed"
    );
    assert!(registry.get_manager(&project_a, &config).is_none());
    registry.close_all().await;
    assert!(registry.get_manager(&project_a, &config).is_none());
}

#[tokio::test]
async fn concurrent_get_manager_returns_same_instance() {
    let temp = tempdir().unwrap();
    let registry = Arc::new(LspManagerRegistry::new(temp.path().join("home")));
    let project = temp.path().join("project");
    let config = LspConfig::default();

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let registry = Arc::clone(&registry);
        let project = project.clone();
        let config = config.clone();
        tasks.push(tokio::spawn(async move {
            registry.get_manager(&project, &config).unwrap()
        }));
    }
    let first = tasks.remove(0).await.unwrap();
    for task in tasks {
        assert!(Arc::ptr_eq(&first, &task.await.unwrap()));
    }
    registry.close_all().await;
}

#[tokio::test]
async fn passes_trust_and_warning_callbacks() {
    let fixture = Fixture::new();
    write_json(
        &fixture.home.join(".moros").join("lsp.json"),
        &json!({
            "defaults": false,
            "servers": [{
                "id": "user",
                "languageIds": ["typescript"],
                "extensions": [".ts"],
                "command": "user-lsp",
                "args": []
            }]
        }),
    );
    write_json(
        &fixture.project.join(".moros").join("lsp.json"),
        &json!({
            "defaults": false,
            "servers": [{
                "id": "project",
                "languageIds": ["python"],
                "extensions": [".py"],
                "command": "project-lsp",
                "args": []
            }]
        }),
    );

    let trust_calls = Arc::new(AtomicUsize::new(0));
    let seen_root = Arc::new(Mutex::new(None));
    let calls = Arc::clone(&trust_calls);
    let seen = Arc::clone(&seen_root);
    let registry = LspManagerRegistry::new(&fixture.home).with_is_trusted(move |root| {
        let calls = Arc::clone(&calls);
        let seen = Arc::clone(&seen);
        let root = root.to_path_buf();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            *seen.lock().unwrap() = Some(root);
            Ok(false)
        }
    });
    let manager = registry
        .get_manager(&fixture.project, &LspConfig::default())
        .unwrap();
    let context = manager
        .for_file(&fixture.file_text("src/main.ts"))
        .await
        .unwrap();
    assert_eq!(context.server.id, "user");
    assert_eq!(context.server.command, "user-lsp");
    assert_eq!(
        expect_error(manager.for_file(&fixture.file_text("src/main.py")).await),
        "No LSP server configured for python"
    );
    assert_eq!(trust_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        seen_root.lock().unwrap().as_deref(),
        Some(fixture.project.as_path())
    );
    registry.close_all().await;

    let fixture = Fixture::new();
    let invalid_path = fixture.home.join(".moros").join("lsp.json");
    std::fs::write(&invalid_path, "{ not-json").unwrap();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&warnings);
    let registry = LspManagerRegistry::new(&fixture.home)
        .with_on_warning(move |message| captured.lock().unwrap().push(message));
    let manager = registry
        .get_manager(&fixture.project, &LspConfig::default())
        .unwrap();
    assert_eq!(
        expect_error(manager.for_file(&fixture.file_text("src/main.ts")).await),
        "No LSP server configured for typescript"
    );
    assert_eq!(
        expect_error(manager.for_file(&fixture.file_text("src/main.rs")).await),
        "No LSP server configured for rust"
    );
    let warnings = warnings.lock().unwrap().clone();
    assert_eq!(warnings.len(), 1, "warnings: {warnings:?}");
    assert!(
        warnings[0].starts_with("Invalid LSP config "),
        "warning: {}",
        warnings[0]
    );
    assert!(warnings[0].contains(&invalid_path.to_string_lossy().into_owned()));
    registry.close_all().await;
}
