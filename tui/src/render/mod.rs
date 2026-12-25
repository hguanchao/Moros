//! 原版 TS 纯渲染层的 Rust 逐行移植。

pub mod approval;
pub mod command_summary;
pub mod copy;
pub mod describe;
pub mod detail;
pub mod footer;
pub mod format;
pub mod markdown;
pub mod markers;
pub mod pages;
pub mod panels;
pub mod question;
pub mod scroll_button;
pub mod streaming_markdown;
pub mod todo;
pub mod transcript;
pub mod turn_status;

#[cfg(test)]
mod oracle_md_tests;
#[cfg(test)]
mod oracle_tests;
