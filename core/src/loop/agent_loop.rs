//! `AgentLoop` 运行循环状态机。
//!
//! 对应原 `loop/agent-loop.ts`：从事件流恢复上下文，驱动模型请求、工具调度、
//! 运行中输入注入、压缩、暂停/中止、后台任务通知与 todo 停滞提醒。
//! 运行态只保存在一次 `run` 的栈上；单飞、入队、暂停与中止由短锁保护的控制面管理。

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};

use serde_json::Value as JsonValue;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::image_budget::{ImageBudget, apply_image_budget};
use super::message_replay::{
    LoadImageFn, PendingCall, ToolInvocation, create_user_message, replay_messages_with_limit,
};
use crate::compaction::{CompactionResult, ContextCompactor};
use crate::events::{
    AbortReason, BackgroundTaskFinishedPayload, BackgroundTaskStatus, BreakpointPausedPayload,
    BreakpointReason, BreakpointResumedPayload, ErrorPayload, Event, EventRecord,
    LlmRequestPayload, LlmResponsePayload, RunAbortedPayload, ToolResultPayload, Usage,
    UserInputImage, UserInputPayload,
};
use crate::llm::{
    CanonicalMessage, CompleteOptions, LlmClient, ModelRequest, ModelResponse, ProviderError,
    StopReason,
};
use crate::session::{EventStore, NewEvent, SessionImageInput};

/// 文本增量回调。
pub type LoopTextCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// 无参数通知回调。
pub type LoopVoidCallback = Arc<dyn Fn() + Send + Sync>;
/// 输入消费回调，参数为 [`AgentLoopInput::id`]。
pub type LoopInputConsumedCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// 存储运行中输入的图片并返回附件元数据。
pub type StoreImagesFuture =
    Pin<Box<dyn Future<Output = Result<Vec<UserInputImage>, String>> + Send + 'static>>;
pub type StoreImagesFn = Arc<dyn Fn(Vec<SessionImageInput>) -> StoreImagesFuture + Send + Sync>;

/// 工具执行器返回的结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolOutcome {
    pub content: String,
    pub is_error: bool,
    pub paused: bool,
    pub images: Vec<UserInputImage>,
}

/// 工具执行 future；拥有入参与 `'static` 生命周期，便于按批次 `tokio::spawn` 并发。
pub type ToolExecuteFuture =
    Pin<Box<dyn Future<Output = Result<ToolOutcome, String>> + Send + 'static>>;

/// 运行循环调用的工具执行端口。
pub trait LoopToolExecutor: Send + Sync {
    /// 执行一次工具调用；`Err` 会转成 `is_error = true` 的工具结果。
    fn execute(
        &self,
        invocation: ToolInvocation,
        corr: String,
        signal: CancellationToken,
    ) -> ToolExecuteFuture;

    /// 多个连续并发安全调用可并行执行；默认全部串行。
    fn is_concurrency_safe(&self, _invocation: &ToolInvocation) -> bool {
        false
    }
}

/// 运行循环调用的模型端口。
pub trait LoopLlm: Send + Sync {
    fn complete<'a>(
        &'a self,
        request: &'a ModelRequest,
        options: CompleteOptions,
    ) -> Pin<Box<dyn Future<Output = Result<ModelResponse, ProviderError>> + Send + 'a>>;
}

impl LoopLlm for LlmClient {
    fn complete<'a>(
        &'a self,
        request: &'a ModelRequest,
        options: CompleteOptions,
    ) -> Pin<Box<dyn Future<Output = Result<ModelResponse, ProviderError>> + Send + 'a>> {
        Box::pin(LlmClient::complete(self, request, options))
    }
}

/// 运行循环调用的压缩端口；非强制压缩，取消由 `signal` 传递。
pub trait LoopCompactor: Send + Sync {
    fn compact<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        context_window: u64,
        signal: Option<CancellationToken>,
        event_seqs: &'a [u64],
    ) -> Pin<Box<dyn Future<Output = Result<CompactionResult, String>> + Send + 'a>>;
}

impl LoopCompactor for ContextCompactor {
    fn compact<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        context_window: u64,
        signal: Option<CancellationToken>,
        event_seqs: &'a [u64],
    ) -> Pin<Box<dyn Future<Output = Result<CompactionResult, String>> + Send + 'a>> {
        Box::pin(ContextCompactor::compact(
            self,
            messages,
            context_window,
            signal,
            event_seqs,
            false,
        ))
    }
}

/// 运行中入队的一条用户输入。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentLoopInput {
    pub id: String,
    pub text: String,
    pub images: Vec<SessionImageInput>,
}

/// 模型失败时返回给调用方的结构化信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopErrorInfo {
    pub message: String,
    pub status: Option<u16>,
    pub error_type: Option<String>,
}

/// 一次 `run` 的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct LoopResult {
    pub messages: Vec<CanonicalMessage>,
    pub turns: u64,
    pub paused: bool,
    pub error: Option<String>,
    pub error_info: Option<LoopErrorInfo>,
}

