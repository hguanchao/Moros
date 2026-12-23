//! Tauri 命令：从原生文件对话框选择任意文件；图片交给 Core 预处理，其余文件登记路径供引用内联。

use moros_core::workspace::ReadTextFileResult;
use tauri::{Runtime, Window};
use tauri_plugin_dialog::DialogExt;

use crate::error::RpcError;
use crate::host::files::PickedAttachment;
use crate::state::AppState;

#[tauri::command]
pub async fn files_pick<R: Runtime>(
    window: Window<R>,
    state: tauri::State<'_, AppState>,
) -> Result<Option<PickedAttachment>, RpcError> {
    let host = state.host()?;
    let title = host.file_dialog_title().await;
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|error| RpcError::new(error.to_string()))?;
    host.prepare_picked_file(&path).await.map(Some)
}

#[tauri::command]
pub async fn file_read_picked(
    state: tauri::State<'_, AppState>,
    path: String,
) -> Result<ReadTextFileResult, RpcError> {
    state.host()?.read_picked_file(&path).await
}
