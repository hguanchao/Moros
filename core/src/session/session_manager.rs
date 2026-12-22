//! 本地会话存储的基础生命周期（对应原 `session/session-manager.ts` 的句柄与读写入口）。
//!
//! 布局：`<root>/sessions/<projectDirName>/<sessionId>/stream.jsonl`。
//! 本模块负责 `Session` 句柄、创建/打开/轻量打开/删除/目录定位、会话列表、前缀解析、改名、归档、刷新、自动命名判定与分叉。

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use tokio::io::AsyncReadExt;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::event_store::{
    EventStore, EventStoreError, EventStoreOptions, EventWarningCallback, NewEvent, format_iso8601,
};
use super::project_dir::{
    WorkspaceRootsError, normalize_project_root, normalize_workspace_roots, project_dir_name,
    resolve_project_path,
};
use super::session_id::{RandomBytes, SessionIdError, create_session_id_at};
use super::session_meta::{
    HEAD_WINDOW_BYTES, STATE_FILENAME, STREAM_FILENAME, SessionMeta, SessionMetaError,
    SessionState, derive_session_meta, is_valid_session_id, read_session_meta, read_session_state,
};
use super::session_title::{
    DEFAULT_SESSION_TITLE, SESSION_TITLE_LIMIT, first_line, is_js_whitespace,
    is_unnamed_session_title, sanitize_session_title,
};
use crate::events::{
    Event, EventRecord, Mode, SessionArchivedPayload, SessionCreatedPayload, SessionRenamedPayload,
};
use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::{is_exists, is_missing_path};

/// 会话管理器的时钟：返回当前系统时间，同时驱动会话 ID、元数据时间与事件时间。
pub type SessionManagerClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// `SessionManager` 选项。
#[derive(Default)]
pub struct SessionManagerOptions {
    /// 缺省为 `SystemTime::now`。
    pub now: Option<SessionManagerClock>,
    /// 会话 ID 的随机字节源；缺省走操作系统 CSPRNG。
    pub random_bytes: Option<RandomBytes>,
    /// 恢复/跳过损坏会话时的告警回调；缺省静默。
    pub on_recovery_warning: Option<EventWarningCallback>,
}

impl SessionManagerOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_now<F>(mut self, now: F) -> Self
    where
        F: Fn() -> SystemTime + Send + Sync + 'static,
    {
        self.now = Some(Arc::new(now));
        self
    }

    pub fn with_random_bytes<F>(mut self, random_bytes: F) -> Self
    where
        F: Fn(usize) -> Vec<u8> + Send + Sync + 'static,
    {
        self.random_bytes = Some(Arc::new(random_bytes));
        self
    }

    pub fn with_recovery_warning<F>(mut self, on_recovery_warning: F) -> Self
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        self.on_recovery_warning = Some(Arc::new(on_recovery_warning));
        self
    }
}

/// `create` 的会话参数；缺省值对齐 TS：`title = New session`、`mode = creator`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreateSessionOptions {
    pub mode: Option<Mode>,
    pub title: Option<String>,
    /// 显式会话 ID；缺省生成 26 位小写 ULID。
    pub id: Option<String>,
    pub forked_from: Option<String>,
    /// 文件/沙箱主根；缺省等于 `project_root`。
    pub workspace_root: Option<PathBuf>,
    /// 全部可访问根；提供时首根必须是主根（`workspace_root` 或 `project_root`）。
    pub roots: Option<Vec<PathBuf>>,
}

/// 会话管理器错误；关键文案对齐 TS。
#[derive(Debug)]
pub enum SessionManagerError {
    InvalidSessionId,
    SessionExists { id: String },
    SessionNotFound { id: String },
    AmbiguousSessionPrefix { spec: String, ids: Vec<String> },
    EmptySessionTitle,
    SessionMetadataUnavailable,
    InvalidWorkspaceRoots(WorkspaceRootsError),
    SessionId(SessionIdError),
    EventStore(EventStoreError),
    Metadata(SessionMetaError),
    Io(std::io::Error),
}

