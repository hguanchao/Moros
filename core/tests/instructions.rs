use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use moros_core::instructions::{
    InstructionSkipCallback, InstructionsError, MAX_INSTRUCTION_BYTES, UserInstructionsSnapshot,
    WorkspaceInstructionFile, WorkspaceInstructions, WorkspaceInstructionsOptions,
    load_workspace_instructions, read_user_instructions, write_user_instructions,
};
use serde_json::json;

fn user_path(home: &std::path::Path) -> PathBuf {
    home.join(".moros").join("AGENTS.md")
}

fn write_bytes(path: &std::path::Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn options(
    home: &std::path::Path,
    project_root: &std::path::Path,
    roots: Vec<PathBuf>,
    include_project: bool,
) -> WorkspaceInstructionsOptions {
    WorkspaceInstructionsOptions {
        home_dir: home.to_path_buf(),
        project_root: project_root.to_path_buf(),
        roots,
        include_project,
        on_skip: None,
    }
}

#[tokio::test]
async fn reads_missing_user_file_as_empty_and_saves_atomically() {
    let home = tempfile::tempdir().unwrap();
    let initial = read_user_instructions(home.path()).await.unwrap();
    assert_eq!(
        initial,
        UserInstructionsSnapshot {
            content: String::new(),
            revision: None,
            oversized: false,
            max_bytes: MAX_INSTRUCTION_BYTES,
        }
    );

    let saved = write_user_instructions(home.path(), "Use concise answers.\n", None)
        .await
        .unwrap();
    assert_eq!(saved.content, "Use concise answers.\n");
    assert!(!saved.oversized);
    assert_eq!(saved.max_bytes, MAX_INSTRUCTION_BYTES);
    let revision = saved.revision.as_deref().unwrap();
    assert_eq!(revision.len(), 64);
    assert!(
        revision
            .chars()
            .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
    );

    assert_eq!(
        fs::read_to_string(user_path(home.path())).unwrap(),
        "Use concise answers.\n"
    );
    assert_eq!(read_user_instructions(home.path()).await.unwrap(), saved);
}

#[tokio::test]
async fn rejects_oversized_saves_by_utf8_bytes_and_preserves_previous_file() {
    let home = tempfile::tempdir().unwrap();
    let mut exact = "中".repeat(MAX_INSTRUCTION_BYTES / 3);
    exact.push_str(&"x".repeat(MAX_INSTRUCTION_BYTES - exact.len()));
    assert_eq!(exact.len(), MAX_INSTRUCTION_BYTES);

    let saved = write_user_instructions(home.path(), &exact, None)
        .await
        .unwrap();
    assert_eq!(saved.content.len(), MAX_INSTRUCTION_BYTES);

    let too_large = format!("{exact}x");
    let error = write_user_instructions(home.path(), &too_large, saved.revision.as_deref())
        .await
        .unwrap_err();
    assert!(matches!(error, InstructionsError::Message(message) if message.contains("32 KiB")));
    assert_eq!(fs::read(user_path(home.path())).unwrap(), exact.as_bytes());
}

#[tokio::test]
async fn detects_external_edit_instead_of_overwriting() {
    let home = tempfile::tempdir().unwrap();
    let original = write_user_instructions(home.path(), "original", None)
        .await
        .unwrap();
    fs::write(user_path(home.path()), "external edit").unwrap();

    let error = write_user_instructions(home.path(), "my draft", original.revision.as_deref())
        .await
        .unwrap_err();
    assert_eq!(error, InstructionsError::Conflict);
    assert_eq!(
        error.to_string(),
        "个性化指令文件已在其他位置修改，请重新加载后再保存"
    );
    assert_eq!(
        fs::read_to_string(user_path(home.path())).unwrap(),
        "external edit"
    );
}

#[tokio::test]
async fn serializes_same_revision_saves_against_first_write() {
    let home = tempfile::tempdir().unwrap();
    let first = write_user_instructions(home.path(), "first", None)
        .await
        .unwrap();
    assert!(first.revision.is_some());

    let error = write_user_instructions(home.path(), "second", None)
        .await
        .unwrap_err();
    assert_eq!(error, InstructionsError::Conflict);
    assert_eq!(fs::read_to_string(user_path(home.path())).unwrap(), "first");
}

#[tokio::test]
async fn does_not_load_oversized_file_into_editor_or_truncate_it() {
    let home = tempfile::tempdir().unwrap();
    let content = "x".repeat(MAX_INSTRUCTION_BYTES + 1);
    let path = user_path(home.path());
    write_bytes(&path, content.as_bytes());

    let snapshot = read_user_instructions(home.path()).await.unwrap();
    assert_eq!(snapshot.content, "");
    assert!(snapshot.oversized);
    assert_eq!(snapshot.revision, None);
    assert_eq!(snapshot.max_bytes, MAX_INSTRUCTION_BYTES);
    assert_eq!(fs::read(&path).unwrap(), content.as_bytes());
}

#[tokio::test]
async fn runtime_save_refuses_existing_oversized_file() {
    let home = tempfile::tempdir().unwrap();
    let content = "x".repeat(MAX_INSTRUCTION_BYTES + 1);
    write_bytes(&user_path(home.path()), content.as_bytes());

    let error = write_user_instructions(home.path(), "draft", None)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "现有个性化指令超过 32 KiB，请在外部缩减后重新载入"
    );
}

