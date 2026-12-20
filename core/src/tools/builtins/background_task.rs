//! 后台 Shell 任务管理器与五个后台任务工具。
//!
//! 对应原 `packages/core/src/tools/builtins/background-task.ts`：事件驱动子进程、
//! 16KB 环形日志（绝对字节偏移续读）、会话隔离、超时/停止/dispose 进程树终止。

use std::collections::HashMap;
use std::io;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use super::bash::{
    Utf8StreamDecoder, create_shell_arguments, default_platform, env_value, terminate_process_tree,
};
use super::log_ring::LogRing;
use crate::tools::tool_utils::json_type_name;
use crate::tools::{
    Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult, ToolRisk, ToolRiskLevel,
};

// 与原 TS 模块顶层常量保持一致（测试断言引用的是同一份值）。
const MAX_ACTIVE_TASKS: usize = 16;
const MAX_RETAINED_TASKS: usize = 100;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
const MAX_TIMEOUT_SECONDS: f64 = 86_400.0;
const MAX_INPUT_LENGTH: usize = 64 * 1024;
const READ_CHUNK_BYTES: usize = 64 * 1024;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const UUID_PATTERN: &str = "^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$";

/// 后台任务状态；序列化值对齐 TS `"running" | "exited" | "stopped" | "timeout"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackgroundTaskStatus {
    Running,
    Exited,
    Stopped,
    Timeout,
}

impl BackgroundTaskStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Stopped => "stopped",
            Self::Timeout => "timeout",
        }
    }
}

/// `list` 返回的单个任务概要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundTaskSummary {
    pub id: String,
    pub status: BackgroundTaskStatus,
    pub started_at: u64,
    pub exit_code: Option<i32>,
}

/// `logs` 返回的增量输出页。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundTaskLogs {
    pub text: String,
    pub next_offset: u64,
    pub truncated: bool,
}

/// `on_started` 回调载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundTaskStarted {
    pub id: String,
    pub session_id: String,
}

/// `on_finished` 回调载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundTaskFinished {
    pub id: String,
    pub session_id: String,
    pub status: BackgroundTaskStatus,
    pub exit_code: i32,
}

type TaskStartedCallback =
    Arc<dyn Fn(BackgroundTaskStarted) -> ToolFuture<'static, Result<(), String>> + Send + Sync>;
type TaskFinishedCallback =
    Arc<dyn Fn(BackgroundTaskFinished) -> ToolFuture<'static, Result<(), String>> + Send + Sync>;
type TaskWarningCallback = Arc<dyn Fn(String) + Send + Sync>;
type TaskClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// 管理器回调与时钟注入；默认全部缺省（无回调、系统时钟）。
#[derive(Clone, Default)]
pub struct BackgroundTaskManagerOptions {
    pub now: Option<TaskClock>,
    pub on_started: Option<TaskStartedCallback>,
    pub on_finished: Option<TaskFinishedCallback>,
    pub on_warning: Option<TaskWarningCallback>,
}

/// 子进程启动选项（shell 路径、平台、环境）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackgroundTaskOptions {
    pub shell_path: Option<String>,
    pub platform: Option<String>,
    pub env: Option<HashMap<String, String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StartSignal {
    Pending,
    Ready,
    Failed(String),
}

#[derive(Debug)]
struct TaskState {
    status: BackgroundTaskStatus,
    exit_code: Option<i32>,
    settled: bool,
}

struct TaskEntry {
    id: String,
    session_id: String,
    started_at: u64,
    pid: Option<u32>,
    state: Mutex<TaskState>,
    output: Mutex<LogRing>,
    stdin: AsyncMutex<Option<ChildStdin>>,
    fallback_kill: Mutex<Option<oneshot::Sender<()>>>,
    started_tx: watch::Sender<StartSignal>,
    closed_tx: watch::Sender<bool>,
}

impl TaskEntry {
    fn transition_if_running(&self, next: BackgroundTaskStatus) -> bool {
        let mut state = lock(&self.state);
        if state.status != BackgroundTaskStatus::Running {
            return false;
        }
        state.status = next;
        true
    }

    fn terminate(&self) {
        let mut fallback = lock(&self.fallback_kill);
        if fallback.is_none() {
            return;
        }
        terminate_process_tree(self.pid, &mut fallback);
    }

    fn append(&self, text: &str) {
        if !text.is_empty() {
            lock(&self.output).append(text);
        }
    }

    fn is_settled(&self) -> bool {
        lock(&self.state).settled
    }

    async fn wait_started(&self) -> StartSignal {
        let mut receiver = self.started_tx.subscribe();
        match receiver
            .wait_for(|signal| !matches!(signal, StartSignal::Pending))
            .await
        {
            Ok(signal) => (*signal).clone(),
            Err(_) => StartSignal::Failed("Background task start cancelled".to_owned()),
        }
    }

    async fn wait_closed(&self) {
        let mut receiver = self.closed_tx.subscribe();
        let _ = receiver.wait_for(|closed| *closed).await;
    }
}

struct ManagerState {
    tasks: Vec<Arc<TaskEntry>>,
    disposed: bool,
}

struct ManagerInner {
    state: Mutex<ManagerState>,
    options: BackgroundTaskManagerOptions,
}

/// 后台 Shell 任务管理器。
pub struct BackgroundTaskManager {
    inner: Arc<ManagerInner>,
}

impl Default for BackgroundTaskManager {
    fn default() -> Self {
        Self::new(BackgroundTaskManagerOptions::default())
    }
}

impl BackgroundTaskManager {
    pub fn new(options: BackgroundTaskManagerOptions) -> Self {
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

    fn now(&self) -> u64 {
        match &self.inner.options.now {
            Some(now) => now(),
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_millis() as u64)
                .unwrap_or(0),
        }
    }

