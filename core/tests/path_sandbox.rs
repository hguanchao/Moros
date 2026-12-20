use std::path::Path;
use std::sync::Arc;

use moros_core::harness::{
    PathPlatform, PathSandboxError, PathSandboxOptions, RealpathFn, RealpathFuture,
    is_inside_spill_directory, qualify_workspace_path, resolve_sandbox_path,
    unqualify_workspace_path, validate_windows_path,
};

fn root_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn canonical_text(path: &Path) -> String {
    let mut text = std::fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    #[cfg(windows)]
    {
        const UNC_PREFIX: &str = "\\\\?\\UNC\\";
        const VERBATIM_PREFIX: &str = "\\\\?\\";
        if let Some(rest) = text.strip_prefix(UNC_PREFIX) {
            text = format!("\\\\{rest}");
        } else if let Some(rest) = text.strip_prefix(VERBATIM_PREFIX) {
            let bytes = rest.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/')
            {
                text = rest.to_owned();
            }
        }
    }
    text
}

fn identity_realpath() -> RealpathFn {
    Arc::new(|path: String| -> RealpathFuture { Box::pin(async move { Ok(path) }) })
}

#[tokio::test]
async fn resolves_relative_and_absolute_paths_inside_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir_all(root.join("sub")).unwrap();
    let file = root.join("sub").join("note.txt");
    std::fs::write(&file, "hello").unwrap();
    std::fs::write(root.join("top.txt"), "top").unwrap();

    let roots = vec![root_string(root)];
    let options = PathSandboxOptions::default();
    let expected_file = canonical_text(&file);

    assert_eq!(
        resolve_sandbox_path(&roots, "sub/note.txt", &options)
            .await
            .unwrap(),
        expected_file
    );
    assert_eq!(
        resolve_sandbox_path(&roots, &expected_file, &options)
            .await
            .unwrap(),
        expected_file
    );
    assert_eq!(
        resolve_sandbox_path(&roots, ".", &options).await.unwrap(),
        canonical_text(root)
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "sub", &options).await.unwrap(),
        canonical_text(&root.join("sub"))
    );
}

#[tokio::test]
async fn rejects_lexical_escapes_and_outside_absolute_paths() {
    let temp = tempfile::tempdir().unwrap();
    let roots = vec![root_string(temp.path())];
    let options = PathSandboxOptions::default();

    for input in ["../outside.txt", "sub/../../outside.txt"] {
        let error = resolve_sandbox_path(&roots, input, &options)
            .await
            .unwrap_err();
        assert_eq!(error.message, "Path escapes the project root");
        assert!(!error.is_missing());
    }

    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("secret.txt");
    std::fs::write(&outside_file, "secret").unwrap();
    let error = resolve_sandbox_path(&roots, &root_string(&outside_file), &options)
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path escapes the project root");
}

#[tokio::test]
async fn rejects_protected_project_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join(".moros")).unwrap();
    std::fs::create_dir_all(root.join("sub").join(".git")).unwrap();
    let roots = vec![root_string(root)];
    let options = PathSandboxOptions::default();

    for input in [".git/config", ".moros/state.json", "sub/.git/HEAD"] {
        let error = resolve_sandbox_path(&roots, input, &options)
            .await
            .unwrap_err();
        assert_eq!(
            error.message,
            "Access to protected project metadata is not allowed"
        );
    }

    #[cfg(windows)]
    {
        for input in [".GIT/config", ".Moros/state.json"] {
            let error = resolve_sandbox_path(&roots, input, &options)
                .await
                .unwrap_err();
            assert_eq!(
                error.message,
                "Access to protected project metadata is not allowed"
            );
        }
    }
}

