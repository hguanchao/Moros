use super::*;

/// 手动压缩结果统计；字段与原 `compactSession` 返回值一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactSessionResult {
    pub compacted: bool,
    pub covered: u64,
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub from_seq: u64,
    pub to_seq: u64,
    pub summary_chars: u64,
    pub degraded: bool,
}

/// 子代理运行进度；供宿主实时展示（不落盘）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentProgress {
    pub tool_call_id: String,
    pub steps: u64,
    pub total_tokens: u64,
    pub elapsed_ms: u64,
}

/// 子代理进度回调。
pub type RunSubagentProgressCallback = Arc<dyn Fn(SubagentProgress) + Send + Sync>;

/// 单次子代理运行的内部参数（对应 TS `#runSubagent` 的 context / runOptions / options）。
#[derive(Clone, Default)]
pub(super) struct SubagentInvocation {
    /// 父会话工具调用 ID；同步 `task` 用于父子事件关联，后台任务缺省使用任务 ID。
    pub(super) tool_call_id: Option<String>,
    /// 取消信号；父会话取消/后台任务停止时传递给子循环。
    pub(super) signal: Option<CancellationToken>,
    /// 子代理是否隐藏真实工作区路径（`/review` 等一次性内部任务使用）。
    pub(super) internal_workspace: bool,
    /// 父运行请求的进度回调；每 500ms 收到一次步数/token/耗时快照。
    pub(super) on_subagent: Option<RunSubagentProgressCallback>,
    /// 后台子代理任务 ID；存在时由管理器负责父子事件并给 finished 事件附带状态。
    pub(super) task_id: Option<String>,
    /// 后台管理器自行处理 `subagent.started` / `subagent.finished`，运行函数不重复落盘。
    pub(super) defer_events: bool,
}

/// 只读审查子会话（`/review`）的用户指令前缀；逐字对齐 TS `REVIEW_INSTRUCTION`。
pub const REVIEW_INSTRUCTION: &str = "You are running a read-only review. Inspect the workspace with the read tools; make no edits and run no mutating commands. Report only defects you can tie to specific code: severity, file and line, the concrete failure, and the smallest fix. Do not report style preferences or speculative concerns. If the evidence is incomplete, say what is missing. Be concise.";

pub(super) const DEFAULT_REVIEW_SCOPE: &str =
    "Review the current workspace for correctness, security, and maintainability issues.";

/// 一次只读审查的可选参数；字段对齐 TS `reviewSession` options。
#[derive(Clone, Default)]
pub struct ReviewSessionOptions {
    pub signal: Option<CancellationToken>,
    pub on_text: Option<LoopTextCallback>,
    pub on_retry: Option<LoopVoidCallback>,
    pub internal_workspace: bool,
}

/// 只读审查结束原因；序列化口径对齐 TS `"done" | "steps" | "aborted"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStopReason {
    Done,
    Steps,
    Aborted,
}

/// 只读审查结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewSessionResult {
    pub report: String,
    pub turns: u64,
    pub stop_reason: ReviewStopReason,
}

/// 一次会话运行的可选参数；字段对齐 TS `RunSessionOptions`。
#[derive(Clone, Default)]
pub struct RunSessionOptions {
    pub signal: Option<CancellationToken>,
    pub images: Vec<SessionImageInput>,
    pub replaces_input_seq: Option<u64>,
    pub on_input_committed: Option<LoopVoidCallback>,
    pub on_text: Option<LoopTextCallback>,
    pub on_warning: Option<ServiceWarningCallback>,
    pub on_reasoning: Option<LoopTextCallback>,
    pub on_retry: Option<LoopVoidCallback>,
    pub subagent: bool,
    pub internal_workspace: bool,
    pub on_subagent: Option<RunSubagentProgressCallback>,
    pub on_tool_output: Option<ToolOutputCallback>,
    pub on_input_consumed: Option<LoopInputConsumedCallback>,
}

/// 会话运行时：模型运行时与已接线的压缩器，供压缩与运行会话共用。
pub(super) struct SessionRuntime {
    pub(super) project_root: PathBuf,
    pub(super) config: AppConfig,
    pub(super) providers: ProvidersFile,
    pub(super) active: ResolvedProvider,
    pub(super) llm: LlmClient,
    pub(super) request: ModelRequest,
    pub(super) compactor: ContextCompactor,
}

