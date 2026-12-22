//! 工作区目录列表与文件读取（对齐 TS `packages/core/src/workspace/files.ts`）。

use std::cmp::Ordering;
use std::fmt;
use std::path::Path;
use std::time::UNIX_EPOCH;

use pinyin::ToPinyin;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};

use crate::harness::path_sandbox::{
    PathPlatform, PathSandboxError, PathSandboxOptions, plain_canonical_path,
    qualify_workspace_path, resolve_sandbox_path, unqualify_workspace_path,
};

/// 文件树默认忽略的目录；与 glob/grep 工具保持同一集合。
pub const IGNORED_DIRECTORIES: &[&str] = &[".git", ".moros", "node_modules", "dist"];

/// 单次列目录的条数上限，防止超大目录拖慢渲染进程。
const DEFAULT_MAX_ENTRIES: usize = 2_000;

/// 文本预览默认上限 1 MiB；超出部分截断并标注。
const DEFAULT_MAX_BYTES: u64 = 1024 * 1024;

/// 二进制探测窗口。
const BINARY_PROBE_BYTES: u64 = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceError {
    pub message: String,
}

impl WorkspaceError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for WorkspaceError {}

impl From<std::io::Error> for WorkspaceError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl From<PathSandboxError> for WorkspaceError {
    fn from(error: PathSandboxError) -> Self {
        Self::new(error.message)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceEntryKind {
    File,
    Directory,
    Symlink,
}

/// 目录项；path 统一使用 `/` 分隔的项目相对路径。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: String,
    pub kind: WorkspaceEntryKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ListDirectoryOptions {
    /// 是否包含点文件；默认包含（.git/.moros 仍按目录忽略）。
    pub include_hidden: bool,
    pub max_entries: Option<usize>,
}

impl Default for ListDirectoryOptions {
    fn default() -> Self {
        Self {
            include_hidden: true,
            max_entries: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ReadTextFileOptions {
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadTextFileResult {
    pub path: String,
    pub bytes: u64,
    pub mtime_ms: f64,
    pub text: Option<String>,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReadFileBytesResult {
    pub path: String,
    pub bytes: u64,
    pub data: Vec<u8>,
    pub truncated: bool,
}

/// 把操作系统分隔符统一成 `/`，供界面和协议使用。
pub fn to_posix_path(value: &str) -> String {
    value.replace('\\', "/")
}

/// 列出项目内一个目录的直接子项，按目录优先、名称排序。
pub async fn list_directory<P: AsRef<Path>>(
    project_roots: &[P],
    relative_dir: &str,
    options: &ListDirectoryOptions,
) -> Result<Vec<WorkspaceEntry>, WorkspaceError> {
    let lookup = if relative_dir.is_empty() {
        "."
    } else {
        relative_dir
    };
    let absolute = resolve_workspace_path(project_roots, lookup).await?;
    let absolute_dir = Path::new(&absolute);
    let mut reader = tokio::fs::read_dir(absolute_dir).await?;
    let max_entries = options.max_entries.unwrap_or(DEFAULT_MAX_ENTRIES);
    let mut result = Vec::new();
    while let Some(entry) = reader.next_entry().await? {
        if result.len() >= max_entries {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !options.include_hidden && name.starts_with('.') {
            continue;
        }
        let file_type = entry.file_type().await?;
        if file_type.is_dir() && IGNORED_DIRECTORIES.contains(&name.as_str()) {
            continue;
        }
        let absolute_entry = absolute_dir.join(&name);
        let path = qualify_workspace_path(
            project_roots,
            &absolute_entry.to_string_lossy(),
            PathPlatform::host(),
        )?;
        if file_type.is_symlink() {
            result.push(WorkspaceEntry {
                name,
                path,
                kind: WorkspaceEntryKind::Symlink,
                bytes: None,
                mtime_ms: None,
            });
            continue;
        }
        if file_type.is_dir() {
            result.push(WorkspaceEntry {
                name,
                path,
                kind: WorkspaceEntryKind::Directory,
                bytes: None,
                mtime_ms: None,
            });
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let info = tokio::fs::metadata(&absolute_entry).await.ok();
        let (bytes, mtime_ms) = match info {
            Some(metadata) => (Some(metadata.len()), Some(file_mtime_ms(&metadata))),
            None => (None, None),
        };
        result.push(WorkspaceEntry {
            name,
            path,
            kind: WorkspaceEntryKind::File,
            bytes,
            mtime_ms,
        });
    }
    result.sort_by(compare_entries);
    Ok(result)
}

/// 读取项目内文本文件预览：二进制与超限都降级返回，不抛错。
pub async fn read_text_file<P: AsRef<Path>>(
    project_roots: &[P],
    relative_path: &str,
    options: &ReadTextFileOptions,
) -> Result<ReadTextFileResult, WorkspaceError> {
    let absolute = resolve_workspace_path(project_roots, relative_path).await?;
    read_text_file_at(Path::new(&absolute), relative_path, options).await
}

/// 按绝对路径读取文本文件（二进制与超限同样降级返回）。
pub async fn read_text_file_at(
    absolute: impl AsRef<Path>,
    display_path: &str,
    options: &ReadTextFileOptions,
) -> Result<ReadTextFileResult, WorkspaceError> {
    let path = absolute.as_ref();
    let info = tokio::fs::metadata(path).await?;
    if !info.is_file() {
        return Err(WorkspaceError::new(format!("{display_path} is not a file")));
    }
    let size = info.len();
    let mtime_ms = file_mtime_ms(&info);
    let max_bytes = options.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    let mut file = tokio::fs::File::open(path).await?;
    let probe_len = size.min(BINARY_PROBE_BYTES) as usize;
    let mut probe = Vec::with_capacity(probe_len);
    if probe_len > 0 {
        (&mut file)
            .take(probe_len as u64)
            .read_to_end(&mut probe)
            .await?;
    }
    if probe.contains(&0) {
        return Ok(ReadTextFileResult {
            path: display_path.to_owned(),
            bytes: size,
            mtime_ms,
            text: None,
            binary: true,
            truncated: false,
        });
    }
    let read_len = size.min(max_bytes) as usize;
    let mut buffer = Vec::with_capacity(read_len);
    if read_len > 0 {
        if probe_len > 0 {
            file.seek(SeekFrom::Start(0)).await?;
        }
        (&mut file)
            .take(read_len as u64)
            .read_to_end(&mut buffer)
            .await?;
    }
    let text = String::from_utf8_lossy(&buffer).into_owned();
    Ok(ReadTextFileResult {
        path: display_path.to_owned(),
        bytes: size,
        mtime_ms,
        text: Some(text),
        binary: false,
        truncated: size > read_len as u64,
    })
}

/// 读取项目内文件原始字节，供图片/二进制预览。
pub async fn read_file_bytes<P: AsRef<Path>>(
    project_roots: &[P],
    relative_path: &str,
    options: &ReadTextFileOptions,
) -> Result<ReadFileBytesResult, WorkspaceError> {
    let absolute = resolve_workspace_path(project_roots, relative_path).await?;
    let path = Path::new(&absolute);
    let info = tokio::fs::metadata(path).await?;
    if !info.is_file() {
        return Err(WorkspaceError::new(format!(
            "{relative_path} is not a file"
        )));
    }
    let size = info.len();
    let max_bytes = options.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    let read_len = size.min(max_bytes) as usize;
    let mut file = tokio::fs::File::open(path).await?;
    let mut data = Vec::with_capacity(read_len);
    if read_len > 0 {
        (&mut file)
            .take(read_len as u64)
            .read_to_end(&mut data)
            .await?;
    }
    Ok(ReadFileBytesResult {
        path: relative_path.to_owned(),
        bytes: size,
        data,
        truncated: size > read_len as u64,
    })
}

/// 确认工作区根仍是可访问目录，返回规范化后的真实路径。
pub async fn assert_workspace_root(
    project_root: impl AsRef<Path>,
) -> Result<String, WorkspaceError> {
    let path = project_root.as_ref();
    let info = tokio::fs::metadata(path).await?;
    if !info.is_dir() {
        return Err(WorkspaceError::new("Workspace root is not a directory"));
    }
    let actual = tokio::fs::canonicalize(path).await?;
    Ok(plain_canonical_path(&actual))
}

/// 路径任一分段命中忽略集即忽略。
pub(crate) fn is_ignored_workspace_path(posix_path: &str) -> bool {
    posix_path
        .split('/')
        .any(|segment| IGNORED_DIRECTORIES.contains(&segment))
}

async fn resolve_workspace_path<P: AsRef<Path>>(
    project_roots: &[P],
    lookup: &str,
) -> Result<String, WorkspaceError> {
    let platform = PathPlatform::host();
    let unqualified = unqualify_workspace_path(project_roots, lookup, platform)?;
    let absolute =
        resolve_sandbox_path(project_roots, &unqualified, &PathSandboxOptions::default()).await?;
    Ok(absolute)
}

fn file_mtime_ms(metadata: &std::fs::Metadata) -> f64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn compare_entries(left: &WorkspaceEntry, right: &WorkspaceEntry) -> Ordering {
    let left_dir = left.kind == WorkspaceEntryKind::Directory;
    let right_dir = right.kind == WorkspaceEntryKind::Directory;
    match (left_dir, right_dir) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => compare_workspace_names(&left.name, &right.name),
    }
}

/// 轻量近似 `Intl.Collator("zh-CN")`：标点/符号 < 数字 < 汉字拼音 < 拉丁字母，
/// 拉丁字母大小写不敏感、同字母时小写优先；完整 ICU 数据依赖过重，不引入。
fn compare_workspace_names(left: &str, right: &str) -> Ordering {
    let left_tokens = collation_tokens(left);
    let right_tokens = collation_tokens(right);
    left_tokens
        .cmp(&right_tokens)
        .then_with(|| compare_case_tie(left, right))
        .then_with(|| left.cmp(right))
}

fn collation_tokens(value: &str) -> Vec<(u8, char)> {
    let mut tokens = Vec::new();
    for character in value.chars() {
        if let Some(pinyin) = character.to_pinyin() {
            for letter in pinyin.plain().chars() {
                tokens.push((2, letter));
            }
            continue;
        }
        if character.is_ascii_digit() {
            tokens.push((1, character));
            continue;
        }
        let bucket = if character.is_ascii_alphabetic() || character.is_alphabetic() {
            3
        } else {
            0
        };
        for lower in character.to_lowercase() {
            tokens.push((bucket, lower));
        }
    }
    tokens
}

fn compare_case_tie(left: &str, right: &str) -> Ordering {
    let mut left_chars = left.chars();
    let mut right_chars = right.chars();
    loop {
        match (left_chars.next(), right_chars.next()) {
            (Some(left_char), Some(right_char)) => {
                if left_char == right_char {
                    continue;
                }
                let left_lower = left_char.is_lowercase();
                let right_lower = right_char.is_lowercase();
                if left_lower != right_lower {
                    return if left_lower {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    };
                }
                return left_char.cmp(&right_char);
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}
