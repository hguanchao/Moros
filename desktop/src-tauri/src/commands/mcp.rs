//! Tauri 命令：MCP 服务器状态、重连、健康检查与配置写入。

use moros_core::mcp::McpStatus;
use tauri::State;

use crate::error::RpcError;
use crate::host::mcp::{McpServerDetail, McpServerDraftInput};
use crate::state::AppState;

#[tauri::command]
pub async fn mcp_status(state: State<'_, AppState>) -> Result<Vec<McpStatus>, RpcError> {
    Ok(state.host()?.mcp_status().await)
}

#[tauri::command]
pub async fn mcp_reconnect(state: State<'_, AppState>, name: String) -> Result<String, RpcError> {
    state.host()?.reconnect_mcp(&name).await
}

#[tauri::command]
pub async fn mcp_health(state: State<'_, AppState>) -> Result<Vec<String>, RpcError> {
    Ok(state.host()?.mcp_health().await)
}

#[tauri::command]
pub async fn mcp_server_upsert(
    state: State<'_, AppState>,
    name: String,
    draft: McpServerDraftInput,
) -> Result<McpServerDetail, RpcError> {
    state.host()?.upsert_mcp_server(&name, draft).await
}

#[tauri::command]
pub async fn mcp_server_detail(
    state: State<'_, AppState>,
    name: String,
) -> Result<Option<McpServerDetail>, RpcError> {
    state.host()?.mcp_server_detail(&name).await
}

#[tauri::command]
pub async fn mcp_server_remove(state: State<'_, AppState>, name: String) -> Result<(), RpcError> {
    state.host()?.remove_mcp_server(&name).await
}

#[tauri::command]
pub async fn mcp_reload(state: State<'_, AppState>) -> Result<(), RpcError> {
    state.host()?.reload_mcp().await
}
