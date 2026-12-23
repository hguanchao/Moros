//! Tauri 命令：会话运行、排队消息、审批与结构化提问。

use serde_json::Value;
use tauri::State;

use crate::error::RpcError;
use crate::state::AppState;

#[tauri::command]
pub async fn chat_send(state: State<'_, AppState>, input: Value) -> Result<Value, RpcError> {
    state.host()?.chat_send(&input).await
}

#[tauri::command]
pub async fn chat_replace_user_message(
    state: State<'_, AppState>,
    input: Value,
) -> Result<(), RpcError> {
    state.host()?.chat_replace_user_message(&input).await
}

#[tauri::command]
pub async fn chat_abort(state: State<'_, AppState>) -> Result<(), RpcError> {
    state.host()?.chat_abort().await
}

#[tauri::command]
pub async fn chat_retry(state: State<'_, AppState>) -> Result<(), RpcError> {
    state.host()?.chat_retry().await
}

#[tauri::command]
pub async fn chat_live(
    state: State<'_, AppState>,
    session_id: Option<String>,
) -> Result<Value, RpcError> {
    state.host()?.chat_live(session_id.as_deref()).await
}

#[tauri::command]
pub async fn chat_clear_queue(state: State<'_, AppState>) -> Result<(), RpcError> {
    state.host()?.chat_clear_queue().await
}

#[tauri::command]
pub async fn chat_queue_item_get(
    state: State<'_, AppState>,
    session_id: String,
    id: String,
) -> Result<Value, RpcError> {
    state.host()?.chat_queue_item_get(&session_id, &id).await
}

#[tauri::command]
pub async fn chat_queue_item_edit(
    state: State<'_, AppState>,
    input: Value,
) -> Result<(), RpcError> {
    state.host()?.chat_queue_item_edit(&input).await
}

#[tauri::command]
pub async fn chat_queue_item_delete(
    state: State<'_, AppState>,
    session_id: String,
    id: String,
) -> Result<(), RpcError> {
    state.host()?.chat_queue_item_delete(&session_id, &id).await
}

#[tauri::command]
pub async fn chat_queue_reorder(
    state: State<'_, AppState>,
    session_id: String,
    ids: Vec<String>,
) -> Result<(), RpcError> {
    state.host()?.chat_queue_reorder(&session_id, &ids).await
}

#[tauri::command]
pub async fn chat_queue_send_now(
    state: State<'_, AppState>,
    session_id: String,
    id: String,
) -> Result<Value, RpcError> {
    state.host()?.chat_queue_send_now(&session_id, &id).await
}

#[tauri::command]
pub async fn approval_respond(
    state: State<'_, AppState>,
    id: String,
    decision: String,
) -> Result<(), RpcError> {
    state.host()?.approval_respond(&id, &decision)
}

#[tauri::command]
pub async fn user_question_respond(
    state: State<'_, AppState>,
    id: String,
    answers: Vec<Value>,
) -> Result<(), RpcError> {
    state.host()?.user_question_respond(&id, answers)
}

#[tauri::command]
pub async fn user_question_decline(state: State<'_, AppState>, id: String) -> Result<(), RpcError> {
    state.host()?.user_question_decline(&id);
    Ok(())
}
