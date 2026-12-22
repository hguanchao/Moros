//! 密钥解析与脱敏（对应原 `config/secrets.ts`）。
//!
//! `resolveSecret` 解析 `${ENV}` 或 `!command`，并在失败信息中隐藏原始值；
//! `redactSecrets` 递归把疑似密钥字段的字符串值替换成 `***`。

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::future::Future;
use std::io;
use std::process::Stdio;

use serde_json::{Map, Value};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdout, Command};
use tokio_util::sync::CancellationToken;

/// `!command` 输出上限：超过即终止子进程。
const MAX_COMMAND_OUTPUT_BYTES: usize = 64 * 1024;
/// 读取子进程 stdout 的缓冲区大小。
const READ_BUFFER_BYTES: usize = 8 * 1024;

/// 密钥来源：环境变量（`${NAME}`）或命令输出（`!command`）。
#[derive(Debug, Clone, Default)]
pub struct SecretResolverOptions<'a> {
    /// 自定义环境变量表；`None` 时读进程环境。
    pub env: Option<&'a HashMap<String, String>>,
    /// 中止 `!command` 子进程用的取消令牌。
    pub cancel: Option<&'a CancellationToken>,
}

/// `resolve_secret` 的失败类型；文案与原 TS 错误一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// 环境变量不存在或为空。
    MissingEnv(String),
    /// `!` 后面没有命令。
    EmptyCommand,
    /// 命令启动/执行/输出校验失败（统一收敛，避免泄漏命令与输出）。
    CommandFailed,
}

impl fmt::Display for SecretError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEnv(name) => {
                write!(formatter, "Secret environment variable {name} is not set")
            }
            Self::EmptyCommand => formatter.write_str("Secret command is empty"),
            Self::CommandFailed => formatter.write_str("Secret command failed"),
        }
    }
}

impl Error for SecretError {}

/// `run_secret_command` 的失败类型。
#[derive(Debug)]
pub enum SecretCommandError {
    /// 被取消令牌中止。
    Aborted,
    /// 子进程启动失败。
    Start(io::Error),
    /// 读取输出或等待退出时出错。
    Io(io::Error),
    /// 退出码非 0（`None` 表示被信号终止）。
    Exited(Option<i32>),
    /// 输出超过 64 KiB，子进程已被终止。
    OutputTooLarge,
}

impl fmt::Display for SecretCommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aborted => formatter.write_str("Secret resolution aborted"),
            Self::Start(_) => formatter.write_str("Secret command could not be started"),
            Self::Io(error) => write!(formatter, "Secret command I/O failed: {error}"),
            Self::Exited(Some(code)) => {
                write!(formatter, "Secret command exited with code {code}")
            }
            Self::Exited(None) => formatter.write_str("Secret command exited with code null"),
            Self::OutputTooLarge => formatter.write_str("Secret command output exceeded 64 KiB"),
        }
    }
}

impl Error for SecretCommandError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Start(error) | Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// 解析 `${ENV}`、`!command` 或字面量密钥。
pub async fn resolve_secret(
    value: &str,
    options: &SecretResolverOptions<'_>,
) -> Result<String, SecretError> {
    resolve_secret_with(value, options, |command, cancel| async move {
        run_secret_command(&command, cancel.as_ref()).await
    })
    .await
}

async fn resolve_secret_with<F, Fut>(
    value: &str,
    options: &SecretResolverOptions<'_>,
    run_command: F,
) -> Result<String, SecretError>
where
    F: FnOnce(String, Option<CancellationToken>) -> Fut,
    Fut: Future<Output = Result<String, SecretCommandError>>,
{
    if let Some(name) = parse_env_placeholder(value) {
        let secret = match options.env {
            Some(env) => env.get(name).cloned(),
            None => std::env::var(name).ok(),
        };
        return match secret {
            Some(secret) if !secret.is_empty() => Ok(secret),
            _ => Err(SecretError::MissingEnv(name.to_string())),
        };
    }
    if let Some(rest) = value.strip_prefix('!') {
        let command = rest.trim();
        if command.is_empty() {
            return Err(SecretError::EmptyCommand);
        }
        let output = run_command(command.to_string(), options.cancel.cloned())
            .await
            .map_err(|_| SecretError::CommandFailed)?;
        let first_line = output.split('\n').next().unwrap_or("").trim();
        if first_line.is_empty() {
            return Err(SecretError::CommandFailed);
        }
        return Ok(first_line.to_string());
    }
    Ok(value.to_string())
}

/// 整串恰好是 `${NAME}`（NAME 必须匹配 `[A-Za-z_][A-Za-z0-9_]*`）时返回变量名。
pub(crate) fn parse_env_placeholder(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("${")?.strip_suffix('}')?;
    let mut chars = inner.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        return None;
    }
    Some(inner)
}