#[tokio::test]
async fn resolves_and_round_trips_multiple_roots() {
    let primary = tempfile::tempdir().unwrap();
    let secondary = tempfile::tempdir().unwrap();
    std::fs::write(secondary.path().join("shared.txt"), "secondary").unwrap();
    std::fs::write(secondary.path().join("only.txt"), "only").unwrap();

    let primary_root = root_string(primary.path());
    let secondary_root = root_string(secondary.path());
    let roots = vec![primary_root.clone(), secondary_root.clone()];
    let options = PathSandboxOptions::default();
    let host = PathPlatform::host();

    let secondary_file = canonical_text(&secondary.path().join("shared.txt"));

    // Relative input falls through the primary root (missing) to the secondary root.
    assert_eq!(
        resolve_sandbox_path(&roots, "shared.txt", &options)
            .await
            .unwrap(),
        secondary_file
    );

    std::fs::write(primary.path().join("shared.txt"), "primary").unwrap();
    let primary_file = canonical_text(&primary.path().join("shared.txt"));
    assert_eq!(
        resolve_sandbox_path(&roots, "root:1/shared.txt", &options)
            .await
            .unwrap(),
        primary_file
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "root:2/shared.txt", &options)
            .await
            .unwrap(),
        secondary_file
    );
    assert_eq!(
        resolve_sandbox_path(&roots, &secondary_file, &options)
            .await
            .unwrap(),
        secondary_file
    );

    assert_eq!(
        qualify_workspace_path(&roots, &secondary_file, host).unwrap(),
        "root:2/shared.txt"
    );
    assert_eq!(
        qualify_workspace_path(&roots, &primary_file, host).unwrap(),
        "root:1/shared.txt"
    );
    assert_eq!(
        qualify_workspace_path(&roots, &root_string(secondary.path()), host).unwrap(),
        "root:2/"
    );
    assert_eq!(
        unqualify_workspace_path(&roots, "root:2/shared.txt", host).unwrap(),
        secondary.path().join("shared.txt").to_string_lossy()
    );
    assert_eq!(
        unqualify_workspace_path(&roots, "plain.txt", host).unwrap(),
        primary.path().join("plain.txt").to_string_lossy()
    );

    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("outside.txt");
    let error = qualify_workspace_path(&roots, &root_string(&outside_file), host).unwrap_err();
    assert_eq!(error.message, "Path is outside all workspace roots");

    for bad in ["root:3/shared.txt", "root:0/shared.txt"] {
        let error = unqualify_workspace_path(&roots, bad, host).unwrap_err();
        assert_eq!(
            error.message,
            format!("Unknown workspace root in path: {bad}")
        );
    }
}

#[tokio::test]
async fn qualify_and_unqualify_choose_longest_root_and_handle_edges() {
    let host = PathPlatform::host();
    let nested = tempfile::tempdir().unwrap();
    let sub = nested.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("file.txt"), "nested").unwrap();

    let outer_root = root_string(nested.path());
    let inner_root = root_string(&sub);
    let target = root_string(&sub.join("file.txt"));

    let roots = vec![outer_root.clone(), inner_root.clone()];
    assert_eq!(
        qualify_workspace_path(&roots, &target, host).unwrap(),
        "root:2/file.txt"
    );
    let duplicate_roots = vec![outer_root.clone(), outer_root.clone()];
    assert_eq!(
        qualify_workspace_path(&duplicate_roots, &outer_root, host).unwrap(),
        "root:1/"
    );

    let single = vec![inner_root.clone()];
    assert_eq!(
        qualify_workspace_path(&single, &target, host).unwrap(),
        "file.txt"
    );
    assert_eq!(
        qualify_workspace_path(&single, &inner_root, host).unwrap(),
        ""
    );
    assert_eq!(
        qualify_workspace_path(&roots, &inner_root, host).unwrap(),
        "root:2/"
    );

    let empty: Vec<String> = Vec::new();
    assert_eq!(
        unqualify_workspace_path(&empty, "plain.txt", host)
            .unwrap_err()
            .message,
        "No workspace roots configured"
    );
    assert_eq!(
        unqualify_workspace_path(&empty, "root:1/a.txt", host)
            .unwrap_err()
            .message,
        "Unknown workspace root in path: root:1/a.txt"
    );
}

