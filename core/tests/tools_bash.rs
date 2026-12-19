use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moros_core::tools::{
    ShellKind, ShellTool, ShellToolOptions, Tool, ToolContext, ToolResource, WriteOutput,
    create_shell_arguments,
};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

const BASH_DESCRIPTION: &str = "Run a Bash command from the workspace root. Use it for git, builds, tests, package managers, and other CLI work; use read, glob, or grep to inspect files and edit or write to change them. Commands require approval and are audited, and run with your user permissions.";
const POWERSHELL_DESCRIPTION: &str = "Run a PowerShell command from the workspace root. Use it for git, builds, tests, package managers, and other CLI work; use read, glob, or grep to inspect files and edit or write to change them. Commands require approval and are audited, and run with your user permissions.";
const SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"command":{"type":"string","minLength":1,"description":"Command to execute; the workspace root is the working directory."},"timeout":{"description":"Optional timeout in seconds; defaults to 120.","type":"number","exclusiveMinimum":0,"maximum":86400}},"required":["command"],"additionalProperties":false}"#;

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

fn platform_shell() -> ShellTool {
    #[cfg(windows)]
    {
        ShellTool::new(ShellKind::PowerShell, ShellToolOptions::default())
    }
    #[cfg(not(windows))]
    {
        ShellTool::new(
            ShellKind::Bash,
            ShellToolOptions {
                shell_path: Some("/bin/sh".to_owned()),
                ..ShellToolOptions::default()
            },
        )
    }
}

fn command_for(tool_name: &str, powershell: &str, bash: &str) -> String {
    if tool_name == "powershell" {
        powershell.to_owned()
    } else {
        bash.to_owned()
    }
}

fn parse_status(content: &str) -> (&str, u64) {
    let (status, rest) = content
        .split_once(" duration=")
        .expect("content contains status and duration");
    let millis = rest
        .strip_suffix(" output-truncated")
        .unwrap_or(rest)
        .strip_suffix("ms")
        .expect("duration ends with ms");
    (status, millis.parse().expect("duration is a number"))
}

#[derive(Clone, Default)]
struct OutputCollector {
    chunks: Arc<Mutex<Vec<String>>>,
}

impl OutputCollector {
    fn write_output(&self) -> WriteOutput {
        let chunks = Arc::clone(&self.chunks);
        WriteOutput::new(move |chunk| {
            let chunks = Arc::clone(&chunks);
            async move {
                chunks.lock().expect("collector lock").push(chunk);
            }
        })
    }

    fn joined(&self) -> String {
        self.chunks.lock().expect("collector lock").concat()
    }
}

fn context(project_root: &Path) -> ToolContext {
    ToolContext::new("test-session", project_root)
}

#[test]
fn metadata_matches_ts_tool_contract() {
    let windows = cfg!(windows);
    let tool = ShellTool::for_platform(ShellToolOptions {
        platform: Some(if windows { "win32" } else { "linux" }.to_owned()),
        env: Some(HashMap::new()),
        ..ShellToolOptions::default()
    });
    assert_eq!(tool.name(), if windows { "powershell" } else { "bash" });
    assert_eq!(
        tool.description(),
        if windows {
            POWERSHELL_DESCRIPTION
        } else {
            BASH_DESCRIPTION
        }
    );
    assert_eq!(tool.resource(), ToolResource::Shell);
    assert_eq!(
        serde_json::to_string(&Value::Object(tool.parameters())).unwrap(),
        SCHEMA
    );

    let original = args(json!({"command": "echo hi", "timeout": 2, "extra": true}));
    assert!(tool.paths(&original).is_empty());
    assert!(!tool.is_concurrency_safe(&original));
    assert_eq!(tool.command(&original), Some("echo hi".to_owned()));
    assert_eq!(tool.command(&args(json!({"command": 1}))), None);
    assert_eq!(
        tool.apply_resolved_paths(&original, &["/unused".to_owned()]),
        original
    );
    let parsed = tool.parse_arguments(&original).unwrap();
    assert_eq!(
        serde_json::to_string(&Value::Object(parsed)).unwrap(),
        r#"{"command":"echo hi","timeout":2}"#
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({}))).unwrap_err(),
        "command: Invalid input: expected string, received undefined"
    );
}

