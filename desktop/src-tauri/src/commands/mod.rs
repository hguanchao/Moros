//! Tauri 命令模块与统一注册入口。

pub mod app;
pub mod files;
pub mod images;
pub mod layout;
pub mod mcp;
pub mod models;
pub mod sessions;
pub mod settings;
pub mod skills;
pub mod window;
pub mod workspace;

use tauri::Builder;

pub fn register_commands<R: tauri::Runtime>(builder: Builder<R>) -> Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        app::app_state,
        images::images_pick,
        files::files_pick,
        sessions::sessions_list,
        sessions::archived_sessions_list,
        sessions::archived_session_restore,
        sessions::archived_session_delete,
        sessions::session_pin,
        layout::sidebar_set_width,
        layout::panel_set_width,
        models::models_list,
        mcp::mcp_status,
        mcp::mcp_reconnect,
        mcp::mcp_health,
        mcp::mcp_server_upsert,
        mcp::mcp_server_detail,
        mcp::mcp_server_remove,
        mcp::mcp_reload,
        settings::settings_get,
        settings::config_summary,
        skills::skills_list,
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
