//! 会话/工具生命周期钩子：严格读取用户级与项目级 `hooks.json`，并发执行外部命令，
//! 按退出码与 stdout 协议聚合 `allow`/`deny` 决定与附加上下文。
//!
//! 行为契约见 `docs/hooks.md`，对应原 TS 实现 `packages/core/src/harness/hooks.ts`。

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use crate::support::fs_error::is_missing_path;
use crate::tools::tool_utils::is_js_whitespace;

/// 7 个钩子事件，顺序即配置展开与序列化顺序。
pub const HOOK_EVENT_NAMES: [HookEventName; 7] = [
    HookEventName::SessionStart,
    HookEventName::UserPromptSubmit,
    HookEventName::PermissionRequest,
    HookEventName::PreToolUse,
    HookEventName::PostToolUse,
    HookEventName::Stop,
    HookEventName::SessionEnd,
];

const DEFAULT_HOOK_TIMEOUT_MS: u64 = 30_000;
const MIN_HOOK_TIMEOUT_MS: u64 = 100;
const MAX_HOOK_TIMEOUT_MS: u64 = 600_000;
const HOOK_OUTPUT_LIMIT: usize = 16 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;
const STDERR_WARNING_CHARS: usize = 200;
const BLOCKED_REASON: &str = "Blocked by hook";
const KILL_COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 钩子事件名（JSON 中使用 PascalCase 字符串）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum HookEventName {
    SessionStart,
    UserPromptSubmit,
    PermissionRequest,
    PreToolUse,
    PostToolUse,
    Stop,
    SessionEnd,
}

impl HookEventName {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PermissionRequest => "PermissionRequest",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::Stop => "Stop",
            Self::SessionEnd => "SessionEnd",
        }
    }
}

impl fmt::Display for HookEventName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 单条钩子处理命令配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "RawHookHandlerConfig")]
pub struct HookHandlerConfig {
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// 7 个事件各自的可选处理器列表；缺失与空数组等价。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", try_from = "RawHookEvents")]
pub struct HookEvents {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_start: Option<Vec<HookHandlerConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_prompt_submit: Option<Vec<HookHandlerConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_request: Option<Vec<HookHandlerConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_tool_use: Option<Vec<HookHandlerConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_tool_use: Option<Vec<HookHandlerConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<Vec<HookHandlerConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_end: Option<Vec<HookHandlerConfig>>,
}

impl HookEvents {
    /// 按事件取处理器切片；未配置时返回空切片。
    pub fn handlers_for(&self, event: HookEventName) -> &[HookHandlerConfig] {
        match event {
            HookEventName::SessionStart => self.session_start.as_deref().unwrap_or(&[]),
            HookEventName::UserPromptSubmit => self.user_prompt_submit.as_deref().unwrap_or(&[]),
            HookEventName::PermissionRequest => self.permission_request.as_deref().unwrap_or(&[]),
            HookEventName::PreToolUse => self.pre_tool_use.as_deref().unwrap_or(&[]),
            HookEventName::PostToolUse => self.post_tool_use.as_deref().unwrap_or(&[]),
            HookEventName::Stop => self.stop.as_deref().unwrap_or(&[]),
            HookEventName::SessionEnd => self.session_end.as_deref().unwrap_or(&[]),
        }
    }
}

/// 单个 `hooks.json` 文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "RawHooksFile")]
pub struct HooksFile {
    pub enabled: bool,
    pub hooks: HookEvents,
}

impl Default for HooksFile {
    fn default() -> Self {
        Self {
            enabled: true,
            hooks: HookEvents::default(),
        }
    }
}

/// `hooks.json` 的 JSON/schema 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookConfigError(String);

impl fmt::Display for HookConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for HookConfigError {}

/// 解析并严格校验 `hooks.json` 文本；失败返回可读错误。
pub fn parse_hooks_file(raw: &str) -> Result<HooksFile, HookConfigError> {
    serde_json::from_str(raw).map_err(|error| HookConfigError(error.to_string()))
}

/// 返回 `[用户级 hooks.json, 项目级 hooks.json]`；项目根目录按 `path.resolve` 语义转为绝对路径。
pub fn hook_file_paths(home_dir: &Path, project_root: &Path) -> [PathBuf; 2] {
    let resolved_project =
        std::path::absolute(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    [
        home_dir.join(".moros").join("hooks.json"),
        resolved_project.join(".moros").join("hooks.json"),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawHookHandlerConfig {
    command: String,
    #[serde(default, deserialize_with = "deserialize_present")]
    matcher: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    timeout_ms: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", deny_unknown_fields, default)]
struct RawHookEvents {
    #[serde(default, deserialize_with = "deserialize_present_handlers")]
    session_start: Option<Vec<RawHookHandlerConfig>>,
    #[serde(default, deserialize_with = "deserialize_present_handlers")]
    user_prompt_submit: Option<Vec<RawHookHandlerConfig>>,
    #[serde(default, deserialize_with = "deserialize_present_handlers")]
    permission_request: Option<Vec<RawHookHandlerConfig>>,
    #[serde(default, deserialize_with = "deserialize_present_handlers")]
    pre_tool_use: Option<Vec<RawHookHandlerConfig>>,
    #[serde(default, deserialize_with = "deserialize_present_handlers")]
    post_tool_use: Option<Vec<RawHookHandlerConfig>>,
    #[serde(default, deserialize_with = "deserialize_present_handlers")]
    stop: Option<Vec<RawHookHandlerConfig>>,
    #[serde(default, deserialize_with = "deserialize_present_handlers")]
    session_end: Option<Vec<RawHookHandlerConfig>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct RawHooksFileFields {
    enabled: bool,
    #[serde(default, deserialize_with = "deserialize_raw_events")]
    hooks: RawHookEvents,
}

impl Default for RawHooksFileFields {
    fn default() -> Self {
        Self {
            enabled: true,
            hooks: RawHookEvents::default(),
        }
    }
}

struct RawHooksFile {
    enabled: bool,
    hooks: RawHookEvents,
}

impl<'de> Deserialize<'de> for RawHooksFile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(serde::de::Error::custom(
                "expected hooks config to be a JSON object",
            ));
        }
        let fields: RawHooksFileFields =
            serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self {
            enabled: fields.enabled,
            hooks: fields.hooks,
        })
    }
}

/// 与 serde `Option` 不同：字段存在但值为 `null` 时走 `T` 的反序列化并报错，
/// 只有字段缺失才使用 `#[serde(default)]` 得到 `None`，对齐 zod `.optional()`。
fn deserialize_present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn deserialize_raw_events<'de, D>(deserializer: D) -> Result<RawHookEvents, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    if !value.is_object() {
        return Err(serde::de::Error::custom(
            "expected hooks to be a JSON object",
        ));
    }
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

/// 事件字段：缺失不调用；存在时必须是数组，且每个元素必须是 JSON 对象
/// （serde 默认允许结构体从数组按位置反序列化，这里显式拒绝以对齐 zod 对象校验）。
fn deserialize_present_handlers<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<RawHookHandlerConfig>>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    let Value::Array(items) = value else {
        return Err(serde::de::Error::custom("expected a JSON array"));
    };
    let mut handlers = Vec::with_capacity(items.len());
    for item in items {
        if !item.is_object() {
            return Err(serde::de::Error::custom(
                "expected hook handler to be a JSON object",
            ));
        }
        handlers.push(serde_json::from_value(item).map_err(serde::de::Error::custom)?);
    }
    Ok(Some(handlers))
}

