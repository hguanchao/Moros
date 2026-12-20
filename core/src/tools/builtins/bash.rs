//! 平台 Shell 工具：Windows 默认 PowerShell，其他平台默认 Bash。
//!
//! 对应原 `packages/core/src/tools/builtins/bash.ts`。

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::tools::tool_utils::json_type_name;
use crate::tools::{
    Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult, WriteOutput,
};

const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_TIMEOUT_SECONDS: f64 = 86_400.0;
const READ_CHUNK_BYTES: usize = 64 * 1024;
const OUTPUT_CHANNEL_CAPACITY: usize = 32;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const BASH_DESCRIPTION: &str = "Run a Bash command from the workspace root. Use it for git, builds, tests, package managers, and other CLI work; use read, glob, or grep to inspect files and edit or write to change them. Commands require approval and are audited, and run with your user permissions.";
const POWERSHELL_DESCRIPTION: &str = "Run a PowerShell command from the workspace root. Use it for git, builds, tests, package managers, and other CLI work; use read, glob, or grep to inspect files and edit or write to change them. Commands require approval and are audited, and run with your user permissions.";

/// Shell 工具类型，同时决定工具名与参数拼装方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    PowerShell,
}

impl ShellKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::PowerShell => "powershell",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Bash => BASH_DESCRIPTION,
            Self::PowerShell => POWERSHELL_DESCRIPTION,
        }
    }
}

/// Shell 工具构造选项；字段语义对齐 TS `BashToolOptions`。
#[derive(Debug, Clone, Default)]
pub struct ShellToolOptions {
    pub shell_path: Option<String>,
    pub platform: Option<String>,
    pub env: Option<HashMap<String, String>>,
    pub timeout_ms: Option<u64>,
}

/// 平台 Shell 内置工具。
#[derive(Debug, Clone)]
pub struct ShellTool {
    kind: ShellKind,
    shell_path: String,
    platform: String,
    env: Option<HashMap<String, String>>,
    timeout_ms: u64,
}

impl Default for ShellTool {
    fn default() -> Self {
        Self::for_platform(ShellToolOptions::default())
    }
}

impl ShellTool {
    /// 建立指定类型的 Shell 工具；配置的 `shellPath` 只用于同类型工具。
    pub fn new(kind: ShellKind, options: ShellToolOptions) -> Self {
        let ShellToolOptions {
            shell_path,
            platform,
            env,
            timeout_ms,
        } = options;
        let platform = platform.unwrap_or_else(default_platform);
        let configured = shell_path.or_else(|| env_value(env.as_ref(), "MOROS_SHELL"));
        let shell_path = match configured {
            Some(path) if shell_kind(&path) == kind => path,
            _ => default_shell_for(kind, &platform, env.as_ref()),
        };
        Self {
            kind,
            shell_path,
            platform,
            env,
            timeout_ms: timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
        }
    }

    /// 按运行平台装载单个 Shell 工具；显式 shellPath/MOROS_SHELL 优先决定工具类型。
    pub fn for_platform(options: ShellToolOptions) -> Self {
        let platform = options.platform.clone().unwrap_or_else(default_platform);
        let configured = options
            .shell_path
            .clone()
            .or_else(|| env_value(options.env.as_ref(), "MOROS_SHELL"));
        let kind = match configured.as_deref() {
            Some(path) => shell_kind(path),
            None if platform == "win32" => ShellKind::PowerShell,
            None => ShellKind::Bash,
        };
        Self::new(kind, options)
    }

