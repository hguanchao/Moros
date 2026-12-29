use super::*;

/// 会话内存工作流与覆盖状态：计划/规格叠加层、模型/推理强度/审批档位覆盖。
#[derive(Default)]
pub(super) struct OverlayState {
    pub(super) plans: HashMap<String, u64>,
    pub(super) specs: HashMap<String, ActiveSpec>,
    pub(super) models: HashMap<String, SelectedModel>,
    pub(super) efforts: HashMap<String, ReasoningEffort>,
    pub(super) approvals: HashMap<String, ApprovalMode>,
}

pub(super) struct LeaseState {
    pub(super) leases: HashMap<String, Arc<SessionLease>>,
    pub(super) sessions: HashMap<String, Session>,
    pub(super) failed: HashSet<String>,
    pub(super) uses: HashMap<String, usize>,
    pub(super) deferred_releases: HashSet<String>,
    pub(super) disposed: bool,
}

pub(super) struct LeaseCoordinator {
    pub(super) process_id: Option<u32>,
    pub(super) host_kind: Option<String>,
    pub(super) on_warning: Option<ServiceWarningCallback>,
    pub(super) lease_clock: Option<SessionLeaseClock>,
    pub(super) heartbeat_ms: Option<u64>,
    pub(super) stale_ms: Option<u64>,
    pub(super) process_alive: Option<ProcessAliveChecker>,
    pub(super) state: Arc<StdMutex<LeaseState>>,
    pub(super) operation_locks: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    pub(super) dispose_lock: AsyncMutex<()>,
    pub(super) leases_idle: Notify,
}

impl LeaseCoordinator {
    pub(super) fn new(options: SessionServiceOptions) -> Self {
        Self {
            process_id: options.process_id,
            host_kind: options.host_kind,
            on_warning: options.on_warning,
            lease_clock: options.lease_clock,
            heartbeat_ms: options.lease_heartbeat_ms,
            stale_ms: options.lease_stale_ms,
            process_alive: options.lease_process_alive,
            state: Arc::new(StdMutex::new(LeaseState {
                leases: HashMap::new(),
                sessions: HashMap::new(),
                failed: HashSet::new(),
                uses: HashMap::new(),
                deferred_releases: HashSet::new(),
                disposed: false,
            })),
            operation_locks: StdMutex::new(HashMap::new()),
            dispose_lock: AsyncMutex::new(()),
            leases_idle: Notify::new(),
        }
    }

