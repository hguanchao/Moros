//! Tauri 命令：只读设置快照与生效配置摘要。

use moros_core::config::SettingsSnapshot;
use moros_core::services::session::ConfigSummary;
use tauri::State;

use crate::error::RpcError;
use crate::state::AppState;

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> Result<SettingsSnapshot, RpcError> {
    state.host()?.settings().await
}

#[tauri::command]
pub async fn config_summary(state: State<'_, AppState>) -> Result<ConfigSummary, RpcError> {
    state.host()?.config_summary().await
}