/// todo 停滞提醒配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TodoReminderOptions {
    pub interval_steps: usize,
    pub max_chars: Option<usize>,
}

/// 运行循环构造选项；公开字段便于按需注入与测试覆盖。
pub struct LoopOptions {
    pub llm: Arc<dyn LoopLlm>,
    pub request: ModelRequest,
    pub tools: Arc<dyn LoopToolExecutor>,
    pub events: EventStore,
    pub system_message: Option<String>,
    pub compactor: Option<Arc<dyn LoopCompactor>>,
    pub context_window: u64,
    /// 0 表示不限制。
    pub max_turns: usize,
    /// false 时 `pause`/`resume` 返回 false，检查点不暂停。
    pub breakpoint: bool,
    pub on_text: Option<LoopTextCallback>,
    pub on_reasoning: Option<LoopTextCallback>,
    pub on_retry: Option<LoopVoidCallback>,
    pub max_consecutive_failures: usize,
    pub max_parallel_tool_calls: usize,
    pub create_id: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    pub store_images: Option<StoreImagesFn>,
    pub load_image: Option<LoadImageFn>,
    pub on_input_committed: Option<LoopVoidCallback>,
    pub on_input_consumed: Option<LoopInputConsumedCallback>,
    pub todo_reminder: Option<TodoReminderOptions>,
}

impl LoopOptions {
    pub fn new(
        llm: Arc<dyn LoopLlm>,
        request: ModelRequest,
        tools: Arc<dyn LoopToolExecutor>,
        events: EventStore,
        context_window: u64,
        max_turns: usize,
    ) -> Self {
        Self {
            llm,
            request,
            tools,
            events,
            system_message: None,
            compactor: None,
            context_window,
            max_turns,
            breakpoint: true,
            on_text: None,
            on_reasoning: None,
            on_retry: None,
            max_consecutive_failures: 5,
            max_parallel_tool_calls: 4,
            create_id: None,
            store_images: None,
            load_image: None,
            on_input_committed: None,
            on_input_consumed: None,
            todo_reminder: None,
        }
    }
}

struct ControlState {
    running: bool,
    accepting_inputs: bool,
    request_in_flight: bool,
    request_starting: bool,
    run_turns: usize,
    inbox: VecDeque<AgentLoopInput>,
    paused: bool,
    abort_token: CancellationToken,
    abort_reason: AbortReason,
}

#[derive(Default)]
struct Streamed {
    text: String,
    reasoning: String,
}

#[derive(Debug, Clone)]
struct OpenTodo {
    content: String,
    status: String,
}

struct RunContext {
    messages: Vec<CanonicalMessage>,
    seqs: Vec<u64>,
    pending_calls: Vec<PendingCall>,
    consecutive_failures: usize,
    turns: u64,
    open_todos: Vec<OpenTodo>,
    steps_since_todo: usize,
    todo_reminder: Option<String>,
    task_notices: Vec<(String, String)>,
    notice_seq: usize,
}

impl RunContext {
    fn new() -> Self {
        Self {
            messages: Vec::new(),
            seqs: Vec::new(),
            pending_calls: Vec::new(),
            consecutive_failures: 0,
            turns: 0,
            open_todos: Vec::new(),
            steps_since_todo: 0,
            todo_reminder: None,
            task_notices: Vec::new(),
            notice_seq: 0,
        }
    }
}

/// Agent 运行循环；支持在 `run` 期间通过共享引用入队、暂停、恢复与中止。
pub struct AgentLoop {
    options: LoopOptions,
    control: StdMutex<ControlState>,
    pause_notify: tokio::sync::Notify,
}

impl AgentLoop {
    pub fn new(options: LoopOptions) -> Self {
        Self {
            options,
            control: StdMutex::new(ControlState {
                running: false,
                accepting_inputs: false,
                request_in_flight: false,
                request_starting: false,
                run_turns: 0,
                inbox: VecDeque::new(),
                paused: false,
                abort_token: CancellationToken::new(),
                abort_reason: AbortReason::External,
            }),
            pause_notify: tokio::sync::Notify::new(),
        }
    }

    /// 运行中输入入队；仅在接收输入、请求未处于启动阶段、未中止且步数上限未占满时接受。
    pub fn enqueue_input(&self, input: AgentLoopInput) -> bool {
        let mut control = lock_unpoisoned(&self.control);
        if !control.accepting_inputs
            || control.request_starting
            || control.abort_token.is_cancelled()
        {
            return false;
        }
        if self.options.max_turns > 0
            && control.run_turns + usize::from(control.request_in_flight) >= self.options.max_turns
        {
            return false;
        }
        control.inbox.push_back(input);
        true
    }

    /// 请求在下一个检查点暂停；断点被关闭时返回 false。
    pub fn pause(&self) -> bool {
        if !self.options.breakpoint {
            return false;
        }
        lock_unpoisoned(&self.control).paused = true;
        true
    }