impl TryFrom<RawHookHandlerConfig> for HookHandlerConfig {
    type Error = String;

    fn try_from(raw: RawHookHandlerConfig) -> Result<Self, Self::Error> {
        if raw.command.is_empty() {
            return Err("command must not be empty".to_owned());
        }
        if let Some(timeout_ms) = raw.timeout_ms
            && !(MIN_HOOK_TIMEOUT_MS..=MAX_HOOK_TIMEOUT_MS).contains(&timeout_ms)
        {
            return Err(format!(
                "timeoutMs must be between {MIN_HOOK_TIMEOUT_MS} and {MAX_HOOK_TIMEOUT_MS}"
            ));
        }
        Ok(Self {
            command: raw.command,
            matcher: raw.matcher,
            timeout_ms: raw.timeout_ms,
        })
    }
}

fn convert_handlers(
    event: HookEventName,
    handlers: Option<Vec<RawHookHandlerConfig>>,
) -> Result<Option<Vec<HookHandlerConfig>>, String> {
    let Some(handlers) = handlers else {
        return Ok(None);
    };
    let mut converted = Vec::with_capacity(handlers.len());
    for (index, handler) in handlers.into_iter().enumerate() {
        let handler = HookHandlerConfig::try_from(handler)
            .map_err(|error| format!("{}[{index}]: {error}", event.as_str()))?;
        converted.push(handler);
    }
    Ok(Some(converted))
}

impl TryFrom<RawHookEvents> for HookEvents {
    type Error = String;

    fn try_from(raw: RawHookEvents) -> Result<Self, Self::Error> {
        Ok(Self {
            session_start: convert_handlers(HookEventName::SessionStart, raw.session_start)?,
            user_prompt_submit: convert_handlers(
                HookEventName::UserPromptSubmit,
                raw.user_prompt_submit,
            )?,
            permission_request: convert_handlers(
                HookEventName::PermissionRequest,
                raw.permission_request,
            )?,
            pre_tool_use: convert_handlers(HookEventName::PreToolUse, raw.pre_tool_use)?,
            post_tool_use: convert_handlers(HookEventName::PostToolUse, raw.post_tool_use)?,
            stop: convert_handlers(HookEventName::Stop, raw.stop)?,
            session_end: convert_handlers(HookEventName::SessionEnd, raw.session_end)?,
        })
    }
}

impl TryFrom<RawHooksFile> for HooksFile {
    type Error = String;

    fn try_from(raw: RawHooksFile) -> Result<Self, Self::Error> {
        let hooks = HookEvents::try_from(raw.hooks).map_err(|error| format!("hooks: {error}"))?;
        Ok(Self {
            enabled: raw.enabled,
            hooks,
        })
    }
}