#[test]
fn platform_and_shell_path_resolution_matches_ts_rules() {
    let git_bash = r"C:\Program Files\Git\bin\bash.exe";
    let configured_bash = ShellTool::for_platform(ShellToolOptions {
        platform: Some("win32".to_owned()),
        env: Some(HashMap::from([(
            "MOROS_SHELL".to_owned(),
            git_bash.to_owned(),
        )])),
        ..ShellToolOptions::default()
    });
    assert_eq!(configured_bash.name(), "bash");
    assert_eq!(
        create_shell_arguments(git_bash, "pwd", "win32"),
        vec!["--noprofile", "-lc", "pwd"]
    );

    let configured_pwsh = ShellTool::for_platform(ShellToolOptions {
        platform: Some("linux".to_owned()),
        env: Some(HashMap::from([(
            "MOROS_SHELL".to_owned(),
            "/opt/pwsh".to_owned(),
        )])),
        ..ShellToolOptions::default()
    });
    assert_eq!(configured_pwsh.name(), "powershell");
    assert_eq!(
        create_shell_arguments("/opt/pwsh", "pwd", "win32"),
        vec![
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8; pwd"
        ]
    );

    let windows_default = ShellTool::for_platform(ShellToolOptions {
        platform: Some("win32".to_owned()),
        env: Some(HashMap::new()),
        ..ShellToolOptions::default()
    });
    assert_eq!(windows_default.name(), "powershell");

    let linux_default = ShellTool::for_platform(ShellToolOptions {
        platform: Some("linux".to_owned()),
        env: Some(HashMap::new()),
        ..ShellToolOptions::default()
    });
    assert_eq!(linux_default.name(), "bash");
}

#[tokio::test]
async fn streams_combined_output_in_workspace_root() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("marker.txt"), "ok").unwrap();
    let tool = platform_shell();
    let command = command_for(
        tool.name(),
        "Write-Output 'stdout-line'; [Console]::Error.WriteLine('stderr-line'); Write-Output '你好'; if (Test-Path 'marker.txt') { Write-Output 'cwd-ok' } else { Write-Output 'cwd-bad' }",
        "printf 'stdout-line\\n'; printf 'stderr-line\\n' >&2; printf '你好\\n'; if [ -f marker.txt ]; then echo cwd-ok; else echo cwd-bad; fi",
    );
    let collector = OutputCollector::default();
    let mut current = context(temp.path());
    current.write_output = Some(collector.write_output());
    let result = tool
        .execute(args(json!({"command": command})), &current)
        .await
        .unwrap();
    assert!(!result.is_error);
    assert!(result.changed_paths.is_empty());
    assert!(!result.content.contains("output-truncated"));
    let (status, duration) = parse_status(&result.content);
    assert_eq!(status, "exit=0");
    assert!(duration < 60_000);
    let output = collector.joined();
    assert!(output.contains("stdout-line"), "output: {output:?}");
    assert!(output.contains("stderr-line"), "output: {output:?}");
    assert!(output.contains("你好"), "output: {output:?}");
    assert!(output.contains("cwd-ok"), "output: {output:?}");
    assert!(!output.contains("cwd-bad"), "output: {output:?}");
}

#[tokio::test]
async fn reports_nonzero_exit_and_streams_before_it() {
    let temp = tempfile::tempdir().unwrap();
    let tool = platform_shell();
    let command = command_for(
        tool.name(),
        "Write-Output 'before'; exit 3",
        "printf 'before\\n'; exit 3",
    );
    let collector = OutputCollector::default();
    let mut current = context(temp.path());
    current.write_output = Some(collector.write_output());
    let result = tool
        .execute(args(json!({"command": command})), &current)
        .await
        .unwrap();
    assert!(result.is_error);
    let (status, _) = parse_status(&result.content);
    assert_eq!(status, "exit=3");
    assert!(collector.joined().contains("before"));
}

