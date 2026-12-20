//! 后台子代理任务管理器与四个子代理任务工具。
//!
//! 对应原 `packages/core/src/tools/builtins/subagent-task.ts`：把真实子代理执行
//! 通过可注入的异步 `run` 回调交给 Core，管理器负责生命周期状态机、取消传播、
//! 16KB 行日志环（绝对字节偏移续读）、会话隔离与 8 并发 / 50 保留限制。

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::background_task::{
    empty_schema, invalid_input, logs_schema, parse_offset, parse_task_id, schema_object,
    task_id_schema,
};
use super::log_ring::LogRing;
use crate::tools::{
    Tool, ToolContext, ToolError, ToolFuture, ToolImageInput, ToolResource, ToolResult,
};

const MAX_ACTIVE_TASKS: usize = 8;
const MAX_RETAINED_TASKS: usize = 50;
const STOPPED_CONTENT: &str = "Subagent was stopped.";
const DISPOSED_MESSAGE: &str = "Subagent task manager is disposed";
const ABORTED_MESSAGE: &str = "Background subagent start aborted";

/// 子代理任务状态；序列化值对齐 TS `"running" | "exited" | "stopped" | "error"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubagentTaskStatus {
    Running,
    Exited,
    Stopped,
    Error,
}

impl SubagentTaskStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Stopped => "stopped",
            Self::Error => "error",
        }
    }
}

/// `list` 返回的单个任务概要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentTaskSummary {
    pub id: String,
    pub status: SubagentTaskStatus,
}

/// `logs` 返回的一页有界日志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentTaskLogs {
    pub text: String,
    pub next_offset: u64,
    pub truncated: bool,
}

/// `onStarted` 回调负载。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentTaskStarted {
    pub id: String,
    pub session_id: String,
    pub task: String,
}

/// 子代理运行结果：`ToolResult` 字段 + 子代理执行统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRunResult {
    pub content: String,
    pub is_error: bool,
    pub changed_paths: Vec<String>,
    pub paused: bool,
    pub images: Vec<ToolImageInput>,
    pub steps: u64,
    pub total_tokens: u64,
    pub duration_ms: u64,
    pub ok: bool,
}

impl SubagentRunResult {
    /// 丢弃子代理统计字段，转为普通工具结果。
    pub fn into_tool_result(self) -> ToolResult {
        ToolResult {
            content: self.content,
            is_error: self.is_error,
            changed_paths: self.changed_paths,
            paused: self.paused,
            images: self.images,
        }
    }

    /// 由普通工具结果与执行统计构造子代理结果。
    pub fn from_tool_result(
        result: ToolResult,
        steps: u64,
        total_tokens: u64,
        duration_ms: u64,
        ok: bool,
    ) -> Self {
        Self {
            content: result.content,
            is_error: result.is_error,
            changed_paths: result.changed_paths,
            paused: result.paused,
            images: result.images,
            steps,
            total_tokens,
            duration_ms,
            ok,
        }
    }
}

/// `onFinished` 回调负载；`status` 只会是 `exited` / `stopped` / `error`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentTaskFinished {
    pub id: String,
    pub session_id: String,
    pub status: SubagentTaskStatus,
    pub result: SubagentRunResult,
}

/// 追加一行日志的同步回调；空文本由管理器忽略。
pub type SubagentLog = Arc<dyn Fn(String) + Send + Sync>;

/// `run` 回调入参：任务标识、指令、取消信号与日志追加函数。
#[derive(Clone)]
pub struct SubagentRunInput {
    pub id: String,
    pub session_id: String,
    pub task: String,
    pub signal: CancellationToken,
    pub log: SubagentLog,
}

impl SubagentRunInput {
    /// 追加一行日志到当前任务（内部自动补换行）。
    pub fn log(&self, text: impl Into<String>) {
        (self.log)(text.into());
    }
}

type RunCallback = Arc<
    dyn Fn(SubagentRunInput) -> ToolFuture<'static, Result<SubagentRunResult, String>>
        + Send
        + Sync,
>;
type StartedCallback =
    Arc<dyn Fn(SubagentTaskStarted) -> ToolFuture<'static, Result<(), String>> + Send + Sync>;
type FinishedCallback =
    Arc<dyn Fn(SubagentTaskFinished) -> ToolFuture<'static, Result<(), String>> + Send + Sync>;
type WarningCallback = Arc<dyn Fn(String) + Send + Sync>;

