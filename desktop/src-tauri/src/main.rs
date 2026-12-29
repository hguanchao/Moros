//! Moros 桌面端 Rust 宿主入口。

#![forbid(unsafe_code)]
// Release 版使用 Windows GUI 子系统，避免启动时弹出控制台黑窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    moros_desktop_lib::run();
}