    async fn execute_command(
        &self,
        args: ShellArgs,
        context: &ToolContext,
    ) -> Result<ToolResult, ToolError> {
        if is_cancelled(context) {
            return Err(abort_error());
        }
        validate_project_root(context).await?;
        tokio::fs::metadata(&context.project_root).await?;
        if is_cancelled(context) {
            return Err(abort_error());
        }

        let timeout = match args.timeout_seconds {
            Some(seconds) => Duration::from_secs_f64(seconds),
            None => Duration::from_millis(self.timeout_ms),
        };
        let shell_args = create_shell_arguments(&self.shell_path, &args.command, &self.platform);
        let mut command = Command::new(&self.shell_path);
        command
            .args(&shell_args)
            .current_dir(&context.project_root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(env) = &self.env {
            command.env_clear();
            command.envs(env);
        }
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        #[cfg(unix)]
        if self.platform != "win32" {
            command.process_group(0);
        }
        let mut child = command.spawn()?;
        let pid = child.id();
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");

        let (byte_tx, mut byte_rx) = mpsc::channel::<Vec<u8>>(OUTPUT_CHANNEL_CAPACITY);
        tokio::spawn(pump_reader(stdout, byte_tx.clone()));
        tokio::spawn(pump_reader(stderr, byte_tx.clone()));
        drop(byte_tx);

        let writer = context.write_output.clone().map(|write_output| {
            let (chunk_tx, chunk_rx) = mpsc::unbounded_channel::<String>();
            let handle = tokio::spawn(write_output_loop(chunk_rx, write_output));
            (chunk_tx, handle)
        });

        let (exit_tx, mut exit_rx) = oneshot::channel::<io::Result<std::process::ExitStatus>>();
        let (fallback_kill_sender, mut fallback_kill_rx) = oneshot::channel::<()>();
        let mut fallback_kill_tx = Some(fallback_kill_sender);
        tokio::spawn(async move {
            tokio::select! {
                status = child.wait() => {
                    let _ = exit_tx.send(status);
                }
                _ = &mut fallback_kill_rx => {
                    let _ = child.start_kill();
                    let status = child.wait().await;
                    let _ = exit_tx.send(status);
                }
            }
        });

        let started_at = tokio::time::Instant::now();
        let deadline = started_at + timeout;
        let timeout_sleep = tokio::time::sleep_until(deadline);
        tokio::pin!(timeout_sleep);
        let cancel = context.signal.clone();
        let cancelled = async move {
            match cancel {
                Some(token) => token.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(cancelled);

        let mut budget = OutputBudget::default();
        let mut decoder = Utf8StreamDecoder::default();
        let mut exit_status: Option<io::Result<std::process::ExitStatus>> = None;
        let mut output_closed = false;
        let mut timed_out = false;
        let mut aborted = false;
        loop {
            if exit_status.is_some() && output_closed {
                break;
            }
            tokio::select! {
                chunk = byte_rx.recv(), if !output_closed => {
                    match chunk {
                        Some(bytes) => {
                            let accepted = budget.accept(&bytes);
                            if !accepted.is_empty()
                                && let Some((chunk_tx, _)) = &writer
                            {
                                let decoded = decoder.write(accepted);
                                if !decoded.is_empty() {
                                    let _ = chunk_tx.send(decoded);
                                }
                            }
                        }
                        None => output_closed = true,
                    }
                }
                status = &mut exit_rx, if exit_status.is_none() => {
                    exit_status = Some(
                        status.unwrap_or_else(|_| Err(io::Error::other("shell wait task failed"))),
                    );
                }
                _ = &mut timeout_sleep, if !timed_out => {
                    timed_out = true;
                    terminate_process_tree(pid, &mut fallback_kill_tx);
                }
                _ = &mut cancelled, if !aborted => {
                    aborted = true;
                    terminate_process_tree(pid, &mut fallback_kill_tx);
                }
            }
        }

        let was_aborted = aborted || is_cancelled(context);
        if let Some((chunk_tx, handle)) = writer {
            if !was_aborted {
                let final_chunk = decoder.end();
                if !final_chunk.is_empty() {
                    let _ = chunk_tx.send(final_chunk);
                }
            }
            drop(chunk_tx);
            let _ = handle.await;
        }
        if was_aborted {
            return Err(abort_error());
        }

        let status = match exit_status {
            Some(Ok(status)) => status,
            Some(Err(error)) => return Err(error.into()),
            None => return Err(ToolError::new("shell exited without a status")),
        };
        let exit_code = status.code().unwrap_or(1);
        let duration_ms = started_at.elapsed().as_millis();
        let status_text = if timed_out {
            "timeout".to_owned()
        } else {
            format!("exit={exit_code}")
        };
        let mut content = format!("{status_text} duration={duration_ms}ms");
        if budget.truncated {
            content.push_str(" output-truncated");
        }
        Ok(ToolResult {
            is_error: timed_out || exit_code != 0,
            content,
            ..ToolResult::default()
        })
    }
}

impl Tool for ShellTool {
    fn name(&self) -> &str {
        self.kind.as_str()
    }

    fn description(&self) -> &str {
        self.kind.description()
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Command to execute; the workspace root is the working directory."
                },
                "timeout": {
                    "description": "Optional timeout in seconds; defaults to 120.",
                    "type": "number",
                    "exclusiveMinimum": 0,
                    "maximum": 86400
                }
            },
            "required": ["command"],
            "additionalProperties": false
        })
        .as_object()
        .expect("bash schema is an object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Shell
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_shell_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        normalized.insert("command".to_owned(), Value::String(parsed.command));
        if let Some(timeout) = parsed.timeout_value {
            normalized.insert("timeout".to_owned(), timeout);
        }
        Ok(normalized)
    }

