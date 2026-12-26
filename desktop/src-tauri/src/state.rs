//! Tauri 宿主共享状态；AppHost 与文件浏览/监听共用同一个 WorkspaceHost。

use std::sync::Arc;

use crate::error::RpcError;
use crate::events::PushSink;
use crate::host::app::AppHost;
use crate::host::workspace::WorkspaceHost;

pub struct AppState {
    workspace: Arc<WorkspaceHost>,
    host: Result<AppHost, RpcError>,
}

impl AppState {
    /// 测试或仅需工作区能力的场景：应用宿主状态尚未注入。
    pub fn new(push: PushSink) -> Self {
        Self {
            workspace: Arc::new(WorkspaceHost::new(push)),
            host: Err(RpcError::coded("host-not-ready", "桌面宿主状态尚未初始化")),
        }
    }

    pub fn with_host(_push: PushSink, host: AppHost) -> Self {
        let workspace = host.workspace_host_arc();
        Self {
            workspace,
            host: Ok(host),
        }
    }

    pub fn with_host_error(push: PushSink, error: RpcError) -> Self {
        Self {
            workspace: Arc::new(WorkspaceHost::new(push)),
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
