//! 工具运行时：Tool trait、工具注册表与工具层公共类型。

use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

pub mod builtin;
pub mod builtins;
pub mod environment;
pub mod output_collector;
pub mod tool_images;
pub mod tool_utils;

pub use builtin::{BuiltinToolOptions, create_builtin_tools};
pub use builtins::{
    AskUserTool, BackgroundTaskFinished, BackgroundTaskLogs, BackgroundTaskManager,
    BackgroundTaskManagerOptions, BackgroundTaskOptions, BackgroundTaskStarted,
    BackgroundTaskStatus, BackgroundTaskSummary, EditTool, FetchedPage, GlobTool, GrepTool,
    LookupHost, LspClient, LspDiagnostic, LspDiagnosticCode, LspDocumentChange, LspDocumentContext,
    LspLocation, LspManager, LspPosition, LspRange, LspTextDocumentIdentifier, LspTextEdit,
    LspWorkspaceEdit, PlanTool, QuestionAnswer, QuestionItem, QuestionOption, QuestionOutcome,
    QuestionRequest, QuestionResult, ReadTool, RequestUserInput, SearchResult, ShellKind,
    ShellTool, ShellToolOptions, SkillBodyReader, SkillScope, SkillSummary, SkillTool, SpecStage,
    SpecTool, SubagentLog, SubagentRunInput, SubagentRunResult, SubagentTaskFinished,
    SubagentTaskLogs, SubagentTaskManager, SubagentTaskManagerOptions, SubagentTaskStarted,
    SubagentTaskStatus, SubagentTaskSummary, TaskRunner, TaskTool, TodoTool, WebFetchOptions,
    WebFetchTool, WebSearchTool, WriteTool, assert_public_destination, body_to_text,
    create_background_task_tools, create_lsp_tools, create_memory_tools, create_shell_arguments,
    create_subagent_task_tools, fetch_with_guards, from_lsp_uri, is_private_address,
    parse_web_search_results, resolve_proxy_url, to_lsp_uri,
};
pub use environment::{EnvironmentOptions, EnvironmentTool, TOOL_NAMES, detect_environment};
pub use output_collector::{
    CollectedOutput, DEFAULT_SPILL_THRESHOLD, OutputCollector, OutputCollectorOptions,
    READ_RESULT_MAX_BYTES, SPILL_READBACK_MAX_BYTES,
};
pub use tool_images::{ToolImageError, ToolImageInput, store_tool_images};
pub use tool_utils::{
    TruncatedText, as_tool_arguments, json_object, truncate_utf8, utf8_boundary_end,
    utf8_boundary_start,
};

/// 工具访问的资源类别；序列化值对齐 TS 的 `"read" | "write" | "shell"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolResource {
    Read,
    Write,
    Shell,
}

/// 工具固定风险等级；审批与策略管线后续消费。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolRiskLevel {
    Low,
    Medium,
    High,
}

/// 工具自报的固定风险（不等同于 shell 命令文本的动态风险分级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolRisk {
    pub level: ToolRiskLevel,
    pub rule: &'static str,
}

/// 工具执行后返回给管线的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolResult {
    pub content: String,
    pub is_error: bool,
    pub changed_paths: Vec<String>,
    pub paused: bool,
    pub images: Vec<ToolImageInput>,
}

impl ToolResult {
    /// 构造一个没有附带字段的成功文本结果。
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            ..Self::default()
        }
    }

    /// 构造一个 `is_error = true` 的错误文本结果。
    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            ..Self::default()
        }
    }
}

/// 工具执行失败的错误消息；管线将其转成 `isError: true` 的工具结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ToolError {}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self { message }
    }
}

impl From<&str> for ToolError {
    fn from(message: &str) -> Self {
        Self {
            message: message.to_owned(),
        }
    }
}

impl From<io::Error> for ToolError {
    fn from(error: io::Error) -> Self {
        Self {
            message: error.to_string(),
        }
    }
}

/// 工具异步执行的 boxed future 别名。
pub type ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

type WriteOutputCallback = Arc<dyn Fn(String) -> ToolFuture<'static, ()> + Send + Sync>;

