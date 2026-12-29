//! 一个项目内全部 MCP server 的生命周期（对应原 `mcp/manager.ts`）。
//!
//! 连接在后台进行，不阻塞宿主启动；工具清单是实时快照。连接失败只影响该 server 的
//! 状态，不会让其它 server 或主流程停下来。断开后按固定退避重连，耗尽后停在
//! unreachable，由手动重连恢复。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Map, Value};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::client::{
    CloseCallback, DEFAULT_CALL_TIMEOUT_MS, ErrorCallback, McpClient, McpClientOptions,
    McpRequestOptions, NotificationCallback,
};
use super::config::{ResolvedMcpEnvironment, resolve_mcp_environment};
use super::http::{HttpTransport, HttpTransportOptions};
use super::json_rpc::McpError;
use super::stdio::{DEFAULT_MAX_MESSAGE_BYTES, StdioTransport, StdioTransportOptions};
use super::transport::McpTransport;
use super::types::{
    McpCallResult, McpConnectionStatus, McpRoot, McpServerConfig, McpServerType, McpStatus,
    McpToolInfo,
};
use crate::config::SecretResolverOptions;

/// 首条消息前给仍在握手的 server 的收口窗口；整个管理器只等第一次。
pub const STARTUP_SETTLE_MS: u64 = 3_000;
const STARTUP_POLL_MS: u64 = 100;
/// 断线重连的退避序列；耗尽后停在 unreachable，等手动重连。
pub const RECONNECT_DELAYS_MS: [u64; 5] = [2_000, 4_000, 8_000, 16_000, 30_000];
/// stderr 只留尾部，够说清「为什么连不上」即可。
const STDERR_TAIL_CHARS: usize = 2_000;
const DEFAULT_CLOSE_TIMEOUT_MS: u64 = 2_000;

/// 测试注入：替换传输层构造。
pub type TransportFactory = Arc<
    dyn Fn(&McpServerConfig, &ResolvedMcpEnvironment) -> Result<Arc<dyn McpTransport>, McpError>
        + Send
        + Sync,
>;

/// `McpManager` 的构造选项。
#[derive(Clone)]
pub struct McpManagerOptions {
    pub project_root: PathBuf,
    /// 全部可访问的工作区根；缺省只有 project_root。stdio 的 cwd 仍用主根。
    pub roots: Option<Vec<PathBuf>>,
    pub servers: Vec<McpServerConfig>,
    pub version: String,
    /// `${ENV}` / `!command` 的解析来源；缺省 process.env。
    pub env: Option<HashMap<String, String>>,
    /// 测试注入：替换传输层构造。
    pub transport_factory: Option<TransportFactory>,
    /// 测试注入：重连退避序列。
    pub reconnect_delays_ms: Option<Vec<u64>>,
    /// 测试注入：启动收口窗口。
    pub startup_settle_ms: Option<u64>,
}

#[derive(Clone)]
struct ManagerConfig {
    project_root: PathBuf,
    roots: Option<Vec<PathBuf>>,
    version: String,
    env: Option<HashMap<String, String>>,
    transport_factory: Option<TransportFactory>,
    reconnect_delays_ms: Vec<u64>,
    startup_settle_ms: u64,
}

/// 一个项目内全部 MCP server 的生命周期。
pub struct McpManager {
    config: ManagerConfig,
    connections: StdMutex<Vec<Arc<McpConnection>>>,
    closed: AtomicBool,
    startup_settled: AtomicBool,
}

impl McpManager {
    pub fn new(options: McpManagerOptions) -> Self {
        let config = ManagerConfig {
            project_root: options.project_root,
            roots: options.roots,
            version: options.version,
            env: options.env,
            transport_factory: options.transport_factory,
            reconnect_delays_ms: options
                .reconnect_delays_ms
                .unwrap_or_else(|| RECONNECT_DELAYS_MS.to_vec()),
            startup_settle_ms: options.startup_settle_ms.unwrap_or(STARTUP_SETTLE_MS),
        };
        let connections = options
            .servers
            .iter()
            .map(|server| Arc::new(McpConnection::new(server.clone(), &config)))
            .collect();
        Self {
            config,
            connections: StdMutex::new(connections),
            closed: AtomicBool::new(false),
            startup_settled: AtomicBool::new(false),
        }
    }

