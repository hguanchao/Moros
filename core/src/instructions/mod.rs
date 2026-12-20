//! 工作区指令（ADR-16）：用户级与项目级 `AGENTS.md` 的发现与读取。
//!
//! 对应原 `packages/core/src/instructions.ts`。用户级
//! （`<home>/.moros/AGENTS.md`）是使用者自己的全局偏好，直接生效；项目级
//! （`<项目根>/AGENTS.md`）属于第三方内容，必须先过工作区信任——信任门由调用方
//! 判定，本模块只按 `include_project` 决定是否读取。单文件 32 KiB 上限：超限截断
//! 并标注，防止上下文膨胀；读取失败经 `on_skip` 上报，不拖累其他层。

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::AsyncReadExt;
use tokio::task::JoinSet;

use crate::session::project_dir::resolve_project_path;
use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::is_missing_path;

/// 单文件的最大字节数；运行时读取超限截断，设置保存超限拒绝。
pub const MAX_INSTRUCTION_BYTES: usize = 32 * 1024;

const CONFLICT_MESSAGE: &str = "个性化指令文件已在其他位置修改，请重新加载后再保存";
const READ_FAILED_MESSAGE: &str = "无法读取个性化指令文件";
const WRITE_FAILED_MESSAGE: &str = "无法保存个性化指令文件";
const NOT_FILE_MESSAGE: &str = "个性化指令路径不是普通文件";
const INVALID_UTF8_MESSAGE: &str = "个性化指令文件不是有效的 UTF-8 文本";
const SAVE_TOO_LARGE_MESSAGE: &str = "个性化指令不能超过 32 KiB";
const EXISTING_TOO_LARGE_MESSAGE: &str = "现有个性化指令超过 32 KiB，请在外部缩减后重新载入";

/// 用户级指令文件操作错误；`Conflict` 对应原 `UserInstructionsConflictError`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstructionsError {
    Conflict,
    Message(String),
}

impl fmt::Display for InstructionsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => formatter.write_str(CONFLICT_MESSAGE),
            Self::Message(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for InstructionsError {}

/// 用户级可编辑指令文件快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInstructionsSnapshot {
    pub content: String,
    /// 当前文件内容的 SHA-256；文件不存在或超限未读取内容时为 `None`。
    pub revision: Option<String>,
    pub oversized: bool,
    pub max_bytes: usize,
}

/// 单个工作区指令文件（用户级或项目级）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInstructionFile {
    /// 指令文件的绝对路径（展示给模型，标注来源）。
    pub path: PathBuf,
    /// 指令正文；超限时按 UTF-8 码点边界安全截断。
    pub content: String,
    /// 是否发生了截断。
    pub truncated: bool,
}

/// 工作区各层指令；缺失的层省略。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInstructions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<WorkspaceInstructionFile>,
    /// 主项目级指令；仅在已信任且文件存在时提供。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<WorkspaceInstructionFile>,
    /// 全部工作区根的指令；缺省时等价于只有 `project`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<WorkspaceInstructionFile>>,
}

/// 条目被跳过时的诊断回调。
pub type InstructionSkipCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// `load_workspace_instructions` 的选项。
#[derive(Clone)]
pub struct WorkspaceInstructionsOptions {
    pub home_dir: PathBuf,
    pub project_root: PathBuf,
    /// 全部工作区根；主项目根始终包含在内。
    pub roots: Vec<PathBuf>,
    /// 是否读取项目级指令（调用方已做信任判定）；false 时即使文件存在也不读。
    pub include_project: bool,
    /// 条目被跳过时的诊断回调（读取失败、空文件等）。
    pub on_skip: Option<InstructionSkipCallback>,
}

struct CurrentUserInstructions {
    bytes: Option<Vec<u8>>,
    revision: Option<String>,
    oversized: bool,
}