#[tokio::test]
async fn truncates_runtime_instructions_at_valid_utf8_boundary() {
    let home = tempfile::tempdir().unwrap();
    let content = format!("{}中尾部", "a".repeat(MAX_INSTRUCTION_BYTES - 1));
    write_bytes(&user_path(home.path()), content.as_bytes());

    let loaded =
        load_workspace_instructions(&options(home.path(), home.path(), vec![], false)).await;
    let user = loaded.user.expect("user instructions loaded");
    assert!(user.truncated);
    assert_eq!(user.content, "a".repeat(MAX_INSTRUCTION_BYTES - 1));
    assert!(!user.content.contains('\u{FFFD}'));
    assert_eq!(user.path, user_path(home.path()));
    assert!(loaded.project.is_none());
    assert!(loaded.projects.is_none());
}

#[tokio::test]
async fn rejects_non_files_and_invalid_utf8_user_instructions() {
    let directory_home = tempfile::tempdir().unwrap();
    fs::create_dir_all(user_path(directory_home.path())).unwrap();
    let error = read_user_instructions(directory_home.path())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "个性化指令路径不是普通文件");

    let invalid_home = tempfile::tempdir().unwrap();
    write_bytes(&user_path(invalid_home.path()), &[0xff]);
    let error = read_user_instructions(invalid_home.path())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "个性化指令文件不是有效的 UTF-8 文本");
}

#[tokio::test]
async fn preserves_bom_and_crlf_bytes_when_saving_unchanged_content() {
    let home = tempfile::tempdir().unwrap();
    let original = "\u{FEFF}line one\r\nline two\r\n".as_bytes();
    write_bytes(&user_path(home.path()), original);

    let snapshot = read_user_instructions(home.path()).await.unwrap();
    assert_eq!(snapshot.content, "\u{FEFF}line one\r\nline two\r\n");
    let saved =
        write_user_instructions(home.path(), &snapshot.content, snapshot.revision.as_deref())
            .await
            .unwrap();
    assert_eq!(saved.revision, snapshot.revision);
    assert_eq!(fs::read(user_path(home.path())).unwrap(), original);
}