/// 写到钩子命令 stdin 的 JSON 载荷（一行，以 `\n` 结束）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookInput {
    pub event: HookEventName,
    pub session_id: String,
    pub project_root: PathBuf,
    pub cwd: PathBuf,
    pub timestamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_text: Option<String>,
}

impl HookInput {
    pub fn new(
        event: HookEventName,
        session_id: impl Into<String>,
        project_root: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
        timestamp: impl Into<String>,
    ) -> Self {
        Self {
            event,
            session_id: session_id.into(),
            project_root: project_root.into(),
            cwd: cwd.into(),
            timestamp: timestamp.into(),
            prompt: None,
            tool: None,
            tool_input: None,
            tool_result: None,
            is_error: None,
            reason: None,
            final_text: None,
        }
    }
}

/// `Core::run_hooks` 风格的触发参数：`cwd`/`timestamp` 可省略，事件由调用点传入。
///
/// 取消信号不放在本结构中；Rust 侧由 `HookRunner::run` 的 `signal` 参数单独传入。
#[derive(Debug, Clone, PartialEq)]
pub struct HookTriggerInput {
    pub session_id: String,
    pub project_root: PathBuf,
    pub cwd: Option<PathBuf>,
    pub timestamp: Option<String>,
    pub prompt: Option<String>,
    pub tool: Option<String>,
    pub tool_input: Option<Value>,
    pub tool_result: Option<Value>,
    pub is_error: Option<bool>,
    pub reason: Option<String>,
    pub final_text: Option<String>,
}

impl HookTriggerInput {
    /// 补齐 `cwd`（缺省为 `project_root`）与 `timestamp`（缺省用 `default_timestamp`）。
    pub fn into_input(
        self,
        event: HookEventName,
        default_timestamp: impl Into<String>,
    ) -> HookInput {
        let cwd = self.cwd.unwrap_or_else(|| self.project_root.clone());
        let timestamp = match self.timestamp {
            Some(timestamp) => timestamp,
            None => default_timestamp.into(),
        };
        HookInput {
            event,
            session_id: self.session_id,
            project_root: self.project_root,
            cwd,
            timestamp,
            prompt: self.prompt,
            tool: self.tool,
            tool_input: self.tool_input,
            tool_result: self.tool_result,
            is_error: self.is_error,
            reason: self.reason,
            final_text: self.final_text,
        }
    }
}

/// JSON 输出中的决定类型，只接受 `allow` / `deny`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HookDecisionKind {
    Allow,
    Deny,
}

/// 单个钩子命令的成功决定。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookDecision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<HookDecisionKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// 同一事件全部钩子命令聚合后的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookOutcome {
    pub decisions: Vec<HookDecision>,
    pub additional_context: String,
    pub denied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

pub type HookRunFuture<'a> = Pin<Box<dyn Future<Output = HookOutcome> + Send + 'a>>;

/// 可注入的钩子执行端口（后续 `harness/pipeline` 与 Core 通过它触发钩子）。
pub trait HookRunner: Send + Sync {
    fn run(
        &self,
        event: HookEventName,
        input: HookInput,
        signal: Option<CancellationToken>,
    ) -> HookRunFuture<'_>;
}

pub type HookWarningCallback = Arc<dyn Fn(String) + Send + Sync>;

pub type HookTrustChecker = Arc<
    dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send>> + Send + Sync,
>;

/// `HookManager` 构造选项。不注入 `spawn`/`readFile`：生产路径直接走真实文件与 shell，
/// 测试通过临时目录与脚本覆盖真实进程行为。
#[derive(Clone)]
pub struct HookManagerOptions {
    pub home_dir: PathBuf,
    pub on_warning: Option<HookWarningCallback>,
    pub env: Option<HashMap<String, String>>,
    pub is_trusted: Option<HookTrustChecker>,
}

