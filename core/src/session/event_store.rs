//! 只追加的 JSONL 会话事件流（对应原 `packages/core/src/session/event-store.ts`）。
//!
//! 磁盘格式：每行一个 `EventRecord` JSON 对象，`seq` 从 1 连续递增。加载时只裁掉
//! 末尾没有换行终止的残行（崩溃恢复）并告警；完整行出现 JSON/字段/序号错误直接失败。
//! 追加成功后先进入内存序列与 OS 缓冲，再在 250ms 合并窗口或显式 `flush_durable`
//! 时 `sync_all`；写句柄空闲 5 秒自动关闭（关闭前会刷盘）。

use std::any::Any;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value as JsonValue};
use tokio::fs::{self, File, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
use tokio::task::AbortHandle;

use crate::events::{Event, EventRecord};
use crate::harness::pipeline::{PipelineEventFuture, PipelineEventSink};
use crate::support::fs_error::is_missing_path;

/// 合并刷盘窗口：崩溃最多丢失这个窗口内的事件，残行由下次加载截断。
pub const DURABLE_FLUSH_MS: u64 = 250;
/// 写句柄空闲关闭时间：常驻句柄省掉 open/close，但不让长跑进程为每个会话占着 fd。
pub const HANDLE_IDLE_MS: u64 = 5_000;

const DEFAULT_PAGE_LIMIT: usize = 200;
const MAX_PAGE_LIMIT: usize = 500;
const BACKGROUND_OUTPUT_OMITTED: &str = "[Background output omitted]";

/// 事件时间戳来源：返回形如 `2026-12-20T00:00:00.000Z` 的 ISO8601 字符串。
pub type EventClock = Arc<dyn Fn() -> String + Send + Sync>;
/// 恢复/刷盘/订阅告警回调；在状态锁外调用。
pub type EventWarningCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// 事件流存储选项（对应 TS `EventStoreOptions`）。
pub struct EventStoreOptions {
    /// 缺省为系统 UTC 时间（毫秒精度）。
    pub now: Option<EventClock>,
    /// 恢复/刷盘/监听器异常告警；缺省静默。
    pub on_recovery_warning: Option<EventWarningCallback>,
    /// 写句柄空闲关闭时间，缺省 [`HANDLE_IDLE_MS`]。
    pub handle_idle_ms: u64,
}

impl Default for EventStoreOptions {
    fn default() -> Self {
        Self {
            now: None,
            on_recovery_warning: None,
            handle_idle_ms: HANDLE_IDLE_MS,
        }
    }
}

impl EventStoreOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_now<F>(mut self, now: F) -> Self
    where
        F: Fn() -> String + Send + Sync + 'static,
    {
        self.now = Some(Arc::new(now));
        self
    }

    pub fn with_recovery_warning<F>(mut self, callback: F) -> Self
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        self.on_recovery_warning = Some(Arc::new(callback));
        self
    }

    pub fn with_handle_idle_ms(mut self, handle_idle_ms: u64) -> Self {
        self.handle_idle_ms = handle_idle_ms;
        self
    }
}

/// 事件流错误。Display 文案对齐原 TS 的关键报错。
#[derive(Debug)]
pub enum EventStoreError {
    Io(std::io::Error),
    InvalidJson {
        line: usize,
    },
    InvalidEvent {
        line: usize,
        message: String,
    },
    InvalidSequence {
        line: usize,
        expected: u64,
        received: u64,
    },
    Serialize(String),
}

impl fmt::Display for EventStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::InvalidJson { line } => write!(formatter, "Invalid event JSON at line {line}"),
            Self::InvalidEvent { line, message } => {
                write!(formatter, "Invalid event at line {line}: {message}")
            }
            Self::InvalidSequence {
                line,
                expected,
                received,
            } => write!(
                formatter,
                "Invalid event sequence at line {line}: expected {expected}, received {received}"
            ),
            Self::Serialize(message) => write!(formatter, "Failed to serialize event: {message}"),
        }
    }
}

impl std::error::Error for EventStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for EventStoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// 待追加事件：不含 `seq` 与强制 `ts`（对应 TS `NewEvent`）。
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub corr: Option<String>,
    pub ts: Option<String>,
    pub event: Event,
}

impl NewEvent {
    pub fn new(event: Event) -> Self {
        Self {
            corr: None,
            ts: None,
            event,
        }
    }

    pub fn with_corr(mut self, corr: impl Into<String>) -> Self {
        self.corr = Some(corr.into());
        self
    }

