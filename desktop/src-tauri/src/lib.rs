//! Moros 桌面端 Tauri 2 宿主 glue；窗口、插件与核心服务接线在后续阶段接入。

#![forbid(unsafe_code)]

use std::env;
use std::path::PathBuf;
use std::sync::Arc;

use tauri::{App, Builder, Emitter, Manager, Runtime};

use crate::error::RpcError;
use crate::events::{PUSH_EVENT, PushMessage, PushSink};
use crate::host::app::{AppHost, AppHostOptions};
use crate::state::AppState;

pub mod commands;
pub mod error;
pub mod events;
pub mod host;
pub mod state;

/// 创建宿主共享状态，并把所有推送消息经 Tauri 事件 `moros:push` 发给渲染层。
pub fn install_state<R: Runtime>(app: &mut App<R>) {
    let handle = app.handle().clone();
    let push: PushSink = Arc::new(move |message: PushMessage| {
        if let Err(error) = handle.emit(PUSH_EVENT, message) {
            eprintln!("[moros] push failed: {error}");
        }
    });
    let state = match resolve_host_options(app) {
        Ok(options) => {
            match tauri::async_runtime::block_on(AppHost::open_with_push(options, push.clone())) {
                Ok(host) => AppState::with_host(push, host),
                Err(error) => {
                    eprintln!("[moros] host init failed: {error}");
                    AppState::with_host_error(push, error)
                }
            }
        }
        Err(error) => {
            eprintln!("[moros] host paths unavailable: {error}");
            AppState::with_host_error(push, error)
        }
    };
    app.manage(state);
}

/// 装配 Tauri Builder：注入宿主状态、注册桌面命令。
pub fn configure<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Resized(_)) {
                let state = crate::commands::window::WindowState {
                    maximized: window.is_maximized().unwrap_or(false),
                    full_screen: window.is_fullscreen().unwrap_or(false),
                };
                let _ = window.emit(PUSH_EVENT, PushMessage::WindowState { state });
            }
        })
        .setup(|app| {
            install_state(app);
            Ok(())
        });
    commands::register_commands(builder)
}

/// 桌面端进程入口。
pub fn run() {
    configure(tauri::Builder::default())
        .run(tauri::generate_context!())
        .expect("error while running Moros desktop");
}

fn resolve_host_options<R: Runtime>(app: &App<R>) -> Result<AppHostOptions, RpcError> {
    let resolver = app.path();
    let home_dir = env::var_os("MOROS_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(|| {
            resolver.home_dir().map_err(|error| {
                RpcError::coded("host-init", format!("无法确定用户主目录：{error}"))
            })
        })?;
    let user_data_dir = env::var_os("MOROS_DESKTOP_USER_DATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(|| {
            resolver.app_data_dir().map_err(|error| {
                RpcError::coded("host-init", format!("无法确定用户数据目录：{error}"))
            })
        })?;
    let documents_dir = resolver
        .document_dir()
        .unwrap_or_else(|_| home_dir.join("Documents"));
    Ok(AppHostOptions {
        user_data_dir,
        documents_dir,
        home_dir,
    })
}
