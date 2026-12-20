//! Core 级 LSP 管理器缓存：按项目与 LSP 配置键复用 `LspManager`，统一关闭全部管理器。
//!
//! 对应原 `packages/core/src/core.ts` 的 `#lspManagers` 与 `#getLspManager(projectRoot, config)`。
//! Core 主体尚未迁移，先将其独立为可测试组件；后续 Core 注入信任判定回调并持有本注册表。

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::task::JoinSet;

use crate::config::LspConfig;
use crate::lsp::config::{LspTrustCallback, LspWarningCallback};
use crate::lsp::manager::{LspManager, LspManagerOptions};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ManagerKey {
    project_root: PathBuf,
    request_timeout_ms: u64,
    max_results: u64,
}

struct RegistryState {
    closed: bool,
    managers: HashMap<ManagerKey, Arc<LspManager>>,
}

/// 按项目根与 LSP 配置缓存管理器；关闭后拒绝再创建新管理器。
pub struct LspManagerRegistry {
    home_dir: PathBuf,
    env: Option<HashMap<String, String>>,
    is_trusted: Option<LspTrustCallback>,
    on_warning: Option<LspWarningCallback>,
    state: Mutex<RegistryState>,
}

impl LspManagerRegistry {
    pub fn new(home_dir: impl Into<PathBuf>) -> Self {
        Self {
            home_dir: home_dir.into(),
            env: None,
            is_trusted: None,
            on_warning: None,
            state: Mutex::new(RegistryState {
                closed: false,
                managers: HashMap::new(),
            }),
        }
    }

    pub fn with_env(mut self, env: HashMap<String, String>) -> Self {
        self.env = Some(env);
        self
    }

    pub fn with_is_trusted<F, Fut>(mut self, is_trusted: F) -> Self
    where
        F: Fn(&Path) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<bool, String>> + Send + 'static,
    {
        self.is_trusted = Some(Arc::new(is_trusted));
        self
    }

    pub fn with_on_warning<F>(mut self, on_warning: F) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        self.on_warning = Some(Arc::new(on_warning));
        self
    }

    /// 返回项目对应的 LSP 管理器；配置禁用或注册表已关闭时返回 `None`。
    pub fn get_manager(&self, project_root: &Path, config: &LspConfig) -> Option<Arc<LspManager>> {
        if !config.enabled {
            return None;
        }
        let key = ManagerKey {
            project_root: project_root.to_path_buf(),
            request_timeout_ms: config.request_timeout_ms,
            max_results: config.max_results,
        };
        let mut state = self.lock_state();
        if state.closed {
            return None;
        }
        if let Some(manager) = state.managers.get(&key) {
            return Some(Arc::clone(manager));
        }
        let max_results = usize::try_from(key.max_results).unwrap_or(usize::MAX);
        let mut options = LspManagerOptions::new(
            &self.home_dir,
            project_root,
            key.request_timeout_ms,
            max_results,
        );
        options.env = self.env.clone();
        options.is_trusted = self.is_trusted.clone();
        options.on_warning = self.on_warning.clone();
        let manager = Arc::new(LspManager::new(options));
        state.managers.insert(key, Arc::clone(&manager));
        Some(manager)
    }

    /// 标记关闭并并发关闭全部缓存的管理器；幂等。
    pub async fn close_all(&self) {
        let managers: Vec<Arc<LspManager>> = {
            let mut state = self.lock_state();
            state.closed = true;
            state.managers.drain().map(|(_, manager)| manager).collect()
        };
        let mut tasks = JoinSet::new();
        for manager in managers {
            tasks.spawn(async move {
                manager.close().await;
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    fn lock_state(&self) -> MutexGuard<'_, RegistryState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