/// 工具向宿主流式写输出的异步回调。
#[derive(Clone)]
pub struct WriteOutput(WriteOutputCallback);

impl WriteOutput {
    pub fn new<F, Fut>(write: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self(Arc::new(move |chunk| Box::pin(write(chunk))))
    }

    pub async fn write(&self, chunk: impl Into<String>) {
        (self.0)(chunk.into()).await;
    }
}

impl fmt::Debug for WriteOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WriteOutput")
    }
}

/// 传给工具执行体的调用上下文。
///
/// `roots` 为 `None` 时等价于只有 `project_root`（用 [`Self::effective_roots`] 取）。
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub tool_call_id: Option<String>,
    pub session_id: String,
    pub project_root: PathBuf,
    pub roots: Option<Vec<PathBuf>>,
    pub signal: Option<CancellationToken>,
    pub write_output: Option<WriteOutput>,
    pub request_user_input: Option<RequestUserInput>,
}

impl ToolContext {
    pub fn new(session_id: impl Into<String>, project_root: impl Into<PathBuf>) -> Self {
        Self {
            tool_call_id: None,
            session_id: session_id.into(),
            project_root: project_root.into(),
            roots: None,
            signal: None,
            write_output: None,
            request_user_input: None,
        }
    }

    /// 全部可访问的工作区根；未显式提供 `roots` 时回退为 `[project_root]`。
    pub fn effective_roots(&self) -> &[PathBuf] {
        self.roots
            .as_deref()
            .unwrap_or(std::slice::from_ref(&self.project_root))
    }
}

/// 可注册到 [`ToolRegistry`] 的工具。
///
/// 模型可见的规格（`name` / `description` / `parameters`）与执行体分开：
/// `parse_arguments` 对应管线执行前的 schema 校验与默认值补全，`execute` 只做执行。
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;

    fn description(&self) -> &str;

    /// 交给模型的参数 JSON Schema 对象。
    fn parameters(&self) -> Map<String, Value>;

    fn resource(&self) -> ToolResource;

    /// 工具固定风险声明；默认无固定风险，由管线按命令/文件写入分级。
    fn risk(&self) -> Option<ToolRisk> {
        None
    }

    /// 校验并规范化原始参数（如补默认值）；默认原样 clone。
    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        Ok(arguments.clone())
    }

    /// 单路径工具声明的路径字段名（如 `"path"`）。
    ///
    /// 声明后默认的 `paths` / `apply_resolved_paths` 会读写该字段；
    /// 多路径或无路径工具保持默认 `None` 并自行覆盖。
    fn path_key(&self) -> Option<&'static str> {
        None
    }

    /// 声明本次调用涉及的路径，供管线在沙箱内解析。
    fn paths(&self, arguments: &Map<String, Value>) -> Vec<String> {
        self.path_key()
            .and_then(|key| arguments.get(key))
            .and_then(Value::as_str)
            .map(|path| vec![path.to_owned()])
            .unwrap_or_default()
    }

    /// 把解析后的绝对路径写回参数；默认按 `path_key` 回填首个路径。
    fn apply_resolved_paths(
        &self,
        arguments: &Map<String, Value>,
        resolved_paths: &[String],
    ) -> Map<String, Value> {
        let mut updated = arguments.clone();
        if let (Some(key), Some(path)) = (self.path_key(), resolved_paths.first()) {
            updated.insert(key.to_owned(), Value::String(path.clone()));
        }
        updated
    }

    /// shell 类工具返回待执行命令文本，供风险分级与 denylist 检查。
    fn command(&self, _arguments: &Map<String, Value>) -> Option<String> {
        None
    }

    /// 本次调用能否与其他调用并发；默认独占。
    fn is_concurrency_safe(&self, _arguments: &Map<String, Value>) -> bool {
        false
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>>;
}

/// 注册表遇到重名工具时的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateToolError {
    pub name: String,
}

impl fmt::Display for DuplicateToolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Tool already registered: {}", self.name)
    }
}

impl std::error::Error for DuplicateToolError {}

