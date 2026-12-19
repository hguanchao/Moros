//! 发布版本号。
//!
//! 单一来源是 Cargo workspace 的 `[workspace.package].version`：各 crate 用
//! `version.workspace = true` 继承，编译期由 Cargo 注入 `CARGO_PKG_VERSION`，
//! 不再手写一份常量（TS 版与根 `package.json` 需要人工同步）。

/// 发布版本号（如 `"0.1.0"`）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