    /// 后台启动全部启用的 server；重复调用是幂等的。
    pub fn start(self: &Arc<Self>) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let connections = lock_unpoisoned(&self.connections).clone();
        for connection in connections {
            tokio::spawn(async move {
                connection.start(false).await;
            });
        }
    }

    /// 每个 server 的实时状态，供 `/mcps` 与启动握手轮询。
    pub fn status(&self) -> Vec<McpStatus> {
        lock_unpoisoned(&self.connections)
            .iter()
            .map(|connection| connection.status())
            .collect()
    }

    /// 当前可用的远端工具清单（server 名 + 工具信息）；每次调用按连接状态生成。
    pub fn tool_infos(&self) -> Vec<(String, McpToolInfo)> {
        let connections = lock_unpoisoned(&self.connections).clone();
        let mut tools = Vec::new();
        for connection in connections {
            if !connection.is_connected() {
                continue;
            }
            for info in connection.tool_infos() {
                tools.push((connection.name().to_string(), info));
            }
        }
        tools
    }

    /// 等待握手收口；只等第一次。超时照常放行，迟到的工具下一轮补上。
    pub async fn await_startup(&self) {
        if self.startup_settled.swap(true, Ordering::SeqCst) {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(self.config.startup_settle_ms);
        while Instant::now() < deadline {
            let connections = lock_unpoisoned(&self.connections).clone();
            let all_settled = connections
                .iter()
                .all(|connection| connection.status().status != McpConnectionStatus::Connecting);
            if all_settled {
                return;
            }
            tokio::time::sleep(Duration::from_millis(STARTUP_POLL_MS)).await;
        }
    }

    /// 是否已有同名 server；运行时增删前去重。
    pub fn has_server(&self, name: &str) -> bool {
        lock_unpoisoned(&self.connections)
            .iter()
            .any(|connection| connection.name() == name)
    }

    /// 运行时新增一个 server 并立即后台连接。同名已存在时忽略。
    pub fn add_server(self: &Arc<Self>, config: McpServerConfig) {
        if self.closed.load(Ordering::SeqCst) || self.has_server(&config.name) {
            return;
        }
        let connection = Arc::new(McpConnection::new(config, &self.config));
        lock_unpoisoned(&self.connections).push(Arc::clone(&connection));
        self.startup_settled.store(false, Ordering::SeqCst);
        tokio::spawn(async move {
            connection.start(false).await;
        });
    }

    /// 运行时移除一个 server：停止连接。返回是否命中并移除了该 server。
    pub async fn remove_server(&self, name: &str) -> bool {
        let connection = {
            let mut connections = lock_unpoisoned(&self.connections);
            let Some(index) = connections
                .iter()
                .position(|candidate| candidate.name() == name)
            else {
                return false;
            };
            connections.remove(index)
        };
        connection.stop().await;
        true
    }

    /// 用新配置替换一个 server（先移除旧连接再新增）。
    pub async fn replace_server(self: &Arc<Self>, config: McpServerConfig) {
        self.remove_server(&config.name).await;
        self.add_server(config);
    }

    fn find(&self, name: &str) -> Result<Arc<McpConnection>, McpError> {
        lock_unpoisoned(&self.connections)
            .iter()
            .find(|connection| connection.name() == name)
            .cloned()
            .ok_or_else(|| McpError::Transport(format!("Unknown MCP server: {name}")))
    }

    /// 手动重连一个 server；返回给使用者看的结果说明。
    pub async fn reconnect(self: &Arc<Self>, name: &str) -> Result<String, McpError> {
        let connection = self.find(name)?;
        Ok(connection.reconnect().await)
    }

    /// 检查全部连接；每个 server 一行。
    pub async fn health_check(&self) -> Vec<String> {
        let connections = lock_unpoisoned(&self.connections).clone();
        let handles: Vec<JoinHandle<String>> = connections
            .into_iter()
            .map(|connection| tokio::spawn(async move { connection.health_check().await }))
            .collect();
        let mut results = Vec::with_capacity(handles.len());
        for handle in handles {
            results.push(handle.await.unwrap_or_default());
        }
        results
    }

    /// 调用某个 server 的工具；未知 server、未连接、超时与协议错误都收敛为错误结果。
    pub async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        arguments: Map<String, Value>,
        options: McpRequestOptions,
    ) -> McpCallResult {
        let connection = match self.find(server) {
            Ok(connection) => connection,
            Err(error) => {
                return McpCallResult {
                    content: redact_text(&error.to_string()),
                    is_error: true,
                };
            }
        };
        connection
            .call(tool, arguments, options.signal, options.on_progress)
            .await
    }

    /// 关闭全部连接与重连定时器；可重复调用。
    pub async fn close(self: &Arc<Self>) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let connections = lock_unpoisoned(&self.connections).clone();
        let handles: Vec<JoinHandle<()>> = connections
            .into_iter()
            .map(|connection| {
                tokio::spawn(async move {
                    connection.stop().await;
                })
            })
            .collect();
        for handle in handles {
            let _ = handle.await;
        }
    }
}

