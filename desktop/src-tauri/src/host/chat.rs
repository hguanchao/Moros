//! 会话运行、流式推送、输入队列、审批与提问桥。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use moros_core::agent_loop::{AgentLoopInput, LoopTextCallback, LoopVoidCallback};
use moros_core::config::schema::{UiLanguage, UiNotify};
use moros_core::events::AbortReason;
use moros_core::harness::{ApprovalDecision, ApprovalRequest, QuestionRequest};
use moros_core::services::session::{RunSessionOptions, SessionService, SubagentProgress};
use moros_core::session::SessionImageInput;
use moros_core::tools::RequestUserInput;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::RpcError;
use crate::events::{PushMessage, PushSink};
use crate::host::app::AppHost;
use crate::host::sessions_ext::build_session_view;

#[derive(Debug, Clone)]
pub struct QueueEntry {
    pub id: String,
    pub text: String,
    pub images: Vec<QueueImage>,
    pub sending: bool,
    pub retry: bool,
}

#[derive(Debug, Clone)]
pub struct QueueImage {
    pub id: String,
    pub input: SessionImageInput,
}

struct RunState {
    run_id: String,
    cancel: CancellationToken,
    started_at: u64,
    paused: bool,
    text: String,
    reasoning: String,
    tool_outputs: HashMap<String, String>,
}

#[derive(Default)]
struct ChatState {
    runs: HashMap<String, RunState>,
    queues: HashMap<String, Vec<QueueEntry>>,
}

pub type RunNotifier = Arc<dyn Fn(UiNotify, bool, String, String) + Send + Sync>;

#[derive(Clone, Default)]
pub struct ChatRuntime {
    inner: Arc<Mutex<ChatState>>,
    notifier: Arc<Mutex<Option<RunNotifier>>>,
}

fn lock_state(inner: &Mutex<ChatState>) -> MutexGuard<'_, ChatState> {
    inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn iso8601_now() -> String {
    crate::host::store::iso8601_now()
}

fn base64_bytes(data: &str) -> usize {
    let trimmed = data.trim_end_matches('=');
    trimmed.len() * 3 / 4
}

fn mime(media_type: &moros_core::events::ImageMediaType) -> &'static str {
    match media_type {
        moros_core::events::ImageMediaType::Png => "image/png",
        moros_core::events::ImageMediaType::Jpeg => "image/jpeg",
        moros_core::events::ImageMediaType::Webp => "image/webp",
        moros_core::events::ImageMediaType::Gif => "image/gif",
    }
}

pub(crate) fn beep() {
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(b"\x07");
    let _ = stdout.flush();
}
#[derive(Debug, Clone)]
struct RunFailure {
    message: String,
    status: Option<u32>,
    error_type: Option<String>,
    source: &'static str,
    actions: Value,
}

fn has_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn classify_run_category(
    status: Option<u32>,
    error_type: Option<&str>,
    message: &str,
) -> &'static str {
    if let Some(status) = status {
        match status {
            402 => return "quota",
            401 | 403 => return "auth",
            404 => return "notFound",
            429 => return "rate",
            408 | 409 => return "transient",
            500..=599 => return "transient",
            400..=499 => return "invalid",
            _ => {}
        }
    }
    let type_lower = error_type.unwrap_or_default().to_lowercase();
    let category_from = |text: &str| -> Option<&'static str> {
        if has_any(
            text,
            &[
                "insufficient credits",
                "insufficient credit",
                "insufficient quota",
                "insufficient balance",
                "out of its allowance",
                "out of allowance",
                "billing",
                "quota",
                "余额",
                "额度",
            ],
        ) {
            Some("quota")
        } else if has_any(
            text,
            &[
                "invalid api key",
                "invalid_api_key",
                "unauthorized",
                "authentication",
                "permission",
                "401",
                "403",
            ],
        ) {
            Some("auth")
        } else if has_any(
            text,
            &[
                "not found",
                "not_found",
                "does not exist",
                "doesn't exist",
                "404",
            ],
        ) {
            Some("notFound")
        } else if has_any(
            text,
            &[
                "rate limit",
                "rate_limit",
                "too many requests",
                "overloaded",
                "429",
            ],
        ) {
            Some("rate")
        } else if has_any(
            text,
            &[
                "context length",
                "context_length",
                "context_window",
                "maximum context",
                "too many tokens",
                "prompt size",
                "上下文长度",
                "上下文超出",
                "上下文超限",
            ],
        ) {
            Some("context")
        } else if has_any(
            text,
            &[
                "http 408",
                "http 409",
                "http 500",
                "http 502",
                "http 503",
                "http 504",
                "timeout",
                "timed out",
                "fetch failed",
                "econn",
                "enotfound",
                "etimedout",
                "socket hang up",
                "network",
                "server error",
                "internal error",
                "unavailable",
            ],
        ) {
            Some("transient")
        } else if has_any(
            text,
            &["invalid request", "invalid_request", "bad request", "400"],
        ) {
            Some("invalid")
        } else {
            None
        }
    };
    if let Some(category) = category_from(&type_lower) {
        return category;
    }
    if let Some(category) = category_from(&message.to_lowercase()) {
        return category;
    }
    "unknown"
}

fn classify_run_error_actions(
    message: &str,
    status: Option<u32>,
    error_type: Option<&str>,
) -> Value {
    let category = classify_run_category(status, error_type, message);
    json!({
        "retry": true,
        "switchModel": category != "unknown" || status.is_some(),
    })
}