/// 管理器回调；`run` 必填，其余可选。
#[derive(Clone)]
pub struct SubagentTaskManagerOptions {
    pub run: RunCallback,
    pub on_started: Option<StartedCallback>,
    pub on_finished: Option<FinishedCallback>,
    pub on_warning: Option<WarningCallback>,
}

impl SubagentTaskManagerOptions {
    /// 以 `run` 回调构造默认选项（其余回调为空）。
    pub fn new<F, Fut>(run: F) -> Self
    where
        F: Fn(SubagentRunInput) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<SubagentRunResult, String>> + Send + 'static,
    {
        Self {
            run: Arc::new(move |input| Box::pin(run(input))),
            on_started: None,
            on_finished: None,
            on_warning: None,
        }
    }

    pub fn with_on_started<F, Fut>(mut self, callback: F) -> Self
    where
        F: Fn(SubagentTaskStarted) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        self.on_started = Some(Arc::new(move |task| Box::pin(callback(task))));
        self
    }

    pub fn with_on_finished<F, Fut>(mut self, callback: F) -> Self
    where
        F: Fn(SubagentTaskFinished) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        self.on_finished = Some(Arc::new(move |task| Box::pin(callback(task))));
        self
    }

    pub fn with_on_warning<F>(mut self, callback: F) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        self.on_warning = Some(Arc::new(callback));
        self
    }
}

#[derive(Debug, Clone)]
enum StartSignal {
    Pending,
    Ready,
    Failed(String),
}

#[derive(Debug)]
struct TaskState {
    status: SubagentTaskStatus,
    settled: bool,
}

struct TaskRecord {
    id: String,
    session_id: String,
    task: String,
    controller: CancellationToken,
    started_at: u64,
    state: Mutex<TaskState>,
    output: Mutex<LogRing>,
    started_tx: watch::Sender<StartSignal>,
    closed_tx: watch::Sender<bool>,
}

impl TaskRecord {
    fn status(&self) -> SubagentTaskStatus {
        lock(&self.state).status
    }

    fn is_settled(&self) -> bool {
        lock(&self.state).settled
    }

    fn is_running(&self) -> bool {
        self.status() == SubagentTaskStatus::Running
    }

    /// 仅当仍为 running 时置为 stopped 并取消子任务 token；返回是否发生转换。
    fn mark_stopped(&self) -> bool {
        let mut state = lock(&self.state);
        if state.status != SubagentTaskStatus::Running {
            return false;
        }
        state.status = SubagentTaskStatus::Stopped;
        self.controller.cancel();
        true
    }

    fn finish_status(&self, succeeded: bool) -> SubagentTaskStatus {
        let mut state = lock(&self.state);
        state.status = if state.status == SubagentTaskStatus::Stopped {
            SubagentTaskStatus::Stopped
        } else if succeeded {
            SubagentTaskStatus::Exited
        } else {
            SubagentTaskStatus::Error
        };
        state.status
    }

    fn finish_failure(&self) -> SubagentTaskStatus {
        let mut state = lock(&self.state);
        state.status = if state.status == SubagentTaskStatus::Stopped {
            SubagentTaskStatus::Stopped
        } else {
            SubagentTaskStatus::Error
        };
        state.status
    }

    fn mark_settled(&self) {
        lock(&self.state).settled = true;
    }

    async fn wait_started(&self) -> StartSignal {
        let mut receiver = self.started_tx.subscribe();
        match receiver
            .wait_for(|signal| !matches!(signal, StartSignal::Pending))
            .await
        {
            Ok(signal) => (*signal).clone(),
            Err(_) => StartSignal::Failed("Background subagent start cancelled".to_owned()),
        }
    }

    async fn wait_closed(&self) {
        let mut receiver = self.closed_tx.subscribe();
        let _ = receiver.wait_for(|closed| *closed).await;
    }
}

struct ManagerState {
    tasks: Vec<Arc<TaskRecord>>,
    disposed: bool,
}

struct ManagerInner {
    state: Mutex<ManagerState>,
    options: SubagentTaskManagerOptions,
}

/// 后台子代理任务管理器。
pub struct SubagentTaskManager {
    inner: Arc<ManagerInner>,
}

impl SubagentTaskManager {
    pub fn new(options: SubagentTaskManagerOptions) -> Self {
        Self {
            inner: Arc::new(ManagerInner {
                state: Mutex::new(ManagerState {
                    tasks: Vec::new(),
                    disposed: false,
                }),
                options,
            }),
        }
    }

