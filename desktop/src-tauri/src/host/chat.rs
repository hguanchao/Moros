//! 会话运行、流式推送、输入队列、审批与提问桥。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use moros_core::agent_loop::{AgentLoopInput, LoopTextCallback, LoopVoidCallback};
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

#[derive(Debug, Clone)]
pub struct QueueEntry {
    pub id: String,
    pub text: String,
    pub images: Vec<QueueImage>,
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

#[derive(Clone, Default)]
pub struct ChatRuntime {
    inner: Arc<Mutex<ChatState>>,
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
        "state": "queued",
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
                let risk = serde_json::to_value(request.risk)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "medium".to_owned());
                let preview = serde_json::to_string_pretty(&request.args).unwrap_or_default();
                let card = json!({
                    "id": id,
                    "sessionId": session_id,
                    "tool": request.tool,
                    "risk": risk,
                    "reason": request.reason,
                    "summary": truncate(&preview.replace('\n', " "), 200),
                    "preview": truncate(&preview, 4000),
                    "requestedAt": iso8601_now(),
                });
                push(PushMessage::Approval { card });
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

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

impl ChatRuntime {
    /// 启动一轮运行：打开会话、登记运行态、订阅事件并推流；结束后自动续跑队列。
    pub fn launch(
        &self,
        service: Arc<SessionService>,
        push: PushSink,
        task_root: String,
        session_id: String,
        entry: QueueEntry,
        replace_input_seq: Option<u64>,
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
                    let inner = runtime.inner.clone();
                    let sid = task_session_id.clone();
                    Arc::new(move |id: &str| {
                        let mut state = lock_state(&inner);
                        if let Some(entries) = state.queues.get_mut(&sid) {
                            entries.retain(|entry| entry.id != id);
                            if entries.is_empty() {
                                state.queues.remove(&sid);
                            }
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
                let mut error_message: Option<String> = None;
                match outcome {
                    Ok(result) => {
                        if let Some(error) = result.error {
                            error_message = Some(error);
                        }
                    }
                    Err(error) => {
                        if !task_cancel.is_cancelled() {
                            error_message = Some(error.to_string());
                        }
                    }
                }
                let was_error = error_message.is_some();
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
                let meta = match task_service.open_session(&task_session_id).await {
                    Ok(latest) => latest.meta().clone(),
                    Err(_) => session.meta().clone(),
                };
                task_push(PushMessage::SessionUpdated { meta });
                task_push(PushMessage::Run {
                    session_id: task_session_id.clone(),
                    run_id: task_run_id,
                    state: if was_error { "error" } else { "idle" }.to_owned(),
                    error: error_message,
                });
                runtime.push_queue(&task_push, &task_session_id);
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
        let entry = self.take_entry(parsed)?;
        let entry_id = entry.id.clone();
        self.chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id.clone(),
                entry,
                seq,
            )
            .await?;
        let _ = entry_id;
        Ok(())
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
        };
        self.chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id,
                entry,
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
                self.chat.remove_queued(session_id, id);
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
        let Some(entry) = self.chat.remove_queued(session_id, id) else {
            return Err(RpcError::new("Queued message is no longer available"));
        };
        self.chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id.to_owned(),
                entry,
                None,
            )
            .await?;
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