impl fmt::Display for SessionManagerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSessionId => write!(formatter, "Invalid session id"),
            Self::SessionExists { id } => write!(formatter, "Session {id} already exists"),
            Self::SessionNotFound { id } => write!(formatter, "Session {id} does not exist"),
            Self::AmbiguousSessionPrefix { spec, ids } => {
                write!(
                    formatter,
                    "Ambiguous session prefix \"{spec}\": {}",
                    ids.join(", ")
                )
            }
            Self::EmptySessionTitle => write!(formatter, "Session title must not be empty"),
            Self::SessionMetadataUnavailable => {
                write!(formatter, "Session metadata is unavailable")
            }
            Self::InvalidWorkspaceRoots(error) => error.fmt(formatter),
            Self::SessionId(error) => error.fmt(formatter),
            Self::EventStore(error) => error.fmt(formatter),
            Self::Metadata(error) => error.fmt(formatter),
            Self::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SessionManagerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidWorkspaceRoots(error) => Some(error),
            Self::SessionId(error) => Some(error),
            Self::EventStore(error) => Some(error),
            Self::Metadata(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::InvalidSessionId
            | Self::SessionExists { .. }
            | Self::SessionNotFound { .. }
            | Self::AmbiguousSessionPrefix { .. }
            | Self::EmptySessionTitle
            | Self::SessionMetadataUnavailable => None,
        }
    }
}

impl From<std::io::Error> for SessionManagerError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<WorkspaceRootsError> for SessionManagerError {
    fn from(error: WorkspaceRootsError) -> Self {
        Self::InvalidWorkspaceRoots(error)
    }
}

impl From<SessionIdError> for SessionManagerError {
    fn from(error: SessionIdError) -> Self {
        Self::SessionId(error)
    }
}

impl From<EventStoreError> for SessionManagerError {
    fn from(error: EventStoreError) -> Self {
        Self::EventStore(error)
    }
}

impl From<SessionMetaError> for SessionManagerError {
    fn from(error: SessionMetaError) -> Self {
        Self::Metadata(error)
    }
}

/// 会话分叉结果：新会话句柄与复制的非 `session.created` 事件条数。
#[derive(Debug)]
pub struct ForkResult {
    pub session: Session,
    pub copied: usize,
}

/// 单个会话的句柄：元数据快照、事件流存储与边车文件目录。
/// 克隆句柄共享同一事件流（事件、订阅、写句柄、缓存与告警），但各自持有独立的元数据快照。
#[derive(Debug, Clone)]
pub struct Session {
    meta: SessionMeta,
    events: EventStore,
    directory: PathBuf,
}

/// 会话列表项：会话目录与会话 ID（目录名即 ID）。
struct SessionDirectoryEntry {
    directory: PathBuf,
    id: String,
}

/// 列表元数据并发读取上限，对齐 TS `LIST_CONCURRENCY`。
const LIST_CONCURRENCY: usize = 8;

impl Session {
    pub fn meta(&self) -> &SessionMeta {
        &self.meta
    }

    pub fn events(&self) -> &EventStore {
        &self.events
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// 追加一条事件；seq 与缺省 ts 由事件流存储分配。
    pub async fn append(&self, event: NewEvent) -> Result<EventRecord, SessionManagerError> {
        self.events
            .append(event)
            .await
            .map_err(SessionManagerError::from)
    }
}

/// 管理本地会话存储：按项目哈希目录组织、一个会话一个目录、元数据由事件流派生。
#[derive(Clone)]
pub struct SessionManager {
    root: PathBuf,
    now: SessionManagerClock,
    random_bytes: Option<RandomBytes>,
    on_recovery_warning: EventWarningCallback,
}

impl SessionManager {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self::with_options(root, SessionManagerOptions::default())
    }

    pub fn with_options(root: impl AsRef<Path>, options: SessionManagerOptions) -> Self {
        let SessionManagerOptions {
            now,
            random_bytes,
            on_recovery_warning,
        } = options;
        let default_clock: SessionManagerClock = Arc::new(SystemTime::now);
        let default_warning: EventWarningCallback = Arc::new(|_: &str| {});
        Self {
            root: root.as_ref().to_path_buf(),
            now: now.unwrap_or(default_clock),
            random_bytes,
            on_recovery_warning: on_recovery_warning.unwrap_or(default_warning),
        }
    }