#[test]
fn qualify_and_unqualify_support_windows_semantics_on_any_host() {
    let windows = PathPlatform::Windows;
    let roots = ["C:\\Work\\App"];
    assert_eq!(
        qualify_workspace_path(&roots, "c:/work/app/src/a.ts", windows).unwrap(),
        "src/a.ts"
    );

    let nested_roots = ["C:\\Work", "C:\\Work\\App"];
    assert_eq!(
        qualify_workspace_path(&nested_roots, "C:\\Work\\App\\src\\a.ts", windows).unwrap(),
        "root:2/src/a.ts"
    );
    assert_eq!(
        qualify_workspace_path(&nested_roots, "C:\\Work\\lib\\a.ts", windows).unwrap(),
        "root:1/lib/a.ts"
    );
    let duplicate_roots = ["C:\\Work\\App", "c:\\work\\app"];
    assert_eq!(
        qualify_workspace_path(&duplicate_roots, "C:\\WORK\\APP\\a.ts", windows).unwrap(),
        "root:1/a.ts"
    );
    assert_eq!(
        qualify_workspace_path(&roots, "D:\\Other\\a.ts", windows)
            .unwrap_err()
            .message,
        "Path is outside all workspace roots"
    );

    let two_roots = ["C:\\Work\\One", "C:\\Work\\Two"];
    assert_eq!(
        unqualify_workspace_path(&two_roots, "root:2/dir\\a.txt", windows).unwrap(),
        "C:\\Work\\Two\\dir\\a.txt"
    );
    assert_eq!(
        unqualify_workspace_path(&two_roots, "root:01/a.txt", windows).unwrap(),
        "C:\\Work\\One\\a.txt"
    );
    assert_eq!(
        unqualify_workspace_path(&two_roots, "root:1/a\nb.txt", windows).unwrap(),
        "C:\\Work\\One\\a\nb.txt"
    );
    assert_eq!(
        unqualify_workspace_path(&two_roots, "plain.txt", windows).unwrap(),
        "C:\\Work\\One\\plain.txt"
    );
    assert_eq!(
        unqualify_workspace_path(&two_roots, "root:9/x", windows)
            .unwrap_err()
            .message,
        "Unknown workspace root in path: root:9/x"
    );
}

#[test]
fn qualify_supports_unc_roots_and_unqualify_absolute_remainders() {
    let windows = PathPlatform::Windows;
    let unc_roots = ["\\\\server\\share\\root"];
    assert_eq!(
        qualify_workspace_path(&unc_roots, "\\\\server\\share\\root\\a.txt", windows).unwrap(),
        "a.txt"
    );
    assert_eq!(
        qualify_workspace_path(&unc_roots, "\\\\server\\share\\root", windows).unwrap(),
        ""
    );

    let mixed_roots = ["C:\\w", "\\\\server\\share\\root"];
    assert_eq!(
        qualify_workspace_path(&mixed_roots, "\\\\server\\share\\root\\a.txt", windows).unwrap(),
        "root:2/a.txt"
    );
    assert_eq!(
        qualify_workspace_path(&["C:\\w"], "\\\\server\\share\\root\\a.txt", windows)
            .unwrap_err()
            .message,
        "Path is outside all workspace roots"
    );

    let roots = ["C:\\Work\\One", "C:\\Work\\Two"];
    assert_eq!(
        unqualify_workspace_path(&roots, "root:1/D:\\escape", windows).unwrap(),
        "D:\\escape"
    );
    assert_eq!(
        unqualify_workspace_path(&roots, "root:1//abs", windows).unwrap(),
        "C:\\abs"
    );
    assert_eq!(
        unqualify_workspace_path(&["C:\\Work\\One"], "root:1/", windows).unwrap(),
        "C:\\Work\\One"
    );
    assert_eq!(
        qualify_workspace_path(&["C:\\"], "C:\\foo\\a.txt", windows).unwrap(),
        "foo/a.txt"
    );
    assert_eq!(
        qualify_workspace_path(&["C:\\", "C:\\foo"], "C:\\foo\\a.txt", windows).unwrap(),
        "root:2/a.txt"
    );
}

#[tokio::test]
async fn expands_home_paths_and_rejects_home_outside_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("note.txt"), "home note").unwrap();
    std::fs::write(root.join("~literal.txt"), "literal").unwrap();

    let roots = vec![root_string(root)];
    let options = PathSandboxOptions {
        home_dir: Some(root_string(&home)),
        ..PathSandboxOptions::default()
    };
    let expected_note = canonical_text(&home.join("note.txt"));
    assert_eq!(
        resolve_sandbox_path(&roots, "~/note.txt", &options)
            .await
            .unwrap(),
        expected_note
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "~\\note.txt", &options)
            .await
            .unwrap(),
        expected_note
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "~", &options).await.unwrap(),
        canonical_text(&home)
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "~literal.txt", &options)
            .await
            .unwrap(),
        canonical_text(&root.join("~literal.txt"))
    );

    let outside_home = tempfile::tempdir().unwrap();
    let outside_options = PathSandboxOptions {
        home_dir: Some(root_string(outside_home.path())),
        ..PathSandboxOptions::default()
    };
    let error = resolve_sandbox_path(&roots, "~/note.txt", &outside_options)
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path escapes the project root");
}