    pub fn with_ts(mut self, ts: impl Into<String>) -> Self {
        self.ts = Some(ts.into());
        self
    }
}

/// `read` 的范围过滤选项（含端点）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventReadOptions {
    pub from_seq: Option<u64>,
    pub to_seq: Option<u64>,
}

/// `read_page` 尾部翻页选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventPageOptions {
    /// 不含该 `seq` 的上界；缺省为流末尾。
    pub before_seq: Option<u64>,
    /// 返回条数，clamp 到 1..=500，缺省 200。
    pub limit: Option<usize>,
}

/// 折叠输入替换后的对话事件页（对应 TS `ConversationEventsPage`）。
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationEventsPage {
    pub events: Vec<EventRecord>,
    /// 最近一次输入替换事件的 `seq`；从未替换时为 0。
    pub revision_seq: u64,
    /// 原始事件流末尾 `seq`，不受分页影响。
    pub last_seq: u64,
}

struct Inner {
    path: PathBuf,
    now: EventClock,
    on_recovery_warning: Option<EventWarningCallback>,
    handle_idle_ms: u64,
    state: Mutex<State>,
    last_seq: AtomicU64,
    listeners: StdMutex<ListenerTable>,
}

struct State {
    events: Arc<Vec<EventRecord>>,
    loaded: bool,
    dirty: bool,
    /// 当前完整 JSONL 的字节长度，用于追加写失败时截回原大小。
    file_len: u64,
    handle: Option<File>,
    handle_timer: Option<AbortHandle>,
    handle_generation: u64,
    flush_timer: Option<AbortHandle>,
    flush_generation: u64,
}

impl State {
    fn new() -> Self {
        Self {
            events: Arc::new(Vec::new()),
            loaded: false,
            dirty: false,
            file_len: 0,
            handle: None,
            handle_timer: None,
            handle_generation: 0,
            flush_timer: None,
            flush_generation: 0,
        }
    }
}

type EventListener = Arc<dyn Fn(&EventRecord) + Send + Sync>;

#[derive(Default)]
struct ListenerTable {
    next_id: u64,
    entries: Vec<(u64, EventListener)>,
}

/// JSONL 事件流存储句柄（`Clone` 共享同一状态与监听器表）。
#[derive(Clone)]
pub struct EventStore {
    inner: Arc<Inner>,
}

impl fmt::Debug for EventStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EventStore")
            .field("path", &self.inner.path)
            .finish_non_exhaustive()
    }
}

/// 事件订阅句柄：可显式幂等退订，`Drop` 时自动退订。
pub struct EventSubscription {
    inner: Weak<Inner>,
    id: u64,
}

impl EventSubscription {
    /// 退订；重复调用安全。
    pub fn unsubscribe(&self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let mut table = lock_unpoisoned(&inner.listeners);
        table.entries.retain(|(entry_id, _)| *entry_id != self.id);
    }
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        self.unsubscribe();
    }
}