    pub(super) fn operation_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = lock_unpoisoned(&self.operation_locks);
        if let Some(lock) = locks.get(session_id).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, weak| weak.upgrade().is_some());
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(session_id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    pub(super) async fn acquire(
        &self,
        session: &Session,
        force: bool,
    ) -> Result<(), SessionServiceError> {
        let session_id = session.meta().id.clone();
        let gate = self.operation_lock(&session_id);
        let _guard = gate.lock().await;
        {
            let state = lock_unpoisoned(&self.state);
            if state.disposed {
                return Err(SessionServiceError::Disposed);
            }
        }

        let stale_lease = {
            let mut state = lock_unpoisoned(&self.state);
            if state.leases.contains_key(&session_id) && !state.failed.contains(&session_id) {
                state.deferred_releases.remove(&session_id);
                if !state.sessions.contains_key(&session_id) {
                    state.sessions.insert(session_id.clone(), session.clone());
                }
                return Ok(());
            }
            state.failed.remove(&session_id);
            state.deferred_releases.remove(&session_id);
            state.sessions.remove(&session_id);
            state.leases.remove(&session_id)
        };
        if let Some(stale_lease) = stale_lease {
            stale_lease.release().await;
        }

        let state = Arc::clone(&self.state);
        let warning = self.on_warning.clone();
        let callback_session_id = session_id.clone();
        let on_heartbeat_error: HeartbeatErrorCallback = Arc::new(move |message| {
            let active = {
                let mut state = lock_unpoisoned(&state);
                if state.leases.contains_key(&callback_session_id) {
                    state.failed.insert(callback_session_id.clone());
                    true
                } else {
                    false
                }
            };
            if active && let Some(on_warning) = &warning {
                on_warning(&format!(
                    "Session lease heartbeat failed for {callback_session_id}: {message}. Writes are blocked until the session is reopened."
                ));
            }
        });
        let mut lease_options = SessionLeaseOptions::new();
        lease_options.pid = self.process_id;
        lease_options.now = self.lease_clock.clone();
        lease_options.heartbeat_ms = self.heartbeat_ms.unwrap_or(DEFAULT_HEARTBEAT_MS);
        lease_options.stale_ms = self.stale_ms.unwrap_or(DEFAULT_STALE_MS);
        lease_options.host = self.host_kind.clone();
        lease_options.force = force;
        lease_options.process_alive = self.process_alive.clone();
        lease_options.on_heartbeat_error = Some(on_heartbeat_error);

        let lease = SessionLease::acquire_with_options(
            session.directory(),
            session_id.clone(),
            lease_options,
        )
        .await?;
        let rejected_lease = {
            let mut state = lock_unpoisoned(&self.state);
            if state.disposed {
                Some(lease)
            } else {
                state.failed.remove(&session_id);
                state.deferred_releases.remove(&session_id);
                state.leases.insert(session_id.clone(), Arc::new(lease));
                state.sessions.insert(session_id, session.clone());
                None
            }
        };
        if let Some(lease) = rejected_lease {
            lease.release().await;
            return Err(SessionServiceError::Disposed);
        }
        Ok(())
    }

    pub(super) async fn release(&self, session_id: &str) {
        let gate = self.operation_lock(session_id);
        let _guard = gate.lock().await;
        let lease = {
            let mut state = lock_unpoisoned(&self.state);
            if state.uses.contains_key(session_id) {
                state.deferred_releases.insert(session_id.to_owned());
                return;
            }
            state.failed.remove(session_id);
            state.sessions.remove(session_id);
            state.leases.remove(session_id)
        };
        if let Some(lease) = lease {
            lease.release().await;
        }
    }

    pub(super) fn session(&self, session_id: &str) -> Option<Session> {
        lock_unpoisoned(&self.state)
            .sessions
            .get(session_id)
            .cloned()
    }

    pub(super) fn sync_session(&self, session: &Session) {
        let session_id = &session.meta().id;
        let mut state = lock_unpoisoned(&self.state);
        if state.leases.contains_key(session_id) {
            state.sessions.insert(session_id.clone(), session.clone());
        }
    }

    pub(super) fn mark_disposed(&self) -> bool {
        let mut state = lock_unpoisoned(&self.state);
        if state.disposed {
            return false;
        }
        state.disposed = true;
        true
    }

    pub(super) fn is_disposed(&self) -> bool {
        lock_unpoisoned(&self.state).disposed
    }

    pub(super) async fn wait_uses_idle(&self) {
        loop {
            let notified = self.leases_idle.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            if lock_unpoisoned(&self.state).uses.is_empty() {
                return;
            }
            notified.await;
        }
    }

    pub(super) async fn wait_operation_gates(&self) {
        let gates: Vec<Arc<AsyncMutex<()>>> = {
            let locks = lock_unpoisoned(&self.operation_locks);
            locks.values().filter_map(Weak::upgrade).collect()
        };
        for gate in gates {
            let guard = gate.lock().await;
            drop(guard);
        }
    }

    pub(super) fn leased_sessions(&self) -> Vec<Session> {
        let mut sessions: Vec<Session> = lock_unpoisoned(&self.state)
            .sessions
            .values()
            .cloned()
            .collect();
        sessions.sort_by(|left, right| left.meta().id.cmp(&right.meta().id));
        sessions
    }

    pub(super) fn leased_session_ids(&self) -> Vec<String> {
        let state = lock_unpoisoned(&self.state);
        let mut ids = BTreeSet::new();
        ids.extend(state.leases.keys().cloned());
        ids.extend(state.sessions.keys().cloned());
        ids.into_iter().collect()
    }

    pub(super) fn begin_use(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<(LeaseUseGuard, bool), SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.disposed {
            return Err(SessionServiceError::Disposed);
        }
        if state.failed.contains(session_id) {
            return Err(SessionServiceError::LeaseHeartbeatFailed);
        }
        let existing = state.leases.contains_key(session_id);
        *state.uses.entry(session_id.to_owned()).or_insert(0) += 1;
        Ok((
            LeaseUseGuard {
                coordinator: Arc::clone(self),
                session_id: session_id.to_owned(),
                active: true,
            },
            existing,
        ))
    }

    pub(super) fn mark_deferred(&self, session_id: &str) {
        lock_unpoisoned(&self.state)
            .deferred_releases
            .insert(session_id.to_owned());
    }

    pub(super) fn drop_use(&self, session_id: &str) -> bool {
        let (should_release, idle) = {
            let mut state = lock_unpoisoned(&self.state);
            let Some(remaining) = state.uses.get(session_id).copied() else {
                return false;
            };
            if remaining > 1 {
                state.uses.insert(session_id.to_owned(), remaining - 1);
                (false, false)
            } else {
                state.uses.remove(session_id);
                let deferred = state.deferred_releases.remove(session_id);
                (deferred && !state.disposed, state.uses.is_empty())
            }
        };
        if idle {
            self.leases_idle.notify_waiters();
        }
        should_release
    }

    pub(super) fn has(&self, session_id: &str) -> bool {
        lock_unpoisoned(&self.state).leases.contains_key(session_id)
    }

    pub(super) fn is_failed(&self, session_id: &str) -> bool {
        lock_unpoisoned(&self.state).failed.contains(session_id)
    }

    /// 为后台任务保留一份租约引用计数；要求已有活动租约且未失效。
    pub(super) fn retain_lease_use(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.disposed {
            return Err(SessionServiceError::Disposed);
        }
        if state.failed.contains(session_id) {
            return Err(SessionServiceError::LeaseHeartbeatFailed);
        }
        if !state.leases.contains_key(session_id) || !state.sessions.contains_key(session_id) {
            return Err(SessionServiceError::LeaseRequired);
        }
        *state.uses.entry(session_id.to_owned()).or_insert(0) += 1;
        Ok(())
    }

    /// 释放后台任务保留的租约引用；若已标记延迟释放且这是最后一个使用者，立即真正释放。
    pub(super) async fn release_lease_use(&self, session_id: &str) {
        if self.drop_use(session_id) {
            self.release(session_id).await;
        }
    }

    pub(super) fn verify_writable(&self, session_id: &str) -> Result<(), SessionServiceError> {
        let state = lock_unpoisoned(&self.state);
        if !state.leases.contains_key(session_id) {
            return Err(SessionServiceError::LeaseRequired);
        }
        if state.failed.contains(session_id) {
            return Err(SessionServiceError::LeaseHeartbeatFailed);
        }
        Ok(())
    }
}

