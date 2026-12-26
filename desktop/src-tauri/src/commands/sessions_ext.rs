//! Tauri 命令：会话生命周期、计划/规格、技能、信任与诊断。

use moros_core::skills::{SkillDocument, SkillSummary};
use serde_json::Value;
use tauri::{Runtime, State, Window};
use tauri_plugin_dialog::DialogExt;

use crate::error::RpcError;
use crate::host::app::{WorkspaceTarget, WorkspaceTrustView};
use crate::state::AppState;

#[tauri::command]
pub async fn sessions_create(state: State<'_, AppState>, input: Value) -> Result<Value, RpcError> {
    state.host()?.sessions_create(&input).await
}

#[tauri::command]
pub async fn sessions_activate(state: State<'_, AppState>, id: String) -> Result<Value, RpcError> {
    state.host()?.sessions_activate(&id).await
}

#[tauri::command]
pub async fn sessions_rename(
    state: State<'_, AppState>,
    id: String,
    title: String,
) -> Result<(), RpcError> {
    state.host()?.sessions_rename(&id, &title).await
}

#[tauri::command]
pub async fn sessions_archive(
    state: State<'_, AppState>,
    id: String,
    archived: bool,
) -> Result<(), RpcError> {
    state.host()?.sessions_archive(&id, archived).await
}

#[tauri::command]
pub async fn sessions_delete(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<Value, RpcError> {
    state.host()?.sessions_delete(&ids).await
}

#[tauri::command]
pub async fn sessions_rename_in_target(
    state: State<'_, AppState>,
    id: String,
    title: String,
    target: WorkspaceTarget,
) -> Result<(), RpcError> {
    state
        .host()?
        .sessions_rename_in_target(&id, &title, &target)
        .await
}

#[tauri::command]
pub async fn sessions_archive_in_target(
    state: State<'_, AppState>,
    id: String,
    archived: bool,
    target: WorkspaceTarget,
) -> Result<(), RpcError> {
    state
        .host()?
        .sessions_archive_in_target(&id, archived, &target)
        .await
}

#[tauri::command]
pub async fn sessions_delete_in_target(
    state: State<'_, AppState>,
    ids: Vec<String>,
    target: WorkspaceTarget,
) -> Result<Value, RpcError> {
    state.host()?.sessions_delete_in_target(&ids, &target).await
}

#[tauri::command]
pub async fn sessions_fork(
    state: State<'_, AppState>,
    id: String,
    upto_seq: Option<u64>,
) -> Result<Value, RpcError> {
    state.host()?.sessions_fork(&id, upto_seq).await
}

#[tauri::command]
pub async fn sessions_export<R: Runtime>(
    window: Window<R>,
    state: State<'_, AppState>,
    id: String,
    path: Option<String>,
) -> Result<Option<Value>, RpcError> {
    let host = state.host()?;
    let target = if let Some(path) = path {
        path
    } else {
        let default_path = host.session_export_default_path(&id).await?;
        let default = std::path::Path::new(&default_path);
        let file_name = default
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("moros-session.md")
            .to_owned();
        let directory = default
            .parent()
            .map(|directory| directory.to_path_buf())
            .unwrap_or_default();
        let title = host.folder_dialog_title("导出会话", "Export session").await;
        let Some(picked) = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title(title)
            .set_directory(directory)
            .set_file_name(&file_name)
            .add_filter("Markdown", &["md"])
            .add_filter("JSON", &["json"])
            .add_filter("HTML", &["html"])
            .blocking_save_file()
        else {
            return Ok(None);
        };
        picked
            .into_path()
            .map(|path| path.to_string_lossy().into_owned())
            .map_err(|error| RpcError::new(error.to_string()))?
    };
    host.sessions_export(&id, &target).await.map(Some)
}

#[tauri::command]
pub async fn sessions_open_workspace(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), RpcError> {
    state.host()?.sessions_open_workspace(&id).await
}

#[tauri::command]
pub async fn sessions_checkpoint(state: State<'_, AppState>) -> Result<Option<Value>, RpcError> {
    state.host()?.sessions_checkpoint().await
}

#[tauri::command]
pub async fn sessions_rollback(state: State<'_, AppState>) -> Result<(), RpcError> {
    state.host()?.sessions_rollback().await
}

#[tauri::command]
pub async fn sessions_rollback_task(state: State<'_, AppState>) -> Result<(), RpcError> {
    state.host()?.sessions_rollback_task().await
}

#[tauri::command]
pub async fn sessions_restore(state: State<'_, AppState>, id: String) -> Result<Value, RpcError> {
    state.host()?.sessions_restore(&id).await
}

#[tauri::command]
pub async fn sessions_compact(state: State<'_, AppState>) -> Result<Value, RpcError> {
    state.host()?.sessions_compact().await
}

#[tauri::command]
pub async fn sessions_review(
    state: State<'_, AppState>,
    prompt: String,
) -> Result<Value, RpcError> {
    state.host()?.sessions_review(&prompt).await
}

#[tauri::command]
pub async fn session_select_model(
    state: State<'_, AppState>,
    provider: String,
    model: String,
) -> Result<(), RpcError> {
    state.host()?.session_select_model(&provider, &model).await
}

#[tauri::command]
pub async fn session_select_effort(
    state: State<'_, AppState>,
    effort: String,
) -> Result<(), RpcError> {
    state.host()?.session_select_effort(&effort).await
}

#[tauri::command]
pub async fn session_select_approval(
    state: State<'_, AppState>,
    mode: String,
) -> Result<(), RpcError> {
    state.host()?.session_select_approval(&mode).await
}

#[tauri::command]
pub async fn session_set_plan(state: State<'_, AppState>, enabled: bool) -> Result<bool, RpcError> {
    state.host()?.session_set_plan(enabled).await
}

#[tauri::command]
pub async fn session_plan_approve(state: State<'_, AppState>) -> Result<Value, RpcError> {
    state.host()?.session_plan_approve().await
}

#[tauri::command]
pub async fn session_spec_start(
    state: State<'_, AppState>,
    goal: String,
) -> Result<Value, RpcError> {
    state.host()?.session_spec_start(&goal).await
}

#[tauri::command]
pub async fn session_spec_resume(
    state: State<'_, AppState>,
    name: String,
) -> Result<Value, RpcError> {
    state.host()?.session_spec_resume(&name).await
}

#[tauri::command]
pub async fn session_spec_leave(state: State<'_, AppState>) -> Result<(), RpcError> {
    state.host()?.session_spec_leave().await
}

#[tauri::command]
pub async fn session_spec_approve(state: State<'_, AppState>) -> Result<Value, RpcError> {
    state.host()?.session_spec_approve().await
}

#[tauri::command]
pub async fn skill_upsert(
    state: State<'_, AppState>,
    draft: Value,
    path: Option<String>,
) -> Result<SkillSummary, RpcError> {
    state.host()?.skill_upsert(&draft, path.as_deref()).await
}

#[tauri::command]
pub async fn skill_remove(state: State<'_, AppState>, path: String) -> Result<(), RpcError> {
    state.host()?.skill_remove(&path).await
}

#[tauri::command]
pub async fn skill_detail(
    state: State<'_, AppState>,
    path: String,
) -> Result<SkillDocument, RpcError> {
    state.host()?.skill_detail(&path).await
}

#[tauri::command]
pub async fn skill_import<R: Runtime>(
    window: Window<R>,
    state: State<'_, AppState>,
) -> Result<Option<SkillSummary>, RpcError> {
    let host = state.host()?;
    let title = host
        .folder_dialog_title(
            "选择技能目录（需含 SKILL.md）",
            "Choose skill directory (must contain SKILL.md)",
        )
        .await;
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|error| RpcError::new(error.to_string()))?;
    host.skill_import(&path).await.map(Some)
}