impl EventStore {
    /// 以缺省选项创建（懒加载，首次读写时才触盘）。
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_options(path, EventStoreOptions::default())
    }

    pub fn with_options(path: impl Into<PathBuf>, options: EventStoreOptions) -> Self {
        let EventStoreOptions {
            now,
            on_recovery_warning,
            handle_idle_ms,
        } = options;
        let now = now.unwrap_or_else(|| Arc::new(current_iso8601) as EventClock);
        Self {
            inner: Arc::new(Inner {
                path: path.into(),
                now,
                on_recovery_warning,
                handle_idle_ms,
                state: Mutex::new(State::new()),
                last_seq: AtomicU64::new(0),
                listeners: StdMutex::new(ListenerTable::default()),
            }),
        }
    }

    /// 当前最后一条事件的 `seq`（空会话或尚未加载时为 `0`）。
    pub fn last_seq(&self) -> u64 {
        self.inner.last_seq.load(Ordering::Acquire)
    }

    /// 懒加载并返回共享只读事件序列。
    pub async fn load(&self) -> Result<Arc<Vec<EventRecord>>, EventStoreError> {
        let mut warnings = Vec::new();
        let outcome = {
            let mut state = self.inner.state.lock().await;
            match load_locked(&self.inner, &mut state, &mut warnings).await {
                Ok(()) => Ok(Arc::clone(&state.events)),
                Err(error) => Err(error),
            }
        };
        self.inner.emit_warnings(&warnings);
        outcome
    }

    /// 重新从磁盘加载（清空内存事件与 `last_seq`），保留监听器与刷盘状态。
    pub async fn reload(&self) -> Result<Arc<Vec<EventRecord>>, EventStoreError> {
        let mut warnings = Vec::new();
        let outcome = {
            let mut state = self.inner.state.lock().await;
            state.events = Arc::new(Vec::new());
            state.loaded = false;
            state.file_len = 0;
            // 重载可能面对被外部替换/截断的文件；丢弃旧句柄，后续追加重新按路径打开。
            discard_handle_locked(&mut state);
            self.inner.last_seq.store(0, Ordering::Release);
            match load_locked(&self.inner, &mut state, &mut warnings).await {
                Ok(()) => Ok(Arc::clone(&state.events)),
                Err(error) => Err(error),
            }
        };
        self.inner.emit_warnings(&warnings);
        outcome
    }

    /// 追加一条事件：自动分配连续 `seq` 与缺省 `ts`，序列化写入 JSONL 后再进入内存并通知订阅者。
    pub async fn append(&self, input: NewEvent) -> Result<EventRecord, EventStoreError> {
        let mut warnings = Vec::new();
        let outcome = {
            let mut state = self.inner.state.lock().await;
            append_locked(&self.inner, &mut state, input, &mut warnings).await
        };
        self.inner.emit_warnings(&warnings);
        let record = outcome?;
        self.inner.notify_listeners(&record);
        Ok(record)
    }

    /// 立即把已写入的事件 `sync_all` 到磁盘；没有待刷数据时为空操作，可重复调用。
    pub async fn flush_durable(&self) -> Result<(), EventStoreError> {
        let mut state = self.inner.state.lock().await;
        flush_locked(&self.inner, &mut state).await
    }

    /// 关闭写句柄并尽力刷盘；可重复调用，之后继续追加会重新打开句柄。
    pub async fn close(&self) {
        let mut state = self.inner.state.lock().await;
        close_locked(&self.inner, &mut state).await;
    }

    /// 订阅实时事件；回调在事件成功写入并进入内存序列后按追加次序调用。
    #[must_use = "dropping the subscription immediately unsubscribes the listener"]
    pub fn subscribe<F>(&self, listener: F) -> EventSubscription
    where
        F: Fn(&EventRecord) + Send + Sync + 'static,
    {
        let mut table = lock_unpoisoned(&self.inner.listeners);
        table.next_id = table.next_id.wrapping_add(1);
        let id = table.next_id;
        table.entries.push((id, Arc::new(listener)));
        EventSubscription {
            inner: Arc::downgrade(&self.inner),
            id,
        }
    }

    /// 共享只读事件快照（零拷贝）；后续追加可能触发写时复制，不应长期持有当作稳定序列。
    pub async fn snapshot(&self) -> Result<Arc<Vec<EventRecord>>, EventStoreError> {
        self.load().await
    }

    /// 读取事件副本，可按 `seq` 闭区间过滤。
    pub async fn read(
        &self,
        options: EventReadOptions,
    ) -> Result<Vec<EventRecord>, EventStoreError> {
        let events = self.load().await?;
        Ok(events
            .iter()
            .filter(|record| {
                options
                    .from_seq
                    .is_none_or(|from_seq| record.seq >= from_seq)
                    && options.to_seq.is_none_or(|to_seq| record.seq <= to_seq)
            })
            .cloned()
            .collect())
    }

    /// 按顺序折叠输入替换，保留生效对话事件的原始 `seq`。
    pub async fn read_conversation(&self) -> Result<ConversationEventsPage, EventStoreError> {
        let events = self.load().await?;
        Ok(fold_conversation(&events))
    }

    /// 取 `before_seq` 之前最近的 `limit` 条事件（不含该 `seq`），按 `seq` 升序返回。
    pub async fn read_page(
        &self,
        options: EventPageOptions,
    ) -> Result<Vec<EventRecord>, EventStoreError> {
        let events = self.load().await?;
        let limit = options
            .limit
            .unwrap_or(DEFAULT_PAGE_LIMIT)
            .clamp(1, MAX_PAGE_LIMIT);
        let last_seq = events.last().map_or(0, |record| record.seq);
        let before_seq = options.before_seq.unwrap_or(last_seq.saturating_add(1));
        // load 已校验 seq 从 1 连续，因此 seq 与下标一一对应，直接按窗口截取。
        let end_index = before_seq.saturating_sub(1).min(events.len() as u64) as usize;
        let start_index = end_index.saturating_sub(limit);
        Ok(events[start_index..end_index].to_vec())
    }
}