    fn command(&self, arguments: &Map<String, Value>) -> Option<String> {
        arguments
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let parsed = parse_shell_arguments(arguments).map_err(ToolError::new)?;
            self.execute_command(parsed, context).await
        })
    }
}

struct ShellArgs {
    command: String,
    timeout_seconds: Option<f64>,
    timeout_value: Option<Value>,
}

fn parse_shell_arguments(mut arguments: Map<String, Value>) -> Result<ShellArgs, String> {
    let command = match arguments.remove("command") {
        Some(Value::String(command)) if !command.is_empty() => command,
        Some(Value::String(_)) => {
            return Err("command: Too small: expected string to have >=1 characters".to_owned());
        }
        Some(value) => {
            return Err(format!(
                "command: Invalid input: expected string, received {}",
                json_type_name(&value)
            ));
        }
        None => {
            return Err("command: Invalid input: expected string, received undefined".to_owned());
        }
    };
    let timeout_value = arguments.remove("timeout");
    let timeout_seconds = match &timeout_value {
        None => None,
        Some(Value::Number(number)) => {
            let seconds = number.as_f64().unwrap_or(f64::INFINITY);
            if seconds <= 0.0 {
                return Err("timeout: Too small: expected number to be >0".to_owned());
            }
            if seconds > MAX_TIMEOUT_SECONDS {
                return Err("timeout: Too big: expected number to be <=86400".to_owned());
            }
            Some(seconds)
        }
        Some(value) => {
            return Err(format!(
                "timeout: Invalid input: expected number, received {}",
                json_type_name(value)
            ));
        }
    };
    Ok(ShellArgs {
        command,
        timeout_seconds,
        timeout_value,
    })
}

/// 按平台与 shell 可执行文件名生成参数列表。
pub fn create_shell_arguments(shell_path: &str, command: &str, platform: &str) -> Vec<String> {
    if platform == "win32" && is_powershell(shell_path) {
        return vec![
            "-NoLogo".to_owned(),
            "-NoProfile".to_owned(),
            "-NonInteractive".to_owned(),
            "-Command".to_owned(),
            format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8; {command}"),
        ];
    }
    if platform == "win32" && is_cmd(shell_path) {
        return vec![
            "/d".to_owned(),
            "/s".to_owned(),
            "/c".to_owned(),
            command.to_owned(),
        ];
    }
    if platform == "win32" {
        return vec![
            "--noprofile".to_owned(),
            "-lc".to_owned(),
            command.to_owned(),
        ];
    }
    vec!["-lc".to_owned(), command.to_owned()]
}

fn executable_name(shell_path: &str) -> &str {
    shell_path.rsplit(['/', '\\']).next().unwrap_or(shell_path)
}

