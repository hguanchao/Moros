//! Tauri 命令：只读模型目录。

use moros_core::services::session::ModelCatalog;
use tauri::State;

use crate::error::RpcError;
use crate::state::AppState;

#[tauri::command]
pub async fn models_list(state: State<'_, AppState>) -> Result<ModelCatalog, RpcError> {
    state.host()?.list_models().await
}