impl PipelineEventSink for EventStore {
    fn last_seq(&self) -> u64 {
        EventStore::last_seq(self)
    }

    fn append<'a>(&'a self, corr: Option<String>, event: Event) -> PipelineEventFuture<'a> {
        Box::pin(async move {
            EventStore::append(
                self,
                NewEvent {
                    corr,
                    ts: None,
                    event,
                },
            )
            .await
            .map_err(|error| error.to_string())
        })
    }
}

impl Inner {
    fn warn(&self, message: &str) {
        if let Some(callback) = &self.on_recovery_warning {
            callback(message);
        }
    }

    fn emit_warnings(&self, warnings: &[String]) {
        for warning in warnings {
            self.warn(warning);
        }
    }

    fn notify_listeners(&self, record: &EventRecord) {
        let listeners: Vec<_> = {
            let table = lock_unpoisoned(&self.listeners);
            table
                .entries
                .iter()
                .map(|(_, listener)| Arc::clone(listener))
                .collect()
        };
        for listener in listeners {
            // 订阅方（IPC 推送等）panic 不能让已落盘的 append 失败：调用方会误以为事件没写成。
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| listener(record))) {
                self.warn(&format!(
                    "Event listener failed after appending seq {}: {}",
                    record.seq,
                    panic_message(payload)
                ));
            }
        }
    }
}