    /// 启动一个后台子代理：`onStarted` 完成后立即返回任务 ID，不等待 `run` 完成；
    /// 若 `onStarted` 失败则等结算/清理后返回同一错误。
    pub async fn start(&self, task: &str, context: &ToolContext) -> Result<String, String> {
        let record = {
            let mut state = lock(&self.inner.state);
            if state.disposed {
                return Err(DISPOSED_MESSAGE.to_owned());
            }
            let active = state.tasks.iter().filter(|task| !task.is_settled()).count();
            if active >= MAX_ACTIVE_TASKS {
                return Err(format!(
                    "Too many background subagents are running (maximum {MAX_ACTIVE_TASKS})"
                ));
            }
            if context
                .signal
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                return Err(ABORTED_MESSAGE.to_owned());
            }
            let controller = match &context.signal {
                Some(signal) => signal.child_token(),
                None => CancellationToken::new(),
            };
            let (started_tx, _) = watch::channel(StartSignal::Pending);
            let (closed_tx, _) = watch::channel(false);
            let record = Arc::new(TaskRecord {
                id: Uuid::new_v4().to_string(),
                session_id: context.session_id.clone(),
                task: task.to_owned(),
                controller,
                started_at: now_ms(),
                state: Mutex::new(TaskState {
                    status: SubagentTaskStatus::Running,
                    settled: false,
                }),
                output: Mutex::new(LogRing::new()),
                started_tx,
                closed_tx,
            });
            state.tasks.push(Arc::clone(&record));
            record
        };
        let inner = Arc::clone(&self.inner);
        let lifecycle_record = Arc::clone(&record);
        tokio::spawn(async move {
            run_subagent_lifecycle(inner, lifecycle_record).await;
        });
        match record.wait_started().await {
            StartSignal::Ready => Ok(record.id.clone()),
            StartSignal::Failed(message) => {
                record.controller.cancel();
                record.wait_closed().await;
                self.remove_task(&record.id);
                Err(message)
            }
            StartSignal::Pending => Err("Background subagent start cancelled".to_owned()),
        }
    }

    /// 向任务追加一行日志（`text + "\n"`）；空文本忽略。
    pub fn append_log(&self, session_id: &str, id: &str, text: &str) -> Result<(), String> {
        append_log_inner(&self.inner, session_id, id, text)
    }

    pub fn list(&self, session_id: &str) -> Vec<SubagentTaskSummary> {
        let tasks = lock(&self.inner.state).tasks.clone();
        tasks
            .into_iter()
            .filter(|task| task.session_id == session_id)
            .map(|task| SubagentTaskSummary {
                id: task.id.clone(),
                status: task.status(),
            })
            .collect()
    }

    pub fn logs(
        &self,
        session_id: &str,
        id: &str,
        offset: u64,
    ) -> Result<SubagentTaskLogs, String> {
        let record = require_record(&self.inner, session_id, id)?;
        let page = lock(&record.output).read(offset);
        Ok(SubagentTaskLogs {
            text: page.text,
            next_offset: page.next_offset,
            truncated: page.truncated,
        })
    }

    /// 停止运行中的子代理并等待其结算；对已结算任务只等待关闭。
    pub async fn stop(&self, session_id: &str, id: &str) -> Result<(), String> {
        let record = require_record(&self.inner, session_id, id)?;
        record.mark_stopped();
        record.wait_closed().await;
        Ok(())
    }

    pub fn has_running(&self, session_id: &str) -> bool {
        let tasks = lock(&self.inner.state).tasks.clone();
        tasks
            .iter()
            .any(|task| task.session_id == session_id && !task.is_settled())
    }

    /// 删除某会话已结算的任务，保留运行中任务。
    pub fn forget_session(&self, session_id: &str) {
        let mut state = lock(&self.inner.state);
        state
            .tasks
            .retain(|task| !(task.session_id == session_id && task.is_settled()));
    }

    /// 幂等关闭：取消所有运行中任务并等待全部结算，然后清空任务表。
    pub async fn dispose(&self) {
        let records = {
            let mut state = lock(&self.inner.state);
            if state.disposed {
                return;
            }
            state.disposed = true;
            state.tasks.clone()
        };
        for record in &records {
            record.mark_stopped();
        }
        for record in &records {
            record.wait_closed().await;
        }
        lock(&self.inner.state).tasks.clear();
    }

    fn remove_task(&self, id: &str) {
        lock(&self.inner.state).tasks.retain(|task| task.id != id);
    }
}