#[derive(Clone)]
struct ConnectionOptions {
    project_root: PathBuf,
    roots: Option<Vec<PathBuf>>,
    version: String,
    env: Option<HashMap<String, String>>,
    transport_factory: Option<TransportFactory>,
    reconnect_delays_ms: Vec<u64>,
}

struct ConnectionState {
    status: McpConnectionStatus,
    failure: String,
    stderr_tail: String,
    tool_infos: Vec<McpToolInfo>,
    reconnect_attempts: usize,
    has_reconnect_timer: bool,
    stopped: bool,
    client_generation: u64,
    /// 最近一次启动尝试完成的序号；并发 start 用它合并成同一次尝试。
    start_epoch: u64,
}

/// 单个 server 的连接、状态与重连。
struct McpConnection {
    config: McpServerConfig,
    options: ConnectionOptions,
    state: StdMutex<ConnectionState>,
    client: AsyncMutex<Option<Arc<McpClient>>>,
    start_lock: AsyncMutex<()>,
    reconnect_task: StdMutex<Option<JoinHandle<()>>>,
}

impl McpConnection {
    fn new(config: McpServerConfig, manager: &ManagerConfig) -> Self {
        let status = if config.disabled {
            McpConnectionStatus::Disabled
        } else {
            McpConnectionStatus::Connecting
        };
        Self {
            options: ConnectionOptions {
                project_root: manager.project_root.clone(),
                roots: manager.roots.clone(),
                version: manager.version.clone(),
                env: manager.env.clone(),
                transport_factory: manager.transport_factory.clone(),
                reconnect_delays_ms: manager.reconnect_delays_ms.clone(),
            },
            config,
            state: StdMutex::new(ConnectionState {
                status,
                failure: String::new(),
                stderr_tail: String::new(),
                tool_infos: Vec::new(),
                reconnect_attempts: 0,
                has_reconnect_timer: false,
                stopped: false,
                client_generation: 0,
                start_epoch: 0,
            }),
            client: AsyncMutex::new(None),
            start_lock: AsyncMutex::new(()),
            reconnect_task: StdMutex::new(None),
        }
    }

    fn name(&self) -> &str {
        &self.config.name
    }

    fn tool_infos(&self) -> Vec<McpToolInfo> {
        lock_unpoisoned(&self.state).tool_infos.clone()
    }

    fn is_connected(&self) -> bool {
        lock_unpoisoned(&self.state).status == McpConnectionStatus::Connected
    }

    fn next_generation(&self) -> u64 {
        let mut state = lock_unpoisoned(&self.state);
        state.client_generation = state.client_generation.wrapping_add(1);
        state.client_generation
    }