/// 读取可编辑的用户级指令文件（不做运行时截断）。
pub async fn read_user_instructions(
    home_dir: &Path,
) -> Result<UserInstructionsSnapshot, InstructionsError> {
    let path = user_instruction_path(home_dir);
    let CurrentUserInstructions {
        bytes,
        revision,
        oversized,
    } = read_current_user_instructions(&path).await?;
    if oversized {
        return Ok(UserInstructionsSnapshot {
            content: String::new(),
            revision: None,
            oversized: true,
            max_bytes: MAX_INSTRUCTION_BYTES,
        });
    }
    let Some(bytes) = bytes else {
        return Ok(UserInstructionsSnapshot {
            content: String::new(),
            revision: None,
            oversized: false,
            max_bytes: MAX_INSTRUCTION_BYTES,
        });
    };
    let content = String::from_utf8(bytes)
        .map_err(|_| InstructionsError::Message(INVALID_UTF8_MESSAGE.to_owned()))?;
    Ok(UserInstructionsSnapshot {
        content,
        revision,
        oversized: false,
        max_bytes: MAX_INSTRUCTION_BYTES,
    })
}

/// 仅当文件仍匹配编辑器读取时的 revision 才保存用户级指令。
pub async fn write_user_instructions(
    home_dir: &Path,
    content: &str,
    expected_revision: Option<&str>,
) -> Result<UserInstructionsSnapshot, InstructionsError> {
    let bytes = content.as_bytes();
    if bytes.len() > MAX_INSTRUCTION_BYTES {
        return Err(InstructionsError::Message(
            SAVE_TOO_LARGE_MESSAGE.to_owned(),
        ));
    }
    let path = user_instruction_path(home_dir);
    let current = read_current_user_instructions(&path).await?;
    if current.oversized {
        return Err(InstructionsError::Message(
            EXISTING_TOO_LARGE_MESSAGE.to_owned(),
        ));
    }
    if current.revision.as_deref() != expected_revision {
        return Err(InstructionsError::Conflict);
    }
    atomic_write_file(&path, bytes)
        .await
        .map_err(|_| InstructionsError::Message(WRITE_FAILED_MESSAGE.to_owned()))?;
    Ok(UserInstructionsSnapshot {
        content: content.to_owned(),
        revision: Some(revision_of(bytes)),
        oversized: false,
        max_bytes: MAX_INSTRUCTION_BYTES,
    })
}

/// 读取工作区指令（ADR-16）。
pub async fn load_workspace_instructions(
    options: &WorkspaceInstructionsOptions,
) -> WorkspaceInstructions {
    let user_path = user_instruction_path(&options.home_dir);
    let (user, skipped) = read_instruction_file_report(&user_path).await;
    emit_skipped(&options.on_skip, skipped);
    if !options.include_project {
        return WorkspaceInstructions {
            user,
            project: None,
            projects: None,
        };
    }

    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for root in std::iter::once(&options.project_root).chain(options.roots.iter()) {
        let path = workspace_instruction_path(root);
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }

    let count = paths.len();
    let mut pending = JoinSet::new();
    for (index, path) in paths.into_iter().enumerate() {
        pending.spawn(async move {
            let (file, skipped) = read_instruction_file_report(&path).await;
            (index, file, skipped)
        });
    }
    let mut results: Vec<Option<(Option<WorkspaceInstructionFile>, Vec<String>)>> =
        (0..count).map(|_| None).collect();
    while let Some(joined) = pending.join_next().await {
        if let Ok((index, file, skipped)) = joined {
            results[index] = Some((file, skipped));
        }
    }

    let mut projects = Vec::new();
    for slot in results.into_iter().flatten() {
        let (file, skipped) = slot;
        emit_skipped(&options.on_skip, skipped);
        if let Some(file) = file {
            projects.push(file);
        }
    }
    let project = projects.first().cloned();
    let projects = (!projects.is_empty()).then_some(projects);
    WorkspaceInstructions {
        user,
        project,
        projects,
    }
}