#[tokio::test]
async fn allow_missing_leaf_returns_normalized_future_path_without_creating_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir_all(root.join("existing")).unwrap();
    let roots = vec![root_string(root)];

    let missing = root.join("new").join("deep").join("file.txt");
    let default_error =
        resolve_sandbox_path(&roots, "new/deep/file.txt", &PathSandboxOptions::default())
            .await
            .unwrap_err();
    assert!(default_error.is_missing());

    let options = PathSandboxOptions {
        allow_missing_leaf: true,
        ..PathSandboxOptions::default()
    };
    let resolved = resolve_sandbox_path(&roots, "new/deep/file.txt", &options)
        .await
        .unwrap();
    let expected = format!(
        "{}{}new{}deep{}file.txt",
        canonical_text(root),
        std::path::MAIN_SEPARATOR,
        std::path::MAIN_SEPARATOR,
        std::path::MAIN_SEPARATOR
    );
    assert_eq!(resolved, expected);
    assert!(!missing.exists());

    let resolved_sub = resolve_sandbox_path(&roots, "existing/a/b.txt", &options)
        .await
        .unwrap();
    let expected_sub = format!(
        "{}{}existing{}a{}b.txt",
        canonical_text(root),
        std::path::MAIN_SEPARATOR,
        std::path::MAIN_SEPARATOR,
        std::path::MAIN_SEPARATOR
    );
    assert_eq!(resolved_sub, expected_sub);
}

#[tokio::test]
async fn allow_missing_leaf_still_fails_when_root_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let missing_root = temp.path().join("missing-root");
    let roots = vec![root_string(&missing_root)];
    let options = PathSandboxOptions {
        allow_missing_leaf: true,
        ..PathSandboxOptions::default()
    };
    let error = resolve_sandbox_path(&roots, "file.txt", &options)
        .await
        .unwrap_err();
    assert!(error.is_missing());
    assert!(!error.message.is_empty());
}

#[tokio::test]
async fn empty_roots_and_unknown_root_prefix_errors() {
    let roots: Vec<String> = Vec::new();
    let options = PathSandboxOptions::default();
    assert_eq!(
        resolve_sandbox_path(&roots, "file.txt", &options)
            .await
            .unwrap_err()
            .message,
        "No workspace roots configured"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "root:1/file.txt", &options)
            .await
            .unwrap_err()
            .message,
        "Unknown workspace root in path: root:1/file.txt"
    );
}

#[tokio::test]
async fn resolves_unicode_and_space_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let nested = root.join("中文 目录");
    std::fs::create_dir_all(&nested).unwrap();
    let file = nested.join("文件 1.txt");
    std::fs::write(&file, "内容").unwrap();

    let roots = vec![root_string(root)];
    let resolved = resolve_sandbox_path(
        &roots,
        "中文 目录/文件 1.txt",
        &PathSandboxOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(resolved, canonical_text(&file));
}