/// 使用会话模型或辅助压缩模型生成摘要的摘要生成器。
pub(super) struct LlmSummaryGenerator {
    pub(super) llm: LlmClient,
    pub(super) request: ModelRequest,
}

impl SummaryGenerator for LlmSummaryGenerator {
    fn summarize<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        signal: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>> {
        let llm = self.llm.clone();
        let request = self.request.clone();
        Box::pin(async move {
            let serialized = serde_json::to_string(messages).map_err(|error| error.to_string())?;
            let mut request = request;
            request.messages = vec![
                CanonicalMessage::System {
                    content: "Summarize the conversation as durable project context. Include decisions with rationale, completed work, pending tasks, open risks, and relevant file paths. Preserve exact identifiers and paths. Do not invent facts. Keep the summary under 200 words.".to_owned(),
                },
                CanonicalMessage::User {
                    content: UserContent::Text(serialized),
                },
            ];
            llm.complete(
                &request,
                CompleteOptions {
                    signal,
                    ..CompleteOptions::default()
                },
            )
            .await
            .map(|response| response.text)
            .map_err(|error| error.to_string())
        })
    }
}

pub(super) fn approval_policy_from_mode(mode: ApprovalMode) -> ApprovalPolicy {
    match mode {
        ApprovalMode::Ask => ApprovalPolicy::Ask,
        ApprovalMode::Auto => ApprovalPolicy::Auto,
        ApprovalMode::Yolo => ApprovalPolicy::Yolo,
    }
}

/// 构造模型请求模板（不含消息）；字段口径对齐 TS `#modelRequest`。
pub(super) fn approval_mode_from_policy(policy: ApprovalPolicy) -> ApprovalMode {
    match policy {
        ApprovalPolicy::Ask => ApprovalMode::Ask,
        ApprovalPolicy::Auto => ApprovalMode::Auto,
        ApprovalPolicy::Yolo => ApprovalMode::Yolo,
    }
}

/// 与 Node `Buffer.from(data, "base64")` 等价的宽松解码：跳过空白与非法字符，
/// `-`/`_` 等价 `+`/`/`，遇 `=` 停止，丢弃尾部不完整余位。
pub(super) fn decode_base64_lenient(data: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len() / 4 * 3);
    let mut accumulator: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in data.as_bytes() {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        accumulator = (accumulator << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((accumulator >> bits) & 0xff) as u8);
        }
    }
    output
}

/// 校验图片预算与规范 Base64 后写入会话附件目录，返回事件与循环使用的图片引用。
pub(super) async fn store_images_for_session(
    session_directory: &Path,
    images: &[SessionImageInput],
) -> Result<Vec<UserInputImage>, String> {
    if images.len() > MAX_IMAGES_PER_REQUEST {
        return Err(format!(
            "Too many images: {}; the maximum per message is {MAX_IMAGES_PER_REQUEST}",
            images.len()
        ));
    }
    let total_bytes: usize = images
        .iter()
        .map(|image| image_byte_length(&image.data))
        .sum();
    if total_bytes > MAX_IMAGE_BYTES_PER_REQUEST {
        return Err(format!(
            "Images total {}; the maximum per message is {}",
            format_image_bytes(total_bytes),
            format_image_bytes(MAX_IMAGE_BYTES_PER_REQUEST)
        ));
    }
    let mut decoded = Vec::with_capacity(images.len());
    for image in images {
        let bytes = decode_base64_lenient(&image.data);
        if encode_base64(&bytes) != image.data {
            return Err("Image data must use canonical Base64 encoding".to_owned());
        }
        decoded.push((image, bytes));
    }
    let store = AttachmentStore::new();
    let mut stored = Vec::with_capacity(decoded.len());
    for (image, bytes) in decoded {
        let attachment_id = Uuid::new_v4().simple().to_string();
        let byte_len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        store
            .put(session_directory, &attachment_id, &bytes)
            .await
            .map_err(|error| format!("Failed to store image attachment: {error}"))?;
        stored.push(UserInputImage {
            attachment_id,
            media_type: image.media_type,
            width: image.width,
            height: image.height,
            bytes: byte_len,
            source_url: image.source_url.clone(),
        });
    }
    Ok(stored)
}

/// 取规范消息中最后一条助手文本；不存在时为空串。
pub(super) fn last_assistant_text(messages: &[CanonicalMessage]) -> String {
    for message in messages.iter().rev() {
        if let CanonicalMessage::Assistant { content, .. } = message {
            return content.clone();
        }
    }
    String::new()
}