/// 对齐桌面旧版错误文案映射：中文界面翻译已知技术错误，模型/网络错误保留原文。
fn describe_user_error(raw: &str, chinese: bool) -> String {
    if !chinese {
        return raw.to_owned();
    }
    let lower = raw.to_lowercase();
    let exact_rules: &[(&str, &str)] = &[
        (
            "a turn is already running",
            "当前回合仍在运行，请等待完成后再试",
        ),
        ("a review is already running", "已有审查任务在运行，请稍候"),
        ("a review is running", "审查任务正在运行，请等待完成"),
        ("the active session changed", "当前会话已切换，请重新发送"),
        ("session is being updated", "会话正在更新，请稍后重试"),
        ("session is busy", "会话正忙，请稍后重试"),
        ("session is read-only", "会话为只读，可能正在另一个窗口使用"),
        ("message is empty", "消息内容为空"),
        ("no active user input at seq", "这条消息已不在当前对话中"),
        (
            "the conversation before this message contains unfinished tool calls",
            "这条消息之前还有未结束的工具调用，无法重发",
        ),
        ("workspace trust is required", "请先确认工作区信任"),
        ("no project is open", "当前没有打开的工作区"),
        ("no session is active", "当前没有活动会话"),
        ("the selected session is unavailable", "所选会话不可用"),
        (
            "session lease heartbeat failed",
            "会话心跳异常，写入已暂停；请重新打开会话后再继续",
        ),
        ("the review produced no report", "审查没有产出报告"),
        ("skipped empty instruction file", "指令文件为空，已跳过"),
        ("subagent event write failed", "子代理事件写入失败"),
        ("cannot load mcp configuration", "无法加载 MCP 配置"),
        (
            "cannot read sessions directory",
            "无法读取会话目录，部分会话可能未显示",
        ),
        (
            "cannot read project session directory",
            "无法读取工作区会话目录，部分会话可能未显示",
        ),
    ];
    for (prefix, label) in exact_rules {
        if lower.starts_with(prefix) {
            if (*prefix == "cannot load mcp configuration"
                || *prefix == "subagent event write failed")
                && let Some(detail) = raw.split_once(':').map(|(_, tail)| tail.trim())
            {
                return format!("{label}：{detail}");
            }
            return (*label).to_owned();
        }
    }
    if lower.starts_with("review failed:") {
        return format!(
            "审查失败：{}",
            raw.split_once(':')
                .map(|(_, tail)| tail.trim())
                .unwrap_or(raw)
        );
    }
    if lower.starts_with("session ") && lower.contains(" is not available in this project") {
        return "会话不属于当前工作区或已被删除".to_owned();
    }
    if lower.starts_with("skipped instruction file ") {
        return format!(
            "无法读取指令文件：{}",
            raw.trim_start_matches("Skipped instruction file ").trim()
        );
    }
    if lower.starts_with("reviewer model is unavailable:")
        || lower.starts_with("compactor model is unavailable:")
    {
        let label = if lower.starts_with("reviewer") {
            "审查"
        } else {
            "压缩"
        };
        let detail = raw
            .split_once(':')
            .map(|(_, tail)| tail.trim())
            .unwrap_or(raw);
        return format!("{label}模型不可用：{detail}");
    }
    const RAW_MARKERS: &[&str] = &[
        "http ",
        "invalid_request_error",
        "rate limit",
        "context length",
        "insufficient credits",
        "insufficient quota",
        "insufficient balance",
        "out of its allowance",
        "billing",
        "quota",
        "fetch failed",
        "econn",
        "enotfound",
        "etimedout",
        "socket hang up",
    ];
    if has_any(&lower, RAW_MARKERS)
        || raw
            .chars()
            .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
    {
        return raw.to_owned();
    }
    format!("操作失败：{raw}")
}

fn prefers_chinese(language: UiLanguage) -> bool {
    match language {
        UiLanguage::ZhCn => true,
        UiLanguage::En => false,
        UiLanguage::Auto => crate::host::images::system_prefers_chinese(),
    }
}
impl ChatRuntime {
    pub fn is_running(&self, session_id: &str) -> bool {
        lock_state(&self.inner).runs.contains_key(session_id)
    }

    pub fn queued_count(&self, session_id: &str) -> usize {
        lock_state(&self.inner)
            .queues
            .get(session_id)
            .map_or(0, Vec::len)
    }

    pub fn live_state(&self, session_id: &str) -> Value {
        let state = lock_state(&self.inner);
        match state.runs.get(session_id) {
            Some(run) => json!({
                "running": true,
                "paused": run.paused,
                "runId": run.run_id,
                "text": run.text,
                "reasoning": run.reasoning,
                "toolOutputs": run.tool_outputs,
                "startedAt": run.started_at,
            }),
            None => json!({
                "running": false,
                "paused": false,
                "text": "",
                "reasoning": "",
                "toolOutputs": {},
            }),
        }
    }

    /// 安装桌面运行完成通知回调（由 Tauri 入口注入窗口聚焦与系统通知能力）。
    pub fn set_notifier(&self, notifier: RunNotifier) {
        *self
            .notifier
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(notifier);
    }

    async fn notify_run_finished(&self, service: &SessionService, title: &str, failed: bool) {
        let Ok(settings) = service.get_settings().await else {
            return;
        };
        let mode = settings.config.ui.notify;
        if mode == UiNotify::Off {
            return;
        }
        let chinese = prefers_chinese(settings.config.ui.language);
        let body = match (chinese, failed) {
            (true, true) => format!("会话 {title} 执行失败"),
            (true, false) => format!("会话 {title} 已完成"),
            (false, true) => format!("Session \"{title}\" failed"),
            (false, false) => format!("Session \"{title}\" finished"),
        };
        let notifier = self
            .notifier
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(notifier) = notifier {
            notifier(mode, failed, title.to_owned(), body);
        } else if mode == UiNotify::Bell {
            beep();
        } else {
            // 未接入窗口层时（测试/无 GUI）降级为提示音，避免桌面通知完全缺失。
            beep();
        }
    }

    fn queue_snapshot(&self, session_id: &str) -> Vec<Value> {
        let state = lock_state(&self.inner);
        state
            .queues
            .get(session_id)
            .map(|entries| entries.iter().map(queue_message_value).collect())
            .unwrap_or_default()
    }