#[tokio::test]
async fn simulates_posix_semantics_on_any_host() {
    let platform = PathPlatform::Posix;
    let options = PathSandboxOptions {
        platform: Some(platform),
        realpath: Some(identity_realpath()),
        allow_missing_leaf: true,
        home_dir: Some("/home/user".to_owned()),
        ..PathSandboxOptions::default()
    };
    let roots = vec!["/workspace".to_owned()];

    assert_eq!(
        resolve_sandbox_path(&roots, "src/app.ts", &options)
            .await
            .unwrap(),
        "/workspace/src/app.ts"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "src/../lib/app.ts", &options)
            .await
            .unwrap(),
        "/workspace/lib/app.ts"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "root:1/src/app.ts", &options)
            .await
            .unwrap(),
        "/workspace/src/app.ts"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, ".GIT/config", &options)
            .await
            .unwrap(),
        "/workspace/.GIT/config"
    );

    for (input, message) in [
        ("../escape", "Path escapes the project root"),
        ("/etc/passwd", "Path escapes the project root"),
        (
            ".git/config",
            "Access to protected project metadata is not allowed",
        ),
        (
            "sub/.moros/state",
            "Access to protected project metadata is not allowed",
        ),
    ] {
        let error = resolve_sandbox_path(&roots, input, &options)
            .await
            .unwrap_err();
        assert_eq!(error.message, message, "input={input}");
    }

    let multi_roots = vec!["/work/one".to_owned(), "/work/two".to_owned()];
    assert_eq!(
        resolve_sandbox_path(&multi_roots, "/work/two/a.txt", &options)
            .await
            .unwrap(),
        "/work/two/a.txt"
    );
    assert_eq!(
        resolve_sandbox_path(&multi_roots, "root:2/a.txt", &options)
            .await
            .unwrap(),
        "/work/two/a.txt"
    );
    assert_eq!(
        resolve_sandbox_path(&multi_roots, "/other/a.txt", &options)
            .await
            .unwrap_err()
            .message,
        "Path escapes the project root"
    );

    let home_roots = vec!["/home".to_owned()];
    assert_eq!(
        resolve_sandbox_path(&home_roots, "~/docs/a.txt", &options)
            .await
            .unwrap(),
        "/home/user/docs/a.txt"
    );
    assert_eq!(
        resolve_sandbox_path(&home_roots, "~", &options)
            .await
            .unwrap(),
        "/home/user"
    );
    assert_eq!(
        resolve_sandbox_path(&home_roots, "~other", &options)
            .await
            .unwrap(),
        "/home/~other"
    );

    assert_eq!(
        qualify_workspace_path(&multi_roots, "/work/two/a.txt", platform).unwrap(),
        "root:2/a.txt"
    );
    assert_eq!(
        unqualify_workspace_path(&multi_roots, "root:2/a.txt", platform).unwrap(),
        "/work/two/a.txt"
    );
}

#[tokio::test]
async fn allow_missing_leaf_walks_up_with_injected_realpath_and_checks_symlinked_parent() {
    let platform = PathPlatform::Posix;
    let realpath: RealpathFn = Arc::new(|path: String| -> RealpathFuture {
        Box::pin(async move {
            if path == "/workspace/new" || path.starts_with("/workspace/new/") {
                Err(PathSandboxError::missing("ENOENT"))
            } else if path == "/workspace/link" || path.starts_with("/workspace/link/") {
                Ok("/outside".to_owned())
            } else {
                Ok(path)
            }
        })
    });
    let options = PathSandboxOptions {
        platform: Some(platform),
        realpath: Some(realpath),
        allow_missing_leaf: true,
        ..PathSandboxOptions::default()
    };
    let roots = vec!["/workspace".to_owned()];

    assert_eq!(
        resolve_sandbox_path(&roots, "new/deep/file.txt", &options)
            .await
            .unwrap(),
        "/workspace/new/deep/file.txt"
    );

    let error = resolve_sandbox_path(&roots, "link/new/file.txt", &options)
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path escapes the project root");
}

#[tokio::test]
async fn non_missing_realpath_errors_propagate_unchanged() {
    let platform = PathPlatform::Posix;
    let realpath: RealpathFn = Arc::new(|path: String| -> RealpathFuture {
        Box::pin(async move {
            if path.ends_with("/denied.txt") {
                Err(PathSandboxError::new("permission denied"))
            } else {
                Ok(path)
            }
        })
    });
    let options = PathSandboxOptions {
        platform: Some(platform),
        realpath: Some(realpath),
        allow_missing_leaf: true,
        ..PathSandboxOptions::default()
    };
    let roots = vec!["/workspace".to_owned()];
    let error = resolve_sandbox_path(&roots, "denied.txt", &options)
        .await
        .unwrap_err();
    assert_eq!(error.message, "permission denied");
    assert!(!error.is_missing());
}

