//! Tauri 命令：会话列表、归档/置顶与历史图片附件读取。

use moros_core::diff::ChangeSummary;
use moros_core::events::EventRecord;
use tauri::State;

use crate::error::RpcError;
use crate::host::sessions::{
    ArchivedSessionPage, ArchivedSessionsQuery, AttachmentReadResult, ConversationEventsPage,
    FileChangeSummary, SessionListQuery, SessionPage,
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

#[tauri::command]
pub async fn archived_session_delete(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), RpcError> {
    state.host()?.delete_archived_session(&id).await
}

#[tauri::command]
pub async fn session_pin(
    state: State<'_, AppState>,
    id: String,
    pinned: bool,
) -> Result<Vec<String>, RpcError> {
    state.host()?.pin_session(&id, pinned).await
}

#[tauri::command]
pub async fn attachment_read(
    state: State<'_, AppState>,
    session_id: String,
    attachment_id: String,
) -> Result<AttachmentReadResult, RpcError> {
    state
        .host()?
        .read_attachment(&session_id, &attachment_id)
        .await
}

#[tauri::command]
pub async fn sessions_events(
    state: State<'_, AppState>,
    id: String,
    before_seq: Option<i64>,
    limit: Option<i64>,
) -> Result<ConversationEventsPage, RpcError> {
    state
        .host()?
        .read_conversation_events_page(&id, before_seq, limit)
        .await
}

#[tauri::command]
pub async fn sessions_replay(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<EventRecord>, RpcError> {
    state.host()?.replay_session(&id).await
}

#[tauri::command]
pub async fn sessions_changes(
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<Vec<FileChangeSummary>, RpcError> {
    state.host()?.read_session_changes(id.as_deref()).await
}

#[tauri::command]
pub async fn sessions_change_stats(
    state: State<'_, AppState>,
    id: String,
) -> Result<ChangeSummary, RpcError> {
    state.host()?.read_session_change_stats(&id).await
}

#[tauri::command]
pub async fn message_feedback(
    state: State<'_, AppState>,
    session_id: String,
    target_seq: i64,
    rating: String,
) -> Result<(), RpcError> {
    state
        .host()?
        .message_feedback(&session_id, target_seq, &rating)
        .await
}
