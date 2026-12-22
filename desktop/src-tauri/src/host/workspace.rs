//! 桌面宿主工作区状态：目录浏览、文件预览与文件变更监听。

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use moros_core::workspace::{
    ListDirectoryOptions, ReadTextFileOptions, ReadTextFileResult, WorkspaceEntry, WorkspaceError,
    WorkspaceWatch, WorkspaceWatchErrorCallback, WorkspaceWatchOptions, assert_workspace_root,
    list_directory, read_file_bytes, read_text_file, watch_workspace,
};
use serde::{Deserialize, Serialize};

use crate::error::RpcError;
use crate::events::{PushMessage, PushSink};

/// 与旧 IPC `z.string().max(4096)` 对齐（按 UTF-16 码元计数）。
const MAX_PATH_UTF16_UNITS: usize = 4096;

/// 与旧 `workspaceReadBinary` 对齐。
const READ_BINARY_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// 任务根在用户文档目录下的文件夹名；每个任务在它下面各占一个子目录。
const TASK_WORKSPACE_DIRECTORY: &str = "Moros";

/// 创建并 canonicalize 稳定任务根；不回退到 cwd/home，也不改变 Core 配置目录。
pub async fn create_task_workspace(documents_dir: &Path) -> Result<String, WorkspaceError> {
    if !documents_dir.is_absolute() {
        return Err(WorkspaceError::new(
            "Desktop user data directory must be absolute",
        ));
    }
    let root = documents_dir.join(TASK_WORKSPACE_DIRECTORY);
    tokio::fs::create_dir_all(&root).await.map_err(|error| {
        WorkspaceError::new(format!(
            "Could not prepare the default tasks workspace: {error}"
        ))
    })?;
    assert_workspace_root(&root).await.map_err(|error| {
        WorkspaceError::new(format!(
            "Could not prepare the default tasks workspace: {}",
            error.message
        ))
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceBinary {
    pub path: String,
    pub bytes: u64,
    pub mime: String,
    pub data_url: String,
    pub truncated: bool,
}

struct WorkspaceState {
    roots: Vec<String>,
    watcher: Option<WorkspaceWatch>,
}

pub struct WorkspaceHost {
    state: Mutex<WorkspaceState>,
    push: PushSink,
}

impl WorkspaceHost {
    pub fn new(push: PushSink) -> Self {
        Self {
            state: Mutex::new(WorkspaceState {
                roots: Vec::new(),
                watcher: None,
            }),
            push,
        }
    }

    pub fn roots(&self) -> Vec<String> {
        self.lock_state().roots.clone()
    }

    /// 替换当前工作区根并重建递归监听；旧监听先关闭，空根不监听。
    pub fn set_roots(&self, roots: Vec<String>) {
        let mut state = self.lock_state();
        if let Some(watcher) = state.watcher.take() {
            watcher.close();
        }
        state.roots = roots;
        if state.roots.is_empty() {
            return;
        }
        let push = Arc::clone(&self.push);
        let on_error: WorkspaceWatchErrorCallback = Arc::new(|error| {
            eprintln!("[moros] workspace watch error: {error}");
        });
        let watcher = watch_workspace(
            &state.roots,
            move |paths| push(PushMessage::Workspace { paths }),
            WorkspaceWatchOptions {
                on_error: Some(on_error),
                ..Default::default()
            },
        );
        state.watcher = Some(watcher);
    }

    pub async fn list(
        &self,
        path: &str,
        include_hidden: Option<bool>,
    ) -> Result<Vec<WorkspaceEntry>, RpcError> {
        validate_path(path, true)?;
        let roots = self.roots();
        let options = ListDirectoryOptions {
            include_hidden: include_hidden.unwrap_or(true),
            max_entries: None,
        };
        list_directory(&roots, path, &options)
            .await
            .map_err(RpcError::from)
    }

    pub async fn read_text(&self, path: &str) -> Result<ReadTextFileResult, RpcError> {
        validate_path(path, false)?;
        let roots = self.roots();
        read_text_file(&roots, path, &ReadTextFileOptions::default())
            .await
            .map_err(RpcError::from)
    }

    pub async fn read_binary(&self, path: &str) -> Result<WorkspaceBinary, RpcError> {
        validate_path(path, false)?;
        let roots = self.roots();
        let options = ReadTextFileOptions {
            max_bytes: Some(READ_BINARY_MAX_BYTES),
        };
        let result = read_file_bytes(&roots, path, &options)
            .await
            .map_err(RpcError::from)?;
        let mime = mime_of(&result.path);
        let data_url = format!("data:{mime};base64,{}", STANDARD.encode(&result.data));
        Ok(WorkspaceBinary {
            path: result.path,
            bytes: result.bytes,
            mime: mime.to_owned(),
            data_url,
            truncated: result.truncated,
        })
    }

    fn lock_state(&self) -> MutexGuard<'_, WorkspaceState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

fn validate_path(path: &str, allow_empty: bool) -> Result<(), RpcError> {
    if !allow_empty && path.is_empty() {
        return Err(RpcError::invalid_request(
            "Workspace path must not be empty",
        ));
    }
    if path.encode_utf16().count() > MAX_PATH_UTF16_UNITS {
        return Err(RpcError::invalid_request("Workspace path is too long"));
    }
    Ok(())
}

fn mime_of(path: &str) -> &'static str {
    let extension = path.rsplit('.').next().unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_of_matches_desktop_preview_types() {
        assert_eq!(mime_of("photo.PNG"), "image/png");
        assert_eq!(mime_of("dir/picture.jpeg"), "image/jpeg");
        assert_eq!(mime_of("anim.webp"), "image/webp");
        assert_eq!(mime_of("icon.svg"), "image/svg+xml");
        assert_eq!(mime_of("manual.pdf"), "application/pdf");
        assert_eq!(mime_of("archive.tar.gz"), "application/octet-stream");
        assert_eq!(mime_of("README"), "application/octet-stream");
    }
}
