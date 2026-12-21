//! Core 会话服务：会话创建/打开、前缀解析、普通与归档会话分页浏览、事件读取与订阅、会话租约协调。
//!
//! 对应原 `core.ts` 的 `createSession` / `openSession` / `resolveSessionId` /
//! `openSessionForMutation` / `subscribeEvents` / `readEvents` / `readEventsPage` /
//! `readConversationEvents` / `readConversationEventsPage` / `listSessions` /
//! `listSessionsPage` / `listArchivedSessionsPage` / `latestSessionId` /
//! `acquireSessionLease` / `releaseSessionLease` / `hasSessionLease` /
//! `refreshSessionUnderLease` / `forkSession` / `renameSession` /
//! `archiveSession` / `restoreArchivedSession` / `deleteArchivedSession` /
//! `deleteSession` / `deleteSessions` / `discardEmptySession` / `approvedScopesFor`
//! （会话级放行作用域表）、租约绑定会话句柄表（`getSessionLeaseSession`）、
//! `dispose` 有序关闭、同会话管理串行队列及后台/子代理任务管理器接线
//! （管理写操作忙检查、删除清理与关闭）、会话运行/管理互斥状态机与 `with_session_run`。
//! 其余管理操作在后续阶段接入。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, Weak};

use tokio::sync::{Mutex as AsyncMutex, Notify};

use crate::events::{Event, EventRecord, PlanApprovedPayload};
use crate::plans::{
    latest_plan_submission, plan_file_stem, plan_implementation_prompt, plan_relative_path,
    write_plan_document,
};
use crate::session::{
    AttachmentStore, AttachmentStoreError, ConversationEventsPage, CreateSessionOptions,
    DEFAULT_HEARTBEAT_MS, DEFAULT_STALE_MS, EventPageOptions, EventReadOptions, EventStoreError,
    EventSubscription, ForkResult, HeartbeatErrorCallback, NewEvent, ProcessAliveChecker, Session,
    SessionLease, SessionLeaseClock, SessionLeaseError, SessionLeaseOptions, SessionManager,
    SessionManagerError, SessionMeta, normalize_project_root,
};
use crate::specs::{
    SpecProgress, SpecStage, allocate_spec_slug, assert_spec_slug, ensure_spec_directory,
    infer_spec_progress, latest_spec_submission, next_spec_stage, spec_exists,
    spec_implementation_prompt, spec_stage_prompt, write_spec_document,
};
use crate::tools::builtins::{BackgroundTaskManager, SubagentTaskManager};

/// 分页默认条数，对齐 TS。
const DEFAULT_PAGE_LIMIT: usize = 50;
/// 分页条数上限，对齐 TS。
const MAX_PAGE_LIMIT: usize = 100;
/// 对话投影分页默认条数，对齐 TS / `EventStore::read_page`。
const DEFAULT_CONVERSATION_PAGE_LIMIT: usize = 200;
/// 对话投影分页条数上限，对齐 TS / `EventStore::read_page`。
const MAX_CONVERSATION_PAGE_LIMIT: usize = 500;

/// 会话服务错误。
#[derive(Debug)]
pub enum SessionServiceError {
    /// 修改/轻量打开需要完整会话 ID。
    FullSessionIdRequired,
    /// 目标会话当前不处于归档状态，不能执行仅限归档会话的操作。
    SessionNotArchived,
    /// 透传会话存储错误。
    Session(SessionManagerError),
    /// 透传事件流错误。
    EventStore(EventStoreError),
    /// 刷新会话快照前未持有该会话的租约。
    LeaseRequired,
    /// 会话租约心跳失败，必须先重新打开租约才能继续写。
    LeaseHeartbeatFailed,
    /// 透传会话目录磁盘租约错误。
    SessionLease(SessionLeaseError),
    /// 透传会话图片附件存储错误。
    AttachmentStore(AttachmentStoreError),
    /// 目标会话仍有运行中的后台 Shell 或子代理任务，管理写操作被拒绝。
    SessionHasRunningTasks,
    /// 目标会话正在运行，或管理写操作正在进行，互斥入口被拒绝。
    SessionBusy,
    /// 会话 Plan/Spec 叠加层状态冲突或规格目录操作失败。
    PlanSpec(String),
    /// 服务已调用 `dispose`，不再接受新的租约获取或写操作。
    Disposed,
}

impl fmt::Display for SessionServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FullSessionIdRequired => write!(formatter, "A full session ID is required"),
            Self::SessionNotArchived => write!(formatter, "Session is not archived"),
            Self::Session(error) => error.fmt(formatter),
            Self::EventStore(error) => error.fmt(formatter),
            Self::LeaseRequired => write!(formatter, "Session lease is required"),
            Self::LeaseHeartbeatFailed => write!(
                formatter,
                "Session lease heartbeat failed; reopen the session to continue"
            ),
            Self::SessionLease(error) => error.fmt(formatter),
            Self::AttachmentStore(error) => error.fmt(formatter),
            Self::SessionHasRunningTasks => {
                write!(formatter, "Session has running background tasks")
            }
            Self::SessionBusy => write!(formatter, "Session is busy"),
            Self::PlanSpec(message) => formatter.write_str(message),
            Self::Disposed => write!(formatter, "Core is disposed"),
        }
    }
}

impl std::error::Error for SessionServiceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::FullSessionIdRequired
            | Self::SessionNotArchived
            | Self::LeaseRequired
            | Self::LeaseHeartbeatFailed
            | Self::SessionHasRunningTasks
            | Self::SessionBusy
            | Self::PlanSpec(_)
            | Self::Disposed => None,
            Self::Session(error) => Some(error),
            Self::EventStore(error) => Some(error),
            Self::SessionLease(error) => Some(error),
            Self::AttachmentStore(error) => Some(error),
        }
    }
}

impl From<SessionManagerError> for SessionServiceError {
    fn from(error: SessionManagerError) -> Self {
        Self::Session(error)
    }
}