/// 保持注册顺序的工具注册表。
#[derive(Default, Clone)]
pub struct ToolRegistry {
    tools: Vec<Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个工具；重名报错且不改变已有注册项。
    pub fn register(&mut self, tool: Arc<dyn Tool>) -> Result<(), DuplicateToolError> {
        if self.get(tool.name()).is_some() {
            return Err(DuplicateToolError {
                name: tool.name().to_owned(),
            });
        }
        self.tools.push(tool);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|tool| tool.name() == name)
            .map(Arc::as_ref)
    }

    /// 按注册顺序遍历工具。
    pub fn iter(&self) -> impl Iterator<Item = &dyn Tool> {
        self.tools.iter().map(Arc::as_ref)
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }
}

impl fmt::Debug for ToolRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.iter().map(|tool| tool.name()))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;

    struct MinimalTool;

    impl Tool for MinimalTool {
        fn name(&self) -> &str {
            "minimal"
        }

        fn description(&self) -> &str {
            "Minimal test tool"
        }

        fn parameters(&self) -> Map<String, Value> {
            json!({"type": "object", "properties": {}})
                .as_object()
                .unwrap()
                .clone()
        }

        fn resource(&self) -> ToolResource {
            ToolResource::Read
        }

        fn execute<'a>(
            &'a self,
            _arguments: Map<String, Value>,
            _context: &'a ToolContext,
        ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
            Box::pin(async { Ok(ToolResult::text("ok")) })
        }
    }

    struct EchoTool {
        name: &'static str,
        safe: bool,
    }

    impl Tool for EchoTool {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            "Echo test tool"
        }

        fn parameters(&self) -> Map<String, Value> {
            json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            })
            .as_object()
            .unwrap()
            .clone()
        }

        fn resource(&self) -> ToolResource {
            ToolResource::Shell
        }

        fn parse_arguments(
            &self,
            arguments: &Map<String, Value>,
        ) -> Result<Map<String, Value>, String> {
            if arguments.get("text").and_then(Value::as_str).is_none() {
                return Err("text is required".to_owned());
            }
            let mut parsed = arguments.clone();
            parsed.entry("limit").or_insert_with(|| json!(10));
            Ok(parsed)
        }

        fn paths(&self, arguments: &Map<String, Value>) -> Vec<String> {
            arguments
                .get("path")
                .and_then(Value::as_str)
                .map(|path| vec![path.to_owned()])
                .unwrap_or_default()
        }

        fn apply_resolved_paths(
            &self,
            arguments: &Map<String, Value>,
            resolved_paths: &[String],
        ) -> Map<String, Value> {
            let mut updated = arguments.clone();
            if let Some(path) = resolved_paths.first() {
                updated.insert("path".into(), Value::String(path.clone()));
            }
            updated
        }

        fn command(&self, arguments: &Map<String, Value>) -> Option<String> {
            arguments
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }

        fn is_concurrency_safe(&self, _arguments: &Map<String, Value>) -> bool {
            self.safe
        }

        fn execute<'a>(
            &'a self,
            arguments: Map<String, Value>,
            context: &'a ToolContext,
        ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
            Box::pin(async move {
                if context
                    .signal
                    .as_ref()
                    .is_some_and(CancellationToken::is_cancelled)
                {
                    return Err(ToolError::new("cancelled"));
                }
                let text = arguments.get("text").and_then(Value::as_str).unwrap_or("");
                if let Some(write_output) = &context.write_output {
                    write_output.write(format!("stream:{text}")).await;
                }
                Ok(ToolResult::text(format!("{}:{text}", self.name)))
            })
        }
    }

    fn arguments(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn tool_resource_serializes_like_ts_union() {
        assert_eq!(
            serde_json::to_string(&ToolResource::Read).unwrap(),
            "\"read\""
        );
        assert_eq!(
            serde_json::to_string(&ToolResource::Write).unwrap(),
            "\"write\""
        );
        assert_eq!(
            serde_json::to_string(&ToolResource::Shell).unwrap(),
            "\"shell\""
        );
    }

    #[test]
    fn tool_result_constructors_and_defaults() {
        let empty = ToolResult::default();
        assert!(empty.content.is_empty());
        assert!(!empty.is_error);
        assert!(empty.changed_paths.is_empty());
        assert!(!empty.paused);
        assert!(empty.images.is_empty());

        let text = ToolResult::text("done");
        assert_eq!(text.content, "done");
        assert!(!text.is_error);

        let error = ToolResult::error("boom");
        assert_eq!(error.content, "boom");
        assert!(error.is_error);
    }

    #[test]
    fn tool_error_exposes_message() {
        assert_eq!(ToolError::new("bad input").to_string(), "bad input");
        assert_eq!(ToolError::from("from str").message, "from str");
        assert_eq!(
            ToolError::from("from string".to_owned()).message,
            "from string"
        );
        let io_error = io::Error::new(io::ErrorKind::NotFound, "missing file");
        assert_eq!(ToolError::from(io_error).message, "missing file");
    }

    #[test]
    fn context_new_and_effective_roots() {
        let mut context = ToolContext::new("session-1", "/workspace");
        assert_eq!(context.tool_call_id, None);
        assert_eq!(context.session_id, "session-1");
        assert_eq!(context.project_root, PathBuf::from("/workspace"));
        assert_eq!(context.roots, None);
        assert!(context.signal.is_none());
        assert!(context.write_output.is_none());
        assert_eq!(context.effective_roots(), [PathBuf::from("/workspace")]);

        context.roots = Some(vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert_eq!(
            context.effective_roots(),
            [PathBuf::from("/a"), PathBuf::from("/b")]
        );
    }

    #[tokio::test]
    async fn context_write_output_forwards_chunks() {
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&chunks);
        let write_output = WriteOutput::new(move |chunk| {
            let captured = Arc::clone(&captured);
            async move {
                captured.lock().unwrap().push(chunk);
            }
        });

        write_output.write("hello").await;
        write_output.write(" world").await;

        assert_eq!(*chunks.lock().unwrap(), ["hello", " world"]);
        assert_eq!(format!("{write_output:?}"), "WriteOutput");
    }

    #[test]
    fn minimal_tool_uses_default_metadata_methods() {
        let tool = MinimalTool;
        let args = arguments(json!({"path": "a.txt"}));
        assert_eq!(tool.parse_arguments(&args).unwrap(), args);
        assert!(tool.paths(&args).is_empty());
        assert_eq!(
            tool.apply_resolved_paths(&args, &["/abs/a.txt".to_owned()]),
            args
        );
        assert_eq!(tool.command(&args), None);
        assert!(!tool.is_concurrency_safe(&args));
        assert_eq!(tool.resource(), ToolResource::Read);
    }

    #[test]
    fn tool_overrides_parse_arguments_paths_command_and_concurrency() {
        let tool = EchoTool {
            name: "echo",
            safe: true,
        };
        let parsed = tool
            .parse_arguments(&arguments(json!({"text": "hi"})))
            .unwrap();
        assert_eq!(parsed.get("limit"), Some(&json!(10)));
        assert!(tool.parse_arguments(&arguments(json!({}))).is_err());

        let args = arguments(json!({"path": "rel/a.txt", "command": "ls"}));
        assert_eq!(tool.paths(&args), ["rel/a.txt"]);
        assert_eq!(tool.command(&args).as_deref(), Some("ls"));
        assert!(tool.is_concurrency_safe(&args));
        let updated = tool.apply_resolved_paths(&args, &["/abs/a.txt".to_owned()]);
        assert_eq!(updated.get("path"), Some(&json!("/abs/a.txt")));
        assert_eq!(updated.get("command"), Some(&json!("ls")));
    }

    #[tokio::test]
    async fn echo_tool_reports_cancellation_before_writing_output() {
        let tool = EchoTool {
            name: "echo",
            safe: false,
        };
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&chunks);
        let mut context = ToolContext::new("s", "/w");
        context.signal = Some(CancellationToken::new());
        context.write_output = Some(WriteOutput::new(move |chunk| {
            let captured = Arc::clone(&captured);
            async move {
                captured.lock().unwrap().push(chunk);
            }
        }));

        context.signal.as_ref().unwrap().cancel();
        let error = tool
            .execute(arguments(json!({"text": "hi"})), &context)
            .await
            .unwrap_err();
        assert_eq!(error.message, "cancelled");
        assert!(chunks.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn echo_tool_streams_output_and_returns_text() {
        let tool = EchoTool {
            name: "echo",
            safe: true,
        };
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&chunks);
        let mut context = ToolContext::new("s", "/w");
        context.write_output = Some(WriteOutput::new(move |chunk| {
            let captured = Arc::clone(&captured);
            async move {
                captured.lock().unwrap().push(chunk);
            }
        }));

        let result = tool
            .execute(arguments(json!({"text": "hi"})), &context)
            .await
            .unwrap();
        assert_eq!(result, ToolResult::text("echo:hi"));
        assert_eq!(*chunks.lock().unwrap(), ["stream:hi"]);
    }

    #[test]
    fn registry_preserves_registration_order_and_lookup() {
        let mut registry = ToolRegistry::new();
        assert!(registry.is_empty());
        assert_eq!(registry.len(), 0);

        registry
            .register(Arc::new(EchoTool {
                name: "first",
                safe: true,
            }))
            .unwrap();
        registry
            .register(Arc::new(EchoTool {
                name: "second",
                safe: false,
            }))
            .unwrap();
        registry.register(Arc::new(MinimalTool)).unwrap();

        assert_eq!(registry.len(), 3);
        assert!(!registry.is_empty());
        let names: Vec<&str> = registry.iter().map(Tool::name).collect();
        assert_eq!(names, ["first", "second", "minimal"]);
        assert_eq!(
            registry.get("second").unwrap().description(),
            "Echo test tool"
        );
        assert!(
            !registry
                .get("minimal")
                .unwrap()
                .is_concurrency_safe(&Map::new())
        );
        assert!(registry.get("missing").is_none());
        assert!(format!("{registry:?}").contains("second"));
    }

    #[test]
    fn registry_rejects_duplicate_names_without_overwriting() {
        let mut registry = ToolRegistry::new();
        registry
            .register(Arc::new(EchoTool {
                name: "echo",
                safe: true,
            }))
            .unwrap();

        let error = registry
            .register(Arc::new(EchoTool {
                name: "echo",
                safe: false,
            }))
            .unwrap_err();
        assert_eq!(
            error,
            DuplicateToolError {
                name: "echo".to_owned()
            }
        );
        assert_eq!(error.to_string(), "Tool already registered: echo");
        assert_eq!(registry.len(), 1);
        assert!(
            registry
                .get("echo")
                .unwrap()
                .is_concurrency_safe(&Map::new())
        );
    }

    #[test]
    fn default_path_helpers_follow_path_key() {
        struct SinglePathTool;

        impl Tool for SinglePathTool {
            fn name(&self) -> &str {
                "single-path"
            }

            fn description(&self) -> &str {
                "Single path test tool"
            }

            fn parameters(&self) -> Map<String, Value> {
                arguments(json!({"type": "object", "properties": {}}))
            }

            fn resource(&self) -> ToolResource {
                ToolResource::Read
            }

            fn path_key(&self) -> Option<&'static str> {
                Some("path")
            }

            fn execute<'a>(
                &'a self,
                _arguments: Map<String, Value>,
                _context: &'a ToolContext,
            ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
                Box::pin(async { Ok(ToolResult::text("ok")) })
            }
        }

        let tool = SinglePathTool;
        let args = arguments(json!({"path": "src/a.ts", "other": 1}));
        assert_eq!(tool.paths(&args), vec!["src/a.ts"]);

        let resolved = tool.apply_resolved_paths(&args, &["/abs/src/a.ts".to_owned()]);
        assert_eq!(resolved["path"], json!("/abs/src/a.ts"));
        assert_eq!(resolved["other"], json!(1));

        // 无路径键的参数保持不变；不声明 path_key 的工具沿用空实现。
        let empty = arguments(json!({}));
        assert!(tool.paths(&empty).is_empty());
        assert_eq!(tool.apply_resolved_paths(&args, &[]), args);

        let minimal = MinimalTool;
        assert!(minimal.paths(&args).is_empty());
        assert_eq!(
            minimal.apply_resolved_paths(&args, &["/abs/src/a.ts".to_owned()]),
            args
        );
    }
}