impl HookManagerOptions {
    pub fn new(home_dir: impl Into<PathBuf>) -> Self {
        Self {
            home_dir: home_dir.into(),
            on_warning: None,
            env: None,
            is_trusted: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfiguredHookHandler {
    event: HookEventName,
    config: HookHandlerConfig,
}

type LoadedHandlers = Arc<[ConfiguredHookHandler]>;
type LoadedHandlersCell = Arc<OnceCell<LoadedHandlers>>;
type LoadedCache = HashMap<(PathBuf, PathBuf), LoadedHandlersCell>;

/// 负责读取/缓存 `hooks.json` 并执行钩子命令的默认 `HookRunner`。
pub struct HookManager {
    home_dir: PathBuf,
    on_warning: Option<HookWarningCallback>,
    env: Option<HashMap<String, String>>,
    is_trusted: Option<HookTrustChecker>,
    loaded: StdMutex<LoadedCache>,
}

impl HookManager {
    pub fn new(options: HookManagerOptions) -> Self {
        Self {
            home_dir: options.home_dir,
            on_warning: options.on_warning,
            env: options.env,
            is_trusted: options.is_trusted,
            loaded: StdMutex::new(HashMap::new()),
        }
    }

    fn warn(&self, message: String) {
        if let Some(callback) = &self.on_warning {
            callback(message);
        }
    }

    fn load_cell(&self, project_root: &Path) -> LoadedHandlersCell {
        let key = (self.home_dir.clone(), project_root.to_path_buf());
        let mut loaded = self
            .loaded
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(loaded.entry(key).or_default())
    }

    async fn handlers(&self, project_root: &Path) -> LoadedHandlers {
        let cell = self.load_cell(project_root);
        cell.get_or_init(|| async { Arc::from(self.load_files(project_root).await) })
            .await
            .clone()
    }

    async fn trusted_paths(&self, project_root: &Path) -> Vec<PathBuf> {
        let [user_path, project_path] = hook_file_paths(&self.home_dir, project_root);
        let Some(checker) = &self.is_trusted else {
            return vec![user_path, project_path];
        };
        match checker(project_root.to_path_buf()).await {
            Ok(true) => vec![user_path, project_path],
            Ok(false) => vec![user_path],
            Err(error) => {
                self.warn(format!(
                    "Could not verify workspace trust for hooks: {error}"
                ));
                vec![user_path]
            }
        }
    }

    async fn load_files(&self, project_root: &Path) -> Vec<ConfiguredHookHandler> {
        let paths = self.trusted_paths(project_root).await;
        let mut handlers = Vec::new();
        for path in paths {
            let bytes = match tokio::fs::read(&path).await {
                Ok(bytes) => bytes,
                Err(error) => {
                    if !is_missing_path(&error) {
                        self.warn(format!(
                            "Could not read hooks config {}: {error}",
                            path.display()
                        ));
                    }
                    continue;
                }
            };
            let raw = String::from_utf8_lossy(&bytes);
            let file = match parse_hooks_file(&raw) {
                Ok(file) => file,
                Err(error) => {
                    self.warn(format!("Invalid hooks config {}: {error}", path.display()));
                    continue;
                }
            };
            if !file.enabled {
                continue;
            }
            for event in HOOK_EVENT_NAMES {
                for config in file.hooks.handlers_for(event) {
                    handlers.push(ConfiguredHookHandler {
                        event,
                        config: config.clone(),
                    });
                }
            }
        }
        handlers
    }

    async fn run_hooks(
        &self,
        event: HookEventName,
        input: HookInput,
        signal: Option<CancellationToken>,
    ) -> HookOutcome {
        let handlers = self.handlers(&input.project_root).await;
        let matched: Vec<ConfiguredHookHandler> = handlers
            .iter()
            .filter(|handler| {
                handler.event == event
                    && matches_hook(handler.config.matcher.as_deref(), input.tool.as_deref())
            })
            .cloned()
            .collect();
        if matched.is_empty() {
            return HookOutcome::default();
        }

        let stdin_json: Arc<str> = match serde_json::to_string(&input) {
            Ok(mut text) => {
                text.push('\n');
                Arc::from(text)
            }
            Err(error) => {
                self.warn(format!(
                    "{event} hook failed: could not serialize hook input: {error}"
                ));
                return HookOutcome::default();
            }
        };

        let project_root = input.project_root;
        let mut handles = Vec::with_capacity(matched.len());
        for handler in matched {
            let stdin_json = Arc::clone(&stdin_json);
            let project_root = project_root.clone();
            let env = self.env.clone();
            let on_warning = self.on_warning.clone();
            let signal = signal.clone();
            handles.push(tokio::spawn(async move {
                match execute_handler(
                    &handler,
                    event,
                    stdin_json,
                    &project_root,
                    env.as_ref(),
                    on_warning.as_ref(),
                    signal,
                )
                .await
                {
                    Ok(decision) => decision,
                    Err(error) => {
                        emit_warning(on_warning.as_ref(), format!("{event} hook failed: {error}"));
                        None
                    }
                }
            }));
        }

        let mut decisions = Vec::with_capacity(handles.len());
        for handle in handles {
            match handle.await {
                Ok(Some(decision)) => decisions.push(decision),
                Ok(None) => {}
                Err(error) => self.warn(format!("{event} hook failed: {error}")),
            }
        }

        let denied = decisions
            .iter()
            .any(|decision| decision.decision == Some(HookDecisionKind::Deny));
        let reason = decisions
            .iter()
            .find(|decision| decision.decision == Some(HookDecisionKind::Deny))
            .and_then(|decision| decision.reason.clone());
        let additional_context = decisions
            .iter()
            .filter_map(|decision| decision.additional_context.as_deref())
            .map(js_trim)
            .filter(|context| !context.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");

        HookOutcome {
            decisions,
            additional_context,
            denied,
            reason,
        }
    }
}

impl HookRunner for HookManager {
    fn run(
        &self,
        event: HookEventName,
        input: HookInput,
        signal: Option<CancellationToken>,
    ) -> HookRunFuture<'_> {
        Box::pin(async move { self.run_hooks(event, input, signal).await })
    }
}

enum WaitOutcome {
    Completed(std::io::Result<std::process::ExitStatus>, Vec<u8>, Vec<u8>),
    TimedOut,
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
async fn execute_handler(
    handler: &ConfiguredHookHandler,
    event: HookEventName,
    stdin_json: Arc<str>,
    project_root: &Path,
    env: Option<&HashMap<String, String>>,
    on_warning: Option<&HookWarningCallback>,
    signal: Option<CancellationToken>,
) -> Result<Option<HookDecision>, String> {
    if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
        return Err("hook was cancelled".to_owned());
    }

    let mut command = shell_command(&handler.config.command);
    command
        .current_dir(project_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(env) = env {
        command.env_clear();
        command.envs(env);
    }
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let timeout =
        Duration::from_millis(handler.config.timeout_ms.unwrap_or(DEFAULT_HOOK_TIMEOUT_MS));

    let wait_outcome = {
        let wait_for_exit = async {
            let write_stdin = async move {
                if let Some(mut stdin) = stdin {
                    let _ = stdin.write_all(stdin_json.as_bytes()).await;
                    let _ = stdin.shutdown().await;
                }
            };
            let read_stdout = read_limited(stdout);
            let read_stderr = read_limited(stderr);
            let (status, stdout_bytes, stderr_bytes, ()) =
                tokio::join!(child.wait(), read_stdout, read_stderr, write_stdin);
            (status, stdout_bytes, stderr_bytes)
        };
        tokio::pin!(wait_for_exit);
        let timeout_sleep = tokio::time::sleep(timeout);
        tokio::pin!(timeout_sleep);
        let cancelled = wait_for_cancel(signal.clone());
        tokio::pin!(cancelled);
        tokio::select! {
            (status, stdout_bytes, stderr_bytes) = &mut wait_for_exit => {
                WaitOutcome::Completed(status, stdout_bytes, stderr_bytes)
            }
            _ = &mut timeout_sleep => WaitOutcome::TimedOut,
            _ = &mut cancelled => WaitOutcome::Cancelled,
        }
    };

    match wait_outcome {
        WaitOutcome::Completed(Ok(status), stdout_bytes, stderr_bytes) => {
            let stdout = String::from_utf8_lossy(&stdout_bytes);
            let stderr = String::from_utf8_lossy(&stderr_bytes);
            let Some(code) = status.code() else {
                emit_warning(
                    on_warning,
                    format!(
                        "{event} hook exited with signal: {}",
                        truncate_chars(js_trim(&stderr), STDERR_WARNING_CHARS)
                    ),
                );
                return Ok(None);
            };
            if code == 2 {
                let reason = js_trim(&stderr);
                let reason = if reason.is_empty() {
                    BLOCKED_REASON.to_owned()
                } else {
                    reason.to_owned()
                };
                return Ok(Some(HookDecision {
                    decision: Some(HookDecisionKind::Deny),
                    reason: Some(reason),
                    additional_context: None,
                }));
            }
            if code != 0 {
                emit_warning(
                    on_warning,
                    format!(
                        "{event} hook exited with {code}: {}",
                        truncate_chars(js_trim(&stderr), STDERR_WARNING_CHARS)
                    ),
                );
                return Ok(None);
            }
            Ok(parse_hook_output(&stdout, event, on_warning))
        }
        WaitOutcome::Completed(Err(error), _, _) => Err(error.to_string()),
        WaitOutcome::TimedOut => {
            kill_process_tree(&mut child, pid).await;
            emit_warning(on_warning, format!("{event} hook exited with signal: "));
            Ok(None)
        }
        WaitOutcome::Cancelled => {
            kill_process_tree(&mut child, pid).await;
            Err("hook was cancelled".to_owned())
        }
    }
}

fn shell_command(command_line: &str) -> Command {
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::process::CommandExt;

        let program = std::env::var_os("COMSPEC").unwrap_or_else(|| OsString::from("cmd.exe"));
        let mut command = std::process::Command::new(program);
        command
            .arg("/d")
            .arg("/s")
            .arg("/c")
            .raw_arg(format!("\"{command_line}\""));
        command.creation_flags(CREATE_NO_WINDOW);
        Command::from(command)
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(command_line);
        #[cfg(unix)]
        command.process_group(0);
        command
    }
}

async fn read_limited<R>(reader: Option<R>) -> Vec<u8>
where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Vec::new();
    };
    let mut captured = Vec::new();
    let mut buffer = [0_u8; READ_CHUNK_BYTES];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if captured.len() < HOOK_OUTPUT_LIMIT {
                    let remaining = HOOK_OUTPUT_LIMIT - captured.len();
                    let take = remaining.min(read);
                    captured.extend_from_slice(&buffer[..take]);
                }
            }
        }
    }
    captured
}

