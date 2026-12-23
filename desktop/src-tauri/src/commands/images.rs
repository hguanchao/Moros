//! Tauri 命令：图片选择、工作区图片与原始字节图片的附件预处理。

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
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

#[tauri::command]
pub async fn images_from_workspace(
    state: tauri::State<'_, AppState>,
    path: String,
) -> Result<PreparedImage, RpcError> {
    state.host()?.prepare_workspace_image(&path).await
}

#[tauri::command]
pub async fn images_from_bytes(
    state: tauri::State<'_, AppState>,
    bytes_base64: String,
    media_type: Option<String>,
) -> Result<PreparedImage, RpcError> {
    let bytes = STANDARD
        .decode(bytes_base64)
        .map_err(|_| RpcError::invalid_request("Image bytes must be valid base64"))?;
    state
        .host()?
        .prepare_image_bytes(&bytes, media_type.as_deref())
}