    fn resolve_shell_path(options: &BackgroundTaskOptions, platform: &str) -> String {
        options
            .shell_path
            .clone()
            .or_else(|| env_value(options.env.as_ref(), "MOROS_SHELL"))
            .unwrap_or_else(|| {
                if platform == "win32" {
                    "powershell.exe".to_owned()
                } else {
                    env_value(options.env.as_ref(), "SHELL").unwrap_or_else(|| "/bin/sh".to_owned())
                }
            })
    }

    /// 启动后台命令并返回任务 ID；`on_started` 失败时会清理进程并返回同一错误。
    pub async fn start(
        &self,
        command: &str,
        context: &ToolContext,
        options: &BackgroundTaskOptions,
        timeout_sec: Option<f64>,
    ) -> Result<String, String> {
        let entry = {
            let mut state = lock(&self.inner.state);
            if state.disposed {
                return Err("Background task manager is disposed".to_owned());
            }
            let active = state.tasks.iter().filter(|task| !task.is_settled()).count();
            if active >= MAX_ACTIVE_TASKS {
                return Err(format!(
                    "Too many background tasks are running (maximum {MAX_ACTIVE_TASKS})"
                ));
            }
            if context
                .signal
                .as_ref()
                .is_some_and(|signal| signal.is_cancelled())
            {
                return Err("Background task start aborted".to_owned());
            }
            let platform = options.platform.clone().unwrap_or_else(default_platform);
            let shell_path = Self::resolve_shell_path(options, &platform);
            let shell_args = create_shell_arguments(&shell_path, command, &platform);
            let mut process = Command::new(&shell_path);
            process
                .args(&shell_args)
                .current_dir(&context.project_root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            if let Some(env) = &options.env {
                process.env_clear();
                process.envs(env);
            }
            #[cfg(windows)]
            process.creation_flags(CREATE_NO_WINDOW);
            #[cfg(unix)]
            if platform != "win32" {
                process.process_group(0);
            }
            let mut child = process.spawn().map_err(|error| error.to_string())?;
            let pid = child.id();
            let stdin = child.stdin.take();
            let stdout = child.stdout.take().expect("stdout is piped");
            let stderr = child.stderr.take().expect("stderr is piped");
            let (fallback_tx, fallback_rx) = oneshot::channel();
            let (started_tx, _) = watch::channel(StartSignal::Pending);
            let (closed_tx, _) = watch::channel(false);
            let entry = Arc::new(TaskEntry {
                id: Uuid::new_v4().to_string(),
                session_id: context.session_id.clone(),
                started_at: self.now(),
                pid,
                state: Mutex::new(TaskState {
                    status: BackgroundTaskStatus::Running,
                    exit_code: None,
                    settled: false,
                }),
                output: Mutex::new(LogRing::new()),
                stdin: AsyncMutex::new(stdin),
                fallback_kill: Mutex::new(Some(fallback_tx)),
                started_tx,
                closed_tx,
            });
            state.tasks.push(entry.clone());
            (entry, stdout, stderr, child, fallback_rx)
        };
        let (entry, stdout, stderr, mut child, fallback_rx) = entry;
        let stdout_handle = tokio::spawn(pump_background_stream(stdout, entry.clone()));
        let stderr_handle = tokio::spawn(pump_background_stream(stderr, entry.clone()));
        let wait_handle = tokio::spawn(async move {
            tokio::select! {
                status = child.wait() => status,
                _ = fallback_rx => {
                    let _ = child.start_kill();
                    child.wait().await
                }
            }
        });
        let inner = self.inner.clone();
        let monitor_entry = entry.clone();
        tokio::spawn(async move {
            run_monitor(
                inner,
                monitor_entry,
                wait_handle,
                stdout_handle,
                stderr_handle,
                timeout_sec,
            )
            .await;
        });
        let started_callback = self.inner.options.on_started.clone();
        let started_info = BackgroundTaskStarted {
            id: entry.id.clone(),
            session_id: entry.session_id.clone(),
        };
        let started_entry = entry.clone();
        tokio::spawn(async move {
            let result = match started_callback {
                Some(callback) => callback(started_info).await,
                None => Ok(()),
            };
            let signal = match result {
                Ok(()) => StartSignal::Ready,
                Err(message) => StartSignal::Failed(message),
            };
            started_entry.started_tx.send_replace(signal);
        });
        match entry.wait_started().await {
            StartSignal::Ready => Ok(entry.id.clone()),
            StartSignal::Failed(message) => {
                if entry.transition_if_running(BackgroundTaskStatus::Stopped) {
                    entry.terminate();
                }
                entry.wait_closed().await;
                self.remove_task(&entry.id);
                Err(message)
            }
            StartSignal::Pending => unreachable!("wait_started resolves non-pending signals"),
        }
    }

    pub fn list(&self, session_id: &str) -> Vec<BackgroundTaskSummary> {
        let state = lock(&self.inner.state);
        state
            .tasks
            .iter()
            .filter(|task| task.session_id == session_id)
            .map(|task| {
                let task_state = lock(&task.state);
                BackgroundTaskSummary {
                    id: task.id.clone(),
                    status: task_state.status,
                    started_at: task.started_at,
                    exit_code: task_state.exit_code,
                }
            })
            .collect()
    }

    pub fn forget_session(&self, session_id: &str) {
        let mut state = lock(&self.inner.state);
        state
            .tasks
            .retain(|task| !(task.session_id == session_id && task.is_settled()));
    }

    pub fn has_running(&self, session_id: &str) -> bool {
        let state = lock(&self.inner.state);
        state
            .tasks
            .iter()
            .any(|task| task.session_id == session_id && !task.is_settled())
    }

    pub fn logs(
        &self,
        session_id: &str,
        task_id: &str,
        offset: u64,
    ) -> Result<BackgroundTaskLogs, String> {
        let entry = self.require(session_id, task_id)?;
        let page = lock(&entry.output).read(offset);
        Ok(BackgroundTaskLogs {
            text: page.text,
            next_offset: page.next_offset,
            truncated: page.truncated,
        })
    }

    pub async fn write(&self, session_id: &str, task_id: &str, input: &str) -> Result<(), String> {
        let entry = self.require(session_id, task_id)?;
        {
            let state = lock(&entry.state);
            if state.status != BackgroundTaskStatus::Running {
                return Err(format!("Background task {task_id} is not running"));
            }
        }
        let mut guard = entry.stdin.lock().await;
        {
            let state = lock(&entry.state);
            if state.status != BackgroundTaskStatus::Running {
                return Err(format!("Background task {task_id} is not running"));
            }
        }
        let Some(stdin) = guard.as_mut() else {
            return Err(format!("Background task {task_id} does not accept input"));
        };
        stdin
            .write_all(input.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        stdin.flush().await.map_err(|error| error.to_string())?;
        Ok(())
    }

    pub async fn stop(&self, session_id: &str, task_id: &str) -> Result<(), String> {
        let entry = self.require(session_id, task_id)?;
        if entry.transition_if_running(BackgroundTaskStatus::Stopped) {
            entry.terminate();
        }
        entry.wait_closed().await;
        Ok(())
    }

    pub async fn dispose(&self) {
        let entries = {
            let mut state = lock(&self.inner.state);
            if state.disposed {
                return;
            }
            state.disposed = true;
            state.tasks.clone()
        };
        for entry in &entries {
            if entry.transition_if_running(BackgroundTaskStatus::Stopped) {
                entry.terminate();
            }
        }
        for entry in &entries {
            entry.wait_closed().await;
        }
        lock(&self.inner.state).tasks.clear();
    }

    fn require(&self, session_id: &str, task_id: &str) -> Result<Arc<TaskEntry>, String> {
        let state = lock(&self.inner.state);
        state
            .tasks
            .iter()
            .find(|task| task.id == task_id && task.session_id == session_id)
            .cloned()
            .ok_or_else(|| format!("Unknown background task: {task_id}"))
    }

    fn remove_task(&self, task_id: &str) {
        let mut state = lock(&self.inner.state);
        state.tasks.retain(|task| task.id != task_id);
    }
}

async fn pump_background_stream<R>(mut reader: R, entry: Arc<TaskEntry>) -> Utf8StreamDecoder
where
    R: AsyncRead + Unpin,
{
    let mut decoder = Utf8StreamDecoder::default();
    let mut buffer = vec![0_u8; READ_CHUNK_BYTES];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let text = decoder.write(&buffer[..read]);
                entry.append(&text);
            }
        }
    }
    decoder
}