impl From<EventStoreError> for SessionServiceError {
    fn from(error: EventStoreError) -> Self {
        Self::EventStore(error)
    }
}

impl From<SessionLeaseError> for SessionServiceError {
    fn from(error: SessionLeaseError) -> Self {
        Self::SessionLease(error)
    }
}

impl From<AttachmentStoreError> for SessionServiceError {
    fn from(error: AttachmentStoreError) -> Self {
        Self::AttachmentStore(error)
    }
}

/// 服务告警回调（租约心跳失败等非致命诊断）。
pub type ServiceWarningCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Core 会话服务选项；默认值与 TS 的 5 秒心跳、30 秒过期一致。
#[derive(Clone, Default)]
pub struct SessionServiceOptions {
    /// 写入租约 owner 的进程 ID；缺省使用当前进程 ID。
    pub process_id: Option<u32>,
    /// 写入租约 owner 的宿主类型（`tui` / `test` 等）。
    pub host_kind: Option<String>,
    /// 租约心跳失败等诊断告警回调。
    pub on_warning: Option<ServiceWarningCallback>,
    /// 租约时钟；缺省使用系统时钟。
    pub lease_clock: Option<SessionLeaseClock>,
    /// 租约心跳间隔毫秒数；缺省为 `DEFAULT_HEARTBEAT_MS`。
    pub lease_heartbeat_ms: Option<u64>,
    /// 租约过期毫秒数；缺省为 `DEFAULT_STALE_MS`。
    pub lease_stale_ms: Option<u64>,
    /// 租约 stale 判定使用的进程存活检查；缺省使用 `process_alive`。
    pub lease_process_alive: Option<ProcessAliveChecker>,
    /// 可选的会话后台 Shell 任务管理器；注入后管理写操作遇运行中任务拒绝，
    /// 删除/空清理成功时调用 `forget_session`，`dispose` 时关闭管理器。
    pub background_tasks: Option<Arc<BackgroundTaskManager>>,
    /// 可选的会话后台子代理任务管理器；行为同 `background_tasks`。
    pub subagent_tasks: Option<Arc<SubagentTaskManager>>,
}

/// 普通会话分页参数；`include_archived = false` 时只返回未归档会话。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionListPageOptions {
    pub cursor: Option<usize>,
    pub limit: Option<usize>,
    pub query: Option<String>,
    pub include_archived: bool,
}

/// 普通会话分页结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionListPage {
    pub items: Vec<SessionMeta>,
    pub next_cursor: Option<usize>,
}

/// 归档会话分页参数；`project_root` 按规范化项目根过滤。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchivedSessionsPageOptions {
    pub cursor: Option<usize>,
    pub limit: Option<usize>,
    pub query: Option<String>,
    pub project_root: Option<PathBuf>,
}

/// 归档会话分页结果；`projects` 为所有含归档会话的项目根（未受查询/项目过滤影响）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedSessionsPage {
    pub items: Vec<SessionMeta>,
    pub projects: Vec<String>,
    pub next_cursor: Option<usize>,
}

/// 批量删除中的单项失败；`error` 为服务层错误文案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteSessionFailure {
    pub id: String,
    pub error: String,
}

/// 批量删除结果，字段与 TS `deleteSessions` 的 `{ deleted, failed }` 一致。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteSessionsResult {
    pub deleted: Vec<String>,
    pub failed: Vec<DeleteSessionFailure>,
}

/// 会话当前进行中的 Spec 叠加层状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSpec {
    pub slug: String,
    pub stage: SpecStage,
}

/// `start_spec` 结果，对应 TS `{ slug }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartSpecResult {
    pub slug: String,
}

/// `resume_spec` 结果，对应 TS `{ slug, stage, prompt }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeSpecResult {
    pub slug: String,
    pub stage: SpecProgress,
    pub prompt: String,
}

/// `approve_plan` 结果，对应 TS `{ path, prompt }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovePlanResult {
    pub path: String,
    pub prompt: String,
}

/// `approve_spec_stage` 结果，对应 TS `{ slug, nextStage, prompt }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApproveSpecStageResult {
    pub slug: String,
    pub next_stage: SpecProgress,
    pub prompt: String,
}

#[derive(Default)]
struct OverlayState {
    plans: HashMap<String, u64>,
    specs: HashMap<String, ActiveSpec>,
}

struct LeaseState {
    leases: HashMap<String, Arc<SessionLease>>,
    sessions: HashMap<String, Session>,
    failed: HashSet<String>,
    uses: HashMap<String, usize>,
    deferred_releases: HashSet<String>,
    disposed: bool,
}

struct LeaseCoordinator {
    process_id: Option<u32>,
    host_kind: Option<String>,
    on_warning: Option<ServiceWarningCallback>,
    lease_clock: Option<SessionLeaseClock>,
    heartbeat_ms: Option<u64>,
    stale_ms: Option<u64>,
    process_alive: Option<ProcessAliveChecker>,
    state: Arc<StdMutex<LeaseState>>,
    operation_locks: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    dispose_lock: AsyncMutex<()>,
    leases_idle: Notify,
}

