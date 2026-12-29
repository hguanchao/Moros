use super::*;

impl SessionService {
    /// 为项目准备 MCP 连接：装载配置并在后台启动全部启用的 server，不等待握手。
    /// MCP 配置只来自用户级 `config.toml`；配置损坏时告警并降级为无 MCP。
    pub async fn prepare_mcp(&self, project_root: impl AsRef<Path>, roots: Option<&[PathBuf]>) {
        if self.leases.is_disposed() {
            return;
        }
        if let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await {
            manager.start();
        }
    }

    /// 限时等待 MCP 启动收口；没有配置 server 时立即返回。
    pub async fn await_mcp_startup(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) {
        let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await else {
            return;
        };
        manager.start();
        manager.await_startup().await;
    }

    /// 当前项目的 MCP 连接状态；尚未准备时返回空数组。
    pub fn mcp_status(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) -> Vec<McpStatus> {
        let root = resolve_project_path(project_root.as_ref());
        let all_roots = unique_workspace_roots(Some(&root), roots);
        let key = mcp_manager_key(&root, &all_roots);
        lock_unpoisoned(&self.mcp_managers)
            .get(&key)
            .map(|manager| manager.status())
            .unwrap_or_default()
    }

    /// 手动重连指定 MCP server，返回可直接展示的结果说明；无配置或未知 server 返回错误。
    pub async fn reconnect_mcp(
        &self,
        project_root: impl AsRef<Path>,
        name: &str,
        roots: Option<&[PathBuf]>,
    ) -> Result<String, SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await else {
            return Err(SessionServiceError::Mcp(
                "No MCP servers are configured".to_string(),
            ));
        };
        manager.start();
        manager
            .reconnect(name)
            .await
            .map_err(|error| SessionServiceError::Mcp(error.to_string()))
    }

    /// 检查全部 MCP 连接，每个 server 一行结果；没有配置或已释放时返回空数组。
    pub async fn health_check_mcp(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) -> Vec<String> {
        let Some((_, manager)) = self.ensure_mcp_manager(project_root.as_ref(), roots).await else {
            return Vec::new();
        };
        manager.start();
        manager.health_check().await
    }

    /// 新增或更新一个 MCP server：校验草稿 → 串行写回用户级 config.toml →
    /// 清配置缓存 → 增量替换目标连接（无缓存管理器时按新配置创建并启动）。
    /// 校验或写盘失败时，现有配置与连接均不受影响。
    pub async fn upsert_mcp_server(
        &self,
        project_root: impl AsRef<Path>,
        name: &str,
        draft: &McpServerDraft,
        roots: Option<&[PathBuf]>,
    ) -> Result<McpServerConfig, SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let config = validate_mcp_server_draft(name, draft).map_err(SessionServiceError::Mcp)?;
        let patch = McpServersPatch {
            set: vec![(name.to_string(), draft.clone())],
            remove: Vec::new(),
        };
        self.with_settings_write(async || {
            update_global_mcp_servers(&patch, &self.home_dir).await?;
            Ok(())
        })
        .await?;
        self.invalidate_config_cache();

        let project_root = project_root.as_ref();
        let (_, _, key) = mcp_manager_scope(project_root, roots);
        let existing = lock_unpoisoned(&self.mcp_managers).get(&key).cloned();
        if let Some(manager) = existing {
            manager.replace_server(config.clone()).await;
        } else if let Some((_, manager)) = self.ensure_mcp_manager(project_root, roots).await {
            manager.start();
        }
        Ok(config)
    }

    /// 删除一个 MCP server：串行写回用户级 config.toml 并清配置缓存；
    /// 已有管理器时只移除目标连接，删除最后一个 server 时一并摘除并关闭管理器。
    pub async fn remove_mcp_server(
        &self,
        project_root: impl AsRef<Path>,
        name: &str,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let patch = McpServersPatch {
            set: Vec::new(),
            remove: vec![name.to_string()],
        };
        self.with_settings_write(async || {
            update_global_mcp_servers(&patch, &self.home_dir).await?;
            Ok(())
        })
        .await?;
        self.invalidate_config_cache();

        let project_root = project_root.as_ref();
        let (_, _, key) = mcp_manager_scope(project_root, roots);
        let existing = lock_unpoisoned(&self.mcp_managers).get(&key).cloned();
        let Some(manager) = existing else {
            if let Some((_, manager)) = self.ensure_mcp_manager(project_root, roots).await {
                manager.start();
            }
            return Ok(());
        };
        manager.remove_server(name).await;
        if manager.status().is_empty() {
            let removed = {
                let _guard = self.mcp_prepare.lock().await;
                let mut managers = lock_unpoisoned(&self.mcp_managers);
                if managers
                    .get(&key)
                    .is_some_and(|current| Arc::ptr_eq(current, &manager))
                {
                    managers.remove(&key)
                } else {
                    None
                }
            };
            if let Some(removed) = removed {
                removed.close().await;
            }
        }
        Ok(())
    }

    /// 重新加载 MCP 配置并重建运行时连接（外部手改 config.toml 后调用）。
    pub async fn reload_mcp(
        &self,
        project_root: impl AsRef<Path>,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        if self.leases.is_disposed() {
            return Err(SessionServiceError::Disposed);
        }
        let project_root = project_root.as_ref();
        self.invalidate_mcp(project_root, roots).await;
        if let Some((_, manager)) = self.ensure_mcp_manager(project_root, roots).await {
            manager.start();
        }
        Ok(())
    }

    /// 清空配置缓存，并关闭、移除指定项目根的 MCP 管理器。
    pub(super) async fn invalidate_mcp(&self, project_root: &Path, roots: Option<&[PathBuf]>) {
        let (_, _, key) = mcp_manager_scope(project_root, roots);
        let manager = {
            let _guard = self.mcp_prepare.lock().await;
            self.invalidate_config_cache();
            lock_unpoisoned(&self.mcp_managers).remove(&key)
        };
        if let Some(manager) = manager {
            manager.close().await;
        }
    }

    pub(super) async fn ensure_mcp_manager(
        &self,
        project_root: &Path,
        roots: Option<&[PathBuf]>,
    ) -> Option<(String, Arc<McpManager>)> {
        if self.leases.is_disposed() {
            return None;
        }
        let (root, all_roots, key) = mcp_manager_scope(project_root, roots);
        if let Some(existing) = lock_unpoisoned(&self.mcp_managers).get(&key) {
            return Some((key, Arc::clone(existing)));
        }
        let _guard = self.mcp_prepare.lock().await;
        if self.leases.is_disposed() {
            return None;
        }
        if let Some(existing) = lock_unpoisoned(&self.mcp_managers).get(&key) {
            return Some((key, Arc::clone(existing)));
        }
        let loaded = match self.load_config_for_project(Some(&root)).await {
            Ok(loaded) => loaded,
            Err(error) => {
                if let Some(on_warning) = &self.on_warning {
                    on_warning(&format!("Cannot load MCP configuration: {error}"));
                }
                return None;
            }
        };
        if loaded.config.mcp_servers.is_empty() {
            return None;
        }
        let manager = Arc::new(McpManager::new(McpManagerOptions {
            project_root: root,
            roots: Some(all_roots),
            servers: loaded.config.mcp_servers.clone(),
            version: VERSION.to_owned(),
            env: self.env.clone(),
            transport_factory: None,
            reconnect_delays_ms: None,
            startup_settle_ms: None,
        }));
        lock_unpoisoned(&self.mcp_managers).insert(key.clone(), Arc::clone(&manager));
        Some((key, manager))
    }
}