#[tokio::test]
async fn simulates_windows_semantics_including_home_protection_and_prefixes() {
    let platform = PathPlatform::Windows;
    let options = PathSandboxOptions {
        platform: Some(platform),
        realpath: Some(identity_realpath()),
        allow_missing_leaf: true,
        home_dir: Some("C:\\Work\\App\\home".to_owned()),
        ..PathSandboxOptions::default()
    };
    let roots = vec!["C:\\Work\\App".to_owned()];

    assert_eq!(
        resolve_sandbox_path(&roots, "src\\main.ts", &options)
            .await
            .unwrap(),
        "C:\\Work\\App\\src\\main.ts"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "src/../lib/a.ts", &options)
            .await
            .unwrap(),
        "C:\\Work\\App\\lib\\a.ts"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "root:1/src\\a.ts", &options)
            .await
            .unwrap(),
        "C:\\Work\\App\\src\\a.ts"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "~/note.txt", &options)
            .await
            .unwrap(),
        "C:\\Work\\App\\home\\note.txt"
    );
    assert_eq!(
        resolve_sandbox_path(&roots, "~", &options).await.unwrap(),
        "C:\\Work\\App\\home"
    );

    let protected = resolve_sandbox_path(&roots, ".GIT\\config", &options)
        .await
        .unwrap_err();
    assert_eq!(
        protected.message,
        "Access to protected project metadata is not allowed"
    );

    let outside_home = PathSandboxOptions {
        home_dir: Some("C:\\Users\\someone".to_owned()),
        ..options.clone()
    };
    let error = resolve_sandbox_path(&roots, "~/note.txt", &outside_home)
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path escapes the project root");

    let cross = resolve_sandbox_path(&roots, "D:\\Repo\\file.txt", &options)
        .await
        .unwrap_err();
    assert_eq!(
        cross.message,
        "UNC paths and cross-drive paths are not allowed"
    );
    let unc = resolve_sandbox_path(&roots, "\\\\server\\share\\file.txt", &options)
        .await
        .unwrap_err();
    assert_eq!(
        unc.message,
        "UNC paths and cross-drive paths are not allowed"
    );
}

#[tokio::test]
async fn spill_directory_allows_read_and_still_enforces_protection() {
    let workspace = tempfile::tempdir().unwrap();
    let spill = tempfile::tempdir().unwrap();
    let spill_file = spill.path().join("out.txt");
    std::fs::write(&spill_file, "spilled").unwrap();
    std::fs::create_dir_all(spill.path().join(".git")).unwrap();

    let roots = vec![root_string(workspace.path())];
    let base = PathSandboxOptions::default();
    let escaped = resolve_sandbox_path(&roots, &root_string(&spill_file), &base)
        .await
        .unwrap_err();
    assert_eq!(escaped.message, "Path escapes the project root");

    let with_spill = PathSandboxOptions {
        spill_directory: Some(root_string(spill.path())),
        allow_missing_leaf: true,
        ..PathSandboxOptions::default()
    };
    assert_eq!(
        resolve_sandbox_path(&roots, &root_string(&spill_file), &with_spill)
            .await
            .unwrap(),
        canonical_text(&spill_file)
    );

    let protected = resolve_sandbox_path(
        &roots,
        &root_string(&spill.path().join(".git").join("config")),
        &with_spill,
    )
    .await
    .unwrap_err();
    assert_eq!(
        protected.message,
        "Access to protected project metadata is not allowed"
    );
}

#[tokio::test]
async fn spill_directory_exempts_cross_drive_targets_under_windows_rules() {
    let options = PathSandboxOptions {
        platform: Some(PathPlatform::Windows),
        realpath: Some(identity_realpath()),
        allow_missing_leaf: true,
        spill_directory: Some("D:\\Temp\\Spill".to_owned()),
        ..PathSandboxOptions::default()
    };
    let roots = vec!["C:\\Repo".to_owned()];

    assert_eq!(
        resolve_sandbox_path(&roots, "D:\\Temp\\Spill\\read.txt", &options)
            .await
            .unwrap(),
        "D:\\Temp\\Spill\\read.txt"
    );
    let cross = resolve_sandbox_path(&roots, "D:\\Temp\\Other\\read.txt", &options)
        .await
        .unwrap_err();
    assert_eq!(
        cross.message,
        "UNC paths and cross-drive paths are not allowed"
    );
    let protected = resolve_sandbox_path(&roots, "D:\\Temp\\Spill\\.moros\\x", &options)
        .await
        .unwrap_err();
    assert_eq!(
        protected.message,
        "Access to protected project metadata is not allowed"
    );

    let no_spill = PathSandboxOptions {
        spill_directory: None,
        ..options
    };
    let cross = resolve_sandbox_path(&roots, "D:\\Temp\\Spill\\read.txt", &no_spill)
        .await
        .unwrap_err();
    assert_eq!(
        cross.message,
        "UNC paths and cross-drive paths are not allowed"
    );
}

