//! `config::bootstrap` 的行为测试；骨架内容以旧 TS 实现导出到 `fixtures/bootstrap/` 的字节为准。

use moros_core::config::{BootstrapResult, ensure_config_files};
use tempfile::tempdir;

const PROVIDERS_FIXTURE: &[u8] = include_bytes!("fixtures/bootstrap/providers.json");
const CONFIG_FIXTURE: &[u8] = include_bytes!("fixtures/bootstrap/config.toml");

#[tokio::test]
async fn creates_directory_and_both_skeleton_files() {
    let temp = tempdir().unwrap();
    let dir = temp.path().join(".moros");

    let result = ensure_config_files(temp.path()).await;

    assert_eq!(
        result,
        BootstrapResult {
            created: vec![dir.join("providers.json"), dir.join("config.toml")],
            errors: Vec::new(),
        }
    );
    assert_eq!(
        tokio::fs::read(dir.join("providers.json")).await.unwrap(),
        PROVIDERS_FIXTURE
    );
    assert_eq!(
        tokio::fs::read(dir.join("config.toml")).await.unwrap(),
        CONFIG_FIXTURE
    );
}

#[tokio::test]
async fn is_idempotent_and_never_overwrites_existing_files() {
    let temp = tempdir().unwrap();
    let dir = temp.path().join(".moros");

    let first = ensure_config_files(temp.path()).await;
    assert_eq!(first.created.len(), 2);
    assert!(first.errors.is_empty());

    let second = ensure_config_files(temp.path()).await;
    assert_eq!(second, BootstrapResult::default());
    assert_eq!(
        tokio::fs::read(dir.join("providers.json")).await.unwrap(),
        PROVIDERS_FIXTURE
    );
    assert_eq!(
        tokio::fs::read(dir.join("config.toml")).await.unwrap(),
        CONFIG_FIXTURE
    );
}

#[tokio::test]
async fn keeps_existing_file_while_creating_the_missing_one() {
    let temp = tempdir().unwrap();
    let dir = temp.path().join(".moros");
    tokio::fs::create_dir_all(&dir).await.unwrap();
    tokio::fs::write(dir.join("providers.json"), b"custom")
        .await
        .unwrap();

    let result = ensure_config_files(temp.path()).await;

    assert_eq!(
        result,
        BootstrapResult {
            created: vec![dir.join("config.toml")],
            errors: Vec::new(),
        }
    );
    assert_eq!(
        tokio::fs::read(dir.join("providers.json")).await.unwrap(),
        b"custom"
    );
    assert_eq!(
        tokio::fs::read(dir.join("config.toml")).await.unwrap(),
        CONFIG_FIXTURE
    );
}

#[tokio::test]
async fn reports_directory_creation_failure_without_panicking() {
    let temp = tempdir().unwrap();
    let dir = temp.path().join(".moros");
    tokio::fs::write(&dir, b"not a directory").await.unwrap();

    let result = ensure_config_files(temp.path()).await;

    assert!(result.created.is_empty());
    assert_eq!(result.errors.len(), 1);
    assert!(
        result.errors[0].starts_with(&format!("Cannot create {}: ", dir.display())),
        "unexpected error: {}",
        result.errors[0]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn records_file_creation_errors_and_continues() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempdir().unwrap();
    let dir = temp.path().join(".moros");
    tokio::fs::create_dir_all(&dir).await.unwrap();
    tokio::fs::write(dir.join("providers.json"), b"existing")
        .await
        .unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let result = ensure_config_files(temp.path()).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    // 以 root 运行的容器会无视目录权限，此时跳过错误分支断言。
    if result.errors.is_empty() {
        return;
    }
    assert!(result.created.is_empty());
    assert_eq!(result.errors.len(), 1);
    let expected_prefix = format!("Cannot create {}: ", dir.join("config.toml").display());
    assert!(result.errors[0].starts_with(&expected_prefix));
    assert_eq!(
        tokio::fs::read(dir.join("providers.json")).await.unwrap(),
        b"existing"
    );
    assert!(!dir.join("config.toml").exists());
}
