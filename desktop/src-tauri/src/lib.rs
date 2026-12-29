//! Moros 桌面端 Tauri 2 宿主 glue；窗口、插件与核心服务接线在后续阶段接入。

// 仅 webview_memory（WebView2 COM 调用）与 window_shadow（DWM 投影）允许最小范围 unsafe，其余代码禁止 unsafe。
#![deny(unsafe_code)]

use std::env;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moros_core::config::schema::UiNotify;
use tauri::{
    App, AppHandle, Builder, Emitter, LogicalPosition, LogicalSize, Manager, Position, Runtime,
    Size, Window, WindowEvent,
};
use tauri_plugin_notification::NotificationExt;

use crate::error::RpcError;
use crate::events::{PUSH_EVENT, PushMessage, PushSink};
use crate::host::app::{AppHost, AppHostOptions};
use crate::host::store::WindowBounds;
use crate::state::AppState;

pub mod commands;
pub mod error;
pub mod events;
pub mod host;
pub mod state;
mod webview_memory;
mod window_shadow;

const MAIN_WINDOW_LABEL: &str = "main";
const WINDOW_SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Default)]
struct WindowPersistence {
    last_normal_bounds: Mutex<Option<WindowBounds>>,
    save_generation: AtomicU64,
}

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
        .plugin(tauri_plugin_notification::init())
        .on_window_event(|window, event| match event {
            WindowEvent::Resized(_) => {
                let state = crate::commands::window::WindowState {
                    maximized: window.is_maximized().unwrap_or(false),
                    full_screen: window.is_fullscreen().unwrap_or(false),
                };
                let _ = window.emit(PUSH_EVENT, PushMessage::WindowState { state });
                record_normal_bounds(window);
                schedule_window_state_save(window);
                webview_memory::sync_window_memory_policy(window);
                window_shadow::sync_window_shadow(window);
            }
            WindowEvent::Moved(_) => {
                record_normal_bounds(window);
                schedule_window_state_save(window);
            }
            WindowEvent::Focused(true) => {
                webview_memory::sync_window_memory_policy(window);
            }
            WindowEvent::CloseRequested { .. } => {
                cancel_pending_window_save(window);
                save_window_state(window);
            }
            _ => {}
        })
        .setup(|app| {
            app.manage(WindowPersistence::default());
            install_state(app);
            setup_main_window(app);
            install_notifier(app);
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

fn setup_main_window<R: Runtime>(app: &App<R>) {
    let Some(webview_window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    let window = webview_window.as_ref().window();
    let (bounds, maximized) = match app.state::<AppState>().host() {
        Ok(host) => (host.window_bounds(), host.window_maximized()),
        Err(_) => (None, false),
    };
    *app.state::<WindowPersistence>()
        .last_normal_bounds
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = bounds.clone();
    if let Some(bounds) = bounds
        && bounds_visible(&window, &bounds)
    {
        let _ = window.set_size(Size::Logical(LogicalSize::new(
            bounds.width as f64,
            bounds.height as f64,
        )));
        let _ = window.set_position(Position::Logical(LogicalPosition::new(
            bounds.x as f64,
            bounds.y as f64,
        )));
    }
    if maximized {
        let _ = window.maximize();
    }
    let _ = webview_window.show();
    webview_memory::sync_window_memory_policy(&window);
    window_shadow::sync_window_shadow(&window);
}

/// 注入桌面运行完成通知：bell 响铃、auto 仅失焦通知、desktop 始终系统通知。
fn install_notifier<R: Runtime>(app: &App<R>) {
    let handle: AppHandle<R> = app.handle().clone();
    let state = app.state::<AppState>();
    let Ok(host) = state.host() else {
        return;
    };
    host.chat
        .set_notifier(Arc::new(move |mode, _failed, _title, body| {
            let focused = handle
                .get_webview_window(MAIN_WINDOW_LABEL)
                .and_then(|window| window.is_focused().ok())
                .unwrap_or(false);
            match mode {
                UiNotify::Off => {}
                UiNotify::Auto if focused => {}
                UiNotify::Bell => crate::host::chat::beep(),
                UiNotify::Auto | UiNotify::Desktop => {
                    if let Err(error) = handle
                        .notification()
                        .builder()
                        .title("Moros Harness")
                        .body(body)
                        .show()
                    {
                        eprintln!("[moros] notification failed: {error}");
                    }
                }
            }
        }));
}

fn logical_window_bounds<R: Runtime>(window: &Window<R>) -> Option<WindowBounds> {
    let scale = window.scale_factor().ok()?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let position = window.outer_position().ok()?.to_logical::<f64>(scale);
    // Tauri 的 `set_size` 设置内容区尺寸，保存 `inner_size` 才能避免每次启动把边框/阴影重复加回去。
    let size = window.inner_size().ok()?.to_logical::<f64>(scale);
    if !position.x.is_finite()
        || !position.y.is_finite()
        || !size.width.is_finite()
        || !size.height.is_finite()
    {
        return None;
    }
    let width = size.width.round();
    let height = size.height.round();
    let x = position.x.round();
    let y = position.y.round();
    if width <= 0.0
        || height <= 0.0
        || x < i32::MIN as f64
        || x > i32::MAX as f64
        || y < i32::MIN as f64
        || y > i32::MAX as f64
        || width > u32::MAX as f64
        || height > u32::MAX as f64
    {
        return None;
    }
    Some(WindowBounds {
        x: x as i32,
        y: y as i32,
        width: width as u32,
        height: height as u32,
    })
}

fn record_normal_bounds<R: Runtime>(window: &Window<R>) {
    if window.is_maximized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false) {
        return;
    }
    let app = window.app_handle();
    let Some(persistence) = app.try_state::<WindowPersistence>() else {
        return;
    };
    let Some(bounds) = logical_window_bounds(window) else {
        return;
    };
    *persistence
        .last_normal_bounds
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(bounds);
}

fn save_window_state<R: Runtime>(window: &Window<R>) {
    let app = window.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let Ok(host) = state.host() else {
        return;
    };
    let maximized = window.is_maximized().unwrap_or(false);
    let full_screen = window.is_fullscreen().unwrap_or(false);
    let normal_bounds = app
        .try_state::<WindowPersistence>()
        .and_then(|persistence| {
            persistence
                .last_normal_bounds
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        });
    let bounds = if maximized || full_screen {
        normal_bounds.or_else(|| logical_window_bounds(window))
    } else {
        logical_window_bounds(window).or(normal_bounds)
    };
    if let Err(error) = host.remember_window(bounds, maximized) {
        eprintln!("[moros] window state save failed: {error}");
    }
}

fn cancel_pending_window_save<R: Runtime>(window: &Window<R>) {
    if let Some(persistence) = window.app_handle().try_state::<WindowPersistence>() {
        persistence.save_generation.fetch_add(1, Ordering::SeqCst);
    }
}

fn schedule_window_state_save<R: Runtime>(window: &Window<R>) {
    let app = window.app_handle().clone();
    let Some(persistence) = app.try_state::<WindowPersistence>() else {
        return;
    };
    let generation = persistence.save_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let window = window.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(WINDOW_SAVE_DEBOUNCE).await;
        let current = app
            .try_state::<WindowPersistence>()
            .map(|persistence| persistence.save_generation.load(Ordering::SeqCst));
        if current != Some(generation) {
            return;
        }
        save_window_state(&window);
    });
}

/// 与旧 Electron `visibleBounds` 一致：窗口矩形必须与至少一个显示器工作区相交。
fn bounds_visible<R: Runtime>(window: &Window<R>, bounds: &WindowBounds) -> bool {
    let Ok(monitors) = window.available_monitors() else {
        return true;
    };
    if monitors.is_empty() {
        return true;
    }
    let x = bounds.x as f64;
    let y = bounds.y as f64;
    let width = bounds.width as f64;
    let height = bounds.height as f64;
    monitors.iter().any(|monitor| {
        let scale = monitor.scale_factor();
        if !scale.is_finite() || scale <= 0.0 {
            return true;
        }
        let position = monitor.position();
        let size = monitor.size();
        let area_x = position.x as f64 / scale;
        let area_y = position.y as f64 / scale;
        let area_width = size.width as f64 / scale;
        let area_height = size.height as f64 / scale;
        x < area_x + area_width
            && x + width > area_x
            && y < area_y + area_height
            && y + height > area_y
    })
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
