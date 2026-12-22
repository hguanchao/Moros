//! Tauri 命令：应用启动快照。

use tauri::State;

use crate::error::RpcError;
use crate::host::app::AppSnapshot;
use crate::state::AppState;

#[tauri::command]
pub async fn app_state(state: State<'_, AppState>) -> Result<AppSnapshot, RpcError> {
    state.host()?.initialize().await
}