async fn wait_for_cancel(signal: Option<CancellationToken>) {
    match signal {
        Some(token) => token.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

#[cfg(unix)]
async fn kill_process_tree(child: &mut Child, pid: Option<u32>) {
    if let Some(pid) = pid {
        let mut command = Command::new("kill");
        command
            .args(["-s", "KILL", "--", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = tokio::time::timeout(KILL_COMMAND_TIMEOUT, command.status()).await;
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

#[cfg(windows)]
async fn kill_process_tree(child: &mut Child, pid: Option<u32>) {
    if let Some(pid) = pid {
        let mut command = Command::new("taskkill");
        command
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let _ = tokio::time::timeout(KILL_COMMAND_TIMEOUT, command.status()).await;
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

#[cfg(not(any(unix, windows)))]
async fn kill_process_tree(child: &mut Child, _pid: Option<u32>) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

fn emit_warning(on_warning: Option<&HookWarningCallback>, message: String) {
    if let Some(callback) = on_warning {
        callback(message);
    }
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn matches_hook(matcher: Option<&str>, tool: Option<&str>) -> bool {
    let Some(matcher) = matcher else {
        return true;
    };
    let matcher = js_trim(matcher);
    if matcher.is_empty() || matcher == "*" {
        return true;
    }
    let Some(tool) = tool else {
        return false;
    };
    matcher
        .split(',')
        .map(js_trim)
        .any(|item| item == "*" || item == tool)
}

fn parse_hook_output(
    stdout: &str,
    event: HookEventName,
    on_warning: Option<&HookWarningCallback>,
) -> Option<HookDecision> {
    let text = js_trim(stdout);
    if text.is_empty() {
        return None;
    }
    if !text.starts_with('{') {
        if matches!(
            event,
            HookEventName::SessionStart | HookEventName::UserPromptSubmit | HookEventName::Stop
        ) {
            return Some(HookDecision {
                decision: None,
                reason: None,
                additional_context: Some(text.to_owned()),
            });
        }
        return None;
    }

    let raw: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => {
            emit_warning(on_warning, format!("{event} hook returned invalid JSON"));
            return None;
        }
    };
    let Value::Object(object) = raw else {
        emit_warning(
            on_warning,
            format!("{event} hook returned invalid decision JSON"),
        );
        return None;
    };

    let decision = if let Some(value) = object.get("decision") {
        match value.as_str() {
            Some("allow") => Some(HookDecisionKind::Allow),
            Some("deny") => Some(HookDecisionKind::Deny),
            _ => {
                emit_warning(
                    on_warning,
                    format!("{event} hook returned invalid decision JSON"),
                );
                return None;
            }
        }
    } else {
        None
    };
    let reason = if let Some(value) = object.get("reason") {
        match value {
            Value::String(text) => Some(text.clone()),
            _ => {
                emit_warning(
                    on_warning,
                    format!("{event} hook returned invalid decision JSON"),
                );
                return None;
            }
        }
    } else {
        None
    };
    let additional_context = if let Some(value) = object.get("additionalContext") {
        match value {
            Value::String(text) => Some(text.clone()),
            _ => {
                emit_warning(
                    on_warning,
                    format!("{event} hook returned invalid decision JSON"),
                );
                return None;
            }
        }
    } else {
        None
    };

    Some(HookDecision {
        decision,
        reason,
        additional_context,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;

    fn warning_sink() -> (HookWarningCallback, Arc<Mutex<Vec<String>>>) {
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&warnings);
        let callback: HookWarningCallback = Arc::new(move |message| {
            sink.lock().unwrap().push(message);
        });
        (callback, warnings)
    }

    #[test]
    fn defaults_and_serialization_follow_contract() {
        let empty = parse_hooks_file("{}").unwrap();
        assert!(empty.enabled);
        for event in HOOK_EVENT_NAMES {
            assert!(empty.hooks.handlers_for(event).is_empty());
        }
        assert_eq!(
            serde_json::to_value(&empty).unwrap(),
            json!({"enabled": true, "hooks": {}})
        );

        let raw = r#"{
            "hooks": {
                "UserPromptSubmit": [{"command": "echo context"}],
                "PreToolUse": [{
                    "command": "guard",
                    "matcher": "bash,write",
                    "timeoutMs": 5000
                }],
                "SessionEnd": [{"command": "audit"}]
            }
        }"#;
        let parsed = parse_hooks_file(raw).unwrap();
        assert!(parsed.enabled);
        assert_eq!(
            parsed.hooks.handlers_for(HookEventName::UserPromptSubmit),
            &[HookHandlerConfig {
                command: "echo context".to_owned(),
                matcher: None,
                timeout_ms: None,
            }]
        );
        assert_eq!(
            parsed.hooks.handlers_for(HookEventName::PreToolUse),
            &[HookHandlerConfig {
                command: "guard".to_owned(),
                matcher: Some("bash,write".to_owned()),
                timeout_ms: Some(5000),
            }]
        );
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            json!({
                "enabled": true,
                "hooks": {
                    "UserPromptSubmit": [{"command": "echo context"}],
                    "PreToolUse": [{
                        "command": "guard",
                        "matcher": "bash,write",
                        "timeoutMs": 5000
                    }],
                    "SessionEnd": [{"command": "audit"}]
                }
            })
        );
    }

    #[test]
    fn rejects_unknown_fields_and_wrong_types() {
        let cases = [
            ("[]", "expected hooks config to be a JSON object"),
            ("{\"extra\":1}", "unknown field"),
            ("{\"enabled\":null}", "invalid type"),
            ("{\"hooks\":null}", "expected hooks to be a JSON object"),
            ("{\"hooks\":[]}", "expected hooks to be a JSON object"),
            ("{\"hooks\":{\"Bogus\":[]}}", "unknown field"),
            ("{\"hooks\":{\"PreToolUse\":{}}}", "expected a JSON array"),
            ("{\"hooks\":{\"PreToolUse\":null}}", "expected a JSON array"),
            ("{\"hooks\":{\"PreToolUse\":[\"x\"]}}", "JSON object"),
            (
                "{\"hooks\":{\"PreToolUse\":[{}]}}",
                "missing field `command`",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"\"}]}}",
                "command must not be empty",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":1}]}}",
                "invalid type",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"extra\":1}]}}",
                "unknown field",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"matcher\":null}]}}",
                "invalid type",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"matcher\":1}]}}",
                "invalid type",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":null}]}}",
                "invalid type",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":99}]}}",
                "timeoutMs must be between 100 and 600000",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":600001}]}}",
                "timeoutMs must be between 100 and 600000",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":100.5}]}}",
                "invalid type",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":-1}]}}",
                "expected u64",
            ),
            (
                "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":\"100\"}]}}",
                "invalid type",
            ),
        ];
        for (raw, expected) in cases {
            let error = parse_hooks_file(raw).unwrap_err().to_string();
            assert!(
                error.contains(expected),
                "raw={raw} error={error} expected={expected}"
            );
        }
        let invalid_json = parse_hooks_file("{bad").unwrap_err().to_string();
        assert!(!invalid_json.is_empty());
    }

    #[test]
    fn accepts_timeout_bounds_and_disabled_file() {
        let raw = r#"{
            "enabled": false,
            "hooks": {
                "SessionStart": [{"command": "a", "timeoutMs": 100}],
                "Stop": [{"command": "b", "timeoutMs": 600000}],
                "PostToolUse": []
            }
        }"#;
        let parsed = parse_hooks_file(raw).unwrap();
        assert!(!parsed.enabled);
        assert_eq!(
            parsed.hooks.session_start.as_ref().unwrap()[0].timeout_ms,
            Some(100)
        );
        assert_eq!(
            parsed.hooks.stop.as_ref().unwrap()[0].timeout_ms,
            Some(600000)
        );
        assert_eq!(parsed.hooks.post_tool_use.as_deref(), Some(&[][..]));
        assert!(parsed.hooks.pre_tool_use.is_none());
    }

    #[test]
    fn hook_file_paths_resolve_project_root_only() {
        let home = Path::new("relative-home");
        let project = Path::new("relative-project");
        let paths = hook_file_paths(home, project);
        assert_eq!(paths[0], PathBuf::from("relative-home/.moros/hooks.json"));
        let resolved = std::path::absolute(project).unwrap();
        assert_eq!(paths[1], resolved.join(".moros").join("hooks.json"));
    }

    #[test]
    fn matches_hook_uses_trimmed_comma_separated_exact_names() {
        assert!(matches_hook(None, None));
        assert!(matches_hook(Some(""), None));
        assert!(matches_hook(Some("  \t"), None));
        assert!(matches_hook(Some(" * "), None));
        assert!(!matches_hook(Some("bash"), None));
        assert!(!matches_hook(Some("bash,edit"), None));
        assert!(matches_hook(Some("bash"), Some("bash")));
        assert!(!matches_hook(Some("bash"), Some("Bash")));
        assert!(matches_hook(Some("bash, edit"), Some("edit")));
        assert!(matches_hook(Some("bash,*"), Some("write")));
        assert!(matches_hook(Some("bash,*"), Some("anything")));
        assert!(!matches_hook(Some("bash|edit"), Some("bash")));
        assert!(!matches_hook(Some("bash.*"), Some("bash")));
    }

    #[test]
    fn parse_hook_output_handles_json_decisions() {
        let (warn, warnings) = warning_sink();
        assert_eq!(
            parse_hook_output(
                " \n\t{\"decision\":\"allow\",\"reason\":\"ok\",\"additionalContext\":\" ctx \",\"extra\":1}\n",
                HookEventName::PermissionRequest,
                Some(&warn),
            ),
            Some(HookDecision {
                decision: Some(HookDecisionKind::Allow),
                reason: Some("ok".to_owned()),
                additional_context: Some(" ctx ".to_owned()),
            })
        );
        assert!(warnings.lock().unwrap().is_empty());

        assert_eq!(
            parse_hook_output("{}", HookEventName::PreToolUse, Some(&warn)),
            Some(HookDecision::default())
        );
        assert_eq!(
            parse_hook_output(
                "{\"decision\":\"deny\"}",
                HookEventName::PreToolUse,
                Some(&warn)
            ),
            Some(HookDecision {
                decision: Some(HookDecisionKind::Deny),
                reason: None,
                additional_context: None,
            })
        );
        assert_eq!(
            parse_hook_output(
                "{\"additionalContext\":\"\"}",
                HookEventName::Stop,
                Some(&warn)
            ),
            Some(HookDecision {
                decision: None,
                reason: None,
                additional_context: Some(String::new()),
            })
        );
        assert!(warnings.lock().unwrap().is_empty());
    }

    #[test]
    fn parse_hook_output_warns_and_ignores_invalid_json_or_decision() {
        let (warn, warnings) = warning_sink();
        assert_eq!(
            parse_hook_output("   ", HookEventName::PreToolUse, Some(&warn)),
            None
        );
        assert_eq!(
            parse_hook_output(" \u{feff} ", HookEventName::PreToolUse, Some(&warn)),
            None
        );
        assert_eq!(
            parse_hook_output("{bad", HookEventName::PreToolUse, Some(&warn)),
            None
        );
        assert_eq!(
            warnings.lock().unwrap().as_slice(),
            &["PreToolUse hook returned invalid JSON"]
        );
        warnings.lock().unwrap().clear();

        for raw in [
            "{\"decision\":\"ask\"}",
            "{\"decision\":\"block\"}",
            "{\"decision\":null}",
            "{\"decision\":true}",
            "{\"reason\":1}",
            "{\"reason\":null}",
            "{\"additionalContext\":{}}",
            "{\"additionalContext\":null}",
        ] {
            assert_eq!(
                parse_hook_output(raw, HookEventName::PostToolUse, Some(&warn)),
                None,
                "raw={raw}"
            );
        }
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 8);
        assert!(
            warnings
                .iter()
                .all(|message| message == "PostToolUse hook returned invalid decision JSON")
        );
    }

    #[test]
    fn parse_hook_output_plain_text_only_on_context_events() {
        let (warn, warnings) = warning_sink();
        for event in [
            HookEventName::SessionStart,
            HookEventName::UserPromptSubmit,
            HookEventName::Stop,
        ] {
            assert_eq!(
                parse_hook_output("  \u{feff}plain context \n", event, Some(&warn)),
                Some(HookDecision {
                    decision: None,
                    reason: None,
                    additional_context: Some("plain context".to_owned()),
                })
            );
        }
        for event in [
            HookEventName::PermissionRequest,
            HookEventName::PreToolUse,
            HookEventName::PostToolUse,
            HookEventName::SessionEnd,
        ] {
            assert_eq!(parse_hook_output("plain text", event, Some(&warn)), None);
            assert_eq!(parse_hook_output("[1,2]", event, Some(&warn)), None);
        }
        assert_eq!(
            parse_hook_output("[1,2]", HookEventName::Stop, Some(&warn)),
            Some(HookDecision {
                decision: None,
                reason: None,
                additional_context: Some("[1,2]".to_owned()),
            })
        );
        assert!(warnings.lock().unwrap().is_empty());
    }

    #[test]
    fn trigger_input_fills_cwd_and_timestamp_defaults() {
        let trigger = HookTriggerInput {
            session_id: "s1".to_owned(),
            project_root: PathBuf::from("/tmp/project"),
            cwd: None,
            timestamp: None,
            prompt: Some("hello".to_owned()),
            tool: None,
            tool_input: None,
            tool_result: None,
            is_error: None,
            reason: None,
            final_text: None,
        };
        let input = trigger.into_input(HookEventName::UserPromptSubmit, "2026-12-20T00:00:00.000Z");
        assert_eq!(input.cwd, PathBuf::from("/tmp/project"));
        assert_eq!(input.timestamp, "2026-12-20T00:00:00.000Z");
        assert_eq!(input.prompt.as_deref(), Some("hello"));

        let trigger = HookTriggerInput {
            session_id: "s2".to_owned(),
            project_root: PathBuf::from("/tmp/project"),
            cwd: Some(PathBuf::from("/tmp/other")),
            timestamp: Some("fixed".to_owned()),
            prompt: None,
            tool: Some("bash".to_owned()),
            tool_input: Some(json!({"command": "ls"})),
            tool_result: None,
            is_error: Some(false),
            reason: None,
            final_text: None,
        };
        let input = trigger.into_input(HookEventName::PreToolUse, "ignored");
        assert_eq!(input.cwd, PathBuf::from("/tmp/other"));
        assert_eq!(input.timestamp, "fixed");
        assert_eq!(input.tool.as_deref(), Some("bash"));
        assert_eq!(input.tool_input, Some(json!({"command": "ls"})));
        assert_eq!(input.is_error, Some(false));
    }

    #[tokio::test]
    async fn read_limited_caps_capture_and_drains_rest() {
        let data = vec![b'x'; HOOK_OUTPUT_LIMIT + 100];
        let captured = read_limited(Some(std::io::Cursor::new(data))).await;
        assert_eq!(captured.len(), HOOK_OUTPUT_LIMIT);
        assert!(captured.iter().all(|byte| *byte == b'x'));

        let none: Option<std::io::Cursor<Vec<u8>>> = None;
        assert!(read_limited(none).await.is_empty());
    }

    #[test]
    fn input_json_uses_camel_case_and_omits_absent_fields() {
        let mut input = HookInput::new(
            HookEventName::PreToolUse,
            "sess-1",
            "/tmp/project",
            "/tmp/project/sub",
            "2026-12-20T00:00:00.000Z",
        );
        input.tool = Some("bash".to_owned());
        input.tool_input = Some(json!({"command": "ls"}));
        input.is_error = Some(false);
        let value = serde_json::to_value(&input).unwrap();
        assert_eq!(value["sessionId"], "sess-1");
        assert_eq!(value["projectRoot"], "/tmp/project");
        assert_eq!(value["toolInput"]["command"], "ls");
        assert_eq!(value["isError"], false);
        assert!(value.get("prompt").is_none());
        assert!(value.get("reason").is_none());
        assert!(value.get("finalText").is_none());
    }
}
