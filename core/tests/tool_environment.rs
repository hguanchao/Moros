use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::Path;

use moros_core::tools::{EnvironmentOptions, TOOL_NAMES, detect_environment};
use serde_json::json;
use tempfile::tempdir;

#[cfg(unix)]
fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

#[tokio::test]
async fn empty_path_reports_all_tools_missing_and_omits_optional_fields() {
    let dir = tempdir().unwrap();
    let env = HashMap::from([
        (
            "PATH".to_string(),
            dir.path().to_string_lossy().into_owned(),
        ),
        ("PATHEXT".to_string(), ".EXE;.CMD;.BAT".to_string()),
    ]);
    let result = detect_environment(EnvironmentOptions {
        platform: Some("linux".to_string()),
        env: Some(env),
        timeout_ms: Some(100),
    })
    .await;

    assert_eq!(result.len(), TOOL_NAMES.len());
    let actual_names: Vec<&str> = result.keys().map(String::as_str).collect();
    let mut expected_names = TOOL_NAMES.to_vec();
    expected_names.sort_unstable();
    assert_eq!(actual_names, expected_names);

    for tool in result.values() {
        assert!(!tool.found);
        assert_eq!(tool.path, None);
        assert_eq!(tool.version, None);
        assert_eq!(serde_json::to_value(tool).unwrap(), json!({"found": false}));
    }
}