async fn load_locked(
    inner: &Arc<Inner>,
    state: &mut State,
    warnings: &mut Vec<String>,
) -> Result<(), EventStoreError> {
    if state.loaded {
        return Ok(());
    }
    let path = &inner.path;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).await?;
    }
    let mut bytes = match fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if is_missing_path(&error) => {
            state.events = Arc::new(Vec::new());
            state.file_len = 0;
            inner.last_seq.store(0, Ordering::Release);
            state.loaded = true;
            return Ok(());
        }
        Err(error) => return Err(EventStoreError::Io(error)),
    };
    let complete_len = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    if complete_len != bytes.len() {
        let discarded = bytes.len() - complete_len;
        // 句柄还开着时先丢弃，再截断并重新加载。
        discard_handle_locked(state);
        let file = OpenOptions::new().write(true).open(path).await?;
        file.set_len(complete_len as u64).await?;
        drop(file);
        bytes.truncate(complete_len);
        warnings.push(format!(
            "Truncated {discarded} incomplete trailing event bytes in {}",
            path.display()
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut parsed = Vec::new();
    for (index, line) in text.split('\n').filter(|line| !line.is_empty()).enumerate() {
        let line_number = index + 1;
        let raw: JsonValue = serde_json::from_str(line)
            .map_err(|_| EventStoreError::InvalidJson { line: line_number })?;
        let record: EventRecord =
            serde_json::from_value(raw).map_err(|error| EventStoreError::InvalidEvent {
                line: line_number,
                message: error.to_string(),
            })?;
        let expected = line_number as u64;
        if record.seq != expected {
            return Err(EventStoreError::InvalidSequence {
                line: line_number,
                expected,
                received: record.seq,
            });
        }
        parsed.push(record);
    }
    let last_seq = parsed.last().map_or(0, |record| record.seq);
    state.file_len = bytes.len() as u64;
    state.events = Arc::new(parsed);
    inner.last_seq.store(last_seq, Ordering::Release);
    state.loaded = true;
    Ok(())
}

async fn append_locked(
    inner: &Arc<Inner>,
    state: &mut State,
    input: NewEvent,
    warnings: &mut Vec<String>,
) -> Result<EventRecord, EventStoreError> {
    load_locked(inner, state, warnings).await?;
    let seq = state.events.last().map_or(0, |record| record.seq) + 1;
    let ts = input.ts.unwrap_or_else(|| (inner.now)());
    let mut record = EventRecord {
        seq,
        ts,
        corr: input.corr,
        event: input.event,
    };
    omit_background_content(&mut record.event);
    let mut line = serde_json::to_string(&record)
        .map_err(|error| EventStoreError::Serialize(error.to_string()))?;
    line.push('\n');

    if state.handle.is_none() {
        let handle = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&inner.path)
            .await?;
        state.handle = Some(handle);
    }
    touch_handle_locked(inner, state);
    let before_len = state.file_len;
    let write_result = async {
        let handle = state
            .handle
            .as_mut()
            .expect("append handle was opened above");
        handle.write_all(line.as_bytes()).await?;
        // Tokio `File` 内部带缓冲：`flush()` 会等待后台写线程真正把本行写入 OS，
        // 否则 append 返回后订阅者或另一个进程可能还看不到/写失败也会被推迟到后面。
        handle.flush().await
    }
    .await;
    if let Err(error) = write_result {
        discard_handle_locked(state);
        if let Err(rollback_error) = rollback_append(inner, before_len).await {
            warnings.push(format!(
                "Failed to roll back incomplete event append in {}: {rollback_error}",
                inner.path.display()
            ));
        }
        return Err(EventStoreError::Io(error));
    }
    state.file_len = before_len + line.len() as u64;
    Arc::make_mut(&mut state.events).push(record.clone());
    inner.last_seq.store(seq, Ordering::Release);
    mark_dirty_locked(inner, state);
    Ok(record)
}

async fn rollback_append(inner: &Inner, target_len: u64) -> std::io::Result<()> {
    match OpenOptions::new().write(true).open(&inner.path).await {
        Ok(file) => {
            file.set_len(target_len).await?;
            file.sync_all().await?;
            drop(file);
            Ok(())
        }
        Err(error) if is_missing_path(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

async fn flush_locked(inner: &Arc<Inner>, state: &mut State) -> Result<(), EventStoreError> {
    if !state.dirty {
        return Ok(());
    }
    state.dirty = false;
    cancel_flush_timer(state);
    let sync_result = if let Some(handle) = state.handle.as_ref() {
        handle.sync_all().await
    } else {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .open(&inner.path)
            .await
        {
            Ok(file) => {
                let result = file.sync_all().await;
                drop(file);
                result
            }
            Err(error) => Err(error),
        }
    };
    if let Err(error) = sync_result {
        state.dirty = true;
        return Err(EventStoreError::Io(error));
    }
    Ok(())
}

async fn close_locked(inner: &Arc<Inner>, state: &mut State) {
    cancel_flush_timer(state);
    if state.dirty {
        // 对齐 TS `close()`：关闭路径尽力刷盘，刷盘失败不向调用方抛出。
        let _ = flush_locked(inner, state).await;
    }
    discard_handle_locked(state);
}

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "listener panicked".to_owned()
    }
}

fn cancel_flush_timer(state: &mut State) {
    if let Some(timer) = state.flush_timer.take() {
        timer.abort();
    }
    state.flush_generation = state.flush_generation.wrapping_add(1);
}

fn discard_handle_locked(state: &mut State) {
    if let Some(timer) = state.handle_timer.take() {
        timer.abort();
    }
    state.handle_generation = state.handle_generation.wrapping_add(1);
    state.handle = None;
}

fn mark_dirty_locked(inner: &Arc<Inner>, state: &mut State) {
    state.dirty = true;
    if state.flush_timer.is_some() {
        return;
    }
    state.flush_generation = state.flush_generation.wrapping_add(1);
    let generation = state.flush_generation;
    let weak = Arc::downgrade(inner);
    let task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(DURABLE_FLUSH_MS)).await;
        let Some(inner) = weak.upgrade() else {
            return;
        };
        run_flush_timer(inner, generation).await;
    });
    state.flush_timer = Some(task.abort_handle());
}

fn touch_handle_locked(inner: &Arc<Inner>, state: &mut State) {
    if let Some(timer) = state.handle_timer.take() {
        timer.abort();
    }
    state.handle_generation = state.handle_generation.wrapping_add(1);
    let generation = state.handle_generation;
    let idle_ms = inner.handle_idle_ms;
    let weak = Arc::downgrade(inner);
    let task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(idle_ms)).await;
        let Some(inner) = weak.upgrade() else {
            return;
        };
        run_idle_timer(inner, generation).await;
    });
    state.handle_timer = Some(task.abort_handle());
}

async fn run_flush_timer(inner: Arc<Inner>, generation: u64) {
    let mut state = inner.state.lock().await;
    if state.flush_generation != generation {
        return;
    }
    state.flush_timer = None;
    if !state.dirty {
        return;
    }
    let result = flush_locked(&inner, &mut state).await;
    drop(state);
    if let Err(error) = result {
        inner.warn(&format!(
            "Failed to flush {}: {error}",
            inner.path.display()
        ));
    }
}

async fn run_idle_timer(inner: Arc<Inner>, generation: u64) {
    let mut state = inner.state.lock().await;
    if state.handle_generation != generation {
        return;
    }
    state.handle_timer = None;
    close_locked(&inner, &mut state).await;
}

