//! Tauri 命令：只读会话列表。

use tauri::State;

use crate::error::RpcError;
use crate::host::sessions::{
    ArchivedSessionPage, ArchivedSessionsQuery, SessionListQuery, SessionPage,
};
use crate::state::AppState;

#[tauri::command]
pub async fn sessions_list(
    state: State<'_, AppState>,
    query: SessionListQuery,
) -> Result<SessionPage, RpcError> {
    state.host()?.list_sessions(query).await
}

#[tauri::command]
pub async fn archived_sessions_list(
    state: State<'_, AppState>,
    query: ArchivedSessionsQuery,
) -> Result<ArchivedSessionPage, RpcError> {
    state.host()?.list_archived_sessions(query).await
}

#[tauri::command]
pub async fn archived_session_restore(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), RpcError> {
    state.host()?.restore_archived_session(&id).await
}