impl LeaseCoordinator {
    fn new(options: SessionServiceOptions) -> Self {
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

    fn operation_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = lock_unpoisoned(&self.operation_locks);
        if let Some(lock) = locks.get(session_id).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, weak| weak.upgrade().is_some());
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(session_id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    async fn acquire(&self, session: &Session, force: bool) -> Result<(), SessionServiceError> {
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

    async fn release(&self, session_id: &str) {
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

    fn session(&self, session_id: &str) -> Option<Session> {
        lock_unpoisoned(&self.state)
            .sessions
            .get(session_id)
            .cloned()
    }

    fn sync_session(&self, session: &Session) {
        let session_id = &session.meta().id;
        let mut state = lock_unpoisoned(&self.state);
        if state.leases.contains_key(session_id) {
            state.sessions.insert(session_id.clone(), session.clone());
        }
    }

    fn mark_disposed(&self) -> bool {
        let mut state = lock_unpoisoned(&self.state);
        if state.disposed {
            return false;
        }
        state.disposed = true;
        true
    }

    async fn wait_uses_idle(&self) {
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

    async fn wait_operation_gates(&self) {
        let gates: Vec<Arc<AsyncMutex<()>>> = {
            let locks = lock_unpoisoned(&self.operation_locks);
            locks.values().filter_map(Weak::upgrade).collect()
        };
        for gate in gates {
            let guard = gate.lock().await;
            drop(guard);
        }
    }

    fn leased_sessions(&self) -> Vec<Session> {
        let mut sessions: Vec<Session> = lock_unpoisoned(&self.state)
            .sessions
            .values()
            .cloned()
            .collect();
        sessions.sort_by(|left, right| left.meta().id.cmp(&right.meta().id));
        sessions
    }

    fn leased_session_ids(&self) -> Vec<String> {
        let state = lock_unpoisoned(&self.state);
        let mut ids = BTreeSet::new();
        ids.extend(state.leases.keys().cloned());
        ids.extend(state.sessions.keys().cloned());
        ids.into_iter().collect()
    }

    fn begin_use(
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

    fn mark_deferred(&self, session_id: &str) {
        lock_unpoisoned(&self.state)
            .deferred_releases
            .insert(session_id.to_owned());
    }

    fn drop_use(&self, session_id: &str) -> bool {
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

    fn has(&self, session_id: &str) -> bool {
        lock_unpoisoned(&self.state).leases.contains_key(session_id)
    }

    fn verify_writable(&self, session_id: &str) -> Result<(), SessionServiceError> {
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

struct LeaseUseGuard {
    coordinator: Arc<LeaseCoordinator>,
    session_id: String,
    active: bool,
}

impl LeaseUseGuard {
    async fn finish(mut self) {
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
struct ManagementCoordinator {
    queues: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
}

impl ManagementCoordinator {
    fn new() -> Self {
        Self {
            queues: StdMutex::new(HashMap::new()),
        }
    }

    fn lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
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

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Default)]
struct ActivityState {
    session_runs: HashSet<String>,
    management_active: HashSet<String>,
}

/// 会话运行/管理互斥状态：运行之间互斥、运行与管理写操作互斥。
/// 所有检查与登记都在同一把短锁内完成，不跨 `await` 持锁；守卫在 drop 时清理。
struct SessionActivity {
    state: StdMutex<ActivityState>,
}

impl SessionActivity {
    fn new() -> Self {
        Self {
            state: StdMutex::new(ActivityState::default()),
        }
    }

    /// 对齐 TS `#assertSessionIdle`：当前只检查活跃运行（`sessionLoops` 尚未迁移）。
    fn assert_idle(&self, session_id: &str) -> Result<(), SessionServiceError> {
        if lock_unpoisoned(&self.state)
            .session_runs
            .contains(session_id)
        {
            Err(SessionServiceError::SessionBusy)
        } else {
            Ok(())
        }
    }

    fn enter_management(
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

    fn begin_run(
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

    fn finish_management(&self, session_id: &str) {
        lock_unpoisoned(&self.state)
            .management_active
            .remove(session_id);
    }

    fn finish_run(&self, session_id: &str) {
        lock_unpoisoned(&self.state).session_runs.remove(session_id);
    }
}

struct ManagementActiveGuard {
    activity: Arc<SessionActivity>,
    session_id: String,
}

impl Drop for ManagementActiveGuard {
    fn drop(&mut self) {
        self.activity.finish_management(&self.session_id);
    }
}

struct SessionRunGuard {
    activity: Arc<SessionActivity>,
    session_id: String,
}

impl Drop for SessionRunGuard {
    fn drop(&mut self) {
        self.activity.finish_run(&self.session_id);
    }
}

/// Core 会话服务门面：持有 `SessionManager` 并提供会话访问/浏览、事件读取与租约协调。
pub struct SessionService {
    sessions: SessionManager,
    leases: Arc<LeaseCoordinator>,
    management: Arc<ManagementCoordinator>,
    activity: Arc<SessionActivity>,
    overlays: StdMutex<OverlayState>,
    approved_scopes: StdMutex<HashMap<String, Arc<StdMutex<HashSet<String>>>>>,
    background_tasks: Option<Arc<BackgroundTaskManager>>,
    subagent_tasks: Option<Arc<SubagentTaskManager>>,
}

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
        Self {
            sessions,
            leases: Arc::new(LeaseCoordinator::new(options)),
            management: Arc::new(ManagementCoordinator::new()),
            activity: Arc::new(SessionActivity::new()),
            overlays: StdMutex::new(OverlayState::default()),
            approved_scopes: StdMutex::new(HashMap::new()),
            background_tasks,
            subagent_tasks,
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

    /// 接受完整会话 ID 或唯一前缀，加载并校验完整事件流。
    pub async fn open_session(&self, session_spec: &str) -> Result<Session, SessionServiceError> {
        let id = self.sessions.resolve_id(session_spec).await?;
        Ok(self.sessions.open(&id).await?)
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

    /// 放弃会话的放行作用域表项（删除/空会话清理成功后调用）。
    fn forget_approved_scopes(&self, session_id: &str) {
        lock_unpoisoned(&self.approved_scopes).remove(session_id);
    }

    /// 放弃会话的 Plan/Spec 叠加层状态（删除/空会话清理成功后调用）。
    fn forget_session_overlays(&self, session_id: &str) {
        let mut overlays = lock_unpoisoned(&self.overlays);
        overlays.plans.remove(session_id);
        overlays.specs.remove(session_id);
    }

    /// 管理写操作前检查会话是否仍有运行中的后台 Shell 或子代理任务。
    fn ensure_no_running_tasks(&self, session_id: &str) -> Result<(), SessionServiceError> {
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
    fn forget_session_tasks(&self, session_id: &str) {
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
        if let Some(manager) = &self.background_tasks {
            manager.dispose().await;
        }
        if let Some(manager) = &self.subagent_tasks {
            manager.dispose().await;
        }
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

    /// 设置或取消会话的计划模式。开启时记录当前事件流最后序号（`planSinceSeq`），
    /// 若该会话有进行中的 Spec 则拒绝；关闭时仅移除登记并返回成功。
    pub fn set_session_plan(
        &self,
        session: &Session,
        enabled: bool,
    ) -> Result<(), SessionServiceError> {
        let session_id = &session.meta().id;
        let mut overlays = lock_unpoisoned(&self.overlays);
        if enabled {
            if overlays.specs.contains_key(session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Leave the spec before entering plan mode".to_owned(),
                ));
            }
            overlays
                .plans
                .insert(session_id.clone(), session.events().last_seq());
        } else {
            overlays.plans.remove(session_id);
        }
        Ok(())
    }

    /// 会话当前是否处于计划模式。
    pub fn is_session_plan(&self, session: &Session) -> bool {
        lock_unpoisoned(&self.overlays)
            .plans
            .contains_key(&session.meta().id)
    }

    /// 进入计划模式时的事件流最后序号，用于只接受进入后的计划提交。
    pub fn plan_since_seq(&self, session: &Session) -> Option<u64> {
        lock_unpoisoned(&self.overlays)
            .plans
            .get(&session.meta().id)
            .copied()
    }

    /// 批准当前待批准计划：取进入计划模式后的最后一次 `plan` 工具提交，写成
    /// Markdown 落盘、追加 `plan.approved` 事件并退出计划模式；写盘与追加都成功
    /// 才清除状态，失败保留计划模式可重试。运行中或并发管理操作时拒绝或串行等待。
    pub async fn approve_plan(
        &self,
        session: &mut Session,
    ) -> Result<ApprovePlanResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if !lock_unpoisoned(&self.overlays)
            .plans
            .contains_key(&session_id)
        {
            return Err(SessionServiceError::PlanSpec(
                "No plan is in progress".to_owned(),
            ));
        }
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        let since_seq = lock_unpoisoned(&self.overlays)
            .plans
            .get(&session_id)
            .copied()
            .ok_or_else(|| SessionServiceError::PlanSpec("No plan is in progress".to_owned()))?;
        let result = self
            .with_session_lease(session, false, async |current| {
                let events = current.events().load().await?;
                let submission =
                    latest_plan_submission(events.as_slice(), since_seq).ok_or_else(|| {
                        SessionServiceError::PlanSpec(
                            "Nothing has been submitted for approval yet".to_owned(),
                        )
                    })?;
                let stem = plan_file_stem(&submission.text, submission.seq);
                write_plan_document(
                    Path::new(&current.meta().project_root),
                    &stem,
                    &submission.text,
                )
                .await
                .map_err(SessionServiceError::PlanSpec)?;
                let path = plan_relative_path(&stem);
                current
                    .append(
                        NewEvent::new(Event::PlanApproved {
                            payload: PlanApprovedPayload {
                                tool_call_id: submission.tool_call_id.clone(),
                                path: path.clone(),
                            },
                        })
                        .with_corr(submission.tool_call_id.clone()),
                    )
                    .await?;
                Ok(ApprovePlanResult {
                    prompt: plan_implementation_prompt(&path, &submission.text),
                    path,
                })
            })
            .await?;
        lock_unpoisoned(&self.overlays).plans.remove(&session_id);
        Ok(result)
    }

    /// 为会话启动一个新的 Spec：分配唯一 slug、创建规格目录并登记 `requirements` 阶段。
    /// 计划模式开启或已有进行中 Spec 时拒绝，不写事件流。
    pub async fn start_spec(
        &self,
        session: &Session,
        goal: &str,
    ) -> Result<StartSpecResult, SessionServiceError> {
        if goal.trim().is_empty() {
            return Err(SessionServiceError::PlanSpec(
                "Spec goal is required".to_owned(),
            ));
        }
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.plans.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Exit plan mode before starting a spec".to_owned(),
                ));
            }
            if overlays.specs.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "A spec is already in progress; leave it first".to_owned(),
                ));
            }
        }
        let project_root = Path::new(&session.meta().project_root);
        let slug = allocate_spec_slug(project_root, goal)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        ensure_spec_directory(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        lock_unpoisoned(&self.overlays).specs.insert(
            session_id,
            ActiveSpec {
                slug: slug.clone(),
                stage: SpecStage::Requirements,
            },
        );
        Ok(StartSpecResult { slug })
    }

    /// 恢复已有 Spec：从磁盘三份文档推断进度；`implementation` 阶段直接返回实现指令且
    /// 不建立叠加层状态，其余阶段登记为进行中状态并返回对应阶段指令。
    pub async fn resume_spec(
        &self,
        session: &Session,
        name: &str,
    ) -> Result<ResumeSpecResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.plans.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Exit plan mode before resuming a spec".to_owned(),
                ));
            }
            if overlays.specs.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "A spec is already in progress; leave it first".to_owned(),
                ));
            }
        }
        let slug = assert_spec_slug(name).map_err(SessionServiceError::PlanSpec)?;
        let project_root = Path::new(&session.meta().project_root);
        if !spec_exists(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?
        {
            return Err(SessionServiceError::PlanSpec(format!(
                "Unknown spec: {slug}"
            )));
        }
        let stage = infer_spec_progress(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        let active_stage = match stage {
            SpecProgress::Requirements => SpecStage::Requirements,
            SpecProgress::Design => SpecStage::Design,
            SpecProgress::Tasks => SpecStage::Tasks,
            SpecProgress::Implementation => {
                return Ok(ResumeSpecResult {
                    slug: slug.clone(),
                    stage,
                    prompt: spec_implementation_prompt(&slug),
                });
            }
        };
        let prompt = spec_stage_prompt(&slug, active_stage);
        lock_unpoisoned(&self.overlays).specs.insert(
            session_id,
            ActiveSpec {
                slug: slug.clone(),
                stage: active_stage,
            },
        );
        Ok(ResumeSpecResult {
            slug,
            stage,
            prompt,
        })
    }

    /// 离开发起中的 Spec 叠加层状态，返回此前是否存在。
    pub fn leave_spec(&self, session: &Session) -> bool {
        lock_unpoisoned(&self.overlays)
            .specs
            .remove(&session.meta().id)
            .is_some()
    }

    /// 取会话当前进行中的 Spec 状态副本；未处于 Spec 工作流时为 `None`。
    pub fn get_active_spec(&self, session: &Session) -> Option<ActiveSpec> {
        lock_unpoisoned(&self.overlays)
            .specs
            .get(&session.meta().id)
            .cloned()
    }

    /// 批准当前 Spec 阶段：取事件流里该阶段最后一次 `spec` 工具提交，原子写入
    /// `<slug>/<stage>.md`；写盘成功后推进到下一阶段或关闭叠加层并返回实现指令。
    /// 写盘失败时阶段不动，可直接重试；与运行及管理写操作互斥。
    pub async fn approve_spec_stage(
        &self,
        session: &mut Session,
    ) -> Result<ApproveSpecStageResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if !lock_unpoisoned(&self.overlays)
            .specs
            .contains_key(&session_id)
        {
            return Err(SessionServiceError::PlanSpec(
                "No spec is in progress".to_owned(),
            ));
        }
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        let active = lock_unpoisoned(&self.overlays)
            .specs
            .get(&session_id)
            .cloned()
            .ok_or_else(|| SessionServiceError::PlanSpec("No spec is in progress".to_owned()))?;
        let (result, next) = self
            .with_session_lease(session, false, async |current| {
                let events = current.events().load().await?;
                let content =
                    latest_spec_submission(events.as_slice(), active.stage).ok_or_else(|| {
                        SessionServiceError::PlanSpec(format!(
                            "Nothing has been submitted for the {} stage yet",
                            active.stage.as_str()
                        ))
                    })?;
                write_spec_document(
                    Path::new(&current.meta().project_root),
                    &active.slug,
                    active.stage,
                    &content,
                )
                .await
                .map_err(SessionServiceError::PlanSpec)?;
                let next = next_spec_stage(active.stage);
                let result = match next {
                    Some(stage) => ApproveSpecStageResult {
                        slug: active.slug.clone(),
                        next_stage: SpecProgress::from(stage),
                        prompt: spec_stage_prompt(&active.slug, stage),
                    },
                    None => ApproveSpecStageResult {
                        slug: active.slug.clone(),
                        next_stage: SpecProgress::Implementation,
                        prompt: spec_implementation_prompt(&active.slug),
                    },
                };
                Ok((result, next))
            })
            .await?;
        let mut overlays = lock_unpoisoned(&self.overlays);
        if overlays.specs.get(&session_id) == Some(&active) {
            match next {
                Some(stage) => {
                    overlays.specs.insert(
                        session_id,
                        ActiveSpec {
                            slug: active.slug,
                            stage,
                        },
                    );
                }
                None => {
                    overlays.specs.remove(&session_id);
                }
            }
        }
        Ok(result)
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

    /// 在源会话租约保护下分叉会话：复制事件前缀后，再把前缀内 `user.input` /
    /// `tool.result` 引用的图片附件复制到新会话目录；附件复制失败时删除已创建
    /// 的分叉会话并返回原错误。无长期租约时临时获取、刷新源快照并在结束后释放。
    pub async fn fork_session(
        &self,
        source: &mut Session,
        upto_seq: Option<u64>,
    ) -> Result<ForkResult, SessionServiceError> {
        self.with_session_lease(source, false, async |source| {
            let events = source.events().load().await?;
            let last_seq = events.last().map_or(0, |record| record.seq);
            let limit = upto_seq.map_or(last_seq, |seq| seq.min(last_seq));
            let mut attachment_ids = BTreeSet::new();
            for record in events
                .iter()
                .filter(|record| record.seq > 1 && record.seq <= limit)
            {
                let images = match &record.event {
                    Event::UserInput { payload } => payload.images.as_deref(),
                    Event::ToolResult { payload } => payload.images.as_deref(),
                    _ => None,
                };
                if let Some(images) = images {
                    for image in images {
                        attachment_ids.insert(image.attachment_id.clone());
                    }
                }
            }
            let ForkResult {
                session: forked,
                copied,
            } = self.sessions.fork(source, upto_seq).await?;
            let store = AttachmentStore::new();
            let copy_result: Result<(), AttachmentStoreError> = async {
                for attachment_id in &attachment_ids {
                    let content = store.get(source.directory(), attachment_id).await?;
                    store
                        .put(forked.directory(), attachment_id, content)
                        .await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = copy_result {
                let _ = self.sessions.delete(&forked.meta().id).await;
                return Err(SessionServiceError::AttachmentStore(error));
            }
            Ok(ForkResult {
                session: forked,
                copied,
            })
        })
        .await
    }

    /// 同会话管理操作串行执行：排队获取按会话 FIFO 锁，复用或临时获取租约，
    /// 在租约内刷新会话快照后调用闭包；错误和取消自动释放锁与临时租约。
    async fn with_session_management<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        self.with_session_management_locked(session, force, operation)
            .await
    }

    /// 已持有同会话管理锁时执行租约保护、刷新快照与闭包。
    async fn with_session_management_locked<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        self.with_session_lease(session, force, async |current| {
            // 取租约期间别的入口可能启动了回合，落盘前再确认一次。
            self.activity.assert_idle(&session_id)?;
            self.ensure_no_running_tasks(&session_id)?;
            self.sessions.refresh(current).await?;
            self.leases.sync_session(current);
            let outcome = operation(current).await;
            self.leases.sync_session(current);
            outcome
        })
        .await
    }

    /// 按完整会话 ID 串行执行管理操作：取得同会话管理锁后优先复用租约表中登记的句柄，
    /// 未持长期租约时轻量打开会话并校验精确 ID，在租约内刷新快照后调用闭包，
    /// 返回已打开会话句柄与闭包结果。
    async fn with_session_management_by_id<T, F>(
        &self,
        session_id: &str,
        force: bool,
        operation: F,
    ) -> Result<(Session, T), SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let gate = self.management.lock(session_id);
        let _guard = gate.lock().await;
        self.activity.assert_idle(session_id)?;
        let mut session = match self.leases.session(session_id) {
            Some(session) => {
                if session.meta().id != session_id {
                    return Err(SessionServiceError::FullSessionIdRequired);
                }
                session
            }
            None => self.open_session_for_mutation(session_id).await?,
        };
        let _active = self.activity.enter_management(session_id)?;
        let outcome = self
            .with_session_management_locked(&mut session, force, operation)
            .await?;
        Ok((session, outcome))
    }

    /// 修改会话标题：在同会话管理队列与租约保护下刷新快照，追加
    /// `session.renamed` 事件并更新 `state.json` 与调用方句柄元数据。
    pub async fn rename_session(
        &self,
        session: &mut Session,
        title: &str,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management(session, false, async |current| {
            self.sessions.rename(current, title).await?;
            Ok(())
        })
        .await
    }

    /// 归档或取消归档会话：在同会话管理队列与租约保护下刷新快照，追加
    /// `session.archived` 事件并更新 `state.json` 与调用方句柄元数据。
    pub async fn archive_session(
        &self,
        session: &mut Session,
        archived: bool,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management(session, false, async |current| {
            self.sessions.archive(current, archived).await?;
            Ok(())
        })
        .await
    }

    /// 恢复已归档会话：接受完整 ID 或唯一前缀，在同会话管理队列与租约内刷新快照，
    /// 确认仍处于归档状态后追加 `session.archived(false)` 并返回更新后的会话句柄。
    pub async fn restore_archived_session(
        &self,
        session_spec: &str,
    ) -> Result<Session, SessionServiceError> {
        let session_id = self.resolve_session_id(session_spec).await?;
        let (session, ()) = self
            .with_session_management_by_id(&session_id, false, async |current| {
                if !current.meta().archived {
                    return Err(SessionServiceError::SessionNotArchived);
                }
                self.sessions.archive(current, false).await?;
                Ok(())
            })
            .await?;
        Ok(session)
    }

    /// 删除已归档会话：接受完整 ID 或唯一前缀，在同会话管理队列与租约内刷新快照，
    /// 确认仍处于归档状态后销毁会话目录、释放租约，并返回删除前的会话句柄。
    pub async fn delete_archived_session(
        &self,
        session_spec: &str,
    ) -> Result<Session, SessionServiceError> {
        let session_id = self.resolve_session_id(session_spec).await?;
        let (session, ()) = self
            .with_session_management_by_id(&session_id, false, async |current| {
                if !current.meta().archived {
                    return Err(SessionServiceError::SessionNotArchived);
                }
                current.events().close().await;
                self.sessions.delete(&session_id).await?;
                self.forget_approved_scopes(&session_id);
                self.forget_session_overlays(&session_id);
                self.forget_session_tasks(&session_id);
                Ok(())
            })
            .await?;
        self.release_session_lease(&session_id).await;
        Ok(session)
    }

    /// 在同会话管理队列与租约内关闭事件句柄、销毁会话目录，并在成功后释放租约。
    async fn delete_managed_session(
        &self,
        session_id: &str,
        force: bool,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management_by_id(session_id, force, async |current| {
            current.events().close().await;
            self.sessions.delete(session_id).await?;
            self.forget_approved_scopes(session_id);
            self.forget_session_overlays(session_id);
            self.forget_session_tasks(session_id);
            Ok(())
        })
        .await?;
        self.release_session_lease(session_id).await;
        Ok(())
    }

    /// 删除会话：按完整会话 ID 排队、获取租约并刷新快照，关闭事件句柄后销毁目录，
    /// 成功后释放租约。空会话清理等调用方前置检查不在本方法内。
    pub async fn delete_session(&self, session_id: &str) -> Result<(), SessionServiceError> {
        self.delete_managed_session(session_id, false).await
    }

    /// 批量删除会话：按输入顺序逐个删除，单个失败不阻断其余删除；
    /// 返回成功 ID 与失败 ID/错误文案清单。`force` 透传给租约抢占逻辑。
    pub async fn delete_sessions(
        &self,
        session_ids: &[String],
        force: bool,
    ) -> DeleteSessionsResult {
        let mut result = DeleteSessionsResult::default();
        for session_id in session_ids {
            match self.delete_managed_session(session_id, force).await {
                Ok(()) => result.deleted.push(session_id.clone()),
                Err(error) => result.failed.push(DeleteSessionFailure {
                    id: session_id.clone(),
                    error: error.to_string(),
                }),
            }
        }
        result
    }

    /// 清理从未产生对话活动的新建会话：仅含 `session.created` / `mode.switched`
    /// 事件时在同会话管理队列与租约内关闭事件句柄、销毁目录并释放租约，返回 `true`；
    /// 出现其他事件（用户输入、改名、归档等）返回 `false` 并保留会话与原有长期租约。
    pub async fn discard_empty_session(
        &self,
        session_id: &str,
    ) -> Result<bool, SessionServiceError> {
        let (_, removed) = self
            .with_session_management_by_id(session_id, false, async |current| {
                let events = current.events().load().await?;
                let has_activity = events.iter().any(|record| {
                    !matches!(
                        record.event,
                        Event::SessionCreated { .. } | Event::ModeSwitched { .. }
                    )
                });
                if has_activity {
                    return Ok(false);
                }
                current.events().close().await;
                self.sessions.delete(session_id).await?;
                self.forget_approved_scopes(session_id);
                self.forget_session_overlays(session_id);
                self.forget_session_tasks(session_id);
                Ok(true)
            })
            .await?;
        if removed {
            self.release_session_lease(session_id).await;
        }
        Ok(removed)
    }

    /// 订阅会话实时事件流；回调在事件落盘后按追加顺序送达。
    /// 返回的 `EventSubscription` 调用 `unsubscribe()` 或 drop 即退订。
    pub fn subscribe_events<F>(&self, session: &Session, listener: F) -> EventSubscription
    where
        F: Fn(&EventRecord) + Send + Sync + 'static,
    {
        session.events().subscribe(listener)
    }

    /// 按序回读原始事件副本，可按 `seq` 闭区间过滤（`from_seq`/`to_seq`）。
    pub async fn read_events(
        &self,
        session: &Session,
        options: EventReadOptions,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read(options).await?)
    }

    /// 向上翻页回读原始事件：`before_seq` 不含该 `seq`，缺省为流末尾；
    /// limit 缺省 200、clamp 到 `1..=500`，返回页按 `seq` 升序。
    pub async fn read_events_page(
        &self,
        session: &Session,
        options: EventPageOptions,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read_page(options).await?)
    }

    /// 读取输入替换折叠后的生效对话事件（保留原始 `seq`，不返回水位）。
    pub async fn read_conversation_events(
        &self,
        session: &Session,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read_conversation().await?.events)
    }

    /// 先折叠整条对话，再按原始 `seq` 取 `before_seq` 之前最近 `limit` 条，
    /// 返回折叠事件页与 `revision_seq` / `last_seq` 水位；limit 缺省 200、clamp 到 `1..=500`。
    pub async fn read_conversation_events_page(
        &self,
        session: &Session,
        options: EventPageOptions,
    ) -> Result<ConversationEventsPage, SessionServiceError> {
        let folded = session.events().read_conversation().await?;
        let limit = options
            .limit
            .unwrap_or(DEFAULT_CONVERSATION_PAGE_LIMIT)
            .clamp(1, MAX_CONVERSATION_PAGE_LIMIT);
        let before_seq = options
            .before_seq
            .unwrap_or_else(|| folded.last_seq.saturating_add(1));
        let end = folded
            .events
            .partition_point(|record| record.seq < before_seq);
        let start = end.saturating_sub(limit);
        Ok(ConversationEventsPage {
            events: folded.events[start..end].to_vec(),
            revision_seq: folded.revision_seq,
            last_seq: folded.last_seq,
        })
    }

    /// 列出会话元数据；`project_root` 缺省列出所有项目，按 `(updatedAt, id)` 升序。
    pub async fn list_sessions(&self, project_root: Option<&Path>) -> Vec<SessionMeta> {
        self.sessions.list(project_root).await
    }

    /// 返回项目最近活动的会话 ID；没有会话时为 `None`。
    pub async fn latest_session_id(&self, project_root: &Path) -> Option<String> {
        self.list_sessions(Some(project_root))
            .await
            .last()
            .map(|meta| meta.id.clone())
    }

    /// 分页列出项目会话：按最后活动时间倒序，支持关键词与归档过滤。
    pub async fn list_sessions_page(
        &self,
        project_root: &Path,
        options: SessionListPageOptions,
    ) -> SessionListPage {
        let limit = clamp_limit(options.limit);
        let query = normalized_query(options.query.as_deref());
        let mut all = self.sessions.list(Some(project_root)).await;
        all.retain(|meta| {
            (options.include_archived || !meta.archived)
                && (query.is_empty() || meta.title.to_lowercase().contains(&query))
        });
        all.reverse();
        paginate(all, options.cursor, limit)
    }

    /// 分页列出跨项目归档会话：按最后活动时间倒序、同时间按 ID 升序。
    pub async fn list_archived_sessions_page(
        &self,
        options: ArchivedSessionsPageOptions,
    ) -> ArchivedSessionsPage {
        let archived = self
            .sessions
            .list(None)
            .await
            .into_iter()
            .filter(|meta| meta.archived)
            .collect::<Vec<_>>();
        let mut projects = archived
            .iter()
            .map(|meta| meta.project_root.clone())
            .collect::<Vec<_>>();
        projects.sort();
        projects.dedup();

        let query = normalized_query(options.query.as_deref());
        let normalized_project = options.project_root.as_deref().map(normalize_project_root);
        let mut filtered = archived
            .into_iter()
            .filter(|meta| {
                normalized_project.as_ref().is_none_or(|project| {
                    normalize_project_root(Path::new(&meta.project_root)) == *project
                })
            })
            .filter(|meta| query.is_empty() || meta.title.to_lowercase().contains(&query))
            .collect::<Vec<_>>();
        filtered.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        let page = paginate(filtered, options.cursor, clamp_limit(options.limit));
        ArchivedSessionsPage {
            items: page.items,
            projects,
            next_cursor: page.next_cursor,
        }
    }
}

