use std::path::Path;

use moros_core::workspace::{
    ListDirectoryOptions, ReadTextFileOptions, WorkspaceEntryKind, assert_workspace_root,
    list_directory, read_file_bytes, read_text_file, read_text_file_at, to_posix_path,
};

#[tokio::test]
async fn list_directory_filters_ignores_sorts_and_limits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for directory in [".git", ".moros", "node_modules", "dist", "src"] {
        tokio::fs::create_dir_all(root.join(directory))
            .await
            .unwrap();
    }
    for file in [
        ".git/ignored",
        ".moros/state.json",
        "node_modules/pkg/index.js",
        "dist/out.js",
        "src/main.rs",
        ".env",
        "alpha.txt",
        "README.md",
        "阿.txt",
        "波.txt",
        "报告.md",
    ] {
        if let Some(parent) = Path::new(file).parent() {
            tokio::fs::create_dir_all(root.join(parent)).await.unwrap();
        }
        tokio::fs::write(root.join(file), "x").await.unwrap();
    }

    let entries = list_directory(&[root], "", &ListDirectoryOptions::default())
        .await
        .unwrap();
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "src",
            ".env",
            "阿.txt",
            "报告.md",
            "波.txt",
            "alpha.txt",
            "README.md",
        ]
    );
    let first = &entries[0];
    assert_eq!(first.kind, WorkspaceEntryKind::Directory);
    assert_eq!(first.path, "src");
    assert!(first.bytes.is_none());
    let alpha = entries
        .iter()
        .find(|entry| entry.name == "alpha.txt")
        .unwrap();
    assert_eq!(alpha.kind, WorkspaceEntryKind::File);
    assert_eq!(alpha.path, "alpha.txt");
    assert_eq!(alpha.bytes, Some(1));
    assert!(alpha.mtime_ms.is_some_and(|mtime| mtime > 0.0));
    assert!(!entries.iter().any(|entry| entry.path.contains('\\')));

    let visible = ListDirectoryOptions {
        include_hidden: false,
        ..Default::default()
    };
    let entries = list_directory(&[root], "", &visible).await.unwrap();
    assert!(!entries.iter().any(|entry| entry.name == ".env"));

    let limited = ListDirectoryOptions {
        max_entries: Some(2),
        ..Default::default()
    };
    let entries = list_directory(&[root], "", &limited).await.unwrap();
    assert_eq!(entries.len(), 2);
}

#[tokio::test]
async fn read_text_file_detects_binary_and_truncates() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    tokio::fs::write(root.join("hello.txt"), "hello 世界")
        .await
        .unwrap();
    tokio::fs::write(root.join("binary.bin"), [b'a', 0, b'b'])
        .await
        .unwrap();
    tokio::fs::write(root.join("long.txt"), "hello world")
        .await
        .unwrap();
    tokio::fs::write(root.join("large.bin"), [1_u8, 2, 3, 4, 5, 6])
        .await
        .unwrap();
    tokio::fs::create_dir(root.join("folder")).await.unwrap();

    let text = read_text_file(&[root], "hello.txt", &ReadTextFileOptions::default())
        .await
        .unwrap();
    assert_eq!(text.path, "hello.txt");
    assert_eq!(text.bytes, 12);
    assert_eq!(text.text.as_deref(), Some("hello 世界"));
    assert!(!text.binary);
    assert!(!text.truncated);
    assert!(text.mtime_ms > 0.0);

    let binary = read_text_file(&[root], "binary.bin", &ReadTextFileOptions::default())
        .await
        .unwrap();
    assert_eq!(binary.text, None);
    assert!(binary.binary);
    assert!(!binary.truncated);
    assert_eq!(binary.bytes, 3);

    let truncated = read_text_file(
        &[root],
        "long.txt",
        &ReadTextFileOptions { max_bytes: Some(5) },
    )
    .await
    .unwrap();
    assert_eq!(truncated.text.as_deref(), Some("hello"));
    assert!(truncated.truncated);
    assert_eq!(truncated.bytes, 11);

    let direct = read_text_file_at(
        root.join("hello.txt"),
        "display.txt",
        &ReadTextFileOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(direct.path, "display.txt");
    assert_eq!(direct.text.as_deref(), Some("hello 世界"));

    let error = read_text_file_at(
        root.join("folder"),
        "folder",
        &ReadTextFileOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "folder is not a file");

    let bytes = read_file_bytes(
        &[root],
        "large.bin",
        &ReadTextFileOptions { max_bytes: Some(4) },
    )
    .await
    .unwrap();
    assert_eq!(bytes.path, "large.bin");
    assert_eq!(bytes.bytes, 6);
    assert_eq!(bytes.data, vec![1, 2, 3, 4]);
    assert!(bytes.truncated);

    let error = read_file_bytes(&[root], "folder", &ReadTextFileOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error.message, "folder is not a file");
}

#[tokio::test]
async fn multi_root_qualifies_and_resolves_paths() {
    let primary = tempfile::tempdir().unwrap();
    let secondary = tempfile::tempdir().unwrap();
    tokio::fs::write(secondary.path().join("shared.txt"), "secondary")
        .await
        .unwrap();
    let roots = vec![
        primary.path().to_string_lossy().into_owned(),
        secondary.path().to_string_lossy().into_owned(),
    ];

    let entries = list_directory(&roots, "root:2/", &ListDirectoryOptions::default())
        .await
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, "root:2/shared.txt");
    let text = read_text_file(&roots, "root:2/shared.txt", &ReadTextFileOptions::default())
        .await
        .unwrap();
    assert_eq!(text.text.as_deref(), Some("secondary"));
    let error = read_text_file(
        &roots,
        "root:9/missing.txt",
        &ReadTextFileOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(error.message.contains("root:9"));
}

#[tokio::test]
async fn assert_workspace_root_canonicalizes_and_rejects_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    tokio::fs::write(root.join("file.txt"), "x").await.unwrap();

    let resolved = assert_workspace_root(root).await.unwrap();
    assert!(Path::new(&resolved).is_absolute());
    assert!(resolved.ends_with(root.file_name().unwrap().to_string_lossy().as_ref()));
    assert!(!resolved.starts_with("\\\\?\\"));

    let error = assert_workspace_root(root.join("file.txt"))
        .await
        .unwrap_err();
    assert_eq!(error.message, "Workspace root is not a directory");

    let outside = tempfile::tempdir().unwrap();
    tokio::fs::write(outside.path().join("secret.txt"), "secret")
        .await
        .unwrap();
    let error = read_text_file(&[root], "../secret.txt", &ReadTextFileOptions::default())
        .await
        .unwrap_err();
    assert!(!error.message.is_empty());

    assert_eq!(to_posix_path(r"a\b\c"), "a/b/c");
}

#[cfg(unix)]
#[tokio::test]
async fn list_directory_marks_symlinks_without_following() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    tokio::fs::create_dir(root.join("real")).await.unwrap();
    tokio::fs::write(root.join("real/file.txt"), "x")
        .await
        .unwrap();
    symlink(root.join("real"), root.join("link")).unwrap();

    let entries = list_directory(&[root], "", &ListDirectoryOptions::default())
        .await
        .unwrap();
    let link = entries.iter().find(|entry| entry.name == "link").unwrap();
    assert_eq!(link.kind, WorkspaceEntryKind::Symlink);
    assert_eq!(link.path, "link");
    assert!(link.bytes.is_none());
    assert!(!entries.iter().any(|entry| entry.path.starts_with("link/")));
}
