//! 桌面宿主领域状态与适配层；命令只做薄包装，可独立于 Tauri 运行时测试。

pub mod app;
pub mod chat;
pub mod files;
pub mod images;
pub mod mcp;
pub mod project;
pub mod sessions;
pub mod sessions_ext;
pub mod store;
pub mod workspace;