#[tokio::test]
async fn windows_search_respects_path_and_extension_order_and_skips_script_probe() {
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    fs::write(first.path().join("git.exe"), "").unwrap();
    fs::write(first.path().join("git.cmd"), "@echo off\r\n").unwrap();
    fs::write(second.path().join("git.exe"), "").unwrap();
    fs::write(second.path().join("node.exe"), "").unwrap();
    fs::write(first.path().join("cargo.bat"), "@echo off\r\n").unwrap();

    let path_env = format!("{};{}", first.path().display(), second.path().display());
    let env = HashMap::from([
        ("PATH".to_string(), path_env),
        ("PATHEXT".to_string(), ".CMD;.BAT;.EXE".to_string()),
    ]);
    let result = detect_environment(EnvironmentOptions {
        platform: Some("win32".to_string()),
        env: Some(env),
        timeout_ms: Some(50),
    })
    .await;

    let git = &result["git"];
    assert!(git.found);
    assert_eq!(
        git.path,
        Some(first.path().join("git.cmd").to_string_lossy().into_owned())
    );
    assert_eq!(git.version, None);

    let node = &result["node"];
    assert!(node.found);
    assert_eq!(
        node.path,
        Some(
            second
                .path()
                .join("node.exe")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_eq!(node.version, None);

    let cargo = &result["cargo"];
    assert!(cargo.found);
    assert_eq!(
        cargo.path,
        Some(
            first
                .path()
                .join("cargo.bat")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_eq!(cargo.version, None);
    assert!(!result["docker"].found);
}

#[tokio::test]
async fn default_windows_pathext_fallback_and_non_windows_ignores_pathext() {
    let win_dir = tempdir().unwrap();
    fs::write(win_dir.path().join("git.exe"), "").unwrap();
    let win_env = HashMap::from([("PATH".to_string(), win_dir.path().display().to_string())]);
    let win_result = detect_environment(EnvironmentOptions {
        platform: Some("win32".to_string()),
        env: Some(win_env),
        timeout_ms: Some(50),
    })
    .await;
    let git = &win_result["git"];
    assert!(git.found);
    assert_eq!(
        git.path,
        Some(
            win_dir
                .path()
                .join("git.exe")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_eq!(git.version, None);

    #[cfg(unix)]
    {
        let linux_dir = tempdir().unwrap();
        let node_path = linux_dir.path().join("node");
        write_executable(&node_path, "#!/bin/sh\necho node v20.0.0\n");
        fs::write(linux_dir.path().join("go.txt"), "").unwrap();
        let linux_env = HashMap::from([
            ("PATH".to_string(), linux_dir.path().display().to_string()),
            ("PATHEXT".to_string(), ".txt".to_string()),
        ]);
        let linux_result = detect_environment(EnvironmentOptions {
            platform: Some("linux".to_string()),
            env: Some(linux_env),
            timeout_ms: Some(300),
        })
        .await;
        let node = &linux_result["node"];
        assert!(node.found);
        assert_eq!(node.path, Some(node_path.to_string_lossy().into_owned()));
        assert_eq!(node.version.as_deref(), Some("node v20.0.0"));
        assert!(!linux_result["go"].found);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn reads_version_skips_failures_and_serializes_present_fields() {
    let dir = tempdir().unwrap();
    let git_path = dir.path().join("git");
    write_executable(
        &git_path,
        "#!/bin/sh\necho 'git version 2.44.0'\necho 'second line'\n",
    );
    write_executable(
        &dir.path().join("node"),
        "#!/bin/sh\nprintf '  v22.1.0\\r\\nmore\\n'\n",
    );
    write_executable(&dir.path().join("npm"), "#!/bin/sh\nexit 7\n");
    write_executable(&dir.path().join("pnpm"), "#!/bin/sh\nprintf '   \\n'\n");

    let env = HashMap::from([("PATH".to_string(), dir.path().display().to_string())]);
    let result = detect_environment(EnvironmentOptions {
        platform: Some("linux".to_string()),
        env: Some(env),
        timeout_ms: Some(2000),
    })
    .await;

    let expected_git_path = git_path.to_string_lossy().into_owned();
    assert!(result["git"].found);
    assert_eq!(result["git"].path, Some(expected_git_path.clone()));
    assert_eq!(result["git"].version.as_deref(), Some("git version 2.44.0"));
    assert_eq!(result["node"].version.as_deref(), Some("v22.1.0"));
    assert!(result["npm"].found);
    assert_eq!(result["npm"].version, None);
    assert!(result["pnpm"].found);
    assert_eq!(result["pnpm"].version, None);

    assert_eq!(
        serde_json::to_value(&result["git"]).unwrap(),
        json!({
            "found": true,
            "path": expected_git_path,
            "version": "git version 2.44.0",
        })
    );
}

#[cfg(windows)]
#[tokio::test]
async fn reads_version_from_windows_executable() {
    let dir = tempdir().unwrap();
    let system_root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let cmd = system_root.join("System32").join("cmd.exe");
    let git_path = dir.path().join("git.exe");
    fs::copy(&cmd, &git_path).unwrap();

    let env = HashMap::from([
        ("PATH".to_string(), dir.path().display().to_string()),
        ("PATHEXT".to_string(), ".EXE".to_string()),
    ]);
    let result = detect_environment(EnvironmentOptions {
        platform: Some("win32".to_string()),
        env: Some(env),
        timeout_ms: Some(3000),
    })
    .await;

    let git = &result["git"];
    assert!(git.found);
    assert_eq!(git.path, Some(git_path.to_string_lossy().into_owned()));
    let version = git
        .version
        .as_deref()
        .expect("copied cmd.exe should print a version line");
    assert!(!version.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn version_probe_timeout_kills_child() {
    let dir = tempdir().unwrap();
    write_executable(&dir.path().join("yarn"), "#!/bin/sh\nexec sleep 10\n");
    let env = HashMap::from([("PATH".to_string(), dir.path().display().to_string())]);
    let started = std::time::Instant::now();
    let result = detect_environment(EnvironmentOptions {
        platform: Some("linux".to_string()),
        env: Some(env),
        timeout_ms: Some(80),
    })
    .await;
    let elapsed = started.elapsed();

    let yarn = &result["yarn"];
    assert!(yarn.found);
    assert_eq!(yarn.version, None);
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "timeout took too long: {elapsed:?}"
    );
}
