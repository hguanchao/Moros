//! Moros core library.
//!
//! 模块随迁移逐领域加入，目录划分见 `docs/rust-refactor-plan.md` §4。

#![forbid(unsafe_code)]

pub mod config;
pub mod diff;
pub mod events;
pub mod llm;
pub mod mcp;
pub mod session;
pub mod support;
pub mod tools;
