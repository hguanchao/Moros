//! 本机开发工具只读探测：PATH 查找 + `--version` 子进程。
//!
//! 对应原 `tools/environment.ts`。只报告常见工具是否存在与版本，不下载、不安装、
//! 不修改环境；版本探测失败/超时只省略 `version` 字段，不影响工具本身的存在性。

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use serde::{Deserialize, Serialize};
use tokio::fs;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdout, Command};
use tokio::task::JoinSet;
use tokio::time::timeout;

/// 固定探测顺序的常见开发工具列表。
pub const TOOL_NAMES: [&str; 12] = [
    "git", "docker", "node", "npm", "pnpm", "yarn", "python", "pip", "go", "cargo", "mysql", "psql",
];

const DEFAULT_TIMEOUT_MS: u64 = 600;
const MAX_VERSION_CHARS: usize = 512;
/// 合法 UTF-8 中 512 个 UTF-16 code unit 最多占 1536 字节；取 2048 留余量，
/// 之后继续排空管道但不再保存。
const MAX_VERSION_OUTPUT_BYTES: usize = 2048;

/// 单个工具的探测结果；`path`/`version` 缺失时序列化省略对应字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentTool {
    pub found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// `detect_environment` 的探测选项。
#[derive(Debug, Clone, Default)]
pub struct EnvironmentOptions {
    /// NodeJS.Platform 风格平台名；缺省按当前操作系统推断（windows→win32、macos→darwin）。
    pub platform: Option<String>,
    /// 自定义环境变量表（如 `PATH`、`PATHEXT`）；缺省读取当前进程环境。
    pub env: Option<HashMap<String, String>>,
    /// 单个工具 `--version` 探测超时；缺省 600ms。
    pub timeout_ms: Option<u64>,
}

struct ExecutableSearch {
    extensions: Vec<String>,
    directories: Vec<PathBuf>,
    require_execute_bit: bool,
}

impl ExecutableSearch {
    fn new(platform: &str, env: Option<&HashMap<String, String>>) -> Self {
        let extensions = if platform == "win32" {
            env_value(env, "PATHEXT")
                .unwrap_or_else(|| ".EXE;.CMD;.BAT".to_string())
                .split(';')
                .map(|extension| extension.to_ascii_lowercase())
                .collect()
        } else {
            vec![String::new()]
        };
        let separator = if platform == "win32" { ';' } else { ':' };
        let directories = env_value(env, "PATH")
            .unwrap_or_default()
            .split(separator)
            .map(PathBuf::from)
            .collect();
        Self {
            extensions,
            directories,
            require_execute_bit: platform != "win32",
        }
    }
}

/// 并发探测 12 个常见本机开发工具，返回按工具名排序的结果映射。
pub async fn detect_environment(options: EnvironmentOptions) -> BTreeMap<String, EnvironmentTool> {
    let platform = Arc::new(
        options
            .platform
            .unwrap_or_else(|| default_platform().to_string()),
    );
    let timeout_ms = options.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    let search = Arc::new(ExecutableSearch::new(&platform, options.env.as_ref()));

    let mut tasks = JoinSet::new();
    for name in TOOL_NAMES {
        let platform = Arc::clone(&platform);
        let search = Arc::clone(&search);
        tasks.spawn(async move {
            let tool = match find_executable(&search, name).await {
                Some(path) => {
                    let version = read_version(&path, &platform, timeout_ms).await;
                    EnvironmentTool {
                        found: true,
                        path: Some(path.to_string_lossy().into_owned()),
                        version,
                    }
                }
                None => EnvironmentTool {
                    found: false,
                    path: None,
                    version: None,
                },
            };
            (name, tool)
        });
    }

    let mut results = BTreeMap::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok((name, tool)) = joined {
            results.insert(name.to_string(), tool);
        }
    }
    results
}

fn env_value(env: Option<&HashMap<String, String>>, key: &str) -> Option<String> {
    match env {
        Some(env) => env.get(key).cloned(),
        None => std::env::var_os(key).map(|value| value.to_string_lossy().into_owned()),
    }
}

fn default_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    }
}

