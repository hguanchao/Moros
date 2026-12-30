//! Tauri 命令：从原生对话框选择本地文件或文件夹；图片交给 Core 预处理，其余文件/目录登记路径供引用。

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
pub async fn files_pick_folder<R: Runtime>(
    window: Window<R>,
    state: tauri::State<'_, AppState>,
) -> Result<Option<PickedAttachment>, RpcError> {
    let host = state.host()?;
    let title = host
        .folder_dialog_title("选择本地文件夹", "Choose local folder")
        .await;
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .blocking_pick_folder()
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