pub(super) struct LeaseUseGuard {
    pub(super) coordinator: Arc<LeaseCoordinator>,
    pub(super) session_id: String,
    pub(super) active: bool,
}

impl LeaseUseGuard {
    pub(super) async fn finish(mut self) {
        let should_release = self.coordinator.drop_use(&self.session_id);
        self.active = false;
        if should_release {
            let coordinator = Arc::clone(&self.coordinator);
            let session_id = self.session_id.clone();
            let handle = tokio::spawn(async move {
                coordinator.release(&session_id).await;
            });
            let _ = handle.await;
        }
    }
}

impl Drop for LeaseUseGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let should_release = self.coordinator.drop_use(&self.session_id);
        if should_release && let Ok(handle) = tokio::runtime::Handle::try_current() {
            let coordinator = Arc::clone(&self.coordinator);
            let session_id = self.session_id.clone();
            handle.spawn(async move {
                coordinator.release(&session_id).await;
            });
        }
    }
}

/// 按会话 ID 串行化管理写操作的 FIFO 队列（weak 表，空闲后自动淘汰）。
pub(super) struct ManagementCoordinator {
    pub(super) queues: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
}

impl ManagementCoordinator {
    pub(super) fn new() -> Self {
        Self {
            queues: StdMutex::new(HashMap::new()),
        }
    }

    pub(super) fn lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        let mut queues = lock_unpoisoned(&self.queues);
        if let Some(lock) = queues.get(session_id).and_then(Weak::upgrade) {
            return lock;
        }
        queues.retain(|_, weak| weak.upgrade().is_some());
        let lock = Arc::new(AsyncMutex::new(()));
        queues.insert(session_id.to_owned(), Arc::downgrade(&lock));
        lock
    }
}