pub(super) fn model_request(
    active: &ResolvedProvider,
    config: &AppConfig,
    messages: Vec<CanonicalMessage>,
) -> ModelRequest {
    let proxy = match config.proxy_mode {
        ProxyMode::Manual => match config
            .http_proxy
            .as_deref()
            .filter(|proxy| !proxy.is_empty())
        {
            Some(proxy) => (Some(ProxyMode::Manual), Some(proxy.to_owned())),
            None => (Some(ProxyMode::Direct), None),
        },
        mode => (Some(mode), None),
    };
    ModelRequest {
        provider: active.name.clone(),
        model: active.model_id.clone(),
        api: active.api,
        base_url: active.base_url.clone(),
        proxy_mode: proxy.0,
        http_proxy: proxy.1,
        api_key: active.api_key.clone(),
        headers: request_client_headers(&active.headers, config.client_identity),
        timeout_ms: Some(active.timeout_ms),
        stream_idle_timeout_sec: Some(config.limits.stream_idle_timeout_sec.max(0.0).trunc() as u64),
        max_tokens: active.max_tokens,
        reasoning_effort: Some(config.reasoning_effort),
        messages,
        tools: None,
    }
}

/// MCP 工具名：`mcp__{server}__{tool}`，非 ASCII 字母数字下划线替换为 `_`。
pub(super) fn mcp_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// 将 MCP 进度通知格式化为一行可读文本；无有效信息时返回 `None`。
pub(super) fn format_mcp_progress(progress: &serde_json::Value) -> Option<String> {
    let message = progress
        .get("message")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty());
    let current = progress
        .get("progress")
        .and_then(serde_json::Value::as_f64)
        .map(|value| value.to_string());
    let total = progress
        .get("total")
        .and_then(serde_json::Value::as_f64)
        .map(|value| value.to_string());
    let counter = match (&current, &total) {
        (Some(current), Some(total)) => Some(format!("{current}/{total}")),
        (Some(current), None) => Some(current.clone()),
        _ => None,
    };
    match (message, counter) {
        (Some(message), Some(counter)) => Some(format!("[MCP progress {counter}] {message}\n")),
        (Some(message), None) => Some(format!("[MCP progress] {message}\n")),
        (None, Some(counter)) => Some(format!("[MCP progress {counter}]\n")),
        (None, None) => None,
    }
}

/// 远端 MCP 工具到本地 `Tool` 的适配器。
pub(super) struct McpToolAdapter {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) parameters: serde_json::Map<String, serde_json::Value>,
    pub(super) server: String,
    pub(super) tool: String,
    pub(super) manager: Arc<McpManager>,
}

impl Tool for McpToolAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> serde_json::Map<String, serde_json::Value> {
        self.parameters.clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Shell
    }

    fn risk(&self) -> Option<ToolRisk> {
        Some(ToolRisk {
            level: ToolRiskLevel::High,
            rule: "mcp-tool",
        })
    }

    fn execute<'a>(
        &'a self,
        arguments: serde_json::Map<String, serde_json::Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        let manager = Arc::clone(&self.manager);
        let server = self.server.clone();
        let tool = self.tool.clone();
        let write_output = context.write_output.clone();
        let signal = context.signal.clone();
        Box::pin(async move {
            let on_progress = write_output.map(|output| {
                Arc::new(move |progress: &serde_json::Value| {
                    let Some(text) = format_mcp_progress(progress) else {
                        return;
                    };
                    let output = output.clone();
                    tokio::spawn(async move {
                        output.write(text).await;
                    });
                }) as crate::mcp::client::ProgressCallback
            });
            let result = manager
                .call_tool(
                    &server,
                    &tool,
                    arguments,
                    McpRequestOptions {
                        signal,
                        timeout_ms: None,
                        on_progress,
                    },
                )
                .await;
            Ok(ToolResult {
                content: result.content,
                is_error: result.is_error,
                ..ToolResult::default()
            })
        })
    }
}

/// 将运行循环的工具调用转入 `ToolPipeline` 的执行器。
pub(super) struct RunPipelineToolExecutor {
    pub(super) pipeline: Arc<ToolPipeline>,
    pub(super) tools: HashMap<String, Arc<dyn Tool>>,
}