fn is_powershell(shell_path: &str) -> bool {
    let name = executable_name(shell_path);
    ["pwsh", "pwsh.exe", "powershell", "powershell.exe"]
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn is_cmd(shell_path: &str) -> bool {
    let name = executable_name(shell_path);
    ["cmd", "cmd.exe"]
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn shell_kind(shell_path: &str) -> ShellKind {
    if is_powershell(shell_path) {
        ShellKind::PowerShell
    } else {
        ShellKind::Bash
    }
}

fn default_shell_for(
    kind: ShellKind,
    platform: &str,
    env: Option<&HashMap<String, String>>,
) -> String {
    let windows = platform == "win32";
    match kind {
        ShellKind::PowerShell => {
            if windows {
                "powershell.exe".to_owned()
            } else {
                "pwsh".to_owned()
            }
        }
        ShellKind::Bash => {
            if windows {
                "bash".to_owned()
            } else {
                env_value(env, "SHELL").unwrap_or_else(|| "/bin/sh".to_owned())
            }
        }
    }
}

pub(crate) fn default_platform() -> String {
    if cfg!(target_os = "windows") {
        "win32".to_owned()
    } else if cfg!(target_os = "macos") {
        "darwin".to_owned()
    } else {
        std::env::consts::OS.to_owned()
    }
}

pub(crate) fn env_value(env: Option<&HashMap<String, String>>, key: &str) -> Option<String> {
    match env {
        Some(env) => env.get(key).cloned(),
        None => std::env::var_os(key).map(|value| value.to_string_lossy().into_owned()),
    }
}

fn is_cancelled(context: &ToolContext) -> bool {
    context
        .signal
        .as_ref()
        .is_some_and(|signal| signal.is_cancelled())
}

fn abort_error() -> ToolError {
    ToolError::new("Shell execution aborted")
}

async fn validate_project_root(context: &ToolContext) -> Result<(), ToolError> {
    let roots = context.effective_roots();
    if roots.is_empty() {
        return Err(ToolError::new("No workspace roots configured"));
    }
    let mut last_error = String::new();
    for root in roots {
        match validate_against_root(root, &context.project_root).await {
            Ok(()) => return Ok(()),
            Err(error) => last_error = error,
        }
    }
    Err(ToolError::new(last_error))
}

async fn validate_against_root(root: &Path, target: &Path) -> Result<(), String> {
    let root_abs = std::path::absolute(root).map_err(|error| error.to_string())?;
    let target_abs = if target.is_absolute() {
        std::path::absolute(target).map_err(|error| error.to_string())?
    } else {
        std::path::absolute(root_abs.join(target)).map_err(|error| error.to_string())?
    };
    windows_prefix_check(&root_abs, &target_abs)?;
    if !path_is_contained(&root_abs, &target_abs) {
        return Err("Path escapes the project root".to_owned());
    }
    assert_unprotected(&root_abs, &target_abs)?;
    let actual_root = tokio::fs::canonicalize(&root_abs)
        .await
        .map_err(|error| error.to_string())?;
    let actual_target = tokio::fs::canonicalize(&target_abs)
        .await
        .map_err(|error| error.to_string())?;
    if !path_is_contained(&actual_root, &actual_target) {
        return Err("Path escapes the project root".to_owned());
    }
    assert_unprotected(&actual_root, &actual_target)
}

#[cfg(windows)]
fn windows_prefix_check(root: &Path, target: &Path) -> Result<(), String> {
    use std::path::{Component, Prefix};

    let is_unc = matches!(
        target.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    );
    if is_unc {
        return Err("UNC paths and cross-drive paths are not allowed".to_owned());
    }
    let prefix_of = |path: &Path| match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            Some(prefix.as_os_str().to_string_lossy().to_lowercase())
        }
        _ => None,
    };
    if prefix_of(root) != prefix_of(target) {
        return Err("UNC paths and cross-drive paths are not allowed".to_owned());
    }
    Ok(())
}

#[cfg(not(windows))]
fn windows_prefix_check(_root: &Path, _target: &Path) -> Result<(), String> {
    Ok(())
}

fn normalized_components(path: &Path) -> Vec<String> {
    let windows = cfg!(windows);
    path.components()
        .map(|component| {
            let text = component.as_os_str().to_string_lossy().into_owned();
            if windows { text.to_lowercase() } else { text }
        })
        .collect()
}

fn path_is_contained(root: &Path, target: &Path) -> bool {
    normalized_components(target).starts_with(&normalized_components(root))
}