/// 用系统默认 shell 执行 `!command`；不继承 stdin，输出超过 64 KiB 时提前终止。
pub async fn run_secret_command(
    command: &str,
    cancel: Option<&CancellationToken>,
) -> Result<String, SecretCommandError> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(SecretCommandError::Aborted);
    }

    let mut process = shell_command(command);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        process.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(SecretCommandError::Start)?;
    let Some(mut stdout) = child.stdout.take() else {
        stop_child(&mut child).await;
        return Err(SecretCommandError::Start(io::Error::other(
            "stdout pipe unavailable",
        )));
    };

    let mut output = Vec::new();
    let outcome = if let Some(cancel) = cancel {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => ReadOutcome::Aborted,
            result = read_command_output(&mut stdout, &mut output) => classify_read(result),
        }
    } else {
        classify_read(read_command_output(&mut stdout, &mut output).await)
    };
    match outcome {
        ReadOutcome::Aborted => {
            stop_child(&mut child).await;
            return Err(SecretCommandError::Aborted);
        }
        ReadOutcome::TooLarge => {
            stop_child(&mut child).await;
            return Err(SecretCommandError::OutputTooLarge);
        }
        ReadOutcome::Failed(error) => {
            stop_child(&mut child).await;
            return Err(SecretCommandError::Io(error));
        }
        ReadOutcome::Done => {}
    }
    drop(stdout);

    let wait = if let Some(cancel) = cancel {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => WaitOutcome::Aborted,
            status = child.wait() => WaitOutcome::Exited(status),
        }
    } else {
        WaitOutcome::Exited(child.wait().await)
    };
    let status = match wait {
        WaitOutcome::Aborted => {
            stop_child(&mut child).await;
            return Err(SecretCommandError::Aborted);
        }
        WaitOutcome::Exited(status) => status.map_err(SecretCommandError::Io)?,
    };
    if !status.success() {
        return Err(SecretCommandError::Exited(status.code()));
    }
    Ok(String::from_utf8_lossy(&output).into_owned())
}

fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    let (shell, args) = (
        std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into()),
        ["/d", "/s", "/c", command],
    );
    #[cfg(not(windows))]
    let (shell, args) = (
        std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()),
        ["-lc", command],
    );
    let mut process = Command::new(shell);
    process.args(args);
    process
}

enum OutputRead {
    Done,
    TooLarge,
}

enum ReadOutcome {
    Done,
    TooLarge,
    Failed(io::Error),
    Aborted,
}

fn classify_read(result: io::Result<OutputRead>) -> ReadOutcome {
    match result {
        Ok(OutputRead::Done) => ReadOutcome::Done,
        Ok(OutputRead::TooLarge) => ReadOutcome::TooLarge,
        Err(error) => ReadOutcome::Failed(error),
    }
}

async fn read_command_output(
    stdout: &mut ChildStdout,
    output: &mut Vec<u8>,
) -> io::Result<OutputRead> {
    let mut buffer = [0_u8; READ_BUFFER_BYTES];
    loop {
        let read = stdout.read(&mut buffer).await?;
        if read == 0 {
            return Ok(OutputRead::Done);
        }
        output.extend_from_slice(&buffer[..read]);
        if output.len() > MAX_COMMAND_OUTPUT_BYTES {
            return Ok(OutputRead::TooLarge);
        }
    }
}

enum WaitOutcome {
    Exited(io::Result<std::process::ExitStatus>),
    Aborted,
}

async fn stop_child(child: &mut Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

/// 递归把疑似密钥的字段值替换成 `***`；命中后只替换字符串值、保留键。
pub fn redact_secrets(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(redact_secrets).collect()),
        Value::Object(object) => {
            let mut result = Map::new();
            for (key, child) in object {
                let redacted = if is_secret_key(&key) && child.is_string() {
                    Value::String("***".to_string())
                } else {
                    redact_secrets(child)
                };
                result.insert(key, redacted);
            }
            Value::Object(result)
        }
        other => other,
    }
}

fn is_secret_key(key: &str) -> bool {
    let lower = key.to_lowercase();
    const NEEDLES: &[&str] = &["authorization", "cookie", "secret", "token", "password"];
    if NEEDLES.iter().any(|needle| lower.contains(needle)) {
        return true;
    }
    contains_api_key(&lower)
}

/// 等价于正则 `api.?key`：`api` 与 `key` 之间最多隔一个字符。
fn contains_api_key(lower: &str) -> bool {
    let mut rest = lower;
    while let Some(index) = rest.find("api") {
        let after = &rest[index + 3..];
        if after.starts_with("key") {
            return true;
        }
        if let Some(first) = after.chars().next()
            && after[first.len_utf8()..].starts_with("key")
        {
            return true;
        }
        // `find` 命中的 `api` 以 ASCII 'a' 开头，前进一个字节不会切坏 UTF-8。
        rest = &rest[index + 1..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn trims_first_line_from_injected_runner() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let seen_for_runner = std::sync::Arc::clone(&seen);
        let result = resolve_secret_with(
            "!  op read secret/key  ",
            &SecretResolverOptions::default(),
            |command, _cancel| async move {
                *seen_for_runner.lock().unwrap() = command;
                Ok("  first-secret  \r\nsecond\n".to_string())
            },
        )
        .await;
        assert_eq!(result.as_deref(), Ok("first-secret"));
        assert_eq!(*seen.lock().unwrap(), "op read secret/key");
    }

    #[tokio::test]
    async fn command_failures_and_empty_output_collapse_to_command_failed() {
        let runner_error = resolve_secret_with(
            "!op read",
            &SecretResolverOptions::default(),
            |_command, _cancel| async { Err(SecretCommandError::Aborted) },
        )
        .await;
        assert_eq!(runner_error, Err(SecretError::CommandFailed));

        let empty_output = resolve_secret_with(
            "!op read",
            &SecretResolverOptions::default(),
            |_command, _cancel| async { Ok("  \r\nvalue".to_string()) },
        )
        .await;
        assert_eq!(empty_output, Err(SecretError::CommandFailed));
    }

    #[test]
    fn redacts_api_key_like_names_precisely() {
        assert!(is_secret_key("apiKey"));
        assert!(is_secret_key("api_key"));
        assert!(is_secret_key("api-key"));
        assert!(is_secret_key("APIKEY"));
        assert!(is_secret_key("apiXkey"));
        assert!(is_secret_key("apiékey"));
        assert!(!is_secret_key("api__key"));
        assert!(!is_secret_key("capital")); // 不因包含 "api" 就误伤
        assert!(is_secret_key("Authorization"));
        assert!(is_secret_key("X-Auth-Token"));
    }
}