    fn sessions_root(&self) -> PathBuf {
        self.root.join("sessions")
    }

    /// 会话数据目录根（通常是 `~/.moros`）。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 创建项目目录下的新会话目录并追加 `session.created` 事件。
    pub async fn create(
        &self,
        project_root: impl AsRef<Path>,
        options: CreateSessionOptions,
    ) -> Result<Session, SessionManagerError> {
        let resolved_root = resolve_project_path(project_root.as_ref());
        let resolved_workspace = options.workspace_root.as_deref().map(resolve_project_path);
        let resolved_roots = match options.roots.as_deref() {
            Some(roots) => {
                let primary = resolved_workspace.as_deref().unwrap_or(&resolved_root);
                let normalized = normalize_workspace_roots(primary, Some(roots))?;
                Some(
                    normalized
                        .iter()
                        .map(|root| root.to_string_lossy().into_owned())
                        .collect::<Vec<_>>(),
                )
            }
            None => None,
        };
        if let Some(forked_from) = options.forked_from.as_deref()
            && !is_valid_session_id(forked_from)
        {
            return Err(SessionMetaError::InvalidMetadata {
                field: "forkedFrom",
            }
            .into());
        }

        let project_directory = self.sessions_root().join(project_dir_name(&resolved_root));
        let id = match options.id {
            Some(requested_id) => {
                self.reserve_session_directory(&project_directory, &requested_id, false)
                    .await?
            }
            None => {
                let generated = create_session_id_at((self.now)(), self.random_bytes.as_ref())?;
                self.reserve_session_directory(&project_directory, &generated, true)
                    .await?
            }
        };
        let now = format_iso8601((self.now)());
        let meta = SessionMeta {
            id,
            title: options
                .title
                .unwrap_or_else(|| DEFAULT_SESSION_TITLE.to_owned()),
            project_root: resolved_root.to_string_lossy().into_owned(),
            workspace_root: resolved_workspace.map(|path| path.to_string_lossy().into_owned()),
            roots: resolved_roots,
            created_at: now.clone(),
            updated_at: now,
            mode: options.mode.unwrap_or(Mode::Creator),
            archived: false,
            forked_from: options.forked_from,
        };
        let directory = project_directory.join(&meta.id);
        let session = Session {
            events: self.create_event_store(&directory),
            directory,
            meta,
        };
        let payload = SessionCreatedPayload {
            title: session.meta.title.clone(),
            project_root: session.meta.project_root.clone(),
            workspace_root: session.meta.workspace_root.clone(),
            roots: session.meta.roots.clone(),
            mode: session.meta.mode,
            forked_from: session.meta.forked_from.clone(),
        };
        session
            .append(NewEvent::new(Event::SessionCreated { payload }))
            .await?;
        Ok(session)
    }

    /// 打开会话：定位目录、加载事件流并从中派生完整元数据。
    pub async fn open(&self, id: &str) -> Result<Session, SessionManagerError> {
        let directory = self.locate_session_directory(id).await?;
        let events = self.create_event_store(&directory);
        let records = events.load().await?;
        let meta = derive_session_meta(id, records.as_slice())?;
        Ok(Session {
            meta,
            events,
            directory,
        })
    }

    /// 轻量打开会话：只读列表投影元数据，不加载或修复事件流。
    pub async fn open_for_mutation(&self, id: &str) -> Result<Session, SessionManagerError> {
        let directory = self.locate_session_directory(id).await?;
        let warning = self.on_recovery_warning.clone();
        let meta = read_session_meta(&directory, id, |message| warning.as_ref()(message))
            .await
            .ok_or(SessionManagerError::SessionMetadataUnavailable)?;
        Ok(Session {
            meta,
            events: self.create_event_store(&directory),
            directory,
        })
    }

    /// 删除会话：整个会话目录直接销毁，项目目录变空后 best-effort 回收。
    pub async fn delete(&self, id: &str) -> Result<(), SessionManagerError> {
        let directory = self.locate_session_directory(id).await?;
        tokio::fs::remove_dir_all(&directory).await?;
        if let Some(project_directory) = directory.parent() {
            let is_empty = match tokio::fs::read_dir(project_directory).await {
                Ok(mut entries) => matches!(entries.next_entry().await, Ok(None)),
                Err(_) => false,
            };
            if is_empty {
                let _ = tokio::fs::remove_dir(project_directory).await;
            }
        }
        Ok(())
    }