async fn read_current_user_instructions(
    path: &Path,
) -> Result<CurrentUserInstructions, InstructionsError> {
    let metadata = match fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if is_missing_path(&error) => {
            return Ok(CurrentUserInstructions {
                bytes: None,
                revision: None,
                oversized: false,
            });
        }
        Err(_) => {
            return Err(InstructionsError::Message(READ_FAILED_MESSAGE.to_owned()));
        }
    };
    if !metadata.file_type().is_file() {
        return Err(InstructionsError::Message(NOT_FILE_MESSAGE.to_owned()));
    }
    let mut file = fs::File::open(path)
        .await
        .map_err(|_| InstructionsError::Message(READ_FAILED_MESSAGE.to_owned()))?;
    let stats = file
        .metadata()
        .await
        .map_err(|_| InstructionsError::Message(READ_FAILED_MESSAGE.to_owned()))?;
    if stats.len() > MAX_INSTRUCTION_BYTES as u64 {
        // 超限文件不整份读入内存：只标记状态，避免大文件拖慢设置页。
        return Ok(CurrentUserInstructions {
            bytes: None,
            revision: None,
            oversized: true,
        });
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .await
        .map_err(|_| InstructionsError::Message(READ_FAILED_MESSAGE.to_owned()))?;
    let revision = Some(revision_of(&bytes));
    Ok(CurrentUserInstructions {
        bytes: Some(bytes),
        revision,
        oversized: false,
    })
}

async fn read_instruction_file_report(
    path: &Path,
) -> (Option<WorkspaceInstructionFile>, Vec<String>) {
    match fs::read(path).await {
        Ok(bytes) => {
            let raw = String::from_utf8_lossy(&bytes);
            if trim_js(&raw).is_empty() {
                return (
                    None,
                    vec![format!("Skipped empty instruction file {}", path.display())],
                );
            }
            let (content, truncated) = truncate_instruction_utf8(&raw, MAX_INSTRUCTION_BYTES);
            (
                Some(WorkspaceInstructionFile {
                    path: path.to_path_buf(),
                    content,
                    truncated,
                }),
                Vec::new(),
            )
        }
        Err(error) => {
            // 文件不存在是常态（多数使用者没有全局/项目指令），静默省略；
            // 其余读取失败（权限、损坏）跳过并上报。
            if is_missing_path(&error) {
                (None, Vec::new())
            } else {
                (
                    None,
                    vec![format!(
                        "Skipped instruction file {}: {error}",
                        path.display()
                    )],
                )
            }
        }
    }
}

fn emit_skipped(on_skip: &Option<InstructionSkipCallback>, messages: Vec<String>) {
    if let Some(callback) = on_skip {
        for message in messages {
            callback(&message);
        }
    }
}

fn user_instruction_path(home_dir: &Path) -> PathBuf {
    resolve_project_path(home_dir)
        .join(".moros")
        .join("AGENTS.md")
}

fn workspace_instruction_path(root: &Path) -> PathBuf {
    resolve_project_path(root).join("AGENTS.md")
}

fn revision_of(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

/// 按码点边界安全截断 UTF-8 文本到 `max_bytes`，并去掉截断后末尾空白。
fn truncate_instruction_utf8(content: &str, max_bytes: usize) -> (String, bool) {
    let bytes = content.as_bytes();
    if bytes.len() <= max_bytes {
        return (content.to_owned(), false);
    }
    let mut end = max_bytes.min(bytes.len());
    while end > 0 && !content.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &content[..end];
    (prefix.trim_end_matches(is_js_whitespace).to_owned(), true)
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

fn is_js_whitespace(character: char) -> bool {
    character.is_whitespace() || character == '\u{feff}'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_of_matches_sha256_vectors() {
        assert_eq!(
            revision_of(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            revision_of(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn truncate_instruction_utf8_respects_boundaries_and_trims_trailing_whitespace() {
        assert_eq!(
            truncate_instruction_utf8("abc", 3),
            ("abc".to_owned(), false)
        );
        assert_eq!(
            truncate_instruction_utf8("abcd", 3),
            ("abc".to_owned(), true)
        );
        assert_eq!(
            truncate_instruction_utf8("a中尾", 2),
            ("a".to_owned(), true)
        );
        assert_eq!(
            truncate_instruction_utf8("a中尾", 4),
            ("a中".to_owned(), true)
        );
        assert_eq!(truncate_instruction_utf8("😀x", 4), ("😀".to_owned(), true));
        assert_eq!(
            truncate_instruction_utf8("abc   ", 5),
            ("abc".to_owned(), true)
        );
        assert_eq!(
            truncate_instruction_utf8("abc   ", 6),
            ("abc   ".to_owned(), false)
        );
        assert_eq!(
            truncate_instruction_utf8("abc \u{feff}", 4),
            ("abc".to_owned(), true)
        );
    }
}
