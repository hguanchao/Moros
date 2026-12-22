//! Tauri 命令：窗口控制；只做参数转发，错误统一转 `RpcError`。

use serde::Serialize;
use tauri::{Runtime, Theme, Window};

use crate::error::RpcError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub maximized: bool,
    pub full_screen: bool,
}

#[tauri::command]
pub fn window_minimize<R: Runtime>(window: Window<R>) -> Result<(), RpcError> {
    window.minimize().map_err(rpc_error)
}

#[tauri::command]
pub fn window_toggle_maximize<R: Runtime>(window: Window<R>) -> Result<(), RpcError> {
    if window.is_maximized().map_err(rpc_error)? {
        window.unmaximize().map_err(rpc_error)
    } else {
        window.maximize().map_err(rpc_error)
    }
}

#[tauri::command]
pub fn window_close<R: Runtime>(window: Window<R>) -> Result<(), RpcError> {
    window.close().map_err(rpc_error)
}

#[tauri::command]
pub fn window_state<R: Runtime>(window: Window<R>) -> Result<WindowState, RpcError> {
    Ok(WindowState {
        maximized: window.is_maximized().map_err(rpc_error)?,
        full_screen: window.is_fullscreen().map_err(rpc_error)?,
    })
}

#[tauri::command]
pub fn window_set_theme<R: Runtime>(window: Window<R>, dark: bool) -> Result<(), RpcError> {
    let theme = if dark { Theme::Dark } else { Theme::Light };
    window.set_theme(Some(theme)).map_err(rpc_error)
}

fn rpc_error(error: tauri::Error) -> RpcError {
    RpcError::new(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_state_serializes_camel_case_fields() {
        let state = WindowState {
            maximized: true,
            full_screen: false,
        };
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            serde_json::json!({ "maximized": true, "fullScreen": false })
        );
    }
}