fn clamp_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_PAGE_LIMIT).clamp(1, MAX_PAGE_LIMIT)
}

fn normalized_query(query: Option<&str>) -> String {
    query.unwrap_or_default().trim().to_lowercase()
}

fn paginate(items: Vec<SessionMeta>, cursor: Option<usize>, limit: usize) -> SessionListPage {
    let offset = cursor.unwrap_or(0);
    let total = items.len();
    let page_items = items
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect::<Vec<_>>();
    let next = offset.saturating_add(page_items.len());
    SessionListPage {
        items: page_items,
        next_cursor: (next < total).then_some(next),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::time::Duration;

    use tokio::sync::{mpsc, oneshot};

    use super::*;
    use crate::events::UserInputPayload;
    use crate::session::NewEvent;

    #[test]
    fn error_display_and_source_match_contract() {
        assert_eq!(
            SessionServiceError::FullSessionIdRequired.to_string(),
            "A full session ID is required"
        );
        assert!(
            SessionServiceError::FullSessionIdRequired
                .source()
                .is_none()
        );
        let error = SessionServiceError::SessionNotArchived;
        assert_eq!(error.to_string(), "Session is not archived");
        assert!(error.source().is_none());
        let error = SessionServiceError::from(SessionManagerError::InvalidSessionId);
        assert_eq!(error.to_string(), "Invalid session id");
        assert!(error.source().is_some());
        for (error, message) in [
            (
                SessionServiceError::LeaseRequired,
                "Session lease is required",
            ),
            (
                SessionServiceError::LeaseHeartbeatFailed,
                "Session lease heartbeat failed; reopen the session to continue",
            ),
        ] {
            assert_eq!(error.to_string(), message);
            assert!(error.source().is_none());
        }
        let error = SessionServiceError::from(SessionLeaseError::Io(std::io::Error::other("disk")));
        assert_eq!(error.to_string(), "disk");
        assert!(error.source().is_some());
        let error = SessionServiceError::from(AttachmentStoreError::InvalidAttachmentId);
        assert_eq!(error.to_string(), "Invalid attachment id");
        assert!(error.source().is_some());
        let error = SessionServiceError::SessionBusy;
        assert_eq!(error.to_string(), "Session is busy");
        assert!(error.source().is_none());
        let error = SessionServiceError::PlanSpec("Spec goal is required".to_owned());
        assert_eq!(error.to_string(), "Spec goal is required");
        assert!(error.source().is_none());
    }

    #[test]
    fn clamp_limit_defaults_and_clamps_to_contract_range() {
        assert_eq!(clamp_limit(None), 50);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(1)), 1);
        assert_eq!(clamp_limit(Some(100)), 100);
        assert_eq!(clamp_limit(Some(101)), 100);
        assert_eq!(clamp_limit(Some(usize::MAX)), 100);
    }

    #[tokio::test]
    async fn management_queue_serializes_same_session_and_allows_other_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let service = Arc::new(SessionService::new(temp.path().join("data")));
        let project_root = temp.path().join("project");
        let mut first_handle = service
            .create_session(
                &project_root,
                CreateSessionOptions {
                    id: Some("queue-session".to_owned()),
                    title: Some("Queue".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let mut second_handle = service
            .open_session_for_mutation("queue-session")
            .await
            .unwrap();
        let mut other_handle = service
            .create_session(
                &project_root,
                CreateSessionOptions {
                    id: Some("other-session".to_owned()),
                    title: Some("Other".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let first_service = Arc::clone(&service);
        let first = tokio::spawn(async move {
            let result = first_service
                .with_session_management(&mut first_handle, false, async |session| {
                    session
                        .append(NewEvent::new(Event::UserInput {
                            payload: UserInputPayload {
                                text: "first".to_owned(),
                                images: None,
                                replaces_input_seq: None,
                            },
                        }))
                        .await?;
                    let _ = entered_tx.send(());
                    let _ = release_rx.await;
                    Ok(())
                })
                .await;
            result?;
            Ok::<Session, SessionServiceError>(first_handle)
        });
        tokio::time::timeout(Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();

        let (second_entered_tx, mut second_entered_rx) = mpsc::unbounded_channel();
        let second_service = Arc::clone(&service);
        let second = tokio::spawn(async move {
            let seen = second_service
                .with_session_management(&mut second_handle, false, async |session| {
                    let _ = second_entered_tx.send(());
                    Ok(session.events().load().await?.len())
                })
                .await?;
            Ok::<(Session, usize), SessionServiceError>((second_handle, seen))
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(80), second_entered_rx.recv())
                .await
                .is_err()
        );

        let (other_entered_tx, other_entered_rx) = oneshot::channel();
        let other_service = Arc::clone(&service);
        let other = tokio::spawn(async move {
            other_service
                .with_session_management(&mut other_handle, false, async |session| {
                    let _ = other_entered_tx.send(session.meta().id.clone());
                    Ok(())
                })
                .await?;
            Ok::<Session, SessionServiceError>(other_handle)
        });
        let other_id = tokio::time::timeout(Duration::from_secs(2), other_entered_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(other_id, "other-session");

        release_tx.send(()).unwrap();
        let first_session = first.await.unwrap().unwrap();
        assert_eq!(first_session.events().load().await.unwrap().len(), 2);
        let (second_session, seen) = second.await.unwrap().unwrap();
        assert_eq!(seen, 2);
        assert_eq!(second_session.events().load().await.unwrap().len(), 2);
        assert_eq!(second_entered_rx.try_recv().unwrap(), ());
        let other_session = other.await.unwrap().unwrap();
        assert_eq!(other_session.events().load().await.unwrap().len(), 1);
        assert!(
            service
                .management
                .queues
                .lock()
                .unwrap()
                .values()
                .all(|weak| weak.strong_count() == 0)
        );
    }

    #[tokio::test]
    async fn session_management_active_blocks_run_until_operation_finishes() {
        let temp = tempfile::tempdir().unwrap();
        let service = Arc::new(SessionService::new(temp.path().join("data")));
        let project_root = temp.path().join("project");
        let mut manage_session = service
            .create_session(
                &project_root,
                CreateSessionOptions {
                    id: Some("manage-active".to_owned()),
                    title: Some("Manage".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let mut run_session = service.open_session("manage-active").await.unwrap();
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let manage_service = Arc::clone(&service);
        let handle = tokio::spawn(async move {
            manage_service
                .with_session_management(&mut manage_session, false, async move |_| {
                    let _ = entered_tx.send(());
                    let _ = release_rx.await;
                    Ok(())
                })
                .await?;
            Ok::<Session, SessionServiceError>(manage_session)
        });
        tokio::time::timeout(Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();

        let called = Arc::new(StdMutex::new(false));
        let called_for_run = Arc::clone(&called);
        let error = service
            .with_session_run(&mut run_session, async move |_| {
                *lock_unpoisoned(&called_for_run) = true;
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(matches!(error, SessionServiceError::SessionBusy));
        assert_eq!(error.to_string(), "Session is busy");
        assert!(error.source().is_none());
        assert!(!*lock_unpoisoned(&called));

        release_tx.send(()).unwrap();
        let managed = handle.await.unwrap().unwrap();
        assert_eq!(managed.meta().id, "manage-active");
        let value = service
            .with_session_run(&mut run_session, async |_| Ok(7))
            .await
            .unwrap();
        assert_eq!(value, 7);
    }
}
