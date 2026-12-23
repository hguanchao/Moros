//! Tauri 命令：桌面布局偏好（侧栏/面板宽度）。只做参数转发，错误统一转 `RpcError`。

use tauri::State;

use crate::error::RpcError;
use crate::state::AppState;

#[tauri::command]
pub fn sidebar_set_width(state: State<'_, AppState>, width: f64) -> Result<u32, RpcError> {
    state.host()?.set_sidebar_width(width)
}

#[tauri::command]
pub fn panel_set_width(state: State<'_, AppState>, width: f64) -> Result<u32, RpcError> {
    state.host()?.set_panel_width(width)
}