#[tauri::command]
pub async fn trust_accept(
    state: State<'_, AppState>,
    remember: bool,
) -> Result<WorkspaceTrustView, RpcError> {
    state.host()?.trust_accept(remember).await
}

#[tauri::command]
pub async fn trust_deny(state: State<'_, AppState>) -> Result<WorkspaceTrustView, RpcError> {
    state.host()?.trust_deny().await
}

#[tauri::command]
pub async fn doctor(state: State<'_, AppState>) -> Result<Value, RpcError> {
    state.host()?.doctor().await
}

#[tauri::command]
pub async fn audit_query(
    state: State<'_, AppState>,
    grep: Option<String>,
) -> Result<Value, RpcError> {
    state.host()?.audit_query(grep.as_deref()).await
}

#[tauri::command]
pub async fn diff_get(state: State<'_, AppState>, seq: u64) -> Result<Value, RpcError> {
    state.host()?.diff_get(seq).await
}

#[tauri::command]
pub async fn trace_get(
    state: State<'_, AppState>,
    session_id: Option<String>,
) -> Result<Value, RpcError> {
    state.host()?.trace_get(session_id.as_deref()).await
}

#[tauri::command]
pub async fn settings_test_model(
    state: State<'_, AppState>,
    input: Value,
) -> Result<Value, RpcError> {
    state.host()?.settings_test_model(&input).await
}
