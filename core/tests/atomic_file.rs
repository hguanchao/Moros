//! `support::atomic_file` 的公开行为测试（对应原 `atomic-file.test.ts`）。

use std::collections::BTreeSet;
use std::fs;

use moros_core::support::atomic_write_file;

fn temp_names(dir: &std::path::Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[tokio::test]
async fn writes_new_file_and_creates_parent_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("nested").join("deep").join("state.json");

    atomic_write_file(&target, "first\n").await.unwrap();

    assert_eq!(fs::read_to_string(&target).unwrap(), "first\n");
    assert_eq!(
        temp_names(target.parent().unwrap()),
        BTreeSet::from(["state.json".to_string()])
    );
}

#[tokio::test]
async fn replaces_existing_file_without_leaving_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("session.state.json");

    atomic_write_file(&target, "first\n").await.unwrap();
    atomic_write_file(&target, "second\n").await.unwrap();

    assert_eq!(fs::read_to_string(&target).unwrap(), "second\n");
    assert_eq!(
        temp_names(dir.path()),
        BTreeSet::from(["session.state.json".to_string()])
    );
}

#[tokio::test]
async fn writes_binary_content_verbatim() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("blob.bin");
    let bytes = [0_u8, 1, 2, 255, 128];

    atomic_write_file(&target, bytes).await.unwrap();

    assert_eq!(fs::read(&target).unwrap(), bytes);
}

#[tokio::test]
async fn cleans_up_temp_file_when_replace_fails() {
    let dir = tempfile::tempdir().unwrap();
    // 目标是一个非空目录：rename 文件覆盖目录一定失败，用来验证错误路径的清理。
    let target = dir.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), "keep").unwrap();

    let error = atomic_write_file(&target, "content\n").await.unwrap_err();
    let _ = error;

    assert_eq!(
        temp_names(dir.path()),
        BTreeSet::from(["target".to_string()])
    );
    assert_eq!(fs::read_to_string(target.join("keep.txt")).unwrap(), "keep");
}

#[tokio::test]
async fn concurrent_writes_leave_one_complete_value_without_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("shared.txt");
    let mut handles = Vec::new();
    for worker in 0..8 {
        let target = target.clone();
        handles.push(tokio::spawn(async move {
            for round in 0..10 {
                let content = format!("worker-{worker}-round-{round}\n");
                atomic_write_file(&target, content).await.unwrap();
            }
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }

    let final_text = fs::read_to_string(&target).unwrap();
    assert!(final_text.starts_with("worker-"));
    assert!(final_text.ends_with('\n'));
    assert_eq!(final_text.lines().count(), 1);
    assert_eq!(
        temp_names(dir.path()),
        BTreeSet::from(["shared.txt".to_string()])
    );
}