impl LoopToolExecutor for RunPipelineToolExecutor {
    fn execute(
        &self,
        invocation: ToolInvocation,
        corr: String,
        signal: CancellationToken,
    ) -> ToolExecuteFuture {
        let pipeline = Arc::clone(&self.pipeline);
        let name = invocation.name;
        let arguments = serde_json::Value::Object(invocation.arguments);
        let call_id = invocation.id;
        Box::pin(async move {
            match pipeline
                .run(&name, arguments, &corr, Some(signal), Some(&call_id))
                .await
            {
                Ok(result) => Ok(ToolOutcome {
                    content: result.content,
                    is_error: result.is_error,
                    paused: result.paused,
                    images: result.stored_images,
                }),
                Err(error) => Ok(ToolOutcome {
                    content: error,
                    is_error: true,
                    paused: false,
                    images: Vec::new(),
                }),
            }
        })
    }

    fn is_concurrency_safe(&self, invocation: &ToolInvocation) -> bool {
        self.tools
            .get(&invocation.name)
            .is_some_and(|tool| tool.is_concurrency_safe(&invocation.arguments))
    }
}

/// 运行结束后将本次注册的循环与管线从服务注册表中移除；按指针相等避免误删接管后的新运行。
pub(super) struct LoopRegistrationGuard<'a> {
    pub(super) service: &'a SessionService,
    pub(super) session_id: String,
    pub(super) agent_loop: Arc<AgentLoop>,
    pub(super) pipeline: Arc<ToolPipeline>,
}

impl Drop for LoopRegistrationGuard<'_> {
    fn drop(&mut self) {
        {
            let mut loops = lock_unpoisoned(&self.service.session_loops);
            if loops
                .get(&self.session_id)
                .is_some_and(|current| Arc::ptr_eq(current, &self.agent_loop))
            {
                loops.remove(&self.session_id);
            }
        }
        let mut pipelines = lock_unpoisoned(&self.service.session_pipelines);
        if pipelines
            .get(&self.session_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.pipeline))
        {
            pipelines.remove(&self.session_id);
        }
    }
}

pub(super) struct RunPipelineInput<'a> {
    pub(super) session: &'a Session,
    pub(super) runtime: &'a SessionRuntime,
    pub(super) workspace_root: &'a Path,
    pub(super) roots: Vec<PathBuf>,
    pub(super) tools: Vec<Arc<dyn Tool>>,
    pub(super) overlay: PolicyOverlay,
    pub(super) options: &'a RunSessionOptions,
}

pub(super) type SessionApprovedScopes = Arc<StdMutex<HashSet<String>>>;
pub(super) type SessionApprovedScopeMap = Arc<StdMutex<HashMap<String, SessionApprovedScopes>>>;

/// 单会话标题派生任务队列：一个 worker 按入队顺序串行消费，避免并发抢锁乱序。
pub(super) struct TitleQueueState {
    pub(super) running: bool,
    pub(super) jobs: VecDeque<TitleJob>,
}

pub(super) struct TitleJob {
    pub(super) session: Session,
    pub(super) text: String,
}

pub(super) struct MemoryExtractionInput {
    pub(super) session: Session,
    pub(super) llm: LlmClient,
    pub(super) request: ModelRequest,
    pub(super) trusted: bool,
    pub(super) enabled: bool,
    pub(super) window_messages: u64,
    pub(super) explicit: bool,
}

/// 记忆抽取在所有退出路径（含 panic 展开）删除项目活跃标记。
pub(super) struct MemoryActiveGuard {
    pub(super) active: Arc<StdMutex<HashSet<String>>>,
    pub(super) project_root: String,
}

impl Drop for MemoryActiveGuard {
    fn drop(&mut self) {
        lock_unpoisoned(&self.active).remove(&self.project_root);
    }
}

pub(super) const MEMORY_EXTRACTION_PROMPT: &str = "Extract durable memories from the conversation. Return only a JSON array of objects with title, type, summary, body. Types: user, feedback, project, reference. Skip secrets, raw commands, tool logs, and facts derivable from code. Return [] when nothing is worth keeping.";

pub(super) static MEMORY_FENCE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^```(?:json)?\s*\n?|\n?```\s*$").expect("valid fence regex"));

/// 对齐 TS `/记住|remember/i` 的显式记忆触发判断。
pub(super) fn memory_explicit_request(text: &str) -> bool {
    text.contains("记住") || text.to_ascii_lowercase().contains("remember")
}