fn is_background_tool(tool: &str) -> bool {
    matches!(tool, "background_start" | "background_send")
}

fn background_send_arguments(args: &JsonValue) -> JsonValue {
    let mut stored = Map::new();
    if let Some(task_id) = args.as_object().and_then(|object| object.get("taskId")) {
        stored.insert("taskId".to_owned(), task_id.clone());
    }
    JsonValue::Object(stored)
}

fn stored_arguments(tool: &str, args: JsonValue) -> JsonValue {
    match tool {
        "background_start" => JsonValue::Object(Map::new()),
        "background_send" => background_send_arguments(&args),
        _ => args,
    }
}

/// 后台任务相关参数（命令/输入）与日志不进入持久化事件。
fn omit_background_content(event: &mut Event) {
    match event {
        Event::LlmResponse { payload } => {
            for call in &mut payload.tool_calls {
                let Some(object) = call.as_object_mut() else {
                    continue;
                };
                let Some(name) = object
                    .get("name")
                    .and_then(JsonValue::as_str)
                    .map(str::to_owned)
                else {
                    continue;
                };
                if !is_background_tool(&name) {
                    continue;
                }
                let stored = if name == "background_start" {
                    JsonValue::Object(Map::new())
                } else {
                    let args = object.get("arguments").cloned().unwrap_or(JsonValue::Null);
                    background_send_arguments(&args)
                };
                object.insert("arguments".to_owned(), stored);
            }
        }
        Event::ToolCall { payload } => {
            let args = std::mem::replace(&mut payload.args, JsonValue::Null);
            payload.args = stored_arguments(&payload.tool, args);
        }
        Event::ApprovalRequested { payload } => {
            let tool = payload.tool.clone();
            let args = std::mem::replace(&mut payload.args, JsonValue::Null);
            payload.args = stored_arguments(&tool, args);
            if is_background_tool(&tool) {
                payload.reason = format!("Tool requires approval: {tool}");
            }
        }
        Event::ApprovalReviewed { payload } => {
            if is_background_tool(&payload.tool) {
                payload.reason = "Background command review".to_owned();
            }
        }
        Event::ToolResult { payload } if payload.tool == "background_logs" && !payload.is_error => {
            payload.result = BACKGROUND_OUTPUT_OMITTED.to_owned();
        }
        _ => {}
    }
}

fn fold_conversation(records: &[EventRecord]) -> ConversationEventsPage {
    let mut events: Vec<EventRecord> = Vec::new();
    let mut revision_seq = 0;
    for event in records {
        if let Event::UserInput { payload } = &event.event
            && let Some(target_seq) = payload.replaces_input_seq
        {
            let mut index = events.len() as isize - 1;
            while index >= 0 && events[index as usize].seq > target_seq {
                index -= 1;
            }
            if index >= 0 {
                let index = index as usize;
                let target = &events[index];
                if target.seq == target_seq && matches!(target.event, Event::UserInput { .. }) {
                    events.truncate(index);
                }
            }
            revision_seq = event.seq;
        }
        events.push(event.clone());
    }
    ConversationEventsPage {
        events,
        revision_seq,
        last_seq: records.last().map_or(0, |record| record.seq),
    }
}

pub(crate) fn current_iso8601() -> String {
    format_iso8601(SystemTime::now())
}