async fn run_monitor(
    inner: Arc<ManagerInner>,
    entry: Arc<TaskEntry>,
    mut wait_handle: JoinHandle<io::Result<ExitStatus>>,
    stdout_handle: JoinHandle<Utf8StreamDecoder>,
    stderr_handle: JoinHandle<Utf8StreamDecoder>,
    timeout_sec: Option<f64>,
) {
    let deadline = timeout_sec.map(|seconds| Instant::now() + Duration::from_secs_f64(seconds));
    let timeout_fut = async {
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(timeout_fut);
    let mut timeout_active = deadline.is_some();
    let exit_status = loop {
        tokio::select! {
            result = &mut wait_handle => break result.ok().and_then(|result| result.ok()),
            _ = &mut timeout_fut, if timeout_active => {
                timeout_active = false;
                if entry.transition_if_running(BackgroundTaskStatus::Timeout) {
                    entry.terminate();
                }
            }
        }
    };
    let mut stdout_decoder = stdout_handle.await.unwrap_or_default();
    let mut stderr_decoder = stderr_handle.await.unwrap_or_default();
    entry.append(&stdout_decoder.end());
    entry.append(&stderr_decoder.end());
    let (status, exit_code) = {
        let mut state = lock(&entry.state);
        if state.status == BackgroundTaskStatus::Running {
            state.status = BackgroundTaskStatus::Exited;
        }
        let exit_code = exit_status.and_then(|status| status.code()).unwrap_or(1);
        state.exit_code = Some(exit_code);
        (state.status, exit_code)
    };
    let started = entry.wait_started().await;
    if started == StartSignal::Ready
        && let Some(on_finished) = &inner.options.on_finished
    {
        let task = BackgroundTaskFinished {
            id: entry.id.clone(),
            session_id: entry.session_id.clone(),
            status,
            exit_code,
        };
        if let Err(message) = on_finished(task).await
            && let Some(on_warning) = &inner.options.on_warning
        {
            on_warning(format!("Background task notification failed: {message}"));
        }
    }
    lock(&entry.state).settled = true;
    prune_tasks(&inner, &entry.session_id);
    entry.closed_tx.send_replace(true);
    let _ = entry.stdin.lock().await.take();
}

fn prune_tasks(inner: &ManagerInner, session_id: &str) {
    let mut state = lock(&inner.state);
    let settled_count = state
        .tasks
        .iter()
        .filter(|task| task.session_id == session_id && task.is_settled())
        .count();
    if settled_count <= MAX_RETAINED_TASKS {
        return;
    }
    let mut remove = settled_count - MAX_RETAINED_TASKS;
    state.tasks.retain(|task| {
        if remove > 0 && task.session_id == session_id && task.is_settled() {
            remove -= 1;
            false
        } else {
            true
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackgroundToolKind {
    Start,
    List,
    Logs,
    Send,
    Stop,
}

struct BackgroundToolContext {
    manager: Arc<BackgroundTaskManager>,
    shell: BackgroundTaskOptions,
}

struct BackgroundTool {
    kind: BackgroundToolKind,
    context: Arc<BackgroundToolContext>,
}

/// 按 TS 顺序创建五个后台任务工具，共享同一管理器与 Shell 选项。
pub fn create_background_task_tools(
    manager: Arc<BackgroundTaskManager>,
    options: BackgroundTaskOptions,
) -> Vec<Arc<dyn Tool>> {
    let context = Arc::new(BackgroundToolContext {
        manager,
        shell: options,
    });
    [
        BackgroundToolKind::Start,
        BackgroundToolKind::List,
        BackgroundToolKind::Logs,
        BackgroundToolKind::Send,
        BackgroundToolKind::Stop,
    ]
    .into_iter()
    .map(|kind| {
        Arc::new(BackgroundTool {
            kind,
            context: context.clone(),
        }) as Arc<dyn Tool>
    })
    .collect()
}

impl Tool for BackgroundTool {
    fn name(&self) -> &str {
        match self.kind {
            BackgroundToolKind::Start => "background_start",
            BackgroundToolKind::List => "background_list",
            BackgroundToolKind::Logs => "background_logs",
            BackgroundToolKind::Send => "background_send",
            BackgroundToolKind::Stop => "background_stop",
        }
    }

    fn description(&self) -> &str {
        match self.kind {
            BackgroundToolKind::Start => {
                "Start a long-running shell command in the background and return its task ID immediately. Use the same shell syntax as the shell tool. Completion is reported automatically, including on the next turn if this turn ends first. Use background_logs for output and background_stop to terminate it."
            }
            BackgroundToolKind::List => {
                "List background shell tasks belonging to this session, including their running or exit status."
            }
            BackgroundToolKind::Logs => {
                "Read buffered output from a background task. Pass nextOffset from the previous result to read only new output."
            }
            BackgroundToolKind::Send => {
                "Send text to a running background task's standard input. Input can execute commands or confirm destructive actions and requires high-risk approval."
            }
            BackgroundToolKind::Stop => {
                "Stop a running background task by ID and terminate its process tree."
            }
        }
    }

    fn parameters(&self) -> Map<String, Value> {
        match self.kind {
            BackgroundToolKind::Start => start_schema(),
            BackgroundToolKind::List => empty_schema(),
            BackgroundToolKind::Logs => logs_schema(),
            BackgroundToolKind::Send => input_schema(),
            BackgroundToolKind::Stop => task_id_schema(),
        }
    }

    fn resource(&self) -> ToolResource {
        match self.kind {
            BackgroundToolKind::Start | BackgroundToolKind::Send | BackgroundToolKind::Stop => {
                ToolResource::Shell
            }
            BackgroundToolKind::List | BackgroundToolKind::Logs => ToolResource::Read,
        }
    }

    fn risk(&self) -> Option<ToolRisk> {
        match self.kind {
            BackgroundToolKind::Send => Some(ToolRisk {
                level: ToolRiskLevel::High,
                rule: "background-stdin",
            }),
            BackgroundToolKind::Stop => Some(ToolRisk {
                level: ToolRiskLevel::High,
                rule: "background-stop",
            }),
            BackgroundToolKind::Start | BackgroundToolKind::List | BackgroundToolKind::Logs => None,
        }
    }

    fn command(&self, arguments: &Map<String, Value>) -> Option<String> {
        match self.kind {
            BackgroundToolKind::Start => arguments
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_owned),
            BackgroundToolKind::Send => arguments
                .get("input")
                .and_then(Value::as_str)
                .map(str::to_owned),
            BackgroundToolKind::List | BackgroundToolKind::Logs | BackgroundToolKind::Stop => None,
        }
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let arguments = arguments.clone();
        match self.kind {
            BackgroundToolKind::Start => {
                let parsed = parse_start_arguments(arguments)?;
                Ok(start_normalized(&parsed))
            }
            BackgroundToolKind::List => {
                parse_list_arguments(arguments)?;
                Ok(Map::new())
            }
            BackgroundToolKind::Logs => {
                let parsed = parse_logs_arguments(arguments)?;
                Ok(logs_normalized(&parsed))
            }
            BackgroundToolKind::Send => {
                let parsed = parse_send_arguments(arguments)?;
                Ok(send_normalized(&parsed))
            }
            BackgroundToolKind::Stop => {
                let task_id = parse_stop_arguments(arguments)?;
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
                BackgroundToolKind::Start => {
                    let parsed = parse_start_arguments(arguments).map_err(ToolError::new)?;
                    let task_id = self
                        .context
                        .manager
                        .start(
                            &parsed.command,
                            context,
                            &self.context.shell,
                            parsed.timeout_sec,
                        )
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!(
                        "Background task {task_id} started."
                    )))
                }
                BackgroundToolKind::List => {
                    parse_list_arguments(arguments).map_err(ToolError::new)?;
                    let tasks = self.context.manager.list(&context.session_id);
                    if tasks.is_empty() {
                        return Ok(ToolResult::text("No background tasks."));
                    }
                    let mut content = String::new();
                    for (index, task) in tasks.iter().enumerate() {
                        if index > 0 {
                            content.push('\n');
                        }
                        content.push_str(&task.id);
                        content.push(' ');
                        content.push_str(task.status.as_str());
                        if let Some(exit_code) = task.exit_code {
                            content.push_str(&format!(" exit={exit_code}"));
                        }
                    }
                    Ok(ToolResult::text(content))
                }
                BackgroundToolKind::Logs => {
                    let parsed = parse_logs_arguments(arguments).map_err(ToolError::new)?;
                    let logs = self
                        .context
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
                BackgroundToolKind::Send => {
                    let parsed = parse_send_arguments(arguments).map_err(ToolError::new)?;
                    self.context
                        .manager
                        .write(&context.session_id, &parsed.task_id, &parsed.input)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!(
                        "Input sent to background task {}.",
                        parsed.task_id
                    )))
                }
                BackgroundToolKind::Stop => {
                    let task_id = parse_stop_arguments(arguments).map_err(ToolError::new)?;
                    self.context
                        .manager
                        .stop(&context.session_id, &task_id)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!(
                        "Background task {task_id} stopped."
                    )))
                }
            }
        })
    }
}

