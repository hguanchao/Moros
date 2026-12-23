//! Tauri 命令：项目对话框、工作区登记、系统集成与 Git 只读查询。

use serde_json::Value;
use tauri::{Runtime, State, Window};
use tauri_plugin_dialog::DialogExt;

use crate::error::RpcError;
use crate::host::app::ProjectSnapshot;
use crate::host::store::RecentProject;
use crate::state::AppState;

fn picked_path(picked: tauri_plugin_dialog::FilePath) -> Result<String, RpcError> {
    picked
        .into_path()
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|error| RpcError::new(error.to_string()))
}

#[tauri::command]
pub async fn open_project_dialog<R: Runtime>(
    window: Window<R>,
    state: State<'_, AppState>,
) -> Result<Option<ProjectSnapshot>, RpcError> {
    let host = state.host()?;
    let title = host.folder_dialog_title("打开项目", "Open project").await;
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let path = picked_path(picked)?;
    host.open_project(&path, None).await.map(Some)
}

#[tauri::command]
pub async fn open_project(
    state: State<'_, AppState>,
    path: String,
    roots: Option<Vec<String>>,
) -> Result<ProjectSnapshot, RpcError> {
    state.host()?.open_project(&path, roots).await
}

#[tauri::command]
pub async fn select_project_dialog<R: Runtime>(
    window: Window<R>,
    state: State<'_, AppState>,
) -> Result<Option<Value>, RpcError> {
    let host = state.host()?;
    let title = host.folder_dialog_title("选择项目", "Choose project").await;
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let path = picked_path(picked)?;
    let root = host.assert_project_directory(&path).await?;
    host.register_project(&root, None, None).await.map(Some)
}

#[tauri::command]
pub async fn create_project_dialog<R: Runtime>(
    window: Window<R>,
    state: State<'_, AppState>,
    name: String,
) -> Result<Option<Value>, RpcError> {
    crate::host::project::validate_project_name(&name)?;
    let host = state.host()?;
    let title = host
        .folder_dialog_title(
            "选择新项目的父目录",
            "Choose parent folder for the new project",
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
    let parent = picked_path(picked)?;
    host.create_project_directory(&parent, &name)
        .await
        .map(Some)
}

#[tauri::command]
pub async fn pick_directory<R: Runtime>(
    window: Window<R>,
    state: State<'_, AppState>,
) -> Result<Option<Vec<String>>, RpcError> {
    let host = state.host()?;
    let title = host
        .folder_dialog_title("选择本地文件夹", "Choose folders")
        .await;
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .blocking_pick_folders()
    else {
        return Ok(None);
    };
    if picked.is_empty() {
        return Ok(None);
    }
    let mut paths = Vec::with_capacity(picked.len());
    for item in picked {
        paths.push(picked_path(item)?);
    }
    host.validate_picked_directories(&paths).await.map(Some)
}

#[tauri::command]
pub async fn register_project(
    state: State<'_, AppState>,
    root: String,
    name: Option<String>,
    roots: Option<Vec<String>>,
) -> Result<Value, RpcError> {
    state
        .host()?
        .register_project(&root, name.as_deref(), roots)
        .await
}

#[tauri::command]
pub async fn open_project_folder(state: State<'_, AppState>, root: String) -> Result<(), RpcError> {
    state.host()?.open_project_folder(&root).await
}

#[tauri::command]
pub async fn open_terminal(state: State<'_, AppState>, root: String) -> Result<(), RpcError> {
    state.host()?.open_terminal(&root).await
}

#[tauri::command]
pub async fn copy_project_path(state: State<'_, AppState>, root: String) -> Result<(), RpcError> {
    state.host()?.copy_project_path(&root).await
}

#[tauri::command]
pub async fn copy_text(state: State<'_, AppState>, text: String) -> Result<(), RpcError> {
    state.host()?.copy_text(&text).await
}

#[tauri::command]
pub async fn forget_project(
    state: State<'_, AppState>,
    root: String,
) -> Result<Vec<RecentProject>, RpcError> {
    state.host()?.forget_project(&root).await
}

#[tauri::command]
pub async fn prepare_workspace(
    state: State<'_, AppState>,
    target: crate::host::app::WorkspaceTarget,
) -> Result<ProjectSnapshot, RpcError> {
    state.host()?.prepare_workspace(target).await
}

#[tauri::command]
pub async fn git_branches(state: State<'_, AppState>, root: String) -> Result<Value, RpcError> {
    state.host()?.git_branches(&root).await
}

#[tauri::command]
pub async fn git_workspace_status(
    state: State<'_, AppState>,
    root: String,
) -> Result<Value, RpcError> {
    state.host()?.git_workspace_status(&root).await
}

#[tauri::command]
pub async fn git_workspace_diff(
    state: State<'_, AppState>,
    root: String,
    group: String,
    path: String,
) -> Result<Value, RpcError> {
    state.host()?.git_workspace_diff(&root, &group, &path).await
}

#[tauri::command]
pub async fn git_checkout(
    state: State<'_, AppState>,
    root: String,
    branch: String,
) -> Result<Value, RpcError> {
    state.host()?.git_checkout(&root, &branch).await
}

#[tauri::command]
pub async fn reveal_workspace_file(
    state: State<'_, AppState>,
    path: String,
) -> Result<(), RpcError> {
    state.host()?.reveal_workspace_file(&path).await
}

#[tauri::command]
pub async fn open_external(state: State<'_, AppState>, url: String) -> Result<(), RpcError> {
    state.host()?.open_external(&url).await
}