async fn find_executable(search: &ExecutableSearch, name: &str) -> Option<PathBuf> {
    for directory in &search.directories {
        for extension in &search.extensions {
            let candidate = directory.join(format!("{name}{extension}"));
            if is_executable(&candidate, search.require_execute_bit).await {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(unix)]
async fn is_executable(path: &Path, require_execute_bit: bool) -> bool {
    match fs::metadata(path).await {
        Ok(metadata) => !require_execute_bit || metadata.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

#[cfg(not(unix))]
async fn is_executable(path: &Path, _require_execute_bit: bool) -> bool {
    fs::metadata(path).await.is_ok()
}

fn is_windows_batch_file(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower.ends_with(".cmd") || lower.ends_with(".bat")
}

async fn read_version(executable: &Path, platform: &str, timeout_ms: u64) -> Option<String> {
    // Windows 的 .cmd/.bat 需要经由 shell 运行，不能直接 CreateProcess；与 TS 一致跳过版本探测。
    if platform == "win32" && is_windows_batch_file(executable) {
        return None;
    }

    let mut command = Command::new(executable);
    command.arg("--version");
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::null());
    command.kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW，对应 Node windowsHide: true

    let mut child = command.spawn().ok()?;
    let Some(stdout) = child.stdout.take() else {
        stop_child(&mut child).await;
        return None;
    };

    match timeout(
        Duration::from_millis(timeout_ms),
        collect_version_output(&mut child, stdout),
    )
    .await
    {
        Ok(Ok(version)) => version,
        Ok(Err(_)) | Err(_) => {
            stop_child(&mut child).await;
            None
        }
    }
}

/// 读取 stdout（只保留前 2 KiB，其余继续排空避免管道写满）并等待进程退出。
async fn collect_version_output(
    child: &mut Child,
    mut stdout: ChildStdout,
) -> io::Result<Option<String>> {
    let mut prefix = Vec::with_capacity(MAX_VERSION_OUTPUT_BYTES);
    let mut buffer = [0_u8; 4096];
    loop {
        let read = stdout.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        if prefix.len() < MAX_VERSION_OUTPUT_BYTES {
            let take = (MAX_VERSION_OUTPUT_BYTES - prefix.len()).min(read);
            prefix.extend_from_slice(&buffer[..take]);
        }
    }
    let status = child.wait().await?;
    if !status.success() {
        return Ok(None);
    }
    let output = String::from_utf8_lossy(&prefix);
    Ok(parse_version_output(&output))
}

/// 与 TS 一致：先按 UTF-16 code unit 截前 512，再 `trim()` 后取 `\r?\n` 第一行。
fn parse_version_output(output: &str) -> Option<String> {
    let units: Vec<u16> = output.encode_utf16().take(MAX_VERSION_CHARS).collect();
    let capped = String::from_utf16_lossy(&units);
    let trimmed = capped.trim();
    let first_line = trimmed.split('\n').next().unwrap_or("");
    let first_line = first_line.strip_suffix('\r').unwrap_or(first_line);
    if first_line.is_empty() {
        None
    } else {
        Some(first_line.to_string())
    }
}

async fn stop_child(child: &mut Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_version_output_trims_and_takes_first_line() {
        assert_eq!(
            parse_version_output("  v1.2.3  "),
            Some("v1.2.3".to_string())
        );
        assert_eq!(
            parse_version_output("first line\nsecond line\n"),
            Some("first line".to_string())
        );
        assert_eq!(
            parse_version_output("v1.2.3\r\nsecond\r\n"),
            Some("v1.2.3".to_string())
        );
        assert_eq!(
            parse_version_output("first\rsecond"),
            Some("first\rsecond".to_string())
        );
        assert_eq!(parse_version_output("   \r\n\t "), None);
        assert_eq!(parse_version_output(""), None);
    }

    #[test]
    fn parse_version_output_caps_at_512_utf16_units() {
        let ascii = "a".repeat(600);
        assert_eq!(parse_version_output(&ascii), Some("a".repeat(512)));

        let emoji = "😀".repeat(300);
        assert_eq!(parse_version_output(&emoji), Some("😀".repeat(256)));
    }

    #[test]
    fn executable_search_parses_platform_specific_env() {
        let win_env = HashMap::from([
            ("PATH".to_string(), "first;second".to_string()),
            ("PATHEXT".to_string(), ".Exe;.Cmd".to_string()),
        ]);
        let win = ExecutableSearch::new("win32", Some(&win_env));
        assert_eq!(win.extensions, vec![".exe".to_string(), ".cmd".to_string()]);
        assert_eq!(
            win.directories,
            vec![PathBuf::from("first"), PathBuf::from("second")]
        );
        assert!(!win.require_execute_bit);

        let linux_env = HashMap::from([
            ("PATH".to_string(), "first:second".to_string()),
            ("PATHEXT".to_string(), ".Exe".to_string()),
        ]);
        let linux = ExecutableSearch::new("linux", Some(&linux_env));
        assert_eq!(linux.extensions, vec![String::new()]);
        assert_eq!(
            linux.directories,
            vec![PathBuf::from("first"), PathBuf::from("second")]
        );
        assert!(linux.require_execute_bit);

        let default_env = HashMap::from([("PATH".to_string(), "only".to_string())]);
        let win_default = ExecutableSearch::new("win32", Some(&default_env));
        assert_eq!(
            win_default.extensions,
            vec![".exe".to_string(), ".cmd".to_string(), ".bat".to_string()]
        );
        assert_eq!(win_default.directories, vec![PathBuf::from("only")]);
    }
}