#[test]
fn is_inside_spill_directory_checks_lexical_containment_per_platform() {
    assert!(is_inside_spill_directory(
        "/tmp/spill",
        "/tmp/spill/a.txt",
        PathPlatform::Posix
    ));
    assert!(is_inside_spill_directory(
        "/tmp/spill",
        "/tmp/spill",
        PathPlatform::Posix
    ));
    assert!(!is_inside_spill_directory(
        "/tmp/spill",
        "/tmp/spill2/a.txt",
        PathPlatform::Posix
    ));
    assert!(!is_inside_spill_directory(
        "/tmp/spill",
        "/tmp/spill/../outside.txt",
        PathPlatform::Posix
    ));

    assert!(is_inside_spill_directory(
        "C:\\Temp\\Spill",
        "c:\\temp\\spill\\a.txt",
        PathPlatform::Windows
    ));
    assert!(!is_inside_spill_directory(
        "C:\\Temp\\Spill",
        "C:\\Temp\\Spill2\\a.txt",
        PathPlatform::Windows
    ));
    assert!(!is_inside_spill_directory(
        "C:\\Temp",
        "D:\\Temp\\a.txt",
        PathPlatform::Windows
    ));
    assert!(!is_inside_spill_directory(
        "C:\\Temp",
        "C:\\Temp\\a\\..\\..\\x.txt",
        PathPlatform::Windows
    ));
}

#[test]
fn validate_windows_path_covers_containment_protection_and_cross_drive() {
    for (root, target) in [
        ("C:\\repo", "C:\\repo\\src\\main.ts"),
        ("C:\\repo", "src\\main.ts"),
        ("C:\\repo", "C:\\repo"),
        ("C:\\", "C:\\foo"),
        ("C:\\Repo", "c:/repo/src/a.ts"),
    ] {
        assert!(
            validate_windows_path(root, target).is_ok(),
            "root={root}, target={target}"
        );
    }

    for (root, target) in [
        ("C:\\repo", "C:\\repo\\.git\\config"),
        ("C:\\repo", "C:\\repo\\.moros\\state"),
        ("C:\\repo", ".GIT\\config"),
        ("C:\\repo", "sub/.Moros/x"),
    ] {
        let error = validate_windows_path(root, target).unwrap_err();
        assert_eq!(
            error.message, "Access to protected project metadata is not allowed",
            "root={root}, target={target}"
        );
    }

    for (root, target) in [
        ("C:\\repo", "C:\\repo2\\a.ts"),
        ("C:\\repo", "C:\\repo\\a\\..\\..\\x.ts"),
        ("C:\\repo", "..\\outside"),
        ("C:\\repo", "D:\\repo\\a.ts"),
        ("C:\\repo", "\\\\server\\share\\a.ts"),
        ("C:\\repo", "//server/share/a.ts"),
    ] {
        let error = validate_windows_path(root, target).unwrap_err();
        let expected = if target.contains("D:") || target.contains("server") {
            "UNC paths and cross-drive paths are not allowed"
        } else {
            "Path escapes the project root"
        };
        assert_eq!(error.message, expected, "root={root}, target={target}");
    }
}

#[tokio::test]
async fn rejects_real_symlink_escapes_for_existing_and_missing_targets() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    let link = workspace.path().join("link");

    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(outside.path(), &link).is_ok();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(outside.path(), &link).is_ok();
    #[cfg(not(any(windows, unix)))]
    let linked = false;

    if !linked {
        return;
    }

    let roots = vec![root_string(workspace.path())];
    let error = resolve_sandbox_path(&roots, "link/secret.txt", &PathSandboxOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path escapes the project root");

    let options = PathSandboxOptions {
        allow_missing_leaf: true,
        ..PathSandboxOptions::default()
    };
    let error = resolve_sandbox_path(&roots, "link/new.txt", &options)
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path escapes the project root");
}