impl ManagerInner {
    fn prune(&self, session_id: &str) {
        let mut state = lock(&self.state);
        let settled: Vec<&Arc<TaskRecord>> = state
            .tasks
            .iter()
            .filter(|task| task.session_id == session_id && task.is_settled())
            .collect();
        let excess = settled.len().saturating_sub(MAX_RETAINED_TASKS);
        if excess == 0 {
            return;
        }
        let remove: Vec<String> = settled[..excess]
            .iter()
            .map(|task| task.id.clone())
            .collect();
        state
            .tasks
            .retain(|task| !remove.iter().any(|id| id == &task.id));
    }
}

fn require_record(
    inner: &ManagerInner,
    session_id: &str,
    id: &str,
) -> Result<Arc<TaskRecord>, String> {
    lock(&inner.state)
        .tasks
        .iter()
        .find(|task| task.id == id && task.session_id == session_id)
        .cloned()
        .ok_or_else(|| format!("Unknown background subagent: {id}"))
}

fn append_log_inner(
    inner: &ManagerInner,
    session_id: &str,
    id: &str,
    text: &str,
) -> Result<(), String> {
    let record = require_record(inner, session_id, id)?;
    if text.is_empty() {
        return Ok(());
    }
    let mut chunk = String::with_capacity(text.len() + 1);
    chunk.push_str(text);
    chunk.push('\n');
    lock(&record.output).append(&chunk);
    Ok(())
}

async fn run_subagent_lifecycle(inner: Arc<ManagerInner>, record: Arc<TaskRecord>) {
    let started_result = match &inner.options.on_started {
        Some(callback) => {
            callback(SubagentTaskStarted {
                id: record.id.clone(),
                session_id: record.session_id.clone(),
                task: record.task.clone(),
            })
            .await
        }
        None => Ok(()),
    };
    record.started_tx.send_replace(match &started_result {
        Ok(()) => StartSignal::Ready,
        Err(message) => StartSignal::Failed(message.clone()),
    });
    if let Err(message) = started_result {
        handle_failure(&inner, &record, message).await;
    } else if record.is_running() {
        let inner_for_log = Arc::clone(&inner);
        let log_session = record.session_id.clone();
        let log_id = record.id.clone();
        let log: SubagentLog = Arc::new(move |text| {
            let _ = append_log_inner(&inner_for_log, &log_session, &log_id, &text);
        });
        let input = SubagentRunInput {
            id: record.id.clone(),
            session_id: record.session_id.clone(),
            task: record.task.clone(),
            signal: record.controller.clone(),
            log,
        };
        match (inner.options.run)(input).await {
            Ok(result) => handle_success(&inner, &record, result).await,
            Err(message) => handle_failure(&inner, &record, message).await,
        }
    } else {
        let status = record.status();
        let result = stopped_result(&record);
        let _ = append_log_inner(&inner, &record.session_id, &record.id, &result.content);
        notify_finished(&inner, &record, status, result).await;
    }
    record.mark_settled();
    inner.prune(&record.session_id);
    record.closed_tx.send_replace(true);
}

async fn handle_success(inner: &ManagerInner, record: &TaskRecord, result: SubagentRunResult) {
    let status = record.finish_status(result.ok);
    let _ = append_log_inner(inner, &record.session_id, &record.id, &result.content);
    notify_finished(inner, record, status, result).await;
}

async fn handle_failure(inner: &ManagerInner, record: &TaskRecord, message: String) {
    let status = record.finish_failure();
    let content = format!("Subagent failed: {message}");
    let _ = append_log_inner(inner, &record.session_id, &record.id, &content);
    let result = SubagentRunResult {
        content,
        is_error: true,
        changed_paths: Vec::new(),
        paused: false,
        images: Vec::new(),
        steps: 0,
        total_tokens: 0,
        duration_ms: now_ms().saturating_sub(record.started_at),
        ok: false,
    };
    notify_finished(inner, record, status, result).await;
}

async fn notify_finished(
    inner: &ManagerInner,
    record: &TaskRecord,
    status: SubagentTaskStatus,
    result: SubagentRunResult,
) {
    let Some(callback) = &inner.options.on_finished else {
        return;
    };
    let event = SubagentTaskFinished {
        id: record.id.clone(),
        session_id: record.session_id.clone(),
        status,
        result,
    };
    if let Err(message) = callback(event).await
        && let Some(warning) = &inner.options.on_warning
    {
        warning(format!(
            "Background subagent notification failed: {message}"
        ));
    }
}