pub(crate) fn format_iso8601(now: SystemTime) -> String {
    let elapsed = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = elapsed.as_secs();
    let milliseconds = elapsed.subsec_millis();
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milliseconds:03}Z")
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    use super::*;
    use crate::events::{
        ApprovalRequestedPayload, ApprovalReviewedPayload, LlmResponsePayload, ReviewDecision,
        Risk, ToolCallPayload, ToolResultPayload, Usage, UserInputPayload,
    };

    fn user_input(text: &str) -> Event {
        Event::UserInput {
            payload: UserInputPayload {
                text: text.to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        }
    }

    #[test]
    fn options_constants_and_errors_match_contract() {
        assert_eq!(DURABLE_FLUSH_MS, 250);
        assert_eq!(HANDLE_IDLE_MS, 5_000);
        assert_eq!(EventStoreOptions::default().handle_idle_ms, 5_000);
        let options = EventStoreOptions::new()
            .with_handle_idle_ms(20)
            .with_now(|| "2026-12-20T00:00:00.000Z".to_owned());
        assert_eq!(options.handle_idle_ms, 20);
        assert_eq!((options.now.unwrap())(), "2026-12-20T00:00:00.000Z");

        assert_eq!(
            EventStoreError::InvalidJson { line: 2 }.to_string(),
            "Invalid event JSON at line 2"
        );
        assert_eq!(
            EventStoreError::InvalidSequence {
                line: 2,
                expected: 2,
                received: 3,
            }
            .to_string(),
            "Invalid event sequence at line 2: expected 2, received 3"
        );
        assert_eq!(
            EventStoreError::InvalidEvent {
                line: 1,
                message: "bad".into(),
            }
            .to_string(),
            "Invalid event at line 1: bad"
        );
    }

    #[test]
    fn omit_background_content_masks_sensitive_payloads() {
        let mut response = Event::LlmResponse {
            payload: LlmResponsePayload {
                text: String::new(),
                reasoning: None,
                tool_calls: vec![
                    serde_json::json!({
                        "id": "c1",
                        "name": "background_start",
                        "arguments": {"command": "secret", "cwd": "/x"},
                    }),
                    serde_json::json!({
                        "id": "c2",
                        "name": "background_send",
                        "arguments": {"taskId": "task-1", "input": "private-input"},
                    }),
                    serde_json::json!({
                        "id": "c3",
                        "name": "background_send",
                        "arguments": {"input": "no-task"},
                    }),
                    serde_json::json!({
                        "id": "c4",
                        "name": "read",
                        "arguments": {"path": "README.md"},
                    }),
                    serde_json::json!({"id": "c5", "name": 7, "arguments": {"x": 1}}),
                    serde_json::json!("not-an-object"),
                ],
                consumed_task_ids: None,
                usage: Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                },
                stop_reason: "tool_use".into(),
            },
        };
        omit_background_content(&mut response);
        let Event::LlmResponse { payload } = response else {
            unreachable!();
        };
        assert_eq!(payload.tool_calls[0]["arguments"], serde_json::json!({}));
        assert_eq!(
            payload.tool_calls[1]["arguments"],
            serde_json::json!({"taskId": "task-1"})
        );
        assert_eq!(payload.tool_calls[2]["arguments"], serde_json::json!({}));
        assert_eq!(
            payload.tool_calls[3]["arguments"],
            serde_json::json!({"path": "README.md"})
        );
        assert_eq!(
            payload.tool_calls[4]["arguments"],
            serde_json::json!({"x": 1})
        );
        assert_eq!(payload.tool_calls[5], serde_json::json!("not-an-object"));
        assert!(
            !serde_json::to_string(&payload.tool_calls)
                .unwrap()
                .contains("secret")
        );

        let mut tool_call = Event::ToolCall {
            payload: ToolCallPayload {
                tool: "background_start".into(),
                args: serde_json::json!({"command": "private-command"}),
                tool_call_id: "call-1".into(),
            },
        };
        omit_background_content(&mut tool_call);
        let Event::ToolCall { payload } = tool_call else {
            unreachable!();
        };
        assert_eq!(payload.args, serde_json::json!({}));

        let mut approval = Event::ApprovalRequested {
            payload: ApprovalRequestedPayload {
                id: "a-1".into(),
                tool: "background_send".into(),
                args: serde_json::json!({"taskId": "task-1", "input": "private-input"}),
                reason: "private-input".into(),
                risk: None,
            },
        };
        omit_background_content(&mut approval);
        let Event::ApprovalRequested { payload } = approval else {
            unreachable!();
        };
        assert_eq!(payload.args, serde_json::json!({"taskId": "task-1"}));
        assert_eq!(payload.reason, "Tool requires approval: background_send");

        let mut normal_approval = Event::ApprovalRequested {
            payload: ApprovalRequestedPayload {
                id: "a-2".into(),
                tool: "bash".into(),
                args: serde_json::json!({"command": "rm -rf build"}),
                reason: "needs approval".into(),
                risk: None,
            },
        };
        omit_background_content(&mut normal_approval);
        let Event::ApprovalRequested { payload } = normal_approval else {
            unreachable!();
        };
        assert_eq!(payload.args, serde_json::json!({"command": "rm -rf build"}));
        assert_eq!(payload.reason, "needs approval");

        let mut reviewed = Event::ApprovalReviewed {
            payload: ApprovalReviewedPayload {
                tool: "background_start".into(),
                risk: Risk::High,
                decision: ReviewDecision::Allow,
                reason: "secret command".into(),
                model: None,
                latency_ms: None,
            },
        };
        omit_background_content(&mut reviewed);
        let Event::ApprovalReviewed { payload } = reviewed else {
            unreachable!();
        };
        assert_eq!(payload.reason, "Background command review");

        let mut normal_reviewed = Event::ApprovalReviewed {
            payload: ApprovalReviewedPayload {
                tool: "bash".into(),
                risk: Risk::High,
                decision: ReviewDecision::Deny,
                reason: "dangerous".into(),
                model: None,
                latency_ms: None,
            },
        };
        omit_background_content(&mut normal_reviewed);
        let Event::ApprovalReviewed { payload } = normal_reviewed else {
            unreachable!();
        };
        assert_eq!(payload.reason, "dangerous");

        for (tool, is_error, expected) in [
            ("background_logs", false, BACKGROUND_OUTPUT_OMITTED),
            ("background_logs", true, "error output"),
            ("bash", false, "regular output"),
        ] {
            let mut result = Event::ToolResult {
                payload: ToolResultPayload {
                    tool: tool.into(),
                    result: if tool == "background_logs" && is_error {
                        "error output".into()
                    } else if tool == "bash" {
                        "regular output".into()
                    } else {
                        "private-output".into()
                    },
                    is_error,
                    tool_call_id: "call-1".into(),
                    elapsed_ms: None,
                    spill_path: None,
                    truncated: None,
                    images: None,
                },
            };
            omit_background_content(&mut result);
            let Event::ToolResult { payload } = result else {
                unreachable!();
            };
            assert_eq!(payload.result, expected);
        }
    }

    #[tokio::test]
    async fn flush_timer_syncs_dirty_state_without_closing_handle() {
        let directory = tempfile::tempdir().unwrap();
        let store = EventStore::new(directory.path().join("stream.jsonl"));
        store
            .append(NewEvent::new(user_input("one")))
            .await
            .unwrap();
        {
            let state = store.inner.state.lock().await;
            assert!(state.dirty);
            assert!(state.handle.is_some());
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            {
                let state = store.inner.state.lock().await;
                if !state.dirty {
                    assert!(state.handle.is_some());
                    break;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "flush timer did not clear dirty state"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        store.close().await;
        let state = store.inner.state.lock().await;
        assert!(state.handle.is_none());
    }

    #[tokio::test]
    async fn idle_timer_flushes_and_closes_handle_then_reopens_on_append() {
        let directory = tempfile::tempdir().unwrap();
        let store = EventStore::with_options(
            directory.path().join("stream.jsonl"),
            EventStoreOptions::new().with_handle_idle_ms(20),
        );
        store
            .append(NewEvent::new(user_input("one")))
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            {
                let state = store.inner.state.lock().await;
                if state.handle.is_none() && !state.dirty {
                    break;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "idle timer did not close the handle and flush"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let second = store
            .append(NewEvent::new(user_input("two")))
            .await
            .unwrap();
        assert_eq!(second.seq, 2);
        store.close().await;
        let lines = std::fs::read_to_string(directory.path().join("stream.jsonl")).unwrap();
        assert_eq!(lines.lines().count(), 2);
    }

    #[tokio::test]
    async fn listener_panic_warns_without_failing_append_or_blocking_other_listeners() {
        let directory = tempfile::tempdir().unwrap();
        let warnings = Arc::new(StdMutex::new(Vec::<String>::new()));
        let collected = Arc::clone(&warnings);
        let store = EventStore::with_options(
            directory.path().join("stream.jsonl"),
            EventStoreOptions::new().with_recovery_warning(move |message| {
                collected.lock().unwrap().push(message.to_owned());
            }),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let second_calls = Arc::clone(&calls);
        let _first = store.subscribe(|_| panic!("listener boom"));
        let _second = store.subscribe(move |_| {
            second_calls.fetch_add(1, AtomicOrdering::SeqCst);
        });

        let record = store
            .append(NewEvent::new(user_input("one")))
            .await
            .unwrap();
        assert_eq!(record.seq, 1);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);
        {
            let warnings = warnings.lock().unwrap();
            assert_eq!(warnings.len(), 1);
            assert_eq!(
                warnings[0],
                "Event listener failed after appending seq 1: listener boom"
            );
        }
        store.close().await;
    }

    #[test]
    fn utc_timestamp_formats_epoch_and_known_date() {
        assert_eq!(format_iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_iso8601(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
            "2023-11-14T22:13:20.123Z"
        );
    }
}
