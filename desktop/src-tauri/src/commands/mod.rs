//! Tauri 命令模块与统一注册入口。

pub mod app;
pub mod sessions;
pub mod settings;
pub mod window;
pub mod workspace;

use tauri::Builder;

pub fn register_commands<R: tauri::Runtime>(builder: Builder<R>) -> Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        app::app_state,
        sessions::sessions_list,
        sessions::archived_sessions_list,
        sessions::archived_session_restore,
        settings::settings_get,
        workspace::workspace_list,
        workspace::workspace_read,
        workspace::workspace_read_binary,
        window::window_minimize,
        window::window_toggle_maximize,
        window::window_close,
        window::window_state,
        window::window_set_theme,
    ])
}