pub(super) fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn resolve_home_dir(explicit: Option<&Path>, data_root: &Path) -> PathBuf {
    if let Some(home) = explicit {
        return resolve_project_path(home);
    }
    if let Some(env_home) = std::env::var_os("MOROS_HOME").filter(|value| !value.is_empty()) {
        return resolve_project_path(Path::new(&env_home));
    }
    data_root
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(super) fn checkpoint_info(record: SnapshotRecord, include_phase: bool) -> CheckpointInfo {
    CheckpointInfo {
        id: record.id,
        seq: record.seq,
        ts: record.ts,
        phase: include_phase.then_some(record.phase),
        files: record.files,
    }
}

pub(super) fn event_reasoning_effort(effort: crate::events::ReasoningEffort) -> ReasoningEffort {
    use crate::events::ReasoningEffort as Event;
    match effort {
        Event::Off => ReasoningEffort::Off,
        Event::Minimal => ReasoningEffort::Minimal,
        Event::Low => ReasoningEffort::Low,
        Event::Medium => ReasoningEffort::Medium,
        Event::High => ReasoningEffort::High,
        Event::Xhigh => ReasoningEffort::Xhigh,
        Event::Max => ReasoningEffort::Max,
    }
}

pub(super) fn is_registered_model(loaded: &LoadedConfig, provider: &str, model: &str) -> bool {
    loaded
        .providers
        .providers
        .get(provider)
        .is_some_and(|registry| {
            registry
                .models
                .iter()
                .any(|candidate| candidate.id == model)
        })
}

pub(super) fn assert_registered_model(
    loaded: &LoadedConfig,
    provider: &str,
    model: &str,
) -> Result<(), SessionServiceError> {
    let Some(registry) = loaded.providers.providers.get(provider) else {
        return Err(SessionServiceError::ModelSelection(format!(
            "Unknown provider: {provider}"
        )));
    };
    if !registry
        .models
        .iter()
        .any(|candidate| candidate.id == model)
    {
        return Err(SessionServiceError::ModelSelection(format!(
            "Unknown model: {provider}/{model}"
        )));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct ActivityState {
    pub(super) session_runs: HashSet<String>,
    pub(super) management_active: HashSet<String>,
}

/// 会话运行/管理互斥状态：运行之间互斥、运行与管理写操作互斥。
/// 所有检查与登记都在同一把短锁内完成，不跨 `await` 持锁；守卫在 drop 时清理。
pub(super) struct SessionActivity {
    pub(super) state: StdMutex<ActivityState>,
}

impl SessionActivity {
    pub(super) fn new() -> Self {
        Self {
            state: StdMutex::new(ActivityState::default()),
        }
    }

    /// 对齐 TS `#assertSessionIdle`：当前只检查活跃运行（`sessionLoops` 尚未迁移）。
    pub(super) fn assert_idle(&self, session_id: &str) -> Result<(), SessionServiceError> {
        if lock_unpoisoned(&self.state)
            .session_runs
            .contains(session_id)
        {
            Err(SessionServiceError::SessionBusy)
        } else {
            Ok(())
        }
    }

    pub(super) fn enter_management(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<ManagementActiveGuard, SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.session_runs.contains(session_id) {
            return Err(SessionServiceError::SessionBusy);
        }
        state.management_active.insert(session_id.to_owned());
        drop(state);
        Ok(ManagementActiveGuard {
            activity: Arc::clone(self),
            session_id: session_id.to_owned(),
        })
    }

    pub(super) fn begin_run(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<SessionRunGuard, SessionServiceError> {
        let mut state = lock_unpoisoned(&self.state);
        if state.management_active.contains(session_id) || state.session_runs.contains(session_id) {
            return Err(SessionServiceError::SessionBusy);
        }
        state.session_runs.insert(session_id.to_owned());
        drop(state);
        Ok(SessionRunGuard {
            activity: Arc::clone(self),
            session_id: session_id.to_owned(),
        })
    }

    pub(super) fn finish_management(&self, session_id: &str) {
        lock_unpoisoned(&self.state)
            .management_active
            .remove(session_id);
    }

    pub(super) fn finish_run(&self, session_id: &str) {
        lock_unpoisoned(&self.state).session_runs.remove(session_id);
    }
}

pub(super) struct ManagementActiveGuard {
    pub(super) activity: Arc<SessionActivity>,
    pub(super) session_id: String,
}

impl Drop for ManagementActiveGuard {
    fn drop(&mut self) {
        self.activity.finish_management(&self.session_id);
    }
}

pub(super) struct SessionRunGuard {
    pub(super) activity: Arc<SessionActivity>,
    pub(super) session_id: String,
}

impl Drop for SessionRunGuard {
    fn drop(&mut self) {
        self.activity.finish_run(&self.session_id);
    }
}