    fn push_queue(&self, push: &PushSink, session_id: &str) {
        let items = self.queue_snapshot(session_id);
        push(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
    }

    fn take_next(&self, session_id: &str) -> Option<QueueEntry> {
        let mut state = lock_state(&self.inner);
        let entries = state.queues.get_mut(session_id)?;
        if entries.is_empty() {
            state.queues.remove(session_id);
            return None;
        }
        let next = entries.remove(0);
        if entries.is_empty() {
            state.queues.remove(session_id);
        }
        Some(next)
    }

    fn remove_queued(&self, session_id: &str, id: &str) -> Option<QueueEntry> {
        let mut state = lock_state(&self.inner);
        let entries = state.queues.get_mut(session_id)?;
        let index = entries.iter().position(|entry| entry.id == id)?;
        let entry = entries.remove(index);
        if entries.is_empty() {
            state.queues.remove(session_id);
        }
        Some(entry)
    }

    fn enqueue(&self, session_id: &str, entry: QueueEntry) -> bool {
        let mut state = lock_state(&self.inner);
        let entries = state.queues.entry(session_id.to_owned()).or_default();
        if entries.len() >= 32 {
            return false;
        }
        entries.push(entry);
        true
    }

    fn mark_sending(&self, session_id: &str, id: &str) -> bool {
        let mut state = lock_state(&self.inner);
        let Some(entries) = state.queues.get_mut(session_id) else {
            return false;
        };
        let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        entry.sending = true;
        true
    }

    /// 运行结束后把尚未被消费的 sending 条目恢复为 queued，避免消息丢失。
    fn restore_sending(&self, session_id: &str) {
        let mut state = lock_state(&self.inner);
        if let Some(entries) = state.queues.get_mut(session_id) {
            for entry in entries {
                entry.sending = false;
            }
        }
    }

    /// 删除会话后丢弃其队列与运行占位，避免残留消息继续触发异常续跑。
    /// 当前有运行或排队工作的会话 ID，用于按工作区判定能否修改 MCP/技能。
    pub fn busy_session_ids(&self) -> Vec<String> {
        let state = lock_state(&self.inner);
        let mut ids: Vec<String> = state.runs.keys().cloned().collect();
        for (id, entries) in &state.queues {
            if !entries.is_empty() && !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids
    }

    pub fn forget_session(&self, session_id: &str) {
        let mut state = lock_state(&self.inner);
        state.queues.remove(session_id);
    }
}

fn queue_message_value(entry: &QueueEntry) -> Value {
    json!({
        "id": entry.id,
        "text": entry.text,
        "imageCount": entry.images.len(),
        "images": entry.images.iter().map(|image| json!({
            "id": image.id,
            "mediaType": mime(&image.input.media_type),
            "width": image.input.width,
            "height": image.input.height,
            "bytes": base64_bytes(&image.input.data),
        })).collect::<Vec<_>>(),
        "state": if entry.sending { "sending" } else { "queued" },
    })
}

/// 把宿主审批 broker 接到前端卡片：请求入队时推卡，结束后清卡。
pub fn approval_callback(
    broker: moros_core::harness::ApprovalBroker,
    push: PushSink,
) -> moros_core::harness::RequestApproval {
    moros_core::harness::RequestApproval::new(
        move |request: ApprovalRequest, session_id: String, signal| {
            let broker = broker.clone();
            let push = push.clone();
            async move {
                let id = request.id.clone();
                let prompt = moros_core::harness::approval_prompt(&request);
                let risk = serde_json::to_value(prompt.risk)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "medium".to_owned());
                let mut card = serde_json::Map::new();
                card.insert("id".into(), json!(id));
                card.insert("sessionId".into(), json!(session_id));
                card.insert("tool".into(), json!(prompt.tool));
                card.insert("risk".into(), json!(risk));
                card.insert("reason".into(), json!(prompt.detail));
                card.insert("summary".into(), json!(prompt.summary.unwrap_or_default()));
                card.insert("preview".into(), json!(prompt.preview.unwrap_or_default()));
                if let Some(save_short) = prompt.save_short {
                    card.insert("saveShort".into(), json!(save_short));
                }
                card.insert("requestedAt".into(), json!(iso8601_now()));
                push(PushMessage::Approval {
                    card: Value::Object(card),
                });
                let result = broker.request(request, signal, Some(&session_id)).await;
                push(PushMessage::ApprovalCleared { id });
                result.map_err(|error| error.to_string())
            }
        },
    )
}

/// 把结构化提问 broker 接到前端问题卡。
pub fn question_callback(
    broker: moros_core::harness::QuestionBroker,
    push: PushSink,
) -> RequestUserInput {
    RequestUserInput::new(
        move |request: QuestionRequest, session_id: String, signal| {
            let broker = broker.clone();
            let push = push.clone();
            async move {
                let id = request.id.clone();
                let questions = serde_json::to_value(&request.questions).unwrap_or(json!([]));
                let card = json!({
                    "id": id,
                    "sessionId": session_id,
                    "questions": questions,
                    "requestedAt": iso8601_now(),
                });
                push(PushMessage::Question { card });
                let result = broker.request(request, signal, Some(&session_id)).await;
                push(PushMessage::QuestionCleared { id });
                result.map_err(|error| moros_core::tools::ToolError::new(error.to_string()))
            }
        },
    )
}

impl ChatRuntime {
    /// 启动一轮运行：打开会话、登记运行态、订阅事件并推流；结束后恢复队列、推送视图并自动续跑。
    #[allow(clippy::too_many_arguments)]
    pub fn launch(
        &self,
        service: Arc<SessionService>,
        push: PushSink,
        task_root: String,
        session_id: String,
        entry: QueueEntry,
        replace_input_seq: Option<u64>,
        commit: Option<tokio::sync::oneshot::Sender<Result<(), String>>>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), RpcError>> + Send + '_>>
    {
        Box::pin(async move {
            if self.is_running(&session_id) {
                return Err(RpcError::new("Session is already running"));
            }
            let mut session = service
                .open_session(&session_id)
                .await
                .map_err(|error| RpcError::new(error.to_string()))?;
            if let Err(error) = service.acquire_session_lease(&session, false).await {
                push(PushMessage::InlineNotice {
                    session_id: session_id.clone(),
                    tone: "error".to_owned(),
                    text: error.to_string(),
                });
                return Err(RpcError::new(error.to_string()));
            }
            let run_id = Uuid::new_v4().to_string();
            let cancel = CancellationToken::new();
            let started_at = now_millis();
            let is_replacement = replace_input_seq.is_some();
            let entry_retry = entry.retry;
            {
                let mut state = lock_state(&self.inner);
                state.runs.insert(
                    session_id.clone(),
                    RunState {
                        run_id: run_id.clone(),
                        cancel: cancel.clone(),
                        started_at,
                        paused: false,
                        text: String::new(),
                        reasoning: String::new(),
                        tool_outputs: HashMap::new(),
                    },
                );
            }
            push(PushMessage::Run {
                session_id: session_id.clone(),
                run_id: run_id.clone(),
                state: "running".to_owned(),
                error: None,
                error_status: None,
                error_type: None,
                error_source: None,
                error_actions: None,
            });
            self.push_queue(&push, &session_id);

            let push_events = push.clone();
            let event_session_id = session_id.clone();
            let subscription = service.subscribe_events(&session, move |record| {
                push_events(PushMessage::Event {
                    session_id: event_session_id.clone(),
                    event: record.clone(),
                });
            });

            let runtime = self.clone();
            let task_service = service.clone();
            let task_push = push.clone();
            let task_session_id = session_id.clone();
            let task_run_id = run_id.clone();
            let task_cancel = cancel.clone();
            tokio::spawn(async move {
                let _subscription = subscription;
                let is_task_session = moros_core::session::normalize_project_root(
                    std::path::Path::new(&session.meta().project_root),
                ) == moros_core::session::normalize_project_root(
                    std::path::Path::new(&task_root),
                );
                let committed = Arc::new(AtomicBool::new(false));
                let commit_sender = Arc::new(Mutex::new(commit));

                let on_text: LoopTextCallback = {
                    let runtime = runtime.clone();
                    let push = task_push.clone();
                    let sid = task_session_id.clone();
                    let rid = task_run_id.clone();
                    Arc::new(move |delta: &str| {
                        {
                            let mut state = lock_state(&runtime.inner);
                            if let Some(run) = state.runs.get_mut(&sid) {
                                run.text.push_str(delta);
                            }
                        }
                        push(PushMessage::Stream {
                            session_id: sid.clone(),
                            run_id: rid.clone(),
                            kind: "text".to_owned(),
                            delta: delta.to_owned(),
                        });
                    })
                };
                let on_reasoning: LoopTextCallback = {
                    let runtime = runtime.clone();
                    let push = task_push.clone();
                    let sid = task_session_id.clone();
                    let rid = task_run_id.clone();
                    Arc::new(move |delta: &str| {
                        {
                            let mut state = lock_state(&runtime.inner);
                            if let Some(run) = state.runs.get_mut(&sid) {
                                run.reasoning.push_str(delta);
                            }
                        }
                        push(PushMessage::Stream {
                            session_id: sid.clone(),
                            run_id: rid.clone(),
                            kind: "reasoning".to_owned(),
                            delta: delta.to_owned(),
                        });
                    })
                };
                let on_retry: LoopVoidCallback = {
                    let runtime = runtime.clone();
                    let push = task_push.clone();
                    let sid = task_session_id.clone();
                    let rid = task_run_id.clone();
                    Arc::new(move || {
                        {
                            let mut state = lock_state(&runtime.inner);
                            if let Some(run) = state.runs.get_mut(&sid) {
                                run.text.clear();
                                run.reasoning.clear();
                            }
                        }
                        push(PushMessage::Retry {
                            session_id: sid.clone(),
                            run_id: rid.clone(),
                        });
                    })
                };
                let on_warning: moros_core::services::session::ServiceWarningCallback = {
                    let push = task_push.clone();
                    let sid = task_session_id.clone();
                    Arc::new(move |message: &str| {
                        push(PushMessage::InlineNotice {
                            session_id: sid.clone(),
                            tone: "warn".to_owned(),
                            text: message.to_owned(),
                        });
                    })
                };
                let on_tool_output: moros_core::harness::ToolOutputCallback = {
                    let runtime = runtime.clone();
                    let push = task_push.clone();
                    let sid = task_session_id.clone();
                    let rid = task_run_id.clone();
                    Arc::new(move |tool_call_id: &str, chunk: &str| {
                        {
                            let mut state = lock_state(&runtime.inner);
                            if let Some(run) = state.runs.get_mut(&sid) {
                                run.tool_outputs
                                    .entry(tool_call_id.to_owned())
                                    .or_default()
                                    .push_str(chunk);
                            }
                        }
                        push(PushMessage::ToolOutput {
                            session_id: sid.clone(),
                            run_id: rid.clone(),
                            tool_call_id: tool_call_id.to_owned(),
                            delta: chunk.to_owned(),
                        });
                    })
                };
                let on_subagent: moros_core::services::session::RunSubagentProgressCallback = {
                    let push = task_push.clone();
                    let sid = task_session_id.clone();
                    let rid = task_run_id.clone();
                    Arc::new(move |progress: SubagentProgress| {
                        push(PushMessage::Subagent {
                            session_id: sid.clone(),
                            run_id: rid.clone(),
                            progress: json!({
                                "toolCallId": progress.tool_call_id,
                                "steps": progress.steps,
                                "totalTokens": progress.total_tokens,
                                "elapsedMs": progress.elapsed_ms,
                            }),
                        });
                    })
                };
                let on_consumed: moros_core::agent_loop::LoopInputConsumedCallback = {
                    let runtime = runtime.clone();
                    let push = task_push.clone();
                    let sid = task_session_id.clone();
                    Arc::new(move |id: &str| {
                        let removed = {
                            let mut state = lock_state(&runtime.inner);
                            if let Some(entries) = state.queues.get_mut(&sid) {
                                let before = entries.len();
                                entries.retain(|entry| entry.id != id);
                                let removed = entries.len() != before;
                                if entries.is_empty() {
                                    state.queues.remove(&sid);
                                }
                                removed
                            } else {
                                false
                            }
                        };
                        if removed {
                            runtime.push_queue(&push, &sid);
                        }
                    })
                };
                let on_input_committed: LoopVoidCallback = {
                    let committed = Arc::clone(&committed);
                    let commit_sender = Arc::clone(&commit_sender);
                    Arc::new(move || {
                        committed.store(true, Ordering::SeqCst);
                        let sender = commit_sender
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .take();
                        if let Some(sender) = sender {
                            let _ = sender.send(Ok(()));
                        }
                    })
                };

                let options = RunSessionOptions {
                    signal: Some(task_cancel.clone()),
                    images: entry
                        .images
                        .iter()
                        .map(|image| image.input.clone())
                        .collect(),
                    replaces_input_seq: replace_input_seq,
                    on_input_committed: Some(on_input_committed),
                    on_text: Some(on_text),
                    on_warning: Some(on_warning),
                    on_reasoning: Some(on_reasoning),
                    on_retry: Some(on_retry),
                    on_subagent: Some(on_subagent),
                    on_tool_output: Some(on_tool_output),
                    on_input_consumed: Some(on_consumed),
                    internal_workspace: is_task_session,
                    ..Default::default()
                };
                let outcome = task_service
                    .run_session(&mut session, &entry.text, options)
                    .await;
                let chinese = task_service
                    .get_settings()
                    .await
                    .ok()
                    .map(|settings| prefers_chinese(settings.config.ui.language))
                    .unwrap_or_else(crate::host::images::system_prefers_chinese);
                let mut failure: Option<RunFailure> = None;
                let mut rejected: Option<String> = None;
                match outcome {
                    Ok(result) => {
                        if let Some(error) = result.error {
                            let info = result.error_info;
                            let message = info
                                .as_ref()
                                .map(|info| info.message.clone())
                                .unwrap_or_else(|| error.clone());
                            if is_replacement && !committed.load(Ordering::SeqCst) {
                                rejected = Some(describe_user_error(&message, chinese));
                            } else {
                                let status =
                                    info.as_ref().and_then(|info| info.status.map(u32::from));
                                let error_type =
                                    info.as_ref().and_then(|info| info.error_type.clone());
                                failure = Some(RunFailure {
                                    message: describe_user_error(&message, chinese),
                                    status,
                                    error_type: error_type.clone(),
                                    source: "llm",
                                    actions: classify_run_error_actions(
                                        &message,
                                        status,
                                        error_type.as_deref(),
                                    ),
                                });
                            }
                        } else if is_replacement && !committed.load(Ordering::SeqCst) {
                            rejected = Some(if chinese {
                                "操作已取消".to_owned()
                            } else {
                                "Operation aborted".to_owned()
                            });
                        }
                    }
                    Err(error) => {
                        let raw = error.to_string();
                        if is_replacement && !committed.load(Ordering::SeqCst) {
                            rejected = Some(describe_user_error(&raw, chinese));
                        } else if !task_cancel.is_cancelled() {
                            let committed_now = committed.load(Ordering::SeqCst);
                            failure = Some(RunFailure {
                                message: describe_user_error(&raw, chinese),
                                status: None,
                                error_type: None,
                                source: "run",
                                actions: json!({
                                    "retry": entry_retry || committed_now,
                                    "switchModel": false,
                                }),
                            });
                        }
                    }
                }
                {
                    let mut state = lock_state(&runtime.inner);
                    if state
                        .runs
                        .get(&task_session_id)
                        .is_some_and(|run| run.run_id == task_run_id)
                    {
                        state.runs.remove(&task_session_id);
                    }
                }
                runtime.restore_sending(&task_session_id);
                let latest = task_service.open_session(&task_session_id).await.ok();
                let meta = latest
                    .as_ref()
                    .map(|latest| latest.meta().clone())
                    .unwrap_or_else(|| session.meta().clone());
                task_push(PushMessage::SessionUpdated { meta: meta.clone() });
                let view_session = latest.as_ref().unwrap_or(&session);
                if let Ok(view) = build_session_view(
                    &task_service,
                    view_session,
                    false,
                    false,
                    runtime.live_state(&task_session_id),
                    runtime.queued_count(&task_session_id),
                )
                .await
                {
                    task_push(PushMessage::SessionView { view });
                }
                runtime.push_queue(&task_push, &task_session_id);
                let failed = failure.is_some();
                match failure {
                    Some(failure) => task_push(PushMessage::Run {
                        session_id: task_session_id.clone(),
                        run_id: task_run_id,
                        state: "error".to_owned(),
                        error: Some(failure.message),
                        error_status: failure.status,
                        error_type: failure.error_type,
                        error_source: Some(failure.source.to_owned()),
                        error_actions: Some(failure.actions),
                    }),
                    None => task_push(PushMessage::Run {
                        session_id: task_session_id.clone(),
                        run_id: task_run_id,
                        state: "idle".to_owned(),
                        error: None,
                        error_status: None,
                        error_type: None,
                        error_source: None,
                        error_actions: None,
                    }),
                }
                let pending_sender = commit_sender
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(sender) = pending_sender {
                    let message = rejected.unwrap_or_else(|| {
                        if chinese {
                            "运行已结束但消息未提交".to_owned()
                        } else {
                            "Run ended before the message was committed".to_owned()
                        }
                    });
                    let _ = sender.send(Err(message));
                } else if rejected.is_none() {
                    runtime
                        .notify_run_finished(&task_service, &meta.title, failed)
                        .await;
                }
                // 自动续跑该会话的下一条排队消息。
                if let Some(next) = runtime.take_next(&task_session_id) {
                    runtime.push_queue(&task_push, &task_session_id);
                    if let Err(error) = runtime
                        .launch(
                            task_service.clone(),
                            task_push.clone(),
                            task_root.clone(),
                            task_session_id.clone(),
                            next,
                            None,
                            None,
                        )
                        .await
                    {
                        task_push(PushMessage::InlineNotice {
                            session_id: task_session_id,
                            tone: "error".to_owned(),
                            text: error.message,
                        });
                    }
                }
            });
            Ok(())
        })
    }
}
#[derive(Debug, Clone)]
struct ChatSendInput {
    session_id: String,
    text: String,
    image_ids: Vec<String>,
}

fn parse_chat_send(
    input: &Value,
    allow_seq: bool,
) -> Result<(ChatSendInput, Option<u64>), RpcError> {
    let object = input
        .as_object()
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected object"))?;
    for key in object.keys() {
        let allowed = matches!(key.as_str(), "sessionId" | "text" | "imageIds")
            || (allow_seq && key == "inputSeq");
        if !allowed {
            return Err(RpcError::invalid_request(format!(
                "Unrecognized key: \"{key}\""
            )));
        }
    }
    let session_id = object
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at sessionId"))?
        .to_owned();
    let text = object
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at text"))?
        .to_owned();
    let image_ids = match object.get("imageIds") {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    RpcError::invalid_request("Invalid input: expected string in imageIds")
                })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected array at imageIds",
            ));
        }
    };
    let seq = if allow_seq {
        match object.get("inputSeq") {
            Some(Value::Number(value)) => {
                Some(value.as_u64().filter(|seq| *seq > 0).ok_or_else(|| {
                    RpcError::invalid_request(
                        "Invalid input: expected positive integer at inputSeq",
                    )
                })?)
            }
            Some(_) => {
                return Err(RpcError::invalid_request(
                    "Invalid input: expected number at inputSeq",
                ));
            }
            None => None,
        }
    } else {
        None
    };
    let trimmed = text.trim().to_owned();
    if trimmed.is_empty() && image_ids.is_empty() {
        return Err(RpcError::new("Message is empty"));
    }
    Ok((
        ChatSendInput {
            session_id,
            text: trimmed,
            image_ids,
        },
        seq,
    ))
}