#[tokio::test]
async fn timeout_kills_command_and_reports_timeout() {
    let temp = tempfile::tempdir().unwrap();
    let tool = platform_shell();
    let command = command_for(tool.name(), "Start-Sleep -Seconds 10", "sleep 10");
    let current = context(temp.path());
    let started = Instant::now();
    let result = tool
        .execute(args(json!({"command": command, "timeout": 0.3})), &current)
        .await
        .unwrap();
    assert!(result.is_error);
    let (status, _) = parse_status(&result.content);
    assert_eq!(status, "timeout");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "timeout took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn cancellation_aborts_pre_cancelled_and_running_commands() {
    let temp = tempfile::tempdir().unwrap();
    let tool = platform_shell();

    let token = CancellationToken::new();
    token.cancel();
    let mut pre_cancelled = context(temp.path());
    pre_cancelled.signal = Some(token);
    let error = tool
        .execute(args(json!({"command": "echo never"})), &pre_cancelled)
        .await
        .unwrap_err();
    assert_eq!(error.message, "Shell execution aborted");

    let token = CancellationToken::new();
    let mut current = context(temp.path());
    current.signal = Some(token.clone());
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        token.cancel();
    });
    let command = command_for(tool.name(), "Start-Sleep -Seconds 10", "sleep 10");
    let started = Instant::now();
    let error = tool
        .execute(args(json!({"command": command})), &current)
        .await
        .unwrap_err();
    canceller.await.unwrap();
    assert_eq!(error.message, "Shell execution aborted");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cancellation took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn passes_configured_environment_to_child() {
    let temp = tempfile::tempdir().unwrap();
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.insert("MOROS_TEST_ENV_VALUE".to_owned(), "from-options".to_owned());
    let tool = if cfg!(windows) {
        ShellTool::new(
            ShellKind::PowerShell,
            ShellToolOptions {
                env: Some(env),
                ..ShellToolOptions::default()
            },
        )
    } else {
        ShellTool::new(
            ShellKind::Bash,
            ShellToolOptions {
                shell_path: Some("/bin/sh".to_owned()),
                env: Some(env),
                ..ShellToolOptions::default()
            },
        )
    };
    let command = command_for(
        tool.name(),
        "Write-Output $env:MOROS_TEST_ENV_VALUE",
        "printf '%s' \"$MOROS_TEST_ENV_VALUE\"",
    );
    let collector = OutputCollector::default();
    let mut current = context(temp.path());
    current.write_output = Some(collector.write_output());
    let result = tool
        .execute(args(json!({"command": command})), &current)
        .await
        .unwrap();
    assert!(!result.is_error);
    assert!(collector.joined().contains("from-options"));
}

#[tokio::test]
async fn validates_project_root_against_workspace_roots() {
    let allowed = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let tool = platform_shell();
    let command = command_for(
        tool.name(),
        "Write-Output 'multi-root-ok'",
        "echo multi-root-ok",
    );

    let mut escaped = context(outside.path());
    escaped.roots = Some(vec![allowed.path().to_path_buf()]);
    let error = tool
        .execute(args(json!({"command": &command})), &escaped)
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path escapes the project root");

    let git_dir = allowed.path().join(".git");
    std::fs::create_dir_all(&git_dir).unwrap();
    let mut protected = context(&git_dir);
    protected.roots = Some(vec![allowed.path().to_path_buf()]);
    let error = tool
        .execute(args(json!({"command": &command})), &protected)
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "Access to protected project metadata is not allowed"
    );

    let missing = context(&allowed.path().join("missing"));
    let error = tool
        .execute(args(json!({"command": &command})), &missing)
        .await
        .unwrap_err();
    assert!(!error.message.is_empty());

    let collector = OutputCollector::default();
    let mut multi_root = context(outside.path());
    multi_root.roots = Some(vec![
        allowed.path().to_path_buf(),
        outside.path().to_path_buf(),
    ]);
    multi_root.write_output = Some(collector.write_output());
    let result = tool
        .execute(args(json!({"command": command})), &multi_root)
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(parse_status(&result.content).0, "exit=0");
    assert!(collector.joined().contains("multi-root-ok"));
}

#[tokio::test]
async fn rejects_invalid_arguments_and_missing_shell() {
    let temp = tempfile::tempdir().unwrap();
    let current = context(temp.path());
    let tool = platform_shell();
    let errors = [
        (
            json!({}),
            "command: Invalid input: expected string, received undefined",
        ),
        (
            json!({"command": ""}),
            "command: Too small: expected string to have >=1 characters",
        ),
        (
            json!({"command": "echo", "timeout": 0}),
            "timeout: Too small: expected number to be >0",
        ),
        (
            json!({"command": "echo", "timeout": 86400.5}),
            "timeout: Too big: expected number to be <=86400",
        ),
        (
            json!({"command": "echo", "timeout": "1"}),
            "timeout: Invalid input: expected number, received string",
        ),
    ];
    for (arguments, expected) in errors {
        let error = tool.execute(args(arguments), &current).await.unwrap_err();
        assert_eq!(error.message, expected);
    }

    let missing_path = if cfg!(windows) {
        r"C:\__moros_missing_shell__\bash.exe"
    } else {
        "/__moros_missing_shell__/bash"
    };
    let missing = ShellTool::new(
        ShellKind::Bash,
        ShellToolOptions {
            shell_path: Some(missing_path.to_owned()),
            ..ShellToolOptions::default()
        },
    );
    let error = missing
        .execute(args(json!({"command": "echo hi"})), &current)
        .await
        .unwrap_err();
    assert!(!error.message.is_empty());
}
