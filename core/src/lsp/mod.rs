//! LSP 子系统：协议层（`protocol`）、配置层（`config`）以及后续迁移的客户端与管理器。

pub mod client;
pub mod config;
pub mod manager;
pub mod protocol;
pub mod registry;

pub use client::{LspClient, LspClientError, LspClientOptions};
pub use config::{
    LspConfigFile, LspConfigOptions, LspServerConfig, LspTrustCallback, LspTrustVerifier,
    LspWarningCallback, default_lsp_servers, language_id_for_file, load_lsp_config,
    lsp_config_paths, merge_servers, parse_lsp_config_file, parse_lsp_server_config,
};
pub use manager::{LspDocumentContext, LspManager, LspManagerOptions};
pub use protocol::*;
pub use registry::LspManagerRegistry;