#[tokio::test]
async fn loads_user_and_project_layers_in_root_order_with_deduplication() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    write_bytes(&home.join(".moros").join("AGENTS.md"), b"user");
    write_bytes(&project_a.join("AGENTS.md"), b"project a");
    write_bytes(&project_b.join("AGENTS.md"), b"project b");

    let loaded = load_workspace_instructions(&options(
        &home,
        &project_a,
        vec![project_b.clone(), project_a.clone()],
        true,
    ))
    .await;
    let user = loaded.user.expect("user layer");
    assert_eq!(user.content, "user");
    assert_eq!(user.path, user_path(&home));
    let project = loaded.project.expect("primary project layer");
    assert_eq!(project.content, "project a");
    assert_eq!(project.path, project_a.join("AGENTS.md"));
    let projects = loaded.projects.expect("project list");
    assert_eq!(projects.len(), 2);
    assert_eq!(projects[0].content, "project a");
    assert_eq!(projects[1].content, "project b");

    let user_only =
        load_workspace_instructions(&options(&home, &project_a, vec![project_b], false)).await;
    assert_eq!(user_only.user.expect("user layer").content, "user");
    assert!(user_only.project.is_none());
    assert!(user_only.projects.is_none());
}

#[tokio::test]
async fn reports_skipped_entries_in_order_and_keeps_reading_other_roots() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    let project_c = temp.path().join("project-c");
    write_bytes(&project_a.join("AGENTS.md"), " \n\u{feff}\t".as_bytes());
    fs::create_dir_all(project_b.join("AGENTS.md")).unwrap();
    write_bytes(&project_c.join("AGENTS.md"), b"project c");

    let messages = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&messages);
    let on_skip: InstructionSkipCallback = Arc::new(move |message: &str| {
        sink.lock().unwrap().push(message.to_owned());
    });
    let mut opts = options(
        &home,
        &project_a,
        vec![project_b.clone(), project_c.clone()],
        true,
    );
    opts.on_skip = Some(on_skip);

    let loaded = load_workspace_instructions(&opts).await;
    assert!(loaded.user.is_none());
    let project = loaded.project.expect("project c still loaded");
    assert_eq!(project.content, "project c");
    assert_eq!(project.path, project_c.join("AGENTS.md"));
    assert_eq!(loaded.projects.unwrap().len(), 1);

    let messages = messages.lock().unwrap();
    assert_eq!(messages.len(), 2);
    assert!(messages[0].starts_with("Skipped empty instruction file "));
    assert!(messages[0].contains(&project_a.join("AGENTS.md").display().to_string()));
    assert!(messages[1].starts_with("Skipped instruction file "));
    assert!(messages[1].contains(&project_b.join("AGENTS.md").display().to_string()));
}

#[tokio::test]
async fn workspace_reads_replace_invalid_utf8_like_node_utf8() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    write_bytes(&project.join("AGENTS.md"), &[b'o', b'k', 0xff, b'x']);

    let loaded = load_workspace_instructions(&options(&home, &project, vec![], true)).await;
    let file = loaded.project.expect("lossy project instructions");
    assert_eq!(file.content, "ok\u{FFFD}x");
    assert!(!file.truncated);
}

#[test]
fn serializes_snapshot_and_workspace_instructions_shapes() {
    let snapshot = UserInstructionsSnapshot {
        content: String::new(),
        revision: None,
        oversized: false,
        max_bytes: MAX_INSTRUCTION_BYTES,
    };
    assert_eq!(
        serde_json::to_string(&snapshot).unwrap(),
        r#"{"content":"","revision":null,"oversized":false,"maxBytes":32768}"#
    );

    let empty = WorkspaceInstructions::default();
    assert_eq!(serde_json::to_string(&empty).unwrap(), "{}");

    let file = WorkspaceInstructionFile {
        path: PathBuf::from("AGENTS.md"),
        content: "rules".to_owned(),
        truncated: false,
    };
    let loaded = WorkspaceInstructions {
        user: None,
        project: Some(file.clone()),
        projects: Some(vec![file]),
    };
    let value = serde_json::to_value(&loaded).unwrap();
    assert!(value.get("user").is_none());
    assert!(value["project"]["path"].is_string());
    assert_eq!(value["project"]["content"], json!("rules"));
    assert_eq!(value["projects"][0]["truncated"], json!(false));
}
