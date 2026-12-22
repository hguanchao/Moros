//! 桌面宿主统一 RPC 错误信封（对应 TS `RpcError`）。

use std::fmt;

use moros_core::workspace::WorkspaceError;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RpcError {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl RpcError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
        }
    }

    pub fn coded(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: Some(code.into()),
        }
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::coded("invalid-request", message)
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for RpcError {}

impl From<WorkspaceError> for RpcError {
    fn from(error: WorkspaceError) -> Self {
        Self::new(error.message)
    }
}