fn stopped_result(record: &TaskRecord) -> SubagentRunResult {
    SubagentRunResult {
        content: STOPPED_CONTENT.to_owned(),
        is_error: false,
        changed_paths: Vec::new(),
        paused: false,
        images: Vec::new(),
        steps: 0,
        total_tokens: 0,
        duration_ms: now_ms().saturating_sub(record.started_at),
        ok: false,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubagentToolKind {
    Start,
    List,
    Logs,
    Stop,
}

struct SubagentTool {
    kind: SubagentToolKind,
    manager: Arc<SubagentTaskManager>,
}

impl SubagentTool {
    fn new(kind: SubagentToolKind, manager: Arc<SubagentTaskManager>) -> Self {
        Self { kind, manager }
    }
}

impl Tool for SubagentTool {
    fn name(&self) -> &str {
        match self.kind {
            SubagentToolKind::Start => "subagent_start",
            SubagentToolKind::List => "subagent_list",
            SubagentToolKind::Logs => "subagent_logs",
            SubagentToolKind::Stop => "subagent_stop",
        }
    }

    fn description(&self) -> &str {
        match self.kind {
            SubagentToolKind::Start => {
                "Start a self-contained subagent in the background and return its task ID immediately. Use subagent_list, subagent_logs, and subagent_stop to manage it."
            }
            SubagentToolKind::List => "List background subagents belonging to this session.",
            SubagentToolKind::Logs => {
                "Read buffered progress and output from a background subagent."
            }
            SubagentToolKind::Stop => "Stop a running background subagent by ID.",
        }
    }

    fn parameters(&self) -> Map<String, Value> {
        match self.kind {
            SubagentToolKind::Start => start_schema(),
            SubagentToolKind::List => empty_schema(),
            SubagentToolKind::Logs => logs_schema(),
            SubagentToolKind::Stop => task_id_schema(),
        }
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let arguments = arguments.clone();
        match self.kind {
            SubagentToolKind::Start => {
                let task = parse_start_arguments(arguments)?;
                let mut normalized = Map::new();
                normalized.insert("task".to_owned(), Value::String(task));
                Ok(normalized)
            }
            SubagentToolKind::List => Ok(Map::new()),
            SubagentToolKind::Logs => {
                let parsed = parse_logs_arguments(arguments)?;
                let mut normalized = Map::new();
                normalized.insert("taskId".to_owned(), Value::String(parsed.task_id));
                normalized.insert("offset".to_owned(), Value::from(parsed.offset));
                Ok(normalized)
            }
            SubagentToolKind::Stop => {
                let mut arguments = arguments;
                let task_id = parse_task_id(&mut arguments)?;
                let mut normalized = Map::new();
                normalized.insert("taskId".to_owned(), Value::String(task_id));
                Ok(normalized)
            }
        }
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            match self.kind {
                SubagentToolKind::Start => {
                    let task = parse_start_arguments(arguments).map_err(ToolError::new)?;
                    let id = self
                        .manager
                        .start(&task, context)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!(
                        "Background subagent {id} started."
                    )))
                }
                SubagentToolKind::List => {
                    let tasks = self.manager.list(&context.session_id);
                    if tasks.is_empty() {
                        return Ok(ToolResult::text("No background subagents."));
                    }
                    let content = tasks
                        .iter()
                        .map(|task| format!("{} {}", task.id, task.status.as_str()))
                        .collect::<Vec<_>>()
                        .join("\n");
                    Ok(ToolResult::text(content))
                }
                SubagentToolKind::Logs => {
                    let parsed = parse_logs_arguments(arguments).map_err(ToolError::new)?;
                    let logs = self
                        .manager
                        .logs(&context.session_id, &parsed.task_id, parsed.offset)
                        .map_err(ToolError::new)?;
                    let mut content = format!("nextOffset={}", logs.next_offset);
                    if logs.truncated {
                        content.push_str(" output-truncated");
                    }
                    content.push('\n');
                    content.push_str(&logs.text);
                    Ok(ToolResult::text(content))
                }
                SubagentToolKind::Stop => {
                    let mut arguments = arguments;
                    let task_id = parse_task_id(&mut arguments).map_err(ToolError::new)?;
                    self.manager
                        .stop(&context.session_id, &task_id)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!(
                        "Background subagent {task_id} stopped."
                    )))
                }
            }
        })
    }
}