    /// 唤醒暂停中的循环；断点被关闭时返回 false。
    pub fn resume(&self) -> bool {
        if !self.options.breakpoint {
            return false;
        }
        lock_unpoisoned(&self.control).paused = false;
        self.pause_notify.notify_one();
        true
    }

    /// 中止当前运行；`None` 映射为外部中止。可在模型流、工具执行或暂停等待中调用。
    pub fn abort(&self, reason: Option<AbortReason>) {
        let token = {
            let mut control = lock_unpoisoned(&self.control);
            control.abort_reason = reason.unwrap_or(AbortReason::External);
            control.abort_token.clone()
        };
        token.cancel();
        self.pause_notify.notify_one();
    }

    /// 追加用户输入并运行至助手停止、达到限制、暂停或失败。
    ///
    /// `replaces_input_seq` 指定时要替换一条已生效的 `user.input`：只恢复它之前的对话，
    /// 且该消息必须包含文本或图片。运行循环同一时间只允许一个 `run`。
    pub async fn run(
        &self,
        text: &str,
        images: &[UserInputImage],
        replaces_input_seq: Option<u64>,
    ) -> Result<LoopResult, String> {
        let token = {
            let mut control = lock_unpoisoned(&self.control);
            if control.running {
                return Err("Agent loop is already running".to_owned());
            }
            control.running = true;
            control.accepting_inputs = true;
            control.request_in_flight = false;
            control.request_starting = false;
            control.run_turns = 0;
            control.inbox.clear();
            control.abort_token = CancellationToken::new();
            control.abort_reason = AbortReason::External;
            control.abort_token.clone()
        };
        let result = self
            .run_inner(text, images, replaces_input_seq, token)
            .await;
        {
            let mut control = lock_unpoisoned(&self.control);
            control.running = false;
            control.accepting_inputs = false;
            control.request_in_flight = false;
            control.request_starting = false;
            control.inbox.clear();
        }
        result
    }