pub(crate) fn schema_object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => unreachable!("background task schema is a JSON object"),
    }
}

pub(crate) fn task_id_property() -> Value {
    json!({
        "type": "string",
        "format": "uuid",
        "pattern": UUID_PATTERN
    })
}

fn start_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "command": {
                "type": "string",
                "minLength": 1,
                "description": "Command to run in the background from the workspace root."
            },
            "timeout": {
                "description": "Optional timeout in seconds.",
                "type": "number",
                "exclusiveMinimum": 0,
                "maximum": 86_400
            }
        },
        "required": ["command"],
        "additionalProperties": false
    }))
}

pub(crate) fn empty_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
}

pub(crate) fn task_id_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "taskId": task_id_property()
        },
        "required": ["taskId"],
        "additionalProperties": false
    }))
}

pub(crate) fn logs_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "taskId": task_id_property(),
            "offset": {
                "default": 0,
                "type": "integer",
                "minimum": 0,
                "maximum": 9_007_199_254_740_991_i64
            }
        },
        "required": ["taskId", "offset"],
        "additionalProperties": false
    }))
}

fn input_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "taskId": task_id_property(),
            "input": {
                "type": "string",
                "maxLength": MAX_INPUT_LENGTH
            }
        },
        "required": ["taskId", "input"],
        "additionalProperties": false
    }))
}