impl AppHost {
    fn lock_prepared_images(&self) -> MutexGuard<'_, crate::host::images::PreparedImageStore> {
        self.prepared_images
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn verify_chat_session(&self, session_id: &str) -> Result<(), RpcError> {
        let active = self.active_session().await?;
        if active != session_id {
            return Err(RpcError::new("The active session changed; send again"));
        }
        if self.is_read_only(session_id) {
            return Err(RpcError::new(
                "Session is read-only: it is open in another window",
            ));
        }
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        if let Ok(status) = self
            .service
            .get_workspace_trust(std::path::Path::new(&root), Some(&roots))
            .await
            && status.required
            && status.decision.is_none()
        {
            return Err(RpcError::new(
                "Workspace trust is required before sending a message",
            ));
        }
        Ok(())
    }

    fn take_entry(&self, input: ChatSendInput) -> Result<QueueEntry, RpcError> {
        let mut store = self.lock_prepared_images();
        let mut images = Vec::new();
        for id in &input.image_ids {
            let Some(prepared) = store.take(id) else {
                return Err(RpcError::new(
                    "An attached image has expired; attach it again",
                ));
            };
            images.push(QueueImage {
                id: Uuid::new_v4().to_string(),
                input: prepared,
            });
        }
        Ok(QueueEntry {
            id: Uuid::new_v4().to_string(),
            text: input.text,
            images,
            sending: false,
            retry: false,
        })
    }

