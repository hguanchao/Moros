//! Tauri 命令：只做参数转发，领域逻辑在 `host/*` 与 `moros_core`。

use moros_core::workspace::{ReadTextFileResult, WorkspaceEntry};
use tauri::State;

use crate::error::RpcError;
use crate::host::app::{ProjectConfigView, WorkspaceTarget};
use crate::host::workspace::WorkspaceBinary;
use crate::state::AppState;

#[tauri::command]
pub async fn workspace_defaults(
    state: State<'_, AppState>,
    target: WorkspaceTarget,
) -> Result<ProjectConfigView, RpcError> {
    state.host()?.workspace_defaults(target).await
}

#[tauri::command]
pub async fn workspace_list(
    state: State<'_, AppState>,
    path: String,
    include_hidden: Option<bool>,
) -> Result<Vec<WorkspaceEntry>, RpcError> {
    state.workspace().list(&path, include_hidden).await
}

#[tauri::command]
pub async fn workspace_read(
    state: State<'_, AppState>,
    path: String,
) -> Result<ReadTextFileResult, RpcError> {
    state.workspace().read_text(&path).await
}

#[tauri::command]
pub async fn workspace_read_binary(
    state: State<'_, AppState>,
    path: String,
) -> Result<WorkspaceBinary, RpcError> {
    state.workspace().read_binary(&path).await
}