fn assert_unprotected(root: &Path, target: &Path) -> Result<(), String> {
    let root_parts = normalized_components(root);
    let target_parts = normalized_components(target);
    if !target_parts.starts_with(&root_parts) {
        return Err("Path escapes the project root".to_owned());
    }
    if target_parts[root_parts.len()..]
        .iter()
        .any(|part| part == ".git" || part == ".moros")
    {
        return Err("Access to protected project metadata is not allowed".to_owned());
    }
    Ok(())
}

#[derive(Default)]
struct OutputBudget {
    consumed: usize,
    truncated: bool,
}

impl OutputBudget {
    fn accept<'a>(&mut self, chunk: &'a [u8]) -> &'a [u8] {
        let remaining = MAX_OUTPUT_BYTES.saturating_sub(self.consumed);
        if remaining == 0 {
            self.truncated = true;
            return &[];
        }
        if chunk.len() > remaining {
            self.consumed += remaining;
            self.truncated = true;
            &chunk[..remaining]
        } else {
            self.consumed += chunk.len();
            chunk
        }
    }
}

#[derive(Default)]
pub(crate) struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    pub(crate) fn write(&mut self, chunk: &[u8]) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        if self.pending.is_empty() {
            if let Ok(valid) = std::str::from_utf8(chunk) {
                return valid.to_owned();
            }
            return self.decode(chunk);
        }
        let mut combined = std::mem::take(&mut self.pending);
        combined.extend_from_slice(chunk);
        self.decode(&combined)
    }

    fn decode(&mut self, bytes: &[u8]) -> String {
        let mut output = String::new();
        let mut rest = bytes;
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    output.push_str(valid);
                    break;
                }
                Err(error) => {
                    let valid_up_to = error.valid_up_to();
                    if valid_up_to > 0 {
                        output.push_str(
                            std::str::from_utf8(&rest[..valid_up_to])
                                .expect("valid prefix is utf-8"),
                        );
                    }
                    let Some(invalid_len) = error.error_len() else {
                        self.pending = rest[valid_up_to..].to_vec();
                        break;
                    };
                    output.push('\u{FFFD}');
                    rest = &rest[valid_up_to + invalid_len..];
                }
            }
        }
        output
    }

    pub(crate) fn end(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let tail = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&tail).into_owned()
    }
}

async fn pump_reader<R>(mut reader: R, tx: mpsc::Sender<Vec<u8>>)
where
    R: AsyncRead + Unpin,
{
    let mut buffer = vec![0_u8; READ_CHUNK_BYTES];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if tx.send(buffer[..read].to_vec()).await.is_err() {
                    break;
                }
            }
        }
    }
}

async fn write_output_loop(
    mut receiver: mpsc::UnboundedReceiver<String>,
    write_output: WriteOutput,
) {
    while let Some(chunk) = receiver.recv().await {
        write_output.write(chunk).await;
    }
}

#[cfg(windows)]
pub(crate) fn terminate_process_tree(pid: Option<u32>, fallback: &mut Option<oneshot::Sender<()>>) {
    use std::os::windows::process::CommandExt;

    if let Some(pid) = pid {
        let mut command = std::process::Command::new("taskkill");
        command
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        if command.status().is_ok() {
            return;
        }
    }
    if let Some(sender) = fallback.take() {
        let _ = sender.send(());
    }
}

