use super::*;

impl SessionService {
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self::with_manager(SessionManager::new(data_dir))
    }

    pub fn with_manager(sessions: SessionManager) -> Self {
        Self::with_options(sessions, SessionServiceOptions::default())
    }

    pub fn with_options(sessions: SessionManager, options: SessionServiceOptions) -> Self {
        let background_tasks = options.background_tasks.clone();
        let subagent_tasks = options.subagent_tasks.clone();
        let request_approval = options.request_approval.clone();
        let request_user_input = options.request_user_input.clone();
        let env = options.env.clone();
        let on_warning = options.on_warning.clone();
        let home_dir = resolve_home_dir(options.home_dir.as_deref(), sessions.root());
        let snapshots = FileSnapshotStore::with_options(
            sessions.root().join("snapshots"),
            SnapshotStoreOptions {
                now: None,
                on_recovery_warning: options.on_warning.clone(),
            },
        );
        let hook_on_warning = options.on_warning.clone().map(|callback| {
            Arc::new(move |message: String| callback(&message)) as HookWarningCallback
        });
        let trust_home = home_dir.clone();
        let session_trust: Arc<StdMutex<HashSet<PathBuf>>> =
            Arc::new(StdMutex::new(HashSet::new()));
        let trust_session = Arc::clone(&session_trust);
        let is_trusted: HookTrustChecker = Arc::new(move |project_root| {
            let home_dir = trust_home.clone();
            let trust_session = Arc::clone(&trust_session);
            Box::pin(async move {
                let project = resolve_project_path(&project_root);
                if lock_unpoisoned(&trust_session).contains(&normalize_project_root(&project)) {
                    return Ok(true);
                }
                if !requires_workspace_trust(&project).await {
                    return Ok(true);
                }
                let global = load_config(&ConfigLoaderOptions {
                    home_dir,
                    project_root: None,
                })
                .await
                .map_err(|error| error.to_string())?;
                let session_trusted = lock_unpoisoned(&trust_session).clone();
                Ok(
                    resolve_workspace_trust(&global.config, &project, Some(&session_trusted)).await
                        == Some(true),
                )
            }) as Pin<Box<dyn Future<Output = Result<bool, String>> + Send>>
        });
        let hooks = Arc::new(HookManager::new(HookManagerOptions {
            home_dir: home_dir.clone(),
            on_warning: hook_on_warning,
            env: options.env.clone(),
            is_trusted: Some(is_trusted),
        }));
        let mut lsp_managers = LspManagerRegistry::new(home_dir.clone());
        if let Some(env) = &env {
            lsp_managers = lsp_managers.with_env(env.clone());
        }
        if let Some(on_warning) = &on_warning {
            let on_warning = Arc::clone(on_warning);
            lsp_managers =
                lsp_managers.with_on_warning(move |message: String| on_warning(&message));
        }
        let mut service = Self {
            sessions,
            snapshots,
            hooks,
            request_approval,
            request_user_input,
            session_loops: Arc::new(StdMutex::new(HashMap::new())),
            session_pipelines: Arc::new(StdMutex::new(HashMap::new())),
            lsp_managers: Arc::new(lsp_managers),
            leases: Arc::new(LeaseCoordinator::new(options)),
            management: Arc::new(ManagementCoordinator::new()),
            activity: Arc::new(SessionActivity::new()),
            overlays: Arc::new(StdMutex::new(OverlayState::default())),
            approved_scopes: Arc::new(StdMutex::new(HashMap::new())),
            background_tasks,
            subagent_tasks,
            title_tasks: Arc::new(StdMutex::new(HashMap::new())),
            memory_active: Arc::new(StdMutex::new(HashSet::new())),
            memory_tasks: Arc::new(StdMutex::new(Vec::new())),
            home_dir,
            env,
            loaded_configs: Arc::new(StdMutex::new(HashMap::new())),
            session_trust,
            settings_writes: Arc::new(AsyncMutex::new(())),
            user_instructions_write: Arc::new(AsyncMutex::new(())),
            on_warning,
            mcp_managers: Arc::new(StdMutex::new(HashMap::new())),
            mcp_prepare: Arc::new(AsyncMutex::new(())),
        };
        if service.background_tasks.is_none() {
            service.background_tasks = Some(Arc::new(build_default_background_manager(
                service.callback_handle(),
                service.on_warning.clone(),
            )));
        }
        if service.subagent_tasks.is_none() {
            service.subagent_tasks = Some(Arc::new(build_default_subagent_manager(
                service.callback_handle(),
                service.on_warning.clone(),
            )));
        }
        service
    }

    /// 构造管理器回调使用的服务句柄：共享全部运行状态，但清空 `background_tasks`
    /// 与 `subagent_tasks` 字段，避免管理器回调与服务字段之间形成 `Arc` 循环引用。
    pub(super) fn callback_handle(&self) -> Self {
        Self {
            sessions: self.sessions.clone(),
            snapshots: self.snapshots.clone(),
            hooks: Arc::clone(&self.hooks),
            request_approval: self.request_approval.clone(),
            request_user_input: self.request_user_input.clone(),
            session_loops: Arc::clone(&self.session_loops),
            session_pipelines: Arc::clone(&self.session_pipelines),
            lsp_managers: Arc::clone(&self.lsp_managers),
            leases: Arc::clone(&self.leases),
            management: Arc::clone(&self.management),
            activity: Arc::clone(&self.activity),
            overlays: Arc::clone(&self.overlays),
            approved_scopes: Arc::clone(&self.approved_scopes),
            background_tasks: None,
            subagent_tasks: None,
            title_tasks: Arc::clone(&self.title_tasks),
            memory_active: Arc::clone(&self.memory_active),
            memory_tasks: Arc::clone(&self.memory_tasks),
            home_dir: self.home_dir.clone(),
            env: self.env.clone(),
            loaded_configs: Arc::clone(&self.loaded_configs),
            session_trust: Arc::clone(&self.session_trust),
            settings_writes: Arc::clone(&self.settings_writes),
            user_instructions_write: Arc::clone(&self.user_instructions_write),
            on_warning: self.on_warning.clone(),
            mcp_managers: Arc::clone(&self.mcp_managers),
            mcp_prepare: Arc::clone(&self.mcp_prepare),
        }
    }

    pub fn manager(&self) -> &SessionManager {
        &self.sessions
    }

    /// 创建一个项目会话；项目根由 `SessionManager` 规范化。
    pub async fn create_session(
        &self,
        project_root: impl AsRef<Path>,
        options: CreateSessionOptions,
    ) -> Result<Session, SessionServiceError> {
        Ok(self.sessions.create(project_root, options).await?)
    }

    /// 接受完整会话 ID 或唯一前缀，加载并校验完整事件流；打开后从最近
    /// `llm.request` 折叠恢复会话级模型与推理强度覆盖（旧格式无 provider 即停）。
    pub async fn open_session(&self, session_spec: &str) -> Result<Session, SessionServiceError> {
        let id = self.sessions.resolve_id(session_spec).await?;
        let session = self.sessions.open(&id).await?;
        self.restore_session_runtime(&session).await?;
        Ok(session)
    }

    /// 手动压缩当前会话有效历史：与普通运行互斥，强制触发一次摘要压缩并返回统计。
    pub async fn compact_session(
        &self,
        session: &mut Session,
        signal: Option<CancellationToken>,
    ) -> Result<CompactSessionResult, SessionServiceError> {
        self.with_session_run(session, async |current| {
            let runtime = self.resolve_runtime(current, signal.as_ref()).await?;
            let directory = current.directory().to_path_buf();
            let load_image: LoadImageFn = Arc::new(move |image: &UserInputImage| {
                let directory = directory.clone();
                let attachment_id = image.attachment_id.clone();
                Box::pin(async move {
                    let bytes = AttachmentStore::new()
                        .get(&directory, &attachment_id)
                        .await
                        .map_err(|error| error.to_string())?;
                    Ok(encode_base64(&bytes))
                }) as LoadImageFuture
            });
            let events = self.read_conversation_events(current).await?;
            let replayed = replay_messages(&events, Some(&load_image))
                .await
                .map_err(SessionServiceError::Runtime)?;
            let result = runtime
                .compactor
                .compact(
                    &replayed.messages,
                    runtime.active.context_window,
                    signal.clone(),
                    &replayed.seqs,
                    true,
                )
                .await
                .map_err(SessionServiceError::Runtime)?;
            Ok(CompactSessionResult {
                compacted: result.compacted,
                covered: result.covered.unwrap_or(0),
                tokens_before: result.tokens_before.unwrap_or(0),
                tokens_after: result.tokens_after.unwrap_or(0),
                from_seq: result.from_seq.unwrap_or(0),
                to_seq: result.to_seq.unwrap_or(0),
                summary_chars: result.summary_chars.unwrap_or(0),
                degraded: result.degraded,
            })
        })
        .await
    }

    /// 将运行中输入投递到会话的活动循环；会话没有可接收的循环时返回 `false`。
    ///
    /// 只做注册表路由，准入判定（是否正在接收、是否已取消、是否达到最大回合数）
    /// 与输入缓存由 [`AgentLoop::enqueue_input`] 统一负责。
    pub fn enqueue_session_input(&self, session_id: &str, input: AgentLoopInput) -> bool {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned();
        agent_loop.is_some_and(|agent_loop| agent_loop.enqueue_input(input))
    }

    /// 请求活动会话的循环在当前模型或工具步骤结束后暂停。
    ///
    /// 会话没有活动循环或当前策略关闭断点时返回 [`SessionServiceError::SessionControl`]；
    /// 暂停在下一个检查点生效并写入 `breakpoint.paused`。
    pub fn pause_session(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::SessionControl(format!(
                    "Session {session_id} has no active loop"
                ))
            })?;
        if !agent_loop.pause() {
            return Err(SessionServiceError::SessionControl(
                "Breakpoints are disabled by the active policy".to_owned(),
            ));
        }
        Ok(())
    }

    /// 恢复活动会话被暂停的循环，使其从检查点继续执行。
    ///
    /// 会话没有活动循环或当前策略关闭断点时返回 [`SessionServiceError::SessionControl`]；
    /// 循环被唤醒后在检查点写入 `breakpoint.resumed` 并继续下一模型请求。
    pub fn resume_session(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::SessionControl(format!(
                    "Session {session_id} has no active loop"
                ))
            })?;
        if !agent_loop.resume() {
            return Err(SessionServiceError::SessionControl(
                "Breakpoints are disabled by the active policy".to_owned(),
            ));
        }
        Ok(())
    }

    /// 中止活动会话当前执行；`None` 归一为外部中止。
    ///
    /// 会话没有活动循环时返回 [`SessionServiceError::SessionControl`]；中止不受断点策略限制，
    /// 模型请求、工具执行与暂停等待都由循环统一取消并写入 `run.aborted`。
    pub fn abort_session(
        &self,
        session_id: &str,
        reason: Option<AbortReason>,
    ) -> Result<(), SessionServiceError> {
        let agent_loop = lock_unpoisoned(&self.session_loops)
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::SessionControl(format!(
                    "Session {session_id} has no active loop"
                ))
            })?;
        agent_loop.abort(reason);
        Ok(())
    }

    /// 只解析完整 ID 或唯一前缀，不读取事件流。
    pub async fn resolve_session_id(
        &self,
        session_spec: &str,
    ) -> Result<String, SessionServiceError> {
        Ok(self.sessions.resolve_id_for_mutation(session_spec).await?)
    }

    /// 按精确完整 ID 轻量打开会话：只读列表投影元数据，不加载或修复事件流。
    pub async fn open_session_for_mutation(
        &self,
        session_id: &str,
    ) -> Result<Session, SessionServiceError> {
        let session = self.sessions.open_for_mutation(session_id).await?;
        if session.meta().id != session_id {
            return Err(SessionServiceError::FullSessionIdRequired);
        }
        Ok(session)
    }

    /// 获取会话目录写租约；已持有且健康时幂等成功。心跳失败的租约视为需要重开：
    /// 先释放旧租约再重新获取，成功后清除失败标记。
    pub async fn acquire_session_lease(
        &self,
        session: &Session,
        force: bool,
    ) -> Result<(), SessionServiceError> {
        self.leases.acquire(session, force).await
    }

    /// 释放本服务持有的会话租约并删除 `session.lock`；未持有或重复释放静默返回。
    pub async fn release_session_lease(&self, session_id: &str) {
        self.leases.release(session_id).await;
    }

    /// 本服务当前是否登记持有该会话的租约。
    pub fn has_session_lease(&self, session_id: &str) -> bool {
        self.leases.has(session_id)
    }

    /// 返回绑定到本服务租约的会话句柄；未持租约时为 `None`。
    /// 克隆句柄与租约句柄共享事件流，元数据为最近一次服务内刷新/变更的快照。
    pub fn get_session_lease_session(&self, session_id: &str) -> Option<Session> {
        self.leases.session(session_id)
    }

    /// 取会话级放行作用域集合；同一会话的每条管线共享同一份，首次使用时懒创建。
    /// 集合仅保存在内存中，不落盘；会话删除/空会话清理成功后移除表项，
    /// `dispose` 清空整张表。调用方已持有的旧句柄不受移除或清空影响。
    pub fn approved_scopes_for(&self, session_id: &str) -> Arc<StdMutex<HashSet<String>>> {
        let mut scopes = lock_unpoisoned(&self.approved_scopes);
        Arc::clone(
            scopes
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(StdMutex::new(HashSet::new()))),
        )
    }

    /// 按项目根读取缓存的原始配置；`None` 表示仅全局层。
    pub(super) async fn load_raw_config(
        &self,
        project_root: Option<&Path>,
    ) -> Result<Arc<LoadedConfig>, SessionServiceError> {
        let key = project_root
            .filter(|path| !path.as_os_str().is_empty())
            .map(resolve_project_path)
            .unwrap_or_default();
        if let Some(cached) = lock_unpoisoned(&self.loaded_configs).get(&key).cloned() {
            return Ok(cached);
        }
        let options = ConfigLoaderOptions {
            home_dir: self.home_dir.clone(),
            project_root: (!key.as_os_str().is_empty()).then(|| key.clone()),
        };
        let loaded = Arc::new(load_config(&options).await?);
        let mut configs = lock_unpoisoned(&self.loaded_configs);
        Ok(Arc::clone(
            configs.entry(key).or_insert_with(|| Arc::clone(&loaded)),
        ))
    }

    /// 清空配置装载缓存；配置写操作或外部修改配置后调用，使后续读取重新装载。
    pub fn invalidate_config_cache(&self) {
        lock_unpoisoned(&self.loaded_configs).clear();
    }

    /// 按 TS `#getConfig` 语义读取配置：存在受保护资源且未信任的项目只读全局层。
    pub(super) async fn load_config_for_project(
        &self,
        project_root: Option<&Path>,
    ) -> Result<Arc<LoadedConfig>, SessionServiceError> {
        let project = project_root
            .filter(|path| !path.as_os_str().is_empty())
            .map(resolve_project_path);
        if let Some(project) = &project
            && requires_workspace_trust(project).await
        {
            let global = self.load_raw_config(None).await?;
            let session_trusted = lock_unpoisoned(&self.session_trust).clone();
            if resolve_workspace_trust(&global.config, project, Some(&session_trusted)).await
                != Some(true)
            {
                return Ok(global);
            }
        }
        self.load_raw_config(project.as_deref()).await
    }

    /// 放弃会话的放行作用域表项（删除/空会话清理成功后调用）。
    pub(super) fn forget_approved_scopes(&self, session_id: &str) {
        lock_unpoisoned(&self.approved_scopes).remove(session_id);
    }

    /// 放弃会话的内存叠加层与覆盖状态（删除/空会话清理成功后调用）。
    pub(super) fn forget_session_overlays(&self, session_id: &str) {
        let mut overlays = lock_unpoisoned(&self.overlays);
        overlays.plans.remove(session_id);
        overlays.specs.remove(session_id);
        overlays.models.remove(session_id);
        overlays.efforts.remove(session_id);
        overlays.approvals.remove(session_id);
    }

    /// 管理写操作前检查会话是否仍有运行中的后台 Shell 或子代理任务。
    pub(super) fn ensure_no_running_tasks(
        &self,
        session_id: &str,
    ) -> Result<(), SessionServiceError> {
        let running = self
            .background_tasks
            .as_ref()
            .is_some_and(|manager| manager.has_running(session_id))
            || self
                .subagent_tasks
                .as_ref()
                .is_some_and(|manager| manager.has_running(session_id));
        if running {
            Err(SessionServiceError::SessionHasRunningTasks)
        } else {
            Ok(())
        }
    }

    /// 丢弃会话已结算的后台/子代理任务记录（删除/空会话清理成功后调用）。
    pub(super) fn forget_session_tasks(&self, session_id: &str) {
        if let Some(manager) = &self.background_tasks {
            manager.forget_session(session_id);
        }
        if let Some(manager) = &self.subagent_tasks {
            manager.forget_session(session_id);
        }
    }

    /// 有序关闭服务：标记 disposed 并拒绝新租约/写操作，等待活跃租约使用归零，
    /// 对租约句柄尽力刷盘并关闭事件写句柄，最后释放全部租约。
    /// 并发调用会等待同一次收尾完成；完成后重复调用立即返回。
    pub async fn dispose(&self) {
        let _guard = self.leases.dispose_lock.lock().await;
        if !self.leases.mark_disposed() {
            return;
        }
        self.wait_memory_tasks().await;
        if let Some(manager) = &self.background_tasks {
            manager.dispose().await;
        }
        if let Some(manager) = &self.subagent_tasks {
            manager.dispose().await;
        }
        let managers: Vec<Arc<McpManager>> = lock_unpoisoned(&self.mcp_managers)
            .values()
            .cloned()
            .collect();
        let mut closing = JoinSet::new();
        for manager in managers {
            closing.spawn(async move {
                manager.close().await;
            });
        }
        while closing.join_next().await.is_some() {}
        lock_unpoisoned(&self.mcp_managers).clear();
        self.lsp_managers.close_all().await;
        lock_unpoisoned(&self.session_loops).clear();
        lock_unpoisoned(&self.session_pipelines).clear();
        self.leases.wait_uses_idle().await;
        self.leases.wait_operation_gates().await;
        for session in self.leases.leased_sessions() {
            let _ = session.events().flush_durable().await;
            session.events().close().await;
        }
        for session_id in self.leases.leased_session_ids() {
            self.leases.release(&session_id).await;
        }
        lock_unpoisoned(&self.approved_scopes).clear();
        let mut overlays = lock_unpoisoned(&self.overlays);
        overlays.plans.clear();
        overlays.specs.clear();
        overlays.models.clear();
        overlays.efforts.clear();
        overlays.approvals.clear();
    }

    /// 在租约保护下执行异步写操作：已有长期租约时直接复用；否则临时获取租约、
    /// 先刷新会话快照再执行操作，结束后自动释放。多步或重叠操作由引用计数保护，
    /// 期间显式释放会延迟到最后一次使用结束；显式获取会取消延迟释放。
    /// 心跳失败或临时获取失败时不调用闭包。
    pub async fn with_session_lease<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        let (guard, existing) = self.leases.begin_use(&session_id)?;
        let outcome = async {
            if !existing {
                self.acquire_session_lease(session, force).await?;
                self.leases.mark_deferred(&session_id);
                self.sessions.refresh(session).await?;
                self.leases.sync_session(session);
            }
            operation(session).await
        }
        .await;
        guard.finish().await;
        outcome
    }

    /// 在互斥状态下执行一次会话运行：管理写操作进行中或该会话已有运行中的回合时
    /// 立即返回 `SessionBusy`；否则登记运行并在租约保护下执行闭包（无长期租约时
    /// 临时获取、刷新快照、结束后释放）。正常返回、错误或 Future 取消/丢弃时都自动
    /// 清除运行登记，不会遗留占用。
    pub async fn with_session_run<T, F>(
        &self,
        session: &mut Session,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let _run = self.activity.begin_run(&session.meta().id)?;
        self.with_session_lease(session, false, operation).await
    }

    /// 在持有本服务租约的前提下从磁盘重新加载事件流并刷新会话快照；
    /// 未持租约或心跳失败时拒绝刷新（fail-closed）。
    pub async fn refresh_session_under_lease(
        &self,
        session: &mut Session,
    ) -> Result<(), SessionServiceError> {
        self.leases.verify_writable(&session.meta().id)?;
        self.sessions.refresh(session).await?;
        self.leases.sync_session(session);
        Ok(())
    }
}