    pub async fn chat_send(&self, input: &Value) -> Result<Value, RpcError> {
        let (parsed, _) = parse_chat_send(input, false)?;
        self.verify_chat_session(&parsed.session_id).await?;
        let session_id = parsed.session_id.clone();
        let entry = self.take_entry(parsed)?;
        let queued = self.chat.is_running(&session_id);
        if queued {
            if !self.chat.enqueue(&session_id, entry) {
                return Err(RpcError::new("Queue is full (32)"));
            }
            let items = self.chat.queue_snapshot(&session_id);
            self.emit(PushMessage::Queue { session_id, items });
            return Ok(json!({ "queued": true }));
        }
        self.chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id,
                entry.clone(),
                None,
                None,
            )
            .await?;
        Ok(json!({ "queued": false }))
    }

    pub async fn chat_replace_user_message(&self, input: &Value) -> Result<(), RpcError> {
        let (parsed, seq) = parse_chat_send(input, true)?;
        self.verify_chat_session(&parsed.session_id).await?;
        if self.chat.is_running(&parsed.session_id)
            || self.chat.queued_count(&parsed.session_id) > 0
        {
            return Err(RpcError::new("Session is running or has queued messages"));
        }
        let session_id = parsed.session_id.clone();
        let mut backup_images = Vec::new();
        for image_id in &parsed.image_ids {
            let image = self
                .lock_prepared_images()
                .peek(image_id)
                .ok_or_else(|| RpcError::new("An attached image has expired; attach it again"))?;
            backup_images.push((image_id.clone(), image));
        }
        let entry = self.take_entry(parsed)?;
        let (commit_tx, commit_rx) = tokio::sync::oneshot::channel();
        let result = match self
            .chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id.clone(),
                entry,
                seq,
                Some(commit_tx),
            )
            .await
        {
            Ok(()) => match commit_rx.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(message)) => Err(RpcError::new(message)),
                Err(_) => Err(RpcError::new("Run ended before the message was committed")),
            },
            Err(error) => Err(error),
        };
        if result.is_err() {
            let mut store = self.lock_prepared_images();
            for (id, image) in backup_images {
                store.restore(id, image);
            }
        }
        result
    }

    pub async fn chat_abort(&self) -> Result<(), RpcError> {
        let session_id = self.active_session().await?;
        let _ = self
            .service
            .abort_session(&session_id, Some(AbortReason::User));
        if let Some(cancel) = self.chat.cancel_token(&session_id) {
            cancel.cancel();
        }
        Ok(())
    }

    pub async fn chat_retry(&self) -> Result<(), RpcError> {
        let session_id = self.active_session().await?;
        self.verify_chat_session(&session_id).await?;
        if self.chat.is_running(&session_id) || self.chat.queued_count(&session_id) > 0 {
            return Err(RpcError::new("Session is running or has queued messages"));
        }
        let entry = QueueEntry {
            id: Uuid::new_v4().to_string(),
            text: String::new(),
            images: Vec::new(),
            sending: false,
            retry: true,
        };
        self.chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id,
                entry,
                None,
                None,
            )
            .await
    }

    pub async fn chat_live(&self, session_id: Option<&str>) -> Result<Value, RpcError> {
        let id = match session_id {
            Some(id) => id.to_owned(),
            None => self.active_session().await?,
        };
        Ok(json!({
            "sessionId": id,
            "live": self.chat.live_state(&id),
            "queued": self.chat.queue_snapshot(&id),
        }))
    }

    pub async fn chat_clear_queue(&self) -> Result<(), RpcError> {
        let session_id = self.active_session().await?;
        self.chat.clear_queue(&session_id);
        let items = self.chat.queue_snapshot(&session_id);
        self.emit(PushMessage::Queue { session_id, items });
        Ok(())
    }

    pub async fn chat_queue_item_get(&self, session_id: &str, id: &str) -> Result<Value, RpcError> {
        self.verify_queue_session(session_id).await?;
        let entry = self
            .chat
            .queued_entry(session_id, id)
            .ok_or_else(|| RpcError::new("Queued message is no longer available"))?;
        Ok(json!({
            "id": entry.id,
            "text": entry.text,
            "images": entry.images.iter().map(|image| json!({
                "id": image.id,
                "mediaType": mime(&image.input.media_type),
                "width": image.input.width,
                "height": image.input.height,
                "bytes": base64_bytes(&image.input.data),
                "dataUrl": format!("data:{};base64,{}", mime(&image.input.media_type), image.input.data),
            })).collect::<Vec<_>>(),
        }))
    }

    pub async fn chat_queue_item_edit(&self, input: &Value) -> Result<(), RpcError> {
        let object = input
            .as_object()
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected object"))?;
        for key in object.keys() {
            if !matches!(key.as_str(), "sessionId" | "id" | "text" | "images") {
                return Err(RpcError::invalid_request(format!(
                    "Unrecognized key: \"{key}\""
                )));
            }
        }
        let session_id = object
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                RpcError::invalid_request("Invalid input: expected string at sessionId")
            })?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at id"))?;
        let text = object
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at text"))?
            .trim()
            .to_owned();
        self.verify_queue_session(session_id).await?;
        let existing = self
            .chat
            .queued_entry(session_id, id)
            .ok_or_else(|| RpcError::new("Queued message is no longer editable"))?;
        if existing.sending {
            return Err(RpcError::new("Queued message is already being sent"));
        }
        let references = object
            .get("images")
            .and_then(Value::as_array)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected array at images"))?;
        let mut images = Vec::new();
        let mut used = std::collections::HashSet::new();
        for reference in references {
            let ref_object = reference
                .as_object()
                .ok_or_else(|| RpcError::invalid_request("Invalid image reference"))?;
            let kind = ref_object
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_request("Invalid image reference"))?;
            let image_id = ref_object
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_request("Invalid image reference"))?;
            if !used.insert(format!("{kind}:{image_id}")) {
                return Err(RpcError::new("Duplicate image in queued message"));
            }
            match kind {
                "existing" => {
                    let found = existing
                        .images
                        .iter()
                        .find(|image| image.id == image_id)
                        .cloned()
                        .ok_or_else(|| RpcError::new("Queued image is no longer available"))?;
                    images.push(found);
                }
                "prepared" => {
                    let prepared = self.lock_prepared_images().take(image_id).ok_or_else(|| {
                        RpcError::new("An attached image has expired; attach it again")
                    })?;
                    images.push(QueueImage {
                        id: Uuid::new_v4().to_string(),
                        input: prepared,
                    });
                }
                _ => return Err(RpcError::invalid_request("Invalid image reference type")),
            }
        }
        if text.is_empty() && images.is_empty() {
            return Err(RpcError::new("Message is empty"));
        }
        self.chat.replace_queued(
            session_id,
            id,
            QueueEntry {
                id: id.to_owned(),
                text,
                images,
                sending: false,
                retry: existing.retry,
            },
        )?;
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        Ok(())
    }

    pub async fn chat_queue_item_delete(&self, session_id: &str, id: &str) -> Result<(), RpcError> {
        self.verify_queue_session(session_id).await?;
        if self
            .chat
            .queued_entry(session_id, id)
            .is_some_and(|entry| entry.sending)
        {
            return Err(RpcError::new("Queued message is already being sent"));
        }
        if self.chat.remove_queued(session_id, id).is_none() {
            return Err(RpcError::new("Queued message is no longer deletable"));
        }
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        Ok(())
    }

    pub async fn chat_queue_reorder(
        &self,
        session_id: &str,
        ids: &[String],
    ) -> Result<(), RpcError> {
        self.verify_queue_session(session_id).await?;
        self.chat.reorder(session_id, ids)?;
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        Ok(())
    }

    pub async fn chat_queue_send_now(&self, session_id: &str, id: &str) -> Result<Value, RpcError> {
        self.verify_queue_session(session_id).await?;
        let entry = self
            .chat
            .queued_entry(session_id, id)
            .ok_or_else(|| RpcError::new("Queued message is no longer available"))?;
        if self.chat.is_running(session_id) {
            if entry.sending {
                return Err(RpcError::new("Queued message is already being sent"));
            }
            let accepted = self.service.enqueue_session_input(
                session_id,
                AgentLoopInput {
                    id: entry.id.clone(),
                    text: entry.text.clone(),
                    images: entry
                        .images
                        .iter()
                        .map(|image| image.input.clone())
                        .collect(),
                },
            );
            if accepted {
                self.chat.mark_sending(session_id, id);
            } else {
                self.chat.move_to_front(session_id, id);
            }
            let items = self.chat.queue_snapshot(session_id);
            self.emit(PushMessage::Queue {
                session_id: session_id.to_owned(),
                items,
            });
            return Ok(json!({ "state": if accepted { "inserted" } else { "queued" } }));
        }
        let Some(index) = self.chat.queued_index(session_id, id) else {
            return Err(RpcError::new("Queued message is no longer available"));
        };
        let Some(entry) = self.chat.remove_queued(session_id, id) else {
            return Err(RpcError::new("Queued message is no longer available"));
        };
        let backup = entry.clone();
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        if let Err(error) = self
            .chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id.to_owned(),
                entry,
                None,
                None,
            )
            .await
        {
            self.chat.insert_queued_at(session_id, index, backup);
            let items = self.chat.queue_snapshot(session_id);
            self.emit(PushMessage::Queue {
                session_id: session_id.to_owned(),
                items,
            });
            return Err(error);
        }
        Ok(json!({ "state": "started" }))
    }

    async fn verify_queue_session(&self, session_id: &str) -> Result<(), RpcError> {
        let active = self.active_session().await?;
        if active != session_id {
            return Err(RpcError::new("The active session changed; try again"));
        }
        Ok(())
    }

    pub fn approval_respond(&self, id: &str, decision: &str) -> Result<(), RpcError> {
        let decision = match decision {
            "allow" => ApprovalDecision::Allow,
            "deny" => ApprovalDecision::Deny,
            "allow-session" => ApprovalDecision::AllowSession,
            _ => return Err(RpcError::invalid_request("Invalid approval decision")),
        };
        self.approvals
            .respond(id, decision)
            .map_err(|error| RpcError::new(error.to_string()))?;
        self.emit(PushMessage::ApprovalCleared { id: id.to_owned() });
        Ok(())
    }

    pub fn user_question_respond(&self, id: &str, answers: Vec<Value>) -> Result<(), RpcError> {
        let parsed = answers
            .into_iter()
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|error| RpcError::invalid_request(error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.questions.respond(id, parsed);
        self.emit(PushMessage::QuestionCleared { id: id.to_owned() });
        Ok(())
    }

    pub fn user_question_decline(&self, id: &str) {
        self.questions.decline(id);
        self.emit(PushMessage::QuestionCleared { id: id.to_owned() });
    }
}

