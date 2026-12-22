//! Tauri 宿主共享状态；后续会话、项目、窗口状态继续作为字段加入。

use crate::error::RpcError;
use crate::events::PushSink;
use crate::host::app::AppHost;
use crate::host::workspace::WorkspaceHost;

pub struct AppState {
    workspace: WorkspaceHost,
    host: Result<AppHost, RpcError>,
}

impl AppState {
    /// 测试或仅需工作区能力的场景：应用宿主状态尚未注入。
    pub fn new(push: PushSink) -> Self {
        Self {
            workspace: WorkspaceHost::new(push),
            host: Err(RpcError::coded("host-not-ready", "桌面宿主状态尚未初始化")),
        }
    }

    pub fn with_host(push: PushSink, host: AppHost) -> Self {
        Self {
            workspace: WorkspaceHost::new(push),
            host: Ok(host),
        }
    }

    pub fn with_host_error(push: PushSink, error: RpcError) -> Self {
        Self {
            workspace: WorkspaceHost::new(push),
            host: Err(error),
        }
    }

    pub fn workspace(&self) -> &WorkspaceHost {
        &self.workspace
    }

    pub fn host(&self) -> Result<&AppHost, RpcError> {
        self.host.as_ref().map_err(Clone::clone)
    }
}