#[derive(Debug, Clone, PartialEq)]
struct StartArgs {
    command: String,
    timeout_value: Option<Value>,
    timeout_sec: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LogsArgs {
    task_id: String,
    offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SendArgs {
    task_id: String,
    input: String,
}

pub(crate) fn invalid_input(expected: &str, value: &Value) -> String {
    format!(
        "Invalid input: expected {expected}, received {}",
        json_type_name(value)
    )
}

fn parse_start_arguments(mut arguments: Map<String, Value>) -> Result<StartArgs, String> {
    let command = match arguments.remove("command") {
        Some(Value::String(command)) if !command.is_empty() => command,
        Some(Value::String(_)) => {
            return Err("command: Too small: expected string to have >=1 characters".to_owned());
        }
        Some(value) => return Err(format!("command: {}", invalid_input("string", &value))),
        None => {
            return Err("command: Invalid input: expected string, received undefined".to_owned());
        }
    };
    let timeout_value = arguments.remove("timeout");
    let timeout_sec = match &timeout_value {
        None => None,
        Some(Value::Number(number)) => {
            let seconds = number.as_f64().unwrap_or(f64::INFINITY);
            if seconds <= 0.0 {
                return Err("timeout: Too small: expected number to be >0".to_owned());
            }
            if seconds > MAX_TIMEOUT_SECONDS {
                return Err("timeout: Too big: expected number to be <=86400".to_owned());
            }
            Some(seconds)
        }
        Some(value) => {
            return Err(format!("timeout: {}", invalid_input("number", value)));
        }
    };
    Ok(StartArgs {
        command,
        timeout_value,
        timeout_sec,
    })
}

fn parse_list_arguments(_arguments: Map<String, Value>) -> Result<(), String> {
    Ok(())
}

pub(crate) fn parse_task_id(arguments: &mut Map<String, Value>) -> Result<String, String> {
    match arguments.remove("taskId") {
        Some(Value::String(task_id)) => {
            if is_zod_uuid(&task_id) {
                Ok(task_id)
            } else {
                Err("taskId: Invalid UUID".to_owned())
            }
        }
        Some(value) => Err(format!("taskId: {}", invalid_input("string", &value))),
        None => Err("taskId: Invalid input: expected string, received undefined".to_owned()),
    }
}

pub(crate) fn parse_offset(value: Option<Value>) -> Result<u64, String> {
    let Some(value) = value else {
        return Ok(0);
    };
    let Value::Number(number) = &value else {
        return Err(format!("offset: {}", invalid_input("number", &value)));
    };
    let offset = number.as_f64().unwrap_or(f64::INFINITY);
    if !offset.is_finite() {
        return Err("offset: Invalid input: expected number, received number".to_owned());
    }
    if offset.fract() != 0.0 {
        return Err("offset: Invalid input: expected int, received number".to_owned());
    }
    if offset < 0.0 {
        return Err("offset: Too small: expected number to be >=0".to_owned());
    }
    if offset > MAX_SAFE_INTEGER {
        return Err("offset: Too big: expected int to be <=9007199254740991".to_owned());
    }
    Ok(offset as u64)
}

fn parse_logs_arguments(mut arguments: Map<String, Value>) -> Result<LogsArgs, String> {
    let task_id = parse_task_id(&mut arguments)?;
    let offset = parse_offset(arguments.remove("offset"))?;
    Ok(LogsArgs { task_id, offset })
}

fn parse_send_arguments(mut arguments: Map<String, Value>) -> Result<SendArgs, String> {
    let task_id = parse_task_id(&mut arguments)?;
    let input = match arguments.remove("input") {
        Some(Value::String(input)) => {
            if input.encode_utf16().count() > MAX_INPUT_LENGTH {
                return Err(format!(
                    "input: Too big: expected string to have <={MAX_INPUT_LENGTH} characters"
                ));
            }
            input
        }
        Some(value) => return Err(format!("input: {}", invalid_input("string", &value))),
        None => {
            return Err("input: Invalid input: expected string, received undefined".to_owned());
        }
    };
    Ok(SendArgs { task_id, input })
}

fn parse_stop_arguments(mut arguments: Map<String, Value>) -> Result<String, String> {
    parse_task_id(&mut arguments)
}

fn start_normalized(parsed: &StartArgs) -> Map<String, Value> {
    let mut normalized = Map::new();
    normalized.insert("command".to_owned(), Value::String(parsed.command.clone()));
    if let Some(timeout) = &parsed.timeout_value {
        normalized.insert("timeout".to_owned(), timeout.clone());
    }
    normalized
}

fn logs_normalized(parsed: &LogsArgs) -> Map<String, Value> {
    let mut normalized = Map::new();
    normalized.insert("taskId".to_owned(), Value::String(parsed.task_id.clone()));
    normalized.insert("offset".to_owned(), Value::from(parsed.offset));
    normalized
}

fn send_normalized(parsed: &SendArgs) -> Map<String, Value> {
    let mut normalized = Map::new();
    normalized.insert("taskId".to_owned(), Value::String(parsed.task_id.clone()));
    normalized.insert("input".to_owned(), Value::String(parsed.input.clone()));
    normalized
}

/// 精确对齐 Zod v4 `z.string().uuid()` 正则：标准 36 位带连字符、版本 1–8、
/// variant 8/9/a/b（大小写不限），外加全零 nil 与全小写 max UUID。
fn is_zod_uuid(value: &str) -> bool {
    if value == "00000000-0000-0000-0000-000000000000"
        || value == "ffffffff-ffff-ffff-ffff-ffffffffffff"
    {
        return true;
    }
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            if *byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    (b'1'..=b'8').contains(&bytes[14])
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_ID: &str = "00000000-0000-4000-8000-000000000000";
    const START_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"command":{"type":"string","minLength":1,"description":"Command to run in the background from the workspace root."},"timeout":{"description":"Optional timeout in seconds.","type":"number","exclusiveMinimum":0,"maximum":86400}},"required":["command"],"additionalProperties":false}"#;
    const TASK_ID_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"}},"required":["taskId"],"additionalProperties":false}"#;
    const LOGS_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"offset":{"default":0,"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["taskId","offset"],"additionalProperties":false}"#;
    const INPUT_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"input":{"type":"string","maxLength":65536}},"required":["taskId","input"],"additionalProperties":false}"#;
    const EMPTY_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{},"additionalProperties":false}"#;

    fn tools() -> Vec<Arc<dyn Tool>> {
        create_background_task_tools(
            Arc::new(BackgroundTaskManager::default()),
            BackgroundTaskOptions::default(),
        )
    }

    fn schema_json(tool: &Arc<dyn Tool>) -> String {
        serde_json::to_string(&Value::Object(tool.parameters())).unwrap()
    }

    fn parse(tool: &Arc<dyn Tool>, value: Value) -> Result<Value, String> {
        tool.parse_arguments(value.as_object().unwrap())
            .map(Value::Object)
    }

    #[test]
    fn schemas_descriptions_resources_and_risk_match_contract() {
        let tools = tools();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
        assert_eq!(
            names,
            [
                "background_start",
                "background_list",
                "background_logs",
                "background_send",
                "background_stop"
            ]
        );
        assert_eq!(
            tools[0].description(),
            "Start a long-running shell command in the background and return its task ID immediately. Use the same shell syntax as the shell tool. Completion is reported automatically, including on the next turn if this turn ends first. Use background_logs for output and background_stop to terminate it."
        );
        assert_eq!(
            tools[1].description(),
            "List background shell tasks belonging to this session, including their running or exit status."
        );
        assert_eq!(
            tools[2].description(),
            "Read buffered output from a background task. Pass nextOffset from the previous result to read only new output."
        );
        assert_eq!(
            tools[3].description(),
            "Send text to a running background task's standard input. Input can execute commands or confirm destructive actions and requires high-risk approval."
        );
        assert_eq!(
            tools[4].description(),
            "Stop a running background task by ID and terminate its process tree."
        );
        assert_eq!(schema_json(&tools[0]), START_SCHEMA_JSON);
        assert_eq!(schema_json(&tools[1]), EMPTY_SCHEMA_JSON);
        assert_eq!(schema_json(&tools[2]), LOGS_SCHEMA_JSON);
        assert_eq!(schema_json(&tools[3]), INPUT_SCHEMA_JSON);
        assert_eq!(schema_json(&tools[4]), TASK_ID_SCHEMA_JSON);
        assert_eq!(
            tools.iter().map(|tool| tool.resource()).collect::<Vec<_>>(),
            [
                ToolResource::Shell,
                ToolResource::Read,
                ToolResource::Read,
                ToolResource::Shell,
                ToolResource::Shell
            ]
        );
        assert_eq!(tools[0].risk(), None);
        assert_eq!(tools[1].risk(), None);
        assert_eq!(tools[2].risk(), None);
        assert_eq!(
            tools[3].risk(),
            Some(ToolRisk {
                level: ToolRiskLevel::High,
                rule: "background-stdin"
            })
        );
        assert_eq!(
            tools[4].risk(),
            Some(ToolRisk {
                level: ToolRiskLevel::High,
                rule: "background-stop"
            })
        );
        let start_args = json!({"command": "echo hi"}).as_object().unwrap().clone();
        let send_args = json!({"taskId": VALID_ID, "input": "yes\n"})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(tools[0].command(&start_args).as_deref(), Some("echo hi"));
        assert_eq!(tools[1].command(&start_args), None);
        assert_eq!(tools[2].command(&start_args), None);
        assert_eq!(tools[3].command(&send_args).as_deref(), Some("yes\n"));
        assert_eq!(tools[4].command(&start_args), None);
        assert_eq!(
            tools[0].command(&json!({"command": 1}).as_object().unwrap().clone()),
            None
        );
        for tool in &tools {
            assert!(!tool.is_concurrency_safe(&Map::new()));
            assert!(tool.paths(&Map::new()).is_empty());
        }
    }

    #[test]
    fn parse_arguments_normalizes_and_strips_unknown_keys() {
        let tools = tools();
        assert_eq!(
            serde_json::to_string(
                &parse(&tools[0], json!({"command": "echo hi", "extra": true})).unwrap()
            )
            .unwrap(),
            r#"{"command":"echo hi"}"#
        );
        assert_eq!(
            serde_json::to_string(
                &parse(
                    &tools[0],
                    json!({"command": "echo hi", "timeout": 1.5, "extra": 1})
                )
                .unwrap()
            )
            .unwrap(),
            r#"{"command":"echo hi","timeout":1.5}"#
        );
        assert_eq!(
            serde_json::to_string(
                &parse(&tools[0], json!({"command": "x", "timeout": 1})).unwrap()
            )
            .unwrap(),
            r#"{"command":"x","timeout":1}"#
        );
        assert_eq!(
            parse(&tools[1], json!({"unexpected": 1})).unwrap(),
            json!({})
        );
        assert_eq!(
            serde_json::to_string(
                &parse(&tools[2], json!({"taskId": VALID_ID, "extra": 1})).unwrap()
            )
            .unwrap(),
            format!(r#"{{"taskId":"{VALID_ID}","offset":0}}"#)
        );
        assert_eq!(
            serde_json::to_string(
                &parse(&tools[2], json!({"taskId": VALID_ID, "offset": 1.0})).unwrap()
            )
            .unwrap(),
            format!(r#"{{"taskId":"{VALID_ID}","offset":1}}"#)
        );
        assert_eq!(
            parse(
                &tools[2],
                json!({"taskId": VALID_ID, "offset": 9007199254740991_u64})
            )
            .unwrap(),
            json!({"taskId": VALID_ID, "offset": 9007199254740991_u64})
        );
        assert_eq!(
            serde_json::to_string(
                &parse(&tools[3], json!({"taskId": VALID_ID, "input": ""})).unwrap()
            )
            .unwrap(),
            format!(r#"{{"taskId":"{VALID_ID}","input":""}}"#)
        );
        assert_eq!(
            serde_json::to_string(&parse(&tools[4], json!({"taskId": VALID_ID, "x": 1})).unwrap())
                .unwrap(),
            format!(r#"{{"taskId":"{VALID_ID}"}}"#)
        );
        // 65,536 个 UTF-16 码元合法（32,768 个 emoji）。
        let max_emoji = "😀".repeat(32_768);
        assert!(parse(&tools[3], json!({"taskId": VALID_ID, "input": max_emoji})).is_ok());
    }

    #[test]
    fn uuid_validation_matches_zod_pattern() {
        for valid in [
            "00000000-0000-4000-8000-000000000000",
            "ffffffff-ffff-4fff-bfff-ffffffffffff",
            "12345678-1234-1234-9234-123456789ABC",
            "00000000-0000-0000-0000-000000000000",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
        ] {
            assert!(is_zod_uuid(valid), "{valid} should be valid");
        }
        for invalid in [
            "",
            "not-a-uuid",
            "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF",
            "00000000-0000-0000-8000-000000000000",
            "00000000-0000-9000-8000-000000000000",
            "00000000-0000-4000-7000-000000000000",
            "00000000000040008000000000000000",
            "00000000-0000-4000-8000-00000000000",
            "00000000-0000-4000-8000-0000000000000",
        ] {
            assert!(!is_zod_uuid(invalid), "{invalid} should be invalid");
        }
    }

    #[test]
    fn parse_errors_match_zod_style_messages() {
        let tools = tools();
        let cases: Vec<(usize, Value, &str)> = vec![
            (
                0,
                json!({}),
                "command: Invalid input: expected string, received undefined",
            ),
            (
                0,
                json!({"command": ""}),
                "command: Too small: expected string to have >=1 characters",
            ),
            (
                0,
                json!({"command": 1}),
                "command: Invalid input: expected string, received number",
            ),
            (
                0,
                json!({"command": "x", "timeout": 0}),
                "timeout: Too small: expected number to be >0",
            ),
            (
                0,
                json!({"command": "x", "timeout": -1}),
                "timeout: Too small: expected number to be >0",
            ),
            (
                0,
                json!({"command": "x", "timeout": 86_401}),
                "timeout: Too big: expected number to be <=86400",
            ),
            (
                0,
                json!({"command": "x", "timeout": "1"}),
                "timeout: Invalid input: expected number, received string",
            ),
            (
                0,
                json!({"command": "x", "timeout": null}),
                "timeout: Invalid input: expected number, received null",
            ),
            (
                2,
                json!({}),
                "taskId: Invalid input: expected string, received undefined",
            ),
            (
                2,
                json!({"taskId": null}),
                "taskId: Invalid input: expected string, received null",
            ),
            (2, json!({"taskId": "bad"}), "taskId: Invalid UUID"),
            (
                2,
                json!({"taskId": VALID_ID, "offset": "1"}),
                "offset: Invalid input: expected number, received string",
            ),
            (
                2,
                json!({"taskId": VALID_ID, "offset": null}),
                "offset: Invalid input: expected number, received null",
            ),
            (
                2,
                json!({"taskId": VALID_ID, "offset": 1.5}),
                "offset: Invalid input: expected int, received number",
            ),
            (
                2,
                json!({"taskId": VALID_ID, "offset": -1.5}),
                "offset: Invalid input: expected int, received number",
            ),
            (
                2,
                json!({"taskId": VALID_ID, "offset": -1}),
                "offset: Too small: expected number to be >=0",
            ),
            (
                2,
                json!({"taskId": VALID_ID, "offset": 9_007_199_254_740_992_u64}),
                "offset: Too big: expected int to be <=9007199254740991",
            ),
            (
                3,
                json!({"taskId": VALID_ID}),
                "input: Invalid input: expected string, received undefined",
            ),
            (
                3,
                json!({"taskId": VALID_ID, "input": 1}),
                "input: Invalid input: expected string, received number",
            ),
            (
                3,
                json!({"taskId": VALID_ID, "input": "a".repeat(65_537)}),
                "input: Too big: expected string to have <=65536 characters",
            ),
            (
                3,
                json!({"taskId": VALID_ID, "input": "😀".repeat(32_769)}),
                "input: Too big: expected string to have <=65536 characters",
            ),
            (4, json!({"taskId": "bad"}), "taskId: Invalid UUID"),
        ];
        for (index, value, expected) in cases {
            assert_eq!(
                parse(&tools[index], value).unwrap_err(),
                expected,
                "tool {}",
                tools[index].name()
            );
        }
    }

    #[test]
    fn decoder_handles_split_multibyte_sequences_independently() {
        let mut decoder = Utf8StreamDecoder::default();
        let bytes = "中".as_bytes();
        assert_eq!(decoder.write(&bytes[..1]), "");
        assert_eq!(decoder.write(&bytes[1..]), "中");
        assert_eq!(decoder.write(&bytes[..2]), "");
        assert_eq!(decoder.end(), "\u{FFFD}");
        assert_eq!(decoder.end(), "");
    }

    #[test]
    fn execute_rejects_invalid_arguments_and_reports_empty_list_before_state_lookup() {
        let tools = tools();
        let context = ToolContext::new("session", ".");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let list = tools[1].execute(Map::new(), &context).await.unwrap();
            assert_eq!(list, ToolResult::text("No background tasks."));
            let logs_error = tools[2]
                .execute(
                    json!({"taskId": VALID_ID, "offset": -1})
                        .as_object()
                        .unwrap()
                        .clone(),
                    &context,
                )
                .await
                .unwrap_err();
            assert_eq!(
                logs_error.message,
                "offset: Too small: expected number to be >=0"
            );
            let send_error = tools[3]
                .execute(
                    json!({"taskId": VALID_ID}).as_object().unwrap().clone(),
                    &context,
                )
                .await
                .unwrap_err();
            assert_eq!(
                send_error.message,
                "input: Invalid input: expected string, received undefined"
            );
            let stop_error = tools[4]
                .execute(
                    json!({"taskId": VALID_ID}).as_object().unwrap().clone(),
                    &context,
                )
                .await
                .unwrap_err();
            assert_eq!(
                stop_error.message,
                format!("Unknown background task: {VALID_ID}")
            );
        });
    }

    #[test]
    fn prune_keeps_the_latest_retained_tasks_per_session() {
        let manager = BackgroundTaskManager::default();
        {
            let mut state = lock(&manager.inner.state);
            for index in 0..(MAX_RETAINED_TASKS + 3) {
                let (started_tx, _) = watch::channel(StartSignal::Ready);
                let (closed_tx, _) = watch::channel(true);
                state.tasks.push(Arc::new(TaskEntry {
                    id: format!("task-{index}"),
                    session_id: "session-a".to_owned(),
                    started_at: index as u64,
                    pid: None,
                    state: Mutex::new(TaskState {
                        status: BackgroundTaskStatus::Exited,
                        exit_code: Some(0),
                        settled: true,
                    }),
                    output: Mutex::new(LogRing::new()),
                    stdin: AsyncMutex::new(None),
                    fallback_kill: Mutex::new(None),
                    started_tx,
                    closed_tx,
                }));
            }
            // 其他会话不受影响。
            let (started_tx, _) = watch::channel(StartSignal::Ready);
            let (closed_tx, _) = watch::channel(true);
            state.tasks.push(Arc::new(TaskEntry {
                id: "other".to_owned(),
                session_id: "session-b".to_owned(),
                started_at: 0,
                pid: None,
                state: Mutex::new(TaskState {
                    status: BackgroundTaskStatus::Exited,
                    exit_code: Some(0),
                    settled: true,
                }),
                output: Mutex::new(LogRing::new()),
                stdin: AsyncMutex::new(None),
                fallback_kill: Mutex::new(None),
                started_tx,
                closed_tx,
            }));
        }
        prune_tasks(&manager.inner, "session-a");
        let state = lock(&manager.inner.state);
        let a: Vec<&str> = state
            .tasks
            .iter()
            .filter(|task| task.session_id == "session-a")
            .map(|task| task.id.as_str())
            .collect();
        assert_eq!(a.len(), MAX_RETAINED_TASKS);
        assert_eq!(a.first().copied(), Some("task-3"));
        let last_id = format!("task-{}", MAX_RETAINED_TASKS + 2);
        assert_eq!(a.last().copied(), Some(last_id.as_str()));
        assert!(state.tasks.iter().any(|task| task.id == "other"));
    }
}