#[cfg(unix)]
pub(crate) fn terminate_process_tree(pid: Option<u32>, fallback: &mut Option<oneshot::Sender<()>>) {
    let signal = |argument: String| {
        std::process::Command::new("kill")
            .args(["-s", "KILL", "--", &argument])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };

    if let Some(pid) = pid {
        if signal(format!("-{pid}")) || signal(pid.to_string()) {
            return;
        }
    }
    if let Some(sender) = fallback.take() {
        let _ = sender.send(());
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn terminate_process_tree(
    _pid: Option<u32>,
    fallback: &mut Option<oneshot::Sender<()>>,
) {
    if let Some(sender) = fallback.take() {
        let _ = sender.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema_string() -> String {
        serde_json::to_string(&Value::Object(ShellTool::default().parameters())).unwrap()
    }

    #[test]
    fn schema_and_shell_arguments_match_ts_contract() {
        assert_eq!(
            schema_string(),
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"command":{"type":"string","minLength":1,"description":"Command to execute; the workspace root is the working directory."},"timeout":{"description":"Optional timeout in seconds; defaults to 120.","type":"number","exclusiveMinimum":0,"maximum":86400}},"required":["command"],"additionalProperties":false}"#
        );
        assert_eq!(
            create_shell_arguments(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                "dir",
                "win32"
            ),
            vec![
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::OutputEncoding = [Text.Encoding]::UTF8; dir"
            ]
        );
        assert_eq!(
            create_shell_arguments("/usr/local/bin/PwSh.exe", "uname", "win32"),
            vec![
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::OutputEncoding = [Text.Encoding]::UTF8; uname"
            ]
        );
        assert_eq!(
            create_shell_arguments(r"C:\Windows\System32\cmd.EXE", "echo hi", "win32"),
            vec!["/d", "/s", "/c", "echo hi"]
        );
        assert_eq!(
            create_shell_arguments(r"C:\Program Files\Git\bin\bash.exe", "pwd", "win32"),
            vec!["--noprofile", "-lc", "pwd"]
        );
        assert_eq!(
            create_shell_arguments("/bin/bash", "pwd", "linux"),
            vec!["-lc", "pwd"]
        );
        assert_eq!(
            create_shell_arguments("/bin/bash", "pwd", "win32"),
            vec!["--noprofile", "-lc", "pwd"]
        );
    }

    #[test]
    fn parses_arguments_and_matches_zod_errors() {
        let normalize = |arguments: Value| {
            parse_shell_arguments(arguments.as_object().unwrap().clone()).map(|parsed| {
                let mut normalized = Map::new();
                normalized.insert("command".to_owned(), Value::String(parsed.command));
                if let Some(timeout) = parsed.timeout_value {
                    normalized.insert("timeout".to_owned(), timeout);
                }
                Value::Object(normalized)
            })
        };
        assert_eq!(
            normalize(json!({"command": "echo hi"})).unwrap(),
            json!({"command": "echo hi"})
        );
        assert_eq!(
            normalize(json!({"command": "echo hi", "timeout": 1, "extra": true})).unwrap(),
            json!({"command": "echo hi", "timeout": 1})
        );
        assert_eq!(
            serde_json::to_string(&normalize(json!({"command": "echo hi", "timeout": 1})).unwrap())
                .unwrap(),
            r#"{"command":"echo hi","timeout":1}"#
        );
        assert_eq!(
            normalize(json!({"command": "echo hi", "timeout": 0.5})).unwrap(),
            json!({"command": "echo hi", "timeout": 0.5})
        );
        let errors = [
            (
                json!({}),
                "command: Invalid input: expected string, received undefined",
            ),
            (
                json!({"command": 1}),
                "command: Invalid input: expected string, received number",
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
                json!({"command": "echo", "timeout": -1}),
                "timeout: Too small: expected number to be >0",
            ),
            (
                json!({"command": "echo", "timeout": 86400.5}),
                "timeout: Too big: expected number to be <=86400",
            ),
            (
                json!({"command": "echo", "timeout": "5"}),
                "timeout: Invalid input: expected number, received string",
            ),
            (
                json!({"command": "echo", "timeout": null}),
                "timeout: Invalid input: expected number, received null",
            ),
            (
                json!({"command": "", "timeout": 0}),
                "command: Too small: expected string to have >=1 characters",
            ),
        ];
        for (input, expected) in errors {
            assert_eq!(normalize(input).unwrap_err(), expected);
        }
    }

    #[test]
    fn resolves_shell_per_kind_and_platform() {
        let env = HashMap::from([("SHELL".to_owned(), "/bin/zsh".to_owned())]);
        let bash = ShellTool::new(
            ShellKind::Bash,
            ShellToolOptions {
                platform: Some("linux".to_owned()),
                env: Some(env.clone()),
                ..ShellToolOptions::default()
            },
        );
        assert_eq!(bash.name(), "bash");
        assert_eq!(bash.shell_path, "/bin/zsh");

        let configured_bash = ShellTool::new(
            ShellKind::Bash,
            ShellToolOptions {
                shell_path: Some(r"C:\Program Files\Git\bin\bash.exe".to_owned()),
                platform: Some("win32".to_owned()),
                env: Some(HashMap::new()),
                ..ShellToolOptions::default()
            },
        );
        assert_eq!(
            configured_bash.shell_path,
            r"C:\Program Files\Git\bin\bash.exe"
        );

        let mismatched = ShellTool::new(
            ShellKind::Bash,
            ShellToolOptions {
                shell_path: Some("pwsh.exe".to_owned()),
                platform: Some("win32".to_owned()),
                env: Some(HashMap::new()),
                ..ShellToolOptions::default()
            },
        );
        assert_eq!(mismatched.shell_path, "bash");

        let powershell = ShellTool::for_platform(ShellToolOptions {
            platform: Some("win32".to_owned()),
            env: Some(HashMap::new()),
            ..ShellToolOptions::default()
        });
        assert_eq!(powershell.name(), "powershell");
        assert_eq!(powershell.shell_path, "powershell.exe");
        assert_eq!(powershell.description(), POWERSHELL_DESCRIPTION);

        let env_override = ShellTool::for_platform(ShellToolOptions {
            platform: Some("win32".to_owned()),
            env: Some(HashMap::from([(
                "MOROS_SHELL".to_owned(),
                r"C:\Program Files\Git\bin\bash.exe".to_owned(),
            )])),
            ..ShellToolOptions::default()
        });
        assert_eq!(env_override.name(), "bash");
        assert_eq!(
            env_override.shell_path,
            r"C:\Program Files\Git\bin\bash.exe"
        );

        let linux = ShellTool::for_platform(ShellToolOptions {
            platform: Some("linux".to_owned()),
            env: Some(env),
            ..ShellToolOptions::default()
        });
        assert_eq!(linux.name(), "bash");
        assert_eq!(linux.shell_path, "/bin/zsh");

        let mac_without_shell = ShellTool::for_platform(ShellToolOptions {
            platform: Some("darwin".to_owned()),
            env: Some(HashMap::new()),
            ..ShellToolOptions::default()
        });
        assert_eq!(mac_without_shell.shell_path, "/bin/sh");

        let non_windows_pwsh = ShellTool::new(
            ShellKind::PowerShell,
            ShellToolOptions {
                platform: Some("darwin".to_owned()),
                env: Some(HashMap::new()),
                ..ShellToolOptions::default()
            },
        );
        assert_eq!(non_windows_pwsh.shell_path, "pwsh");
    }

    #[test]
    fn decoder_and_budget_handle_chunk_edges() {
        let mut decoder = Utf8StreamDecoder::default();
        assert_eq!(decoder.write(&[0xE4, 0xBD]), "");
        assert_eq!(decoder.write(&[0xA0]), "你");
        assert_eq!(decoder.write(b"ok\xE4"), "ok");
        assert_eq!(decoder.write(&[0xBD, 0xA0]), "你");
        assert_eq!(decoder.write(b"abc\xFF\xFF"), "abc\u{FFFD}\u{FFFD}");
        assert_eq!(decoder.write(&[0xE4, 0xBD]), "");
        assert_eq!(decoder.end(), "\u{FFFD}");
        assert_eq!(decoder.end(), "");

        let chunk = vec![b'a'; 1024 * 1024];
        let mut budget = OutputBudget::default();
        for _ in 0..16 {
            assert_eq!(budget.accept(&chunk).len(), 1024 * 1024);
            assert!(!budget.truncated);
        }
        assert_eq!(budget.accept(&chunk).len(), 0);
        assert!(budget.truncated);

        let mut partial_budget = OutputBudget {
            consumed: MAX_OUTPUT_BYTES - 3,
            truncated: false,
        };
        assert_eq!(partial_budget.accept(b"abcdef").len(), 3);
        assert!(partial_budget.truncated);
        assert_eq!(partial_budget.accept(b"x").len(), 0);
    }
}