impl ChatRuntime {
    fn cancel_token(&self, session_id: &str) -> Option<CancellationToken> {
        lock_state(&self.inner)
            .runs
            .get(session_id)
            .map(|run| run.cancel.clone())
    }

    fn clear_queue(&self, session_id: &str) {
        let mut state = lock_state(&self.inner);
        state.queues.remove(session_id);
    }

    fn queued_entry(&self, session_id: &str, id: &str) -> Option<QueueEntry> {
        lock_state(&self.inner)
            .queues
            .get(session_id)?
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
    }

    fn replace_queued(
        &self,
        session_id: &str,
        id: &str,
        entry: QueueEntry,
    ) -> Result<(), RpcError> {
        let mut state = lock_state(&self.inner);
        let entries = state
            .queues
            .get_mut(session_id)
            .ok_or_else(|| RpcError::new("Queued message is no longer editable"))?;
        let target = entries
            .iter_mut()
            .find(|candidate| candidate.id == id)
            .ok_or_else(|| RpcError::new("Queued message is no longer editable"))?;
        *target = entry;
        Ok(())
    }

    fn reorder(&self, session_id: &str, ids: &[String]) -> Result<(), RpcError> {
        let mut state = lock_state(&self.inner);
        let entries = state
            .queues
            .get(session_id)
            .ok_or_else(|| RpcError::new("Invalid queue order"))?;
        let mut seen = std::collections::HashSet::new();
        if ids.len() != entries.len() || !ids.iter().all(|id| seen.insert(id.clone())) {
            return Err(RpcError::new("Invalid queue order"));
        }
        let mut reordered = Vec::with_capacity(entries.len());
        for id in ids {
            let entry = entries
                .iter()
                .find(|candidate| &candidate.id == id)
                .cloned()
                .ok_or_else(|| RpcError::new("Invalid queue order"))?;
            reordered.push(entry);
        }
        state.queues.insert(session_id.to_owned(), reordered);
        Ok(())
    }

    fn queued_index(&self, session_id: &str, id: &str) -> Option<usize> {
        lock_state(&self.inner)
            .queues
            .get(session_id)?
            .iter()
            .position(|entry| entry.id == id)
    }

    fn insert_queued_at(&self, session_id: &str, index: usize, entry: QueueEntry) {
        let mut state = lock_state(&self.inner);
        let entries = state.queues.entry(session_id.to_owned()).or_default();
        let index = index.min(entries.len());
        entries.insert(index, entry);
    }

    fn move_to_front(&self, session_id: &str, id: &str) {
        let mut state = lock_state(&self.inner);
        if let Some(entries) = state.queues.get_mut(session_id)
            && let Some(index) = entries.iter().position(|entry| entry.id == id)
        {
            let entry = entries.remove(index);
            entries.insert(0, entry);
        }
    }
}