    async fn run_inner(
        &self,
        text: &str,
        images: &[UserInputImage],
        replaces_input_seq: Option<u64>,
        token: CancellationToken,
    ) -> Result<LoopResult, String> {
        if replaces_input_seq.is_some() {
            if token.is_cancelled() {
                return Ok(self.stopped_result(&RunContext::new()));
            }
            if text.is_empty() && images.is_empty() {
                return Err("Replacement input must include text or images".to_owned());
            }
        }
        let mut ctx = RunContext::new();
        self.restore_context(&mut ctx, replaces_input_seq).await?;

        let mut streamed: Option<Arc<StdMutex<Streamed>>> = None;
        let mut last_corr: Option<String> = None;

        if !text.is_empty() || !images.is_empty() {
            if replaces_input_seq.is_none() {
                self.settle_pending_calls(&mut ctx, "Tool call was cancelled before execution.")
                    .await?;
            }
            let user_message =
                create_user_message(text, images, self.options.load_image.as_ref(), None).await?;
            if replaces_input_seq.is_some() && token.is_cancelled() {
                return Err("Operation aborted".to_owned());
            }
            let event = self
                .append_event(
                    None,
                    Event::UserInput {
                        payload: UserInputPayload {
                            text: text.to_owned(),
                            images: (!images.is_empty()).then(|| images.to_vec()),
                            replaces_input_seq,
                        },
                    },
                )
                .await?;
            ctx.messages.push(user_message);
            ctx.seqs.push(event.seq);
            if let Some(callback) = &self.options.on_input_committed {
                callback();
            }
        }

        while !token.is_cancelled() {
            self.checkpoint(&token).await?;
            if token.is_cancelled() {
                break;
            }
            let run_turns = lock_unpoisoned(&self.control).run_turns;
            if self.options.max_turns > 0 && run_turns >= self.options.max_turns {
                self.settle_pending_calls(&mut ctx, "Tool call was cancelled: turn limit reached.")
                    .await?;
                self.append_event(
                    None,
                    Event::BreakpointPaused {
                        payload: BreakpointPausedPayload {
                            reason: BreakpointReason::TurnLimit,
                        },
                    },
                )
                .await?;
                return Ok(LoopResult {
                    messages: ctx.messages,
                    turns: ctx.turns,
                    paused: true,
                    error: None,
                    error_info: None,
                });
            }

            if !ctx.pending_calls.is_empty() {
                let paused = self.execute_pending_tools(&mut ctx, &token).await?;
                if paused || token.is_cancelled() {
                    self.settle_pending_calls(&mut ctx, "Tool call was cancelled.")
                        .await?;
                    if token.is_cancelled() {
                        self.record_abort(streamed.as_ref(), last_corr.as_deref())
                            .await;
                    }
                    return Ok(LoopResult {
                        messages: ctx.messages,
                        turns: ctx.turns,
                        paused: true,
                        error: None,
                        error_info: None,
                    });
                }
                continue;
            }

            self.append_inbox(&mut ctx, &token).await?;
            if token.is_cancelled() {
                break;
            }

            ctx.messages = apply_image_budget(&ctx.messages, ImageBudget::default());
            if let Some(compactor) = &self.options.compactor {
                let compacted = compactor
                    .compact(
                        &ctx.messages,
                        self.options.context_window,
                        Some(token.clone()),
                        &ctx.seqs,
                    )
                    .await?;
                if compacted.compacted {
                    ctx.messages = compacted.messages;
                    if let Some(seqs) = compacted.seqs {
                        ctx.seqs = seqs;
                    }
                }
            }
            if !lock_unpoisoned(&self.control).inbox.is_empty() {
                continue;
            }

            self.maybe_inject_todo_reminder(&mut ctx);
            let snapshot = self
                .options
                .events
                .snapshot()
                .await
                .map_err(|error| error.to_string())?;
            self.refresh_task_notices(&mut ctx, &snapshot);
            let notice_system = ctx
                .task_notices
                .iter()
                .map(|(id, text)| {
                    format!("<system-reminder data-id=\"{id}\">\n{text}\n</system-reminder>")
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut sections: Vec<String> = Vec::new();
            if let Some(system_message) = &self.options.system_message
                && !system_message.is_empty()
            {
                sections.push(system_message.clone());
            }
            if !notice_system.is_empty() {
                sections.push(notice_system);
            }
            if let Some(reminder) = &ctx.todo_reminder
                && !reminder.is_empty()
            {
                sections.push(reminder.clone());
            }
            let system = sections.join("\n\n");
            let mut input_messages =
                Vec::with_capacity(ctx.messages.len() + usize::from(!system.is_empty()));
            if !system.is_empty() {
                input_messages.push(CanonicalMessage::System { content: system });
            }
            input_messages.extend(ctx.messages.iter().cloned());

            let corr = self
                .options
                .create_id
                .as_ref()
                .map(|create| create())
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            last_corr = Some(corr.clone());
            let mut request = self.options.request.clone();
            request.messages = input_messages.clone();
            let current_stream = Arc::new(StdMutex::new(Streamed::default()));
            streamed = Some(Arc::clone(&current_stream));
            {
                let mut control = lock_unpoisoned(&self.control);
                control.request_in_flight = true;
                control.request_starting = true;
            }
            let request_event = self
                .append_event(
                    Some(&corr),
                    Event::LlmRequest {
                        payload: LlmRequestPayload {
                            endpoint: api_name(request.api),
                            model: request.model.clone(),
                            provider: Some(request.provider.clone()),
                            reasoning_effort: request.reasoning_effort.map(event_reasoning_effort),
                            message_count: input_messages.len() as u64,
                        },
                    },
                )
                .await;
            lock_unpoisoned(&self.control).request_starting = false;
            request_event?;

            let user_on_text = self.options.on_text.clone();
            let user_on_reasoning = self.options.on_reasoning.clone();
            let user_on_retry = self.options.on_retry.clone();
            let stream_for_text = Arc::clone(&current_stream);
            let stream_for_reasoning = Arc::clone(&current_stream);
            let stream_for_retry = Arc::clone(&current_stream);
            let complete_options = CompleteOptions {
                signal: Some(token.clone()),
                retry: Default::default(),
                on_text: Some(Arc::new(move |delta: &str| {
                    lock_unpoisoned(&stream_for_text).text.push_str(delta);
                    if let Some(callback) = &user_on_text {
                        callback(delta);
                    }
                })),
                on_reasoning: Some(Arc::new(move |delta: &str| {
                    lock_unpoisoned(&stream_for_reasoning)
                        .reasoning
                        .push_str(delta);
                    if let Some(callback) = &user_on_reasoning {
                        callback(delta);
                    }
                })),
                on_retry: Some(Arc::new(move || {
                    {
                        let mut stream = lock_unpoisoned(&stream_for_retry);
                        stream.text.clear();
                        stream.reasoning.clear();
                    }
                    if let Some(callback) = &user_on_retry {
                        callback();
                    }
                })),
            };
            let response = match self.options.llm.complete(&request, complete_options).await {
                Ok(response) => response,
                Err(error) => {
                    lock_unpoisoned(&self.control).request_in_flight = false;
                    if token.is_cancelled() {
                        break;
                    }
                    let message = error.message.clone();
                    let status = error.status;
                    let error_type = error.error_type.clone();
                    self.append_event(
                        Some(&corr),
                        Event::Error {
                            payload: ErrorPayload {
                                kind: "llm".to_owned(),
                                message: message.clone(),
                                recoverable: true,
                                status: status.map(i32::from),
                                error_type: error_type.clone(),
                            },
                        },
                    )
                    .await?;
                    return Ok(LoopResult {
                        messages: ctx.messages,
                        turns: ctx.turns,
                        paused: false,
                        error: Some(message.clone()),
                        error_info: Some(LoopErrorInfo {
                            message,
                            status,
                            error_type,
                        }),
                    });
                }
            };
            {
                let mut control = lock_unpoisoned(&self.control);
                control.request_in_flight = false;
                control.run_turns += 1;
            }
            ctx.turns += 1;
            let consumed_task_ids = if response.stop_reason == StopReason::Error {
                Vec::new()
            } else {
                ctx.task_notices.iter().map(|(id, _)| id.clone()).collect()
            };
            self.record_response(&mut ctx, response.clone(), &corr, consumed_task_ids)
                .await?;
            streamed = None;
            ctx.steps_since_todo += 1;
            if response.tool_calls.is_empty() {
                if !lock_unpoisoned(&self.control).inbox.is_empty() {
                    continue;
                }
                lock_unpoisoned(&self.control).accepting_inputs = false;
                break;
            }
            ctx.pending_calls = response
                .tool_calls
                .iter()
                .map(|call| PendingCall {
                    corr: corr.clone(),
                    invocation: ToolInvocation {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                        item_id: None,
                    },
                })
                .collect();
        }

        if token.is_cancelled() {
            self.settle_pending_calls(&mut ctx, "Tool call was cancelled.")
                .await?;
            self.record_abort(streamed.as_ref(), last_corr.as_deref())
                .await;
        }
        Ok(self.stopped_result(&ctx))
    }

    fn stopped_result(&self, ctx: &RunContext) -> LoopResult {
        LoopResult {
            messages: ctx.messages.clone(),
            turns: ctx.turns,
            paused: lock_unpoisoned(&self.control).paused,
            error: None,
            error_info: None,
        }
    }

    async fn append_event(&self, corr: Option<&str>, event: Event) -> Result<EventRecord, String> {
        let mut input = NewEvent::new(event);
        if let Some(corr) = corr {
            input = input.with_corr(corr);
        }
        self.options
            .events
            .append(input)
            .await
            .map_err(|error| error.to_string())
    }

    async fn restore_context(
        &self,
        ctx: &mut RunContext,
        replaces_input_seq: Option<u64>,
    ) -> Result<(), String> {
        let mut records = self
            .options
            .events
            .read_conversation()
            .await
            .map_err(|error| error.to_string())?
            .events;
        if let Some(seq) = replaces_input_seq {
            let Some(index) = records.iter().position(|record| {
                record.seq == seq && matches!(record.event, Event::UserInput { .. })
            }) else {
                return Err(format!("No active user input at seq {seq}"));
            };
            records.truncate(index);
        }
        let replayed = replay_messages_with_limit(
            &records,
            self.options.load_image.as_ref(),
            self.options.max_consecutive_failures,
        )
        .await?;
        if replaces_input_seq.is_some() && !replayed.pending_calls.is_empty() {
            return Err(
                "The conversation before this message contains unfinished tool calls".to_owned(),
            );
        }
        ctx.messages = replayed.messages;
        ctx.seqs = replayed.seqs;
        ctx.turns = replayed.turns;
        ctx.pending_calls = replayed.pending_calls;
        ctx.consecutive_failures = replayed.consecutive_failures;
        ctx.open_todos.clear();
        ctx.todo_reminder = None;
        if replaces_input_seq.is_some() {
            return Ok(());
        }
        for record in records.iter().rev() {
            match &record.event {
                Event::UserInput { .. } => break,
                Event::ToolCall { payload } if payload.tool == "todo" => {
                    let empty = serde_json::Map::new();
                    let args = payload.args.as_object().unwrap_or(&empty);
                    ctx.open_todos = parse_open_todos(args);
                    break;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn maybe_inject_todo_reminder(&self, ctx: &mut RunContext) {
        let Some(config) = self.options.todo_reminder else {
            return;
        };
        if config.interval_steps == 0
            || ctx.steps_since_todo < config.interval_steps
            || ctx.open_todos.is_empty()
        {
            return;
        }
        ctx.steps_since_todo = 0;
        let max_chars = config.max_chars.unwrap_or(4096);
        let mut list = ctx
            .open_todos
            .iter()
            .map(|todo| format!("- [{}] {}", todo.status, todo.content))
            .collect::<Vec<_>>()
            .join("\n");
        if list.chars().count() > max_chars {
            list = format!("{}…", list.chars().take(max_chars).collect::<String>());
        }
        ctx.todo_reminder = Some(format!(
            "<system-reminder>\n\
             An open task list has remained unchanged while work continued. Reconcile it with actual progress: \
             call the todo tool with the full list — mark finished work `completed`, current work `in_progress`, \
             later work `pending`. If tracking is no longer useful, clear it with an empty list. \
             Keep this reminder out of your reply to the user.\n\n\
             Current task list:\n{list}\n\
             </system-reminder>"
        ));
    }

    async fn append_inbox(
        &self,
        ctx: &mut RunContext,
        token: &CancellationToken,
    ) -> Result<(), String> {
        loop {
            if token.is_cancelled() {
                return Ok(());
            }
            let input = lock_unpoisoned(&self.control).inbox.front().cloned();
            let Some(input) = input else {
                return Ok(());
            };
            let images = if input.images.is_empty() {
                Vec::new()
            } else {
                let Some(store_images) = &self.options.store_images else {
                    return Err("Image storage is not configured".to_owned());
                };
                store_images(input.images.clone()).await?
            };
            let message =
                create_user_message(&input.text, &images, self.options.load_image.as_ref(), None)
                    .await?;
            let event = self
                .append_event(
                    None,
                    Event::UserInput {
                        payload: UserInputPayload {
                            text: input.text.clone(),
                            images: (!images.is_empty()).then_some(images),
                            replaces_input_seq: None,
                        },
                    },
                )
                .await?;
            ctx.messages.push(message);
            ctx.seqs.push(event.seq);
            lock_unpoisoned(&self.control).inbox.pop_front();
            if let Some(callback) = &self.options.on_input_consumed {
                callback(&input.id);
            }
        }
    }

    async fn settle_pending_calls(&self, ctx: &mut RunContext, reason: &str) -> Result<(), String> {
        if ctx.pending_calls.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut ctx.pending_calls);
        for PendingCall { corr, invocation } in pending {
            let outcome = ToolOutcome {
                content: reason.to_owned(),
                is_error: true,
                paused: false,
                images: Vec::new(),
            };
            self.record_tool_result(ctx, &corr, &invocation, &outcome, None)
                .await?;
        }
        Ok(())
    }

    async fn record_tool_result(
        &self,
        ctx: &mut RunContext,
        corr: &str,
        invocation: &ToolInvocation,
        outcome: &ToolOutcome,
        seq: Option<u64>,
    ) -> Result<(), String> {
        let seq = match seq {
            Some(seq) => seq,
            None => {
                self.append_event(
                    Some(corr),
                    Event::ToolResult {
                        payload: ToolResultPayload {
                            tool: invocation.name.clone(),
                            result: outcome.content.clone(),
                            is_error: outcome.is_error,
                            tool_call_id: invocation.id.clone(),
                            elapsed_ms: Some(0),
                            spill_path: None,
                            truncated: None,
                            images: None,
                        },
                    },
                )
                .await?
                .seq
            }
        };
        let tool_message = CanonicalMessage::Tool {
            tool_call_id: invocation.id.clone(),
            content: outcome.content.clone(),
            is_error: outcome.is_error.then_some(true),
        };

        let mut inserted = false;
        if let Some(index) = ctx.messages.iter().rposition(|message| {
            matches!(
                message,
                CanonicalMessage::Assistant {
                    tool_calls: Some(calls),
                    ..
                } if calls.iter().any(|call| call.id == invocation.id)
            )
        }) && let CanonicalMessage::Assistant {
            tool_calls: Some(calls),
            ..
        } = &ctx.messages[index]
        {
            let mut call_order: HashMap<String, usize> = HashMap::new();
            for (order, call) in calls.iter().enumerate() {
                call_order.insert(call.id.clone(), order);
            }
            if let Some(&order) = call_order.get(invocation.id.as_str()) {
                let mut insert_at = index + 1;
                while insert_at < ctx.messages.len() {
                    let next_order = match &ctx.messages[insert_at] {
                        CanonicalMessage::Tool { tool_call_id, .. } => {
                            call_order.get(tool_call_id).copied().unwrap_or(usize::MAX)
                        }
                        _ => usize::MAX,
                    };
                    if next_order > order {
                        break;
                    }
                    insert_at += 1;
                }
                ctx.messages.insert(insert_at, tool_message.clone());
                ctx.seqs.insert(insert_at, seq);
                inserted = true;
            }
        }
        if !inserted {
            ctx.messages.push(tool_message);
            ctx.seqs.push(seq);
        }

        if !outcome.images.is_empty() {
            let text = format!(
                "Tool {} returned {} image(s).",
                invocation.name,
                outcome.images.len()
            );
            let message = create_user_message(
                &text,
                &outcome.images,
                self.options.load_image.as_ref(),
                None,
            )
            .await?;
            ctx.messages.push(message);
            ctx.seqs.push(seq);
        }
        Ok(())
    }

    async fn execute_pending_tools(
        &self,
        ctx: &mut RunContext,
        token: &CancellationToken,
    ) -> Result<bool, String> {
        let width = self.options.max_parallel_tool_calls.max(1);
        while !ctx.pending_calls.is_empty() {
            self.checkpoint(token).await?;
            if token.is_cancelled() {
                return Ok(true);
            }
            let first = ctx.pending_calls.remove(0);
            let mut batch = vec![first];
            if self.options.tools.is_concurrency_safe(&batch[0].invocation) {
                while batch.len() < width
                    && !ctx.pending_calls.is_empty()
                    && self
                        .options
                        .tools
                        .is_concurrency_safe(&ctx.pending_calls[0].invocation)
                {
                    batch.push(ctx.pending_calls.remove(0));
                }
            }
            let batch_corr = batch[0].corr.clone();
            let seqs: Arc<StdMutex<HashMap<String, u64>>> = Arc::new(StdMutex::new(HashMap::new()));
            let seqs_for_listener = Arc::clone(&seqs);
            let listener_corr = batch_corr.clone();
            let subscription = self.options.events.subscribe(move |record| {
                if let Event::ToolResult { payload } = &record.event
                    && record.corr.as_deref() == Some(listener_corr.as_str())
                {
                    lock_unpoisoned(&seqs_for_listener)
                        .insert(payload.tool_call_id.clone(), record.seq);
                }
            });

            let mut handles = Vec::with_capacity(batch.len());
            for item in &batch {
                let tools = Arc::clone(&self.options.tools);
                let invocation = item.invocation.clone();
                let corr = item.corr.clone();
                let signal = token.clone();
                handles.push(tokio::spawn(async move {
                    if signal.is_cancelled() {
                        return ToolOutcome {
                            content: "Tool call was cancelled.".to_owned(),
                            is_error: true,
                            paused: false,
                            images: Vec::new(),
                        };
                    }
                    match tools.execute(invocation, corr, signal).await {
                        Ok(outcome) => outcome,
                        Err(error) => ToolOutcome {
                            content: error,
                            is_error: true,
                            paused: false,
                            images: Vec::new(),
                        },
                    }
                }));
            }
            let mut outcomes = Vec::with_capacity(handles.len());
            for handle in handles {
                outcomes.push(handle.await.unwrap_or_else(|_| ToolOutcome {
                    content: "Tool execution failed".to_owned(),
                    is_error: true,
                    paused: false,
                    images: Vec::new(),
                }));
            }
            drop(subscription);

            let mut circuit_break = false;
            let mut any_paused = false;
            for (index, item) in batch.into_iter().enumerate() {
                let outcome = outcomes[index].clone();
                any_paused |= outcome.paused;
                let seq = lock_unpoisoned(&seqs).get(&item.invocation.id).copied();
                self.record_tool_result(ctx, &item.corr, &item.invocation, &outcome, seq)
                    .await?;
                ctx.consecutive_failures = if outcome.is_error {
                    ctx.consecutive_failures + 1
                } else {
                    0
                };
                circuit_break |= ctx.consecutive_failures >= self.options.max_consecutive_failures;
                if !outcome.is_error && item.invocation.name == "todo" {
                    ctx.open_todos = parse_open_todos(&item.invocation.arguments);
                    ctx.steps_since_todo = 0;
                    ctx.todo_reminder = None;
                }
            }
            if token.is_cancelled() || any_paused {
                return Ok(true);
            }
            if circuit_break {
                self.append_event(
                    Some(&batch_corr),
                    Event::BreakpointPaused {
                        payload: BreakpointPausedPayload {
                            reason: BreakpointReason::CircuitBreak,
                        },
                    },
                )
                .await?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn refresh_task_notices(&self, ctx: &mut RunContext, records: &[EventRecord]) {
        while ctx.notice_seq < records.len() {
            let record = &records[ctx.notice_seq];
            ctx.notice_seq += 1;
            match &record.event {
                Event::BackgroundTaskFinished { payload } => {
                    let text = format!(
                        "Background task {}: {} (exit {}).",
                        payload.task_id,
                        background_status(payload),
                        payload.exit_code
                    );
                    set_notice(&mut ctx.task_notices, &payload.task_id, text);
                }
                Event::SubagentFinished { payload } => {
                    let Some(task_id) = payload.task_id.as_ref().filter(|id| !id.is_empty()) else {
                        continue;
                    };
                    let status = payload
                        .status
                        .map(subagent_status)
                        .unwrap_or(if payload.ok { "exited" } else { "error" });
                    let preview = payload.preview.chars().take(200).collect::<String>();
                    let text = format!("Subagent {task_id}: {status}.\n{preview}");
                    set_notice(&mut ctx.task_notices, task_id, text);
                }
                Event::LlmResponse { payload } => {
                    if let Some(consumed) = &payload.consumed_task_ids {
                        ctx.task_notices
                            .retain(|(id, _)| !consumed.iter().any(|consumed| consumed == id));
                    }
                }
                _ => {}
            }
        }
    }

    async fn record_response(
        &self,
        ctx: &mut RunContext,
        response: ModelResponse,
        corr: &str,
        consumed_task_ids: Vec<String>,
    ) -> Result<(), String> {
        let tool_calls_json: Vec<JsonValue> = response
            .tool_calls
            .iter()
            .filter_map(|call| serde_json::to_value(call).ok())
            .collect();
        let stop_reason = serde_json::to_value(response.stop_reason)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "end_turn".to_owned());
        let usage = response.usage.map_or_else(
            || Usage {
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: None,
                cache_write_tokens: None,
            },
            |usage| Usage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_read_tokens: usage.cache_read_tokens,
                cache_write_tokens: usage.cache_write_tokens,
            },
        );
        let event = self
            .append_event(
                Some(corr),
                Event::LlmResponse {
                    payload: LlmResponsePayload {
                        text: response.text.clone(),
                        reasoning: response.reasoning.clone(),
                        tool_calls: tool_calls_json,
                        consumed_task_ids: (!consumed_task_ids.is_empty())
                            .then_some(consumed_task_ids),
                        usage,
                        stop_reason,
                    },
                },
            )
            .await?;
        ctx.messages.push(CanonicalMessage::Assistant {
            content: response.text,
            tool_calls: (!response.tool_calls.is_empty()).then_some(response.tool_calls),
        });
        ctx.seqs.push(event.seq);
        Ok(())
    }

    async fn record_abort(
        &self,
        streamed: Option<&Arc<StdMutex<Streamed>>>,
        last_corr: Option<&str>,
    ) {
        if let Some(streamed) = streamed {
            let (text, reasoning) = {
                let stream = lock_unpoisoned(streamed);
                (stream.text.clone(), stream.reasoning.clone())
            };
            if !text.is_empty() || !reasoning.is_empty() {
                let mut input = NewEvent::new(Event::LlmResponse {
                    payload: LlmResponsePayload {
                        text,
                        reasoning: (!reasoning.is_empty()).then_some(reasoning),
                        tool_calls: Vec::new(),
                        consumed_task_ids: None,
                        usage: Usage {
                            input_tokens: 0,
                            output_tokens: 0,
                            cache_read_tokens: None,
                            cache_write_tokens: None,
                        },
                        stop_reason: "aborted".to_owned(),
                    },
                });
                if let Some(corr) = last_corr {
                    input = input.with_corr(corr);
                }
                let _ = self.options.events.append(input).await;
            }
        }
        let reason = lock_unpoisoned(&self.control).abort_reason;
        let _ = self
            .options
            .events
            .append(NewEvent::new(Event::RunAborted {
                payload: RunAbortedPayload {
                    reason: Some(reason),
                },
            }))
            .await;
    }

    async fn checkpoint(&self, token: &CancellationToken) -> Result<(), String> {
        if token.is_cancelled() || !lock_unpoisoned(&self.control).paused {
            return Ok(());
        }
        self.append_event(
            None,
            Event::BreakpointPaused {
                payload: BreakpointPausedPayload {
                    reason: BreakpointReason::User,
                },
            },
        )
        .await?;
        if !lock_unpoisoned(&self.control).paused || token.is_cancelled() {
            return Ok(());
        }
        loop {
            let notified = self.pause_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !lock_unpoisoned(&self.control).paused || token.is_cancelled() {
                break;
            }
            tokio::select! {
                () = &mut notified => {}
                () = token.cancelled() => {}
            }
        }
        if token.is_cancelled() {
            return Ok(());
        }
        lock_unpoisoned(&self.control).paused = false;
        self.append_event(
            None,
            Event::BreakpointResumed {
                payload: BreakpointResumedPayload {
                    reason: BreakpointReason::User,
                },
            },
        )
        .await
        .map(|_| ())
    }
}

fn event_reasoning_effort(effort: crate::llm::ReasoningEffort) -> crate::events::ReasoningEffort {
    use crate::events::ReasoningEffort as Event;
    use crate::llm::ReasoningEffort as Config;
    match effort {
        Config::Off => Event::Off,
        Config::Minimal => Event::Minimal,
        Config::Low => Event::Low,
        Config::Medium => Event::Medium,
        Config::High => Event::High,
        Config::Xhigh => Event::Xhigh,
        Config::Max => Event::Max,
    }
}

fn parse_open_todos(args: &serde_json::Map<String, JsonValue>) -> Vec<OpenTodo> {
    let Some(todos) = args.get("todos").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    let mut open = Vec::new();
    for entry in todos {
        let Some(record) = entry.as_object() else {
            continue;
        };
        let Some(content) = record.get("content").and_then(JsonValue::as_str) else {
            continue;
        };
        let status = record
            .get("status")
            .and_then(JsonValue::as_str)
            .unwrap_or("pending");
        if matches!(status, "completed" | "failed" | "cancelled") {
            continue;
        }
        open.push(OpenTodo {
            content: content.to_owned(),
            status: status.to_owned(),
        });
    }
    open
}

fn set_notice(notices: &mut Vec<(String, String)>, id: &str, text: String) {
    if let Some((_, existing)) = notices
        .iter_mut()
        .find(|(existing_id, _)| existing_id == id)
    {
        *existing = text;
    } else {
        notices.push((id.to_owned(), text));
    }
}

fn api_name(api: crate::llm::ProviderApi) -> String {
    serde_json::to_value(api)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn background_status(payload: &BackgroundTaskFinishedPayload) -> &'static str {
    match payload.status {
        BackgroundTaskStatus::Exited => "exited",
        BackgroundTaskStatus::Stopped => "stopped",
        BackgroundTaskStatus::Timeout => "timeout",
    }
}

fn subagent_status(status: crate::events::SubagentStatus) -> &'static str {
    match status {
        crate::events::SubagentStatus::Exited => "exited",
        crate::events::SubagentStatus::Stopped => "stopped",
        crate::events::SubagentStatus::Error => "error",
    }
}

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}