/// 创建四个子代理任务工具（顺序：start / list / logs / stop）。
pub fn create_subagent_task_tools(manager: Arc<SubagentTaskManager>) -> Vec<Arc<dyn Tool>> {
    [
        SubagentToolKind::Start,
        SubagentToolKind::List,
        SubagentToolKind::Logs,
        SubagentToolKind::Stop,
    ]
    .into_iter()
    .map(|kind| Arc::new(SubagentTool::new(kind, Arc::clone(&manager))) as Arc<dyn Tool>)
    .collect()
}

fn start_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "task": {
                "type": "string",
                "minLength": 1,
                "description": "Complete, self-contained instructions for the background subagent."
            }
        },
        "required": ["task"],
        "additionalProperties": false
    }))
}

struct SubagentLogsArgs {
    task_id: String,
    offset: u64,
}

fn parse_start_arguments(mut arguments: Map<String, Value>) -> Result<String, String> {
    match arguments.remove("task") {
        Some(Value::String(task)) if !task.is_empty() => Ok(task),
        Some(Value::String(_)) => {
            Err("task: Too small: expected string to have >=1 characters".to_owned())
        }
        Some(value) => Err(format!("task: {}", invalid_input("string", &value))),
        None => Err("task: Invalid input: expected string, received undefined".to_owned()),
    }
}