    /// 启动或重连；失败写进状态，不向调用方抛错。
    async fn start(self: &Arc<Self>, force: bool) {
        let epoch = {
            let state = lock_unpoisoned(&self.state);
            if state.stopped || self.config.disabled {
                return;
            }
            if !force && state.status == McpConnectionStatus::Connected {
                return;
            }
            state.start_epoch
        };
        let _guard = self.start_lock.lock().await;
        {
            let state = lock_unpoisoned(&self.state);
            if state.stopped || self.config.disabled {
                return;
            }
            // 等锁期间已经有人跑过一轮启动/重连：直接共享那次结果，不再额外拉一次连接。
            if state.start_epoch != epoch {
                return;
            }
            if !force && state.status == McpConnectionStatus::Connected {
                return;
            }
        }
        self.start_internal().await;
        let mut state = lock_unpoisoned(&self.state);
        state.start_epoch = state.start_epoch.wrapping_add(1);
    }

    async fn start_internal(self: &Arc<Self>) {
        // 重连前先收掉旧连接：两个连接同时存在会让工具调用落到哪个都不确定。
        self.close_current_client().await;
        {
            let mut state = lock_unpoisoned(&self.state);
            if state.stopped {
                return;
            }
            state.status = McpConnectionStatus::Connecting;
            state.failure.clear();
            state.stderr_tail.clear();
        }

        if self.config.server_type == McpServerType::Sse {
            self.mark_unreachable(
                "SSE transport is not supported; use Streamable HTTP instead".to_string(),
                false,
            );
            return;
        }

        let secret_options = SecretResolverOptions {
            env: self.options.env.as_ref(),
            cancel: None,
        };
        let environment = match resolve_mcp_environment(&self.config, &secret_options).await {
            Ok(environment) => environment,
            Err(error) => {
                self.mark_unreachable(format!("Cannot resolve environment: {error}"), false);
                return;
            }
        };
        if self.is_stopped() {
            return;
        }

        let transport = match &self.options.transport_factory {
            Some(factory) => match factory(&self.config, &environment) {
                Ok(transport) => transport,
                Err(error) => {
                    self.mark_unreachable(error.to_string(), false);
                    return;
                }
            },
            None => match self.create_transport(&environment) {
                Ok(transport) => transport,
                Err(error) => {
                    self.mark_unreachable(error.to_string(), false);
                    return;
                }
            },
        };
        if self.is_stopped() {
            transport.close().await;
            return;
        }

        let generation = self.next_generation();
        let weak = Arc::downgrade(self);
        let on_close: CloseCallback = Arc::new(move || {
            if let Some(connection) = weak.upgrade() {
                connection.handle_disconnect(generation);
            }
        });
        let weak = Arc::downgrade(self);
        let on_notification: NotificationCallback = Arc::new(move |method, _| {
            if method == "notifications/tools/list_changed"
                && let Some(connection) = weak.upgrade()
            {
                tokio::spawn(async move {
                    connection.refresh_tools().await;
                });
            }
        });
        let weak = Arc::downgrade(self);
        let on_error: ErrorCallback = Arc::new(move |text: &str| {
            if let Some(connection) = weak.upgrade() {
                connection.append_error_line(text);
            }
        });
        let call_timeout_ms = self
            .config
            .timeout_seconds
            .map(|seconds| seconds.saturating_mul(1_000))
            .unwrap_or(DEFAULT_CALL_TIMEOUT_MS);
        let roots = self
            .options
            .roots
            .clone()
            .unwrap_or_else(|| vec![self.options.project_root.clone()])
            .iter()
            .map(|root| McpRoot {
                uri: Url::from_file_path(root)
                    .map(|url| url.to_string())
                    .unwrap_or_else(|_| root.to_string_lossy().to_string()),
                name: root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("")
                    .to_string(),
            })
            .collect();
        let client = Arc::new(McpClient::new(
            transport,
            McpClientOptions {
                client_name: "moros".to_string(),
                version: self.options.version.clone(),
                control_timeout_ms: None,
                call_timeout_ms,
                roots: Some(roots),
                on_notification: Some(on_notification),
                on_error: Some(on_error),
                on_close: Some(on_close),
            },
        ));
        *self.client.lock().await = Some(Arc::clone(&client));

        let result: Result<(), McpError> = async {
            client.connect().await?;
            let tools = match client.list_tools(McpRequestOptions::default()).await {
                Ok(tools) => tools,
                // server 没声明 tools 能力时不回答 tools/list；按「没有工具」处理。
                Err(error) if error.is_method_not_found() => Vec::new(),
                Err(error) => return Err(error),
            };
            if self.is_stopped() || !self.is_current_generation(generation) {
                client.close().await;
                return Err(McpError::aborted());
            }
            self.clear_reconnect_timer();
            {
                let mut state = lock_unpoisoned(&self.state);
                state.tool_infos = tools;
                state.status = McpConnectionStatus::Connected;
                state.failure.clear();
                state.stderr_tail.clear();
                state.reconnect_attempts = 0;
                state.has_reconnect_timer = false;
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            let detail = redact_text(&error.to_string());
            self.close_current_client().await;
            if self.is_stopped() {
                return;
            }
            self.mark_unreachable(detail, true);
        }
    }

    fn create_transport(
        self: &Arc<Self>,
        environment: &ResolvedMcpEnvironment,
    ) -> Result<Arc<dyn McpTransport>, McpError> {
        match self.config.server_type {
            McpServerType::Stdio => {
                let weak = Arc::downgrade(self);
                let on_stderr = Arc::new(move |chunk: String| {
                    if let Some(connection) = weak.upgrade() {
                        connection.append_stderr_chunk(&chunk);
                    }
                });
                let transport = StdioTransport::new(StdioTransportOptions {
                    command: self.config.command.clone().unwrap_or_default(),
                    args: self.config.args.clone(),
                    cwd: self.options.project_root.clone(),
                    env: environment.env.clone(),
                    inherit_env: true,
                    max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
                    close_timeout_ms: DEFAULT_CLOSE_TIMEOUT_MS,
                    on_stderr: Some(on_stderr),
                });
                Ok(Arc::new(transport))
            }
            McpServerType::Http => {
                let transport = HttpTransport::new(HttpTransportOptions {
                    url: self.config.url.clone().unwrap_or_default(),
                    headers: environment.headers.clone(),
                    open_get_stream: true,
                })?;
                Ok(Arc::new(transport))
            }
            McpServerType::Sse => Err(McpError::Transport(
                "SSE transport is not supported; use Streamable HTTP instead".to_string(),
            )),
        }
    }

    fn is_stopped(&self) -> bool {
        lock_unpoisoned(&self.state).stopped
    }

    fn is_current_generation(&self, generation: u64) -> bool {
        lock_unpoisoned(&self.state).client_generation == generation
    }

    fn append_stderr_chunk(&self, chunk: &str) {
        let mut state = lock_unpoisoned(&self.state);
        state.stderr_tail = tail_str(&format!("{}{}", state.stderr_tail, chunk));
    }

    fn append_error_line(&self, line: &str) {
        let mut state = lock_unpoisoned(&self.state);
        let combined = if state.stderr_tail.is_empty() {
            line.to_string()
        } else {
            format!("{}\n{}", state.stderr_tail, line)
        };
        state.stderr_tail = tail_str(&combined);
    }

    fn handle_disconnect(self: &Arc<Self>, generation: u64) {
        {
            let mut state = lock_unpoisoned(&self.state);
            if state.stopped
                || self.config.disabled
                || state.client_generation != generation
                || state.status == McpConnectionStatus::Disabled
            {
                return;
            }
            state.status = McpConnectionStatus::Unreachable;
            state.failure = "Connection closed".to_string();
            state.tool_infos.clear();
        }
        self.schedule_reconnect();
    }

    /// 手动重连；返回结果说明。
    async fn reconnect(self: &Arc<Self>) -> String {
        if self.is_stopped() {
            return format!("{} has been removed", self.name());
        }
        if self.config.disabled {
            return format!("{} is disabled in config.toml", self.name());
        }
        self.clear_reconnect_timer();
        {
            let mut state = lock_unpoisoned(&self.state);
            if !state.stopped {
                state.reconnect_attempts = 0;
                state.has_reconnect_timer = false;
            }
        }
        self.start(true).await;
        let state = lock_unpoisoned(&self.state);
        if state.status == McpConnectionStatus::Connected {
            return format!(
                "Reconnected {}: {} tool(s)",
                self.name(),
                state.tool_infos.len()
            );
        }
        let failure = if state.failure.is_empty() {
            "unknown error"
        } else {
            state.failure.as_str()
        };
        format!("Could not reconnect {}: {failure}", self.name())
    }

    /// 健康检查；失败时标记不可用并排期重连。
    async fn health_check(self: &Arc<Self>) -> String {
        if self.is_stopped() {
            return format!("{}: removed", self.name());
        }
        if self.config.disabled {
            return format!("{}: disabled", self.name());
        }
        let client = self.client.lock().await.clone();
        let (status, failure) = {
            let state = lock_unpoisoned(&self.state);
            (state.status, state.failure.clone())
        };
        let Some(client) = client.filter(|_| status == McpConnectionStatus::Connected) else {
            let detail = if failure.is_empty() {
                String::new()
            } else {
                format!(" ({failure})")
            };
            return format!("{}: {}{detail}", self.name(), status.as_str());
        };
        match client.ping(McpRequestOptions::default()).await {
            Ok(()) => format!("{}: ok", self.name()),
            Err(error) => {
                let failure = redact_text(&error.to_string());
                {
                    let mut state = lock_unpoisoned(&self.state);
                    state.failure = failure.clone();
                    state.status = McpConnectionStatus::Unreachable;
                }
                self.close_current_client().await;
                self.schedule_reconnect();
                format!("{}: failed ({failure})", self.name())
            }
        }
    }

    /// 执行一次远端调用；连接不可用时返回错误结果而不是抛错。
    async fn call(
        &self,
        tool: &str,
        args: Map<String, Value>,
        signal: Option<CancellationToken>,
        on_progress: Option<super::client::ProgressCallback>,
    ) -> McpCallResult {
        let client = self.client.lock().await.clone();
        let (status, failure) = {
            let state = lock_unpoisoned(&self.state);
            (state.status, state.failure.clone())
        };
        let Some(client) = client.filter(|_| status == McpConnectionStatus::Connected) else {
            let reason = if failure.is_empty() {
                "not connected yet"
            } else {
                failure.as_str()
            };
            return McpCallResult {
                content: format!("MCP server {} is unavailable: {reason}", self.name()),
                is_error: true,
            };
        };
        let options = McpRequestOptions {
            signal,
            timeout_ms: None,
            on_progress,
        };
        match client.call_tool(tool, args, options).await {
            Ok(result) => result,
            Err(error) => McpCallResult {
                content: format!(
                    "MCP tool {}/{tool} failed: {}",
                    self.name(),
                    redact_text(&error.to_string())
                ),
                is_error: true,
            },
        }
    }

    /// 一行状态；连接失败必须把原因带出来。
    fn status(&self) -> McpStatus {
        let state = lock_unpoisoned(&self.state);
        if state.stopped || self.config.disabled {
            return McpStatus {
                name: self.name().to_string(),
                status: McpConnectionStatus::Disabled,
                detail: String::new(),
            };
        }
        match state.status {
            McpConnectionStatus::Connecting => McpStatus {
                name: self.name().to_string(),
                status: McpConnectionStatus::Connecting,
                detail: String::new(),
            },
            McpConnectionStatus::Connected => McpStatus {
                name: self.name().to_string(),
                status: McpConnectionStatus::Connected,
                detail: if state.tool_infos.is_empty() {
                    "no tools".to_string()
                } else {
                    format!("{} tool(s)", state.tool_infos.len())
                },
            },
            McpConnectionStatus::Unreachable => {
                let mut detail = if state.stderr_tail.is_empty() {
                    state.failure.clone()
                } else {
                    format!("{}\n{}", state.failure, state.stderr_tail)
                };
                if state.has_reconnect_timer {
                    detail.push_str(&format!(
                        " (retrying: attempt {}/{})",
                        state.reconnect_attempts,
                        self.options.reconnect_delays_ms.len()
                    ));
                } else if state.reconnect_attempts >= self.options.reconnect_delays_ms.len() {
                    detail.push_str(" (retries exhausted; reconnect from /mcps)");
                }
                McpStatus {
                    name: self.name().to_string(),
                    status: McpConnectionStatus::Unreachable,
                    detail,
                }
            }
            McpConnectionStatus::Disabled => McpStatus {
                name: self.name().to_string(),
                status: McpConnectionStatus::Disabled,
                detail: String::new(),
            },
        }
    }

    /// 停止连接、清掉重连定时器；幂等。
    async fn stop(self: &Arc<Self>) {
        {
            let mut state = lock_unpoisoned(&self.state);
            if state.stopped {
                return;
            }
            state.stopped = true;
        }
        self.clear_reconnect_timer();
        self.next_generation();
        let client = self.client.lock().await.take();
        if let Some(client) = client {
            client.close().await;
        }
        let _guard = self.start_lock.lock().await;
        let mut state = lock_unpoisoned(&self.state);
        state.tool_infos.clear();
        state.status = McpConnectionStatus::Disabled;
    }

    async fn refresh_tools(self: &Arc<Self>) {
        let client = self.client.lock().await.clone();
        let Some(client) = client else {
            return;
        };
        if !self.is_connected() {
            return;
        }
        match client.list_tools(McpRequestOptions::default()).await {
            Ok(tools) => {
                let mut state = lock_unpoisoned(&self.state);
                if !state.stopped {
                    state.tool_infos = tools;
                }
            }
            Err(error) => {
                self.append_error_line(&redact_text(&error.to_string()));
            }
        }
    }

    fn mark_unreachable(self: &Arc<Self>, message: String, retry: bool) {
        {
            let mut state = lock_unpoisoned(&self.state);
            if state.stopped {
                return;
            }
            state.status = McpConnectionStatus::Unreachable;
            state.failure = redact_text(&message);
            state.tool_infos.clear();
        }
        if retry {
            self.schedule_reconnect();
        }
    }

    /// 断线后的自动重连；退避耗尽就停在 unreachable，等手动重连。
    fn schedule_reconnect(self: &Arc<Self>) {
        let delay = {
            let mut state = lock_unpoisoned(&self.state);
            if state.stopped || self.config.disabled || state.has_reconnect_timer {
                return;
            }
            let Some(delay) = self
                .options
                .reconnect_delays_ms
                .get(state.reconnect_attempts)
                .copied()
            else {
                return;
            };
            state.reconnect_attempts += 1;
            state.has_reconnect_timer = true;
            delay
        };
        let weak = Arc::downgrade(self);
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let Some(connection) = weak.upgrade() else {
                return;
            };
            {
                let mut state = lock_unpoisoned(&connection.state);
                if state.stopped {
                    return;
                }
                state.has_reconnect_timer = false;
            }
            tokio::spawn(async move {
                connection.start(true).await;
            });
        });
        *lock_unpoisoned(&self.reconnect_task) = Some(handle);
    }

    fn clear_reconnect_timer(&self) {
        let handle = lock_unpoisoned(&self.reconnect_task).take();
        if let Some(handle) = handle {
            handle.abort();
        }
    }

    async fn close_current_client(&self) {
        self.next_generation();
        let client = self.client.lock().await.take();
        if let Some(client) = client {
            client.close().await;
        }
    }
}

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

/// 状态行会展示 server 的错误与 stderr，常见的密钥形态先粗脱敏再截断。
pub fn redact_text(text: &str) -> String {
    static KEY_PATTERN: OnceLock<Regex> = OnceLock::new();
    static BEARER_PATTERN: OnceLock<Regex> = OnceLock::new();
    let key_pattern = KEY_PATTERN.get_or_init(|| {
        Regex::new(r"(?i)(api[_-]?key|token|password|secret|authorization)\s*[:=]\s*\S+")
            .expect("valid redact regex")
    });
    let bearer_pattern =
        BEARER_PATTERN.get_or_init(|| Regex::new(r"(?i)Bearer\s+\S+").expect("valid redact regex"));
    let replaced = bearer_pattern.replace_all(text, "Bearer ***");
    key_pattern.replace_all(&replaced, "${1}=***").into_owned()
}

fn tail_str(text: &str) -> String {
    let redacted = redact_text(text);
    let count = redacted.chars().count();
    if count > STDERR_TAIL_CHARS {
        redacted.chars().skip(count - STDERR_TAIL_CHARS).collect()
    } else {
        redacted
    }
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
