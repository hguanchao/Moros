//! Tauri 命令：只读设置快照与生效配置摘要。

use moros_core::config::DiscoveredModel;
use moros_core::config::SettingsSnapshot;
use moros_core::config::model_catalog::ModelMetadata;
use moros_core::instructions::UserInstructionsSnapshot;
use moros_core::services::session::ConfigSummary;
use tauri::State;

use crate::error::RpcError;
use crate::state::AppState;

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> Result<SettingsSnapshot, RpcError> {
    state.host()?.settings().await
}

#[tauri::command]
pub async fn settings_update(
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> Result<SettingsSnapshot, RpcError> {
    state.host()?.update_settings(&patch).await
}

#[tauri::command]
pub async fn settings_upsert_provider(
    state: State<'_, AppState>,
    name: String,
    draft: serde_json::Value,
) -> Result<SettingsSnapshot, RpcError> {
    state.host()?.upsert_provider(&name, &draft).await
}

#[tauri::command]
pub async fn settings_delete_provider(
    state: State<'_, AppState>,
    name: String,
) -> Result<SettingsSnapshot, RpcError> {
    state.host()?.delete_provider(&name).await
}

#[tauri::command]
pub async fn settings_rename_provider(
    state: State<'_, AppState>,
    from: String,
    to: String,
) -> Result<SettingsSnapshot, RpcError> {
    state.host()?.rename_provider(&from, &to).await
}

#[tauri::command]
pub async fn settings_reveal_secret(
    state: State<'_, AppState>,
    name: String,
) -> Result<String, RpcError> {
    state.host()?.reveal_provider_secret(&name).await
}

#[tauri::command]
pub async fn settings_lookup_model_metadata(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<ModelMetadata>, RpcError> {
    state.host()?.lookup_model_metadata(&id).await
}

#[tauri::command]
pub async fn settings_discover_models(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<Vec<DiscoveredModel>, RpcError> {
    state.host()?.discover_models(&input).await
}

#[tauri::command]
pub async fn user_instructions_get(
    state: State<'_, AppState>,
) -> Result<UserInstructionsSnapshot, RpcError> {
    state.host()?.user_instructions().await
}

#[tauri::command]
pub async fn user_instructions_save(
    state: State<'_, AppState>,
    content: String,
    expected_revision: Option<String>,
) -> Result<UserInstructionsSnapshot, RpcError> {
    state
        .host()?
        .user_instructions_save(&content, expected_revision.as_deref())
        .await
}

#[tauri::command]
pub async fn config_summary(state: State<'_, AppState>) -> Result<ConfigSummary, RpcError> {
    state.host()?.config_summary().await
}
