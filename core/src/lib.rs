//! Moros core library.
//!
//! 模块随迁移逐领域加入，目录划分见 `docs/rust-refactor-plan.md` §4。

#![forbid(unsafe_code)]

/// 磁盘目录为 `loop/`；`loop` 是 Rust 关键字，模块名取 `agent_loop`。
#[path = "loop/mod.rs"]
pub mod agent_loop;
pub mod compaction;
pub mod config;
pub mod diff;
pub mod events;
pub mod harness;
pub mod instructions;
pub mod llm;
pub mod lsp;
pub mod mcp;
pub mod memory;
pub mod plans;
pub mod prompt;
pub mod services;
pub mod session;
pub mod skills;
pub mod specs;
pub mod support;
pub mod tools;
pub mod trust;
pub mod workspace;