fn parse_logs_arguments(mut arguments: Map<String, Value>) -> Result<SubagentLogsArgs, String> {
    let task_id = parse_task_id(&mut arguments)?;
    let offset = parse_offset(arguments.remove("offset"))?;
    Ok(SubagentLogsArgs { task_id, offset })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const START_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"task":{"type":"string","minLength":1,"description":"Complete, self-contained instructions for the background subagent."}},"required":["task"],"additionalProperties":false}"#;
    const TASK_ID_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"}},"required":["taskId"],"additionalProperties":false}"#;
    const LOGS_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"offset":{"default":0,"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["taskId","offset"],"additionalProperties":false}"#;
    const LIST_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{},"additionalProperties":false}"#;

    fn test_manager(options: SubagentTaskManagerOptions) -> SubagentTaskManager {
        SubagentTaskManager::new(options)
    }

    fn unused_options() -> SubagentTaskManagerOptions {
        SubagentTaskManagerOptions::new(|_| async { Err("unused".to_owned()) })
    }

    fn synthetic_record(
        id: &str,
        session_id: &str,
        status: SubagentTaskStatus,
        settled: bool,
    ) -> Arc<TaskRecord> {
        let (started_tx, _) = watch::channel(StartSignal::Pending);
        let (closed_tx, _) = watch::channel(false);
        Arc::new(TaskRecord {
            id: id.to_owned(),
            session_id: session_id.to_owned(),
            task: "task".to_owned(),
            controller: CancellationToken::new(),
            started_at: 0,
            state: Mutex::new(TaskState { status, settled }),
            output: Mutex::new(LogRing::new()),
            started_tx,
            closed_tx,
        })
    }

    #[test]
    fn tool_metadata_schemas_and_resources() {
        let manager = Arc::new(test_manager(unused_options()));
        let tools = create_subagent_task_tools(manager);
        let expected = [
            (
                "subagent_start",
                "Start a self-contained subagent in the background and return its task ID immediately. Use subagent_list, subagent_logs, and subagent_stop to manage it.",
                START_SCHEMA_JSON,
            ),
            (
                "subagent_list",
                "List background subagents belonging to this session.",
                LIST_SCHEMA_JSON,
            ),
            (
                "subagent_logs",
                "Read buffered progress and output from a background subagent.",
                LOGS_SCHEMA_JSON,
            ),
            (
                "subagent_stop",
                "Stop a running background subagent by ID.",
                TASK_ID_SCHEMA_JSON,
            ),
        ];
        assert_eq!(tools.len(), expected.len());
        for (tool, (name, description, schema)) in tools.iter().zip(expected) {
            assert_eq!(tool.name(), name);
            assert_eq!(tool.description(), description);
            assert_eq!(serde_json::to_string(&tool.parameters()).unwrap(), schema);
            assert_eq!(tool.resource(), ToolResource::Read);
            assert_eq!(tool.risk(), None);
            assert!(tool.command(&Map::new()).is_none());
            assert!(!tool.is_concurrency_safe(&Map::new()));
            assert!(tool.paths(&Map::new()).is_empty());
        }
    }

    #[test]
    fn parse_arguments_normalizes_and_matches_zod_errors() {
        let manager = Arc::new(test_manager(unused_options()));
        let tools = create_subagent_task_tools(manager);
        let start = &tools[0];
        let list = &tools[1];
        let logs = &tools[2];
        let stop = &tools[3];

        let parsed = start
            .parse_arguments(
                &json!({"task": "inspect", "role": "reviewer", "extra": 1})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed["task"], json!("inspect"));
        assert_eq!(
            start.parse_arguments(&Map::new()).unwrap_err(),
            "task: Invalid input: expected string, received undefined"
        );
        assert_eq!(
            start
                .parse_arguments(&json!({"task": ""}).as_object().unwrap().clone())
                .unwrap_err(),
            "task: Too small: expected string to have >=1 characters"
        );
        assert_eq!(
            start
                .parse_arguments(&json!({"task": 42}).as_object().unwrap().clone())
                .unwrap_err(),
            "task: Invalid input: expected string, received number"
        );

        assert!(
            list.parse_arguments(&json!({"unknown": true}).as_object().unwrap().clone())
                .unwrap()
                .is_empty()
        );

        let uuid = "00000000-0000-0000-0000-000000000000";
        let parsed = logs
            .parse_arguments(&json!({"taskId": uuid}).as_object().unwrap().clone())
            .unwrap();
        assert_eq!(parsed["taskId"], json!(uuid));
        assert_eq!(parsed["offset"], json!(0));
        let parsed = logs
            .parse_arguments(
                &json!({"taskId": uuid, "offset": 1.0, "extra": "x"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        assert_eq!(parsed["offset"], json!(1));
        assert_eq!(parsed.len(), 2);

        assert_eq!(
            logs.parse_arguments(&json!({}).as_object().unwrap().clone())
                .unwrap_err(),
            "taskId: Invalid input: expected string, received undefined"
        );
        assert_eq!(
            logs.parse_arguments(&json!({"taskId": "bad"}).as_object().unwrap().clone())
                .unwrap_err(),
            "taskId: Invalid UUID"
        );
        for (offset, expected) in [
            (json!(-1), "offset: Too small: expected number to be >=0"),
            (
                json!(1.5),
                "offset: Invalid input: expected int, received number",
            ),
            (
                json!(9_007_199_254_740_992_i64),
                "offset: Too big: expected int to be <=9007199254740991",
            ),
            (
                json!("x"),
                "offset: Invalid input: expected number, received string",
            ),
        ] {
            assert_eq!(
                logs.parse_arguments(
                    &json!({"taskId": uuid, "offset": offset})
                        .as_object()
                        .unwrap()
                        .clone()
                )
                .unwrap_err(),
                expected
            );
        }

        let parsed = stop
            .parse_arguments(
                &json!({"taskId": uuid, "extra": 1})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed["taskId"], json!(uuid));
        assert_eq!(
            stop.parse_arguments(&Map::new()).unwrap_err(),
            "taskId: Invalid input: expected string, received undefined"
        );
        assert_eq!(
            stop.parse_arguments(
                &json!({"taskId": "ffffffff-ffff-ffff-ffff-ffffffffffff"})
                    .as_object()
                    .unwrap()
                    .clone()
            )
            .unwrap()
            .len(),
            1
        );
        assert_eq!(
            stop.parse_arguments(
                &json!({"taskId": "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"})
                    .as_object()
                    .unwrap()
                    .clone()
            )
            .unwrap_err(),
            "taskId: Invalid UUID"
        );
    }

    #[test]
    fn append_log_adds_newlines_ignores_empty_and_validates_owner() {
        let manager = test_manager(unused_options());
        let id = "00000000-0000-0000-0000-000000000001";
        manager
            .inner
            .state
            .lock()
            .unwrap()
            .tasks
            .push(synthetic_record(
                id,
                "s1",
                SubagentTaskStatus::Running,
                false,
            ));

        manager.append_log("s1", id, "hello").unwrap();
        manager.append_log("s1", id, "").unwrap();
        let page = manager.logs("s1", id, 0).unwrap();
        assert_eq!(
            page,
            SubagentTaskLogs {
                text: "hello\n".to_owned(),
                next_offset: 6,
                truncated: false,
            }
        );
        assert_eq!(
            manager.append_log("other", id, "x").unwrap_err(),
            format!("Unknown background subagent: {id}")
        );
        assert_eq!(
            manager.logs("other", id, 0).unwrap_err(),
            format!("Unknown background subagent: {id}")
        );
        assert_eq!(
            manager
                .logs("s1", "00000000-0000-0000-0000-000000000002", 0)
                .unwrap_err(),
            "Unknown background subagent: 00000000-0000-0000-0000-000000000002"
        );

        let big = "x".repeat(300);
        for _ in 0..100 {
            manager.append_log("s1", id, &big).unwrap();
        }
        let page = manager.logs("s1", id, 0).unwrap();
        assert!(page.truncated);
        assert_eq!(page.next_offset, 6 + 100 * 301);
        assert!(page.text.len() <= 16 * 1024);
        assert!(page.text.starts_with('x'));
        assert!(page.text.ends_with(&format!("{big}\n")));
        let next = manager.logs("s1", id, page.next_offset).unwrap();
        assert!(next.text.is_empty());
        assert!(!next.truncated);
        assert_eq!(next.next_offset, page.next_offset);
    }

    #[test]
    fn prune_retains_latest_fifty_settled_per_session() {
        let manager = test_manager(unused_options());
        {
            let mut state = manager.inner.state.lock().unwrap();
            state.tasks.push(synthetic_record(
                "running-s1",
                "s1",
                SubagentTaskStatus::Running,
                false,
            ));
            for index in 0..53 {
                state.tasks.push(synthetic_record(
                    &format!("t-{index:02}"),
                    "s1",
                    SubagentTaskStatus::Exited,
                    true,
                ));
            }
            for index in 0..2 {
                state.tasks.push(synthetic_record(
                    &format!("other-{index}"),
                    "s2",
                    SubagentTaskStatus::Exited,
                    true,
                ));
            }
        }
        manager.inner.prune("s1");
        let state = manager.inner.state.lock().unwrap();
        let ids: Vec<&str> = state
            .tasks
            .iter()
            .filter(|task| task.session_id == "s1")
            .map(|task| task.id.as_str())
            .collect();
        assert_eq!(ids.len(), 51);
        assert_eq!(ids[0], "running-s1");
        assert!(!ids.contains(&"t-00"));
        assert!(!ids.contains(&"t-01"));
        assert!(!ids.contains(&"t-02"));
        assert!(ids.contains(&"t-03"));
        assert!(ids.contains(&"t-52"));
        assert_eq!(
            state
                .tasks
                .iter()
                .filter(|task| task.session_id == "s2")
                .count(),
            2
        );
    }

    #[test]
    fn execute_empty_list_and_error_messages_match_contract() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let manager = Arc::new(test_manager(unused_options()));
            let tools = create_subagent_task_tools(Arc::clone(&manager));
            let context = ToolContext::new("session-1", PathBuf::from("."));
            let list_result = tools[1].execute(Map::new(), &context).await.unwrap();
            assert_eq!(list_result.content, "No background subagents.");
            assert!(!list_result.is_error);

            let uuid = "00000000-0000-0000-0000-000000000000";
            let error = tools[2]
                .execute(
                    json!({"taskId": uuid, "offset": 0})
                        .as_object()
                        .unwrap()
                        .clone(),
                    &context,
                )
                .await
                .unwrap_err();
            assert_eq!(
                error.message,
                format!("Unknown background subagent: {uuid}")
            );
            let error = tools[3]
                .execute(
                    json!({"taskId": uuid}).as_object().unwrap().clone(),
                    &context,
                )
                .await
                .unwrap_err();
            assert_eq!(
                error.message,
                format!("Unknown background subagent: {uuid}")
            );
            let error = tools[0].execute(Map::new(), &context).await.unwrap_err();
            assert_eq!(
                error.message,
                "task: Invalid input: expected string, received undefined"
            );
            assert!(manager.list("session-1").is_empty());

            let result = SubagentRunResult {
                content: "done".to_owned(),
                is_error: false,
                changed_paths: vec!["a.txt".to_owned()],
                paused: false,
                images: Vec::new(),
                steps: 3,
                total_tokens: 30,
                duration_ms: 12,
                ok: true,
            };
            let tool_result = result.clone().into_tool_result();
            assert_eq!(
                tool_result,
                ToolResult {
                    content: "done".to_owned(),
                    is_error: false,
                    changed_paths: vec!["a.txt".to_owned()],
                    paused: false,
                    images: Vec::new(),
                }
            );
            assert_eq!(
                SubagentRunResult::from_tool_result(tool_result, 3, 30, 12, true),
                result
            );
        });
    }
}
