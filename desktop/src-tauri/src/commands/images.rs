//! Tauri 命令：从原生文件对话框选择图片并交给 Core 预处理。

use tauri::{Runtime, Window};
use tauri_plugin_dialog::DialogExt;

use crate::error::RpcError;
use crate::host::images::PreparedImage;
use crate::state::AppState;

#[tauri::command]
pub async fn images_pick<R: Runtime>(
    window: Window<R>,
    state: tauri::State<'_, AppState>,
) -> Result<Option<PreparedImage>, RpcError> {
    let host = state.host()?;
    let title = host.image_dialog_title().await;
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|error| RpcError::new(error.to_string()))?;
    host.prepare_image_path(&path).await.map(Some)
}