    /// 返回会话目录路径；附件、报告等边车文件都放在该目录下。
    pub async fn directory(&self, id: &str) -> Result<PathBuf, SessionManagerError> {
        self.locate_session_directory(id).await
    }

    /// 列出本地会话元数据，按 `(updatedAt, id)` 升序；损坏条目告警后跳过。
    ///
    /// `project_root` 为 `None` 时列出所有项目，否则只读取该项目哈希目录并按明文
    /// `projectRoot` 过滤哈希碰撞。
    pub async fn list(&self, project_root: Option<&Path>) -> Vec<SessionMeta> {
        let sessions_root = self.sessions_root();
        let project_directories = if let Some(project_root) = project_root {
            vec![sessions_root.join(project_dir_name(project_root))]
        } else {
            let mut entries = match tokio::fs::read_dir(&sessions_root).await {
                Ok(entries) => entries,
                Err(error) if is_missing_path(&error) => return Vec::new(),
                Err(error) => {
                    self.warn(&format!(
                        "Cannot read sessions directory {}: {error}",
                        sessions_root.display()
                    ));
                    return Vec::new();
                }
            };
            let mut directories = Vec::new();
            loop {
                match entries.next_entry().await {
                    Ok(Some(entry)) => {
                        let is_directory = match entry.file_type().await {
                            Ok(file_type) => file_type.is_dir(),
                            Err(_) => false,
                        };
                        if is_directory {
                            directories.push(sessions_root.join(entry.file_name()));
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        self.warn(&format!(
                            "Cannot read sessions directory {}: {error}",
                            sessions_root.display()
                        ));
                        return Vec::new();
                    }
                }
            }
            directories
        };

        let mut directory_entries = Vec::new();
        for project_directory in project_directories {
            let mut children = match tokio::fs::read_dir(&project_directory).await {
                Ok(children) => children,
                Err(error) if is_missing_path(&error) => continue,
                Err(error) => {
                    self.warn(&format!(
                        "Cannot read project session directory {}: {error}",
                        project_directory.display()
                    ));
                    continue;
                }
            };
            loop {
                match children.next_entry().await {
                    Ok(Some(child)) => {
                        let is_directory = match child.file_type().await {
                            Ok(file_type) => file_type.is_dir(),
                            Err(_) => false,
                        };
                        if is_directory {
                            directory_entries.push(SessionDirectoryEntry {
                                directory: project_directory.join(child.file_name()),
                                id: child.file_name().to_string_lossy().into_owned(),
                            });
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        self.warn(&format!(
                            "Cannot read project session directory {}: {error}",
                            project_directory.display()
                        ));
                        break;
                    }
                }
            }
        }

        let normalized_project_root = project_root.map(normalize_project_root);
        let results = self.read_session_metas(directory_entries).await;
        let mut metas = Vec::new();
        for meta in results.into_iter().flatten() {
            if let Some(normalized) = &normalized_project_root
                && normalize_project_root(Path::new(&meta.project_root)) != *normalized
            {
                continue;
            }
            metas.push(meta);
        }
        metas.sort_by(|left, right| {
            left.updated_at
                .cmp(&right.updated_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        metas
    }

    /// 解析会话 ID：优先精确命中目录，否则在所有会话中按唯一前缀匹配。
    pub async fn resolve_id(&self, spec: &str) -> Result<String, SessionManagerError> {
        if !is_valid_session_id(spec) {
            return Err(SessionManagerError::InvalidSessionId);
        }
        match self.locate_session_directory(spec).await {
            Ok(_) => return Ok(spec.to_owned()),
            Err(SessionManagerError::SessionNotFound { .. }) => {}
            Err(error) => return Err(error),
        }
        let mut matches = self
            .list(None)
            .await
            .into_iter()
            .filter(|meta| meta.id.starts_with(spec))
            .map(|meta| meta.id)
            .collect::<Vec<_>>();
        if matches.len() == 1 {
            return Ok(matches.remove(0));
        }
        if matches.is_empty() {
            return Err(SessionManagerError::SessionNotFound {
                id: spec.to_owned(),
            });
        }
        Err(SessionManagerError::AmbiguousSessionPrefix {
            spec: spec.to_owned(),
            ids: matches,
        })
    }

    /// 修改类操作的 ID 解析入口；当前与 `resolve_id` 相同，后续由调用侧叠加写租约。
    pub async fn resolve_id_for_mutation(&self, spec: &str) -> Result<String, SessionManagerError> {
        self.resolve_id(spec).await
    }

    /// 修改会话标题：追加 `session.renamed` 事件并更新列表投影。
    pub async fn rename(
        &self,
        session: &mut Session,
        title: &str,
    ) -> Result<(), SessionManagerError> {
        let clean = clean_session_title(title);
        if clean.is_empty() {
            return Err(SessionManagerError::EmptySessionTitle);
        }
        let event = session
            .append(NewEvent::new(Event::SessionRenamed {
                payload: SessionRenamedPayload {
                    title: clean.clone(),
                },
            }))
            .await?;
        Self::write_state(
            &session.directory,
            SessionState {
                title: Some(clean.clone()),
                archived: None,
            },
        )
        .await?;
        session.meta.title = clean;
        session.meta.updated_at = event.ts;
        Ok(())
    }

    /// 归档或取消归档会话：追加事件并更新列表投影。
    pub async fn archive(
        &self,
        session: &mut Session,
        archived: bool,
    ) -> Result<(), SessionManagerError> {
        let event = session
            .append(NewEvent::new(Event::SessionArchived {
                payload: SessionArchivedPayload { archived },
            }))
            .await?;
        Self::write_state(
            &session.directory,
            SessionState {
                title: None,
                archived: Some(archived),
            },
        )
        .await?;
        session.meta.archived = archived;
        session.meta.updated_at = event.ts;
        Ok(())
    }

    /// 重读磁盘事件流并重新派生会话元数据快照。
    pub async fn refresh(&self, session: &mut Session) -> Result<(), SessionManagerError> {
        let records = session.events.reload().await?;
        let meta = derive_session_meta(&session.meta.id, records.as_slice())?;
        session.meta = meta;
        Ok(())
    }

    /// 从源会话分叉：新会话以独立的 `session.created`（带 `forkedFrom`）开头，
    /// 复制源流 `seq <= upto_seq` 的其余事件；seq 重新编号，`ts` 与 `corr` 保留原值。
    /// 源会话不受影响；`upto_seq` 缺省复制全部，超出末序号时夹到末序号。
    pub async fn fork(
        &self,
        source: &Session,
        upto_seq: Option<u64>,
    ) -> Result<ForkResult, SessionManagerError> {
        let events = source.events.load().await?;
        let last_seq = events.last().map(|record| record.seq).unwrap_or(0);
        let limit = upto_seq.map_or(last_seq, |seq| seq.min(last_seq));
        let session = self
            .create(
                &source.meta.project_root,
                CreateSessionOptions {
                    mode: Some(source.meta.mode),
                    title: Some(format!("Fork of {}", source.meta.title)),
                    forked_from: Some(source.meta.id.clone()),
                    workspace_root: source.meta.workspace_root.as_deref().map(PathBuf::from),
                    roots: source.meta.roots.as_ref().map(|roots| {
                        roots
                            .iter()
                            .map(|root| PathBuf::from(root.as_str()))
                            .collect()
                    }),
                    ..Default::default()
                },
            )
            .await?;
        let mut copied = 0;
        for record in events
            .iter()
            .filter(|record| record.seq > 1 && record.seq <= limit)
        {
            let mut event = NewEvent::new(record.event.clone()).with_ts(record.ts.clone());
            if let Some(corr) = &record.corr {
                event = event.with_corr(corr.clone());
            }
            session.append(event).await?;
            copied += 1;
        }
        Ok(ForkResult { session, copied })
    }

    /// 会话是否可被自动命名：无显式标题投影且 created 标题是「未命名」哨兵。
    ///
    /// 读取或解析失败统一返回 `false`，宁可跳过命名也不误接管。
    pub async fn is_auto_titleable(&self, session: &Session) -> bool {
        let state = read_session_state(&session.directory).await;
        if state.title.is_some() {
            return false;
        }
        let Some(created_title) = read_created_title(&session.directory).await else {
            return false;
        };
        is_unnamed_session_title(&created_title)
    }

    async fn write_state(directory: &Path, patch: SessionState) -> Result<(), SessionManagerError> {
        let current = read_session_state(directory).await;
        let merged = SessionState {
            title: patch.title.or(current.title),
            archived: patch.archived.or(current.archived),
        };
        let mut content = serde_json::to_string(&merged)
            .map_err(|error| SessionManagerError::Io(std::io::Error::other(error)))?;
        content.push('\n');
        atomic_write_file(&directory.join(STATE_FILENAME), content).await?;
        Ok(())
    }

    async fn read_session_metas(
        &self,
        entries: Vec<SessionDirectoryEntry>,
    ) -> Vec<Option<SessionMeta>> {
        if entries.is_empty() {
            return Vec::new();
        }
        let entries = Arc::new(entries);
        let cursor = Arc::new(AtomicUsize::new(0));
        let worker_count = LIST_CONCURRENCY.min(entries.len());
        let mut tasks = JoinSet::new();
        for _ in 0..worker_count {
            let entries = Arc::clone(&entries);
            let cursor = Arc::clone(&cursor);
            let warning = self.on_recovery_warning.clone();
            tasks.spawn(async move {
                let mut local = Vec::new();
                loop {
                    let index = cursor.fetch_add(1, Ordering::Relaxed);
                    let Some(entry) = entries.get(index) else {
                        break;
                    };
                    let meta = read_session_meta(&entry.directory, &entry.id, |message| {
                        warning.as_ref()(message)
                    })
                    .await;
                    local.push((index, meta));
                }
                local
            });
        }
        let mut results = vec![None; entries.len()];
        while let Some(joined) = tasks.join_next().await {
            if let Ok(local) = joined {
                for (index, meta) in local {
                    results[index] = meta;
                }
            }
        }
        results
    }

    fn warn(&self, message: &str) {
        self.on_recovery_warning.as_ref()(message);
    }

    async fn reserve_session_directory(
        &self,
        project_directory: &Path,
        requested_id: &str,
        allow_suffix: bool,
    ) -> Result<String, SessionManagerError> {
        if !is_valid_session_id(requested_id) {
            return Err(SessionManagerError::InvalidSessionId);
        }
        tokio::fs::create_dir_all(project_directory).await?;
        let mut candidate = requested_id.to_owned();
        loop {
            match tokio::fs::create_dir(project_directory.join(&candidate)).await {
                Ok(()) => return Ok(candidate),
                Err(error) if is_exists(&error) => {
                    if !allow_suffix {
                        return Err(SessionManagerError::SessionExists {
                            id: requested_id.to_owned(),
                        });
                    }
                    let suffix = Uuid::new_v4().simple().to_string();
                    candidate = format!("{requested_id}-{}", &suffix[..4]);
                }
                Err(error) => return Err(SessionManagerError::Io(error)),
            }
        }
    }

    async fn locate_session_directory(&self, id: &str) -> Result<PathBuf, SessionManagerError> {
        if !is_valid_session_id(id) {
            return Err(SessionManagerError::InvalidSessionId);
        }
        let sessions_root = self.sessions_root();
        let mut entries = match tokio::fs::read_dir(&sessions_root).await {
            Ok(entries) => entries,
            Err(error) if is_missing_path(&error) => {
                return Err(SessionManagerError::SessionNotFound { id: id.to_owned() });
            }
            Err(error) => return Err(SessionManagerError::Io(error)),
        };
        while let Some(entry) = entries.next_entry().await? {
            let is_directory = match entry.file_type().await {
                Ok(file_type) => file_type.is_dir(),
                Err(_) => false,
            };
            if !is_directory {
                continue;
            }
            let candidate = sessions_root.join(entry.file_name()).join(id);
            if let Ok(metadata) = tokio::fs::metadata(&candidate).await
                && metadata.is_dir()
            {
                return Ok(candidate);
            }
        }
        Err(SessionManagerError::SessionNotFound { id: id.to_owned() })
    }

    fn create_event_store(&self, directory: &Path) -> EventStore {
        let clock = self.now.clone();
        let warning = self.on_recovery_warning.clone();
        let options = EventStoreOptions::new()
            .with_now(move || format_iso8601((clock)()))
            .with_recovery_warning(move |message| warning.as_ref()(message));
        EventStore::with_options(directory.join(STREAM_FILENAME), options)
    }
}

/// 只读流首行取 `session.created` 标题；缺失、损坏或首事件不是 created 时返回 `None`。
async fn read_created_title(directory: &Path) -> Option<String> {
    let file = tokio::fs::File::open(directory.join(STREAM_FILENAME))
        .await
        .ok()?;
    let mut limited = file.take(HEAD_WINDOW_BYTES as u64);
    let mut buffer = Vec::new();
    limited.read_to_end(&mut buffer).await.ok()?;
    let head = String::from_utf8_lossy(&buffer);
    let first_line = head.split('\n').next().unwrap_or_default();
    let record = serde_json::from_str::<EventRecord>(first_line).ok()?;
    match record.event {
        Event::SessionCreated { payload } => Some(payload.title),
        _ => None,
    }
}

/// 改名标题清洗，严格对齐 TS：清洗控制字符 → 取首行并截断 60 码位 → 连续空白折叠为单个空格。
fn clean_session_title(title: &str) -> String {
    let sanitized = sanitize_session_title(title);
    let line = first_line(sanitized.as_ref(), SESSION_TITLE_LIMIT);
    let mut clean = String::with_capacity(line.len());
    let mut previous_whitespace = false;
    for character in line.chars() {
        if is_js_whitespace(character) {
            if !previous_whitespace {
                clean.push(' ');
                previous_whitespace = true;
            }
        } else {
            clean.push(character);
            previous_whitespace = false;
        }
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn options_builders_store_injected_components() {
        let fixed = UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
        let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
        let warnings_for_callback = warnings.clone();
        let options = SessionManagerOptions::new()
            .with_now(move || fixed)
            .with_random_bytes(|length| vec![9u8; length])
            .with_recovery_warning(move |message| {
                warnings_for_callback
                    .lock()
                    .unwrap()
                    .push(message.to_owned());
            });
        assert_eq!((options.now.as_ref().unwrap())(), fixed);
        let random = options.random_bytes.as_ref().unwrap();
        assert_eq!(random.as_ref()(4), vec![9u8; 4]);
        (options.on_recovery_warning.as_ref().unwrap())("warning");
        assert_eq!(warnings.lock().unwrap().as_slice(), ["warning"]);
    }

    #[test]
    fn error_display_matches_contract_messages() {
        assert_eq!(
            SessionManagerError::InvalidSessionId.to_string(),
            "Invalid session id"
        );
        assert_eq!(
            SessionManagerError::SessionExists {
                id: "abc".to_owned()
            }
            .to_string(),
            "Session abc already exists"
        );
        assert_eq!(
            SessionManagerError::SessionNotFound {
                id: "abc".to_owned()
            }
            .to_string(),
            "Session abc does not exist"
        );
        assert_eq!(
            SessionManagerError::AmbiguousSessionPrefix {
                spec: "abc".to_owned(),
                ids: vec!["abc-one".to_owned(), "abc-two".to_owned()],
            }
            .to_string(),
            "Ambiguous session prefix \"abc\": abc-one, abc-two"
        );
        assert_eq!(
            SessionManagerError::EmptySessionTitle.to_string(),
            "Session title must not be empty"
        );
        assert_eq!(
            SessionManagerError::SessionMetadataUnavailable.to_string(),
            "Session metadata is unavailable"
        );
        assert_eq!(
            SessionManagerError::InvalidWorkspaceRoots(WorkspaceRootsError::Empty).to_string(),
            "At least one workspace root is required"
        );
        assert_eq!(
            SessionManagerError::InvalidWorkspaceRoots(WorkspaceRootsError::FirstRootNotPrimary)
                .to_string(),
            "The first workspace root must be the primary workspace root"
        );
    }
}
