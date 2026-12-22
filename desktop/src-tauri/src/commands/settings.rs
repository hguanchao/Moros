//! Tauri 命令：只读设置快照。

use moros_core::config::SettingsSnapshot;
use tauri::State;

use crate::error::RpcError;
use crate::state::AppState;

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> Result<SettingsSnapshot, RpcError> {
    state.host()?.settings().await
}
