//! `AgentLoop` 行为测试：端口 TS `agent-loop.test.ts` 并补充暂停/断点/替换输入用例。

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use moros_core::agent_loop::{
    AgentLoop, AgentLoopInput, LoopCompactor, LoopLlm, LoopOptions, LoopToolExecutor,
    ToolExecuteFuture, ToolInvocation, ToolOutcome, replay_messages,
};
use moros_core::compaction::CompactionResult;
use moros_core::events::{
    AbortReason, BackgroundTaskFinishedPayload, BackgroundTaskStatus, BreakpointReason, Event,
    EventRecord, ImageMediaType, LlmResponsePayload, ToolResultPayload, Usage,
};
use moros_core::llm::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, CompleteOptions, ModelRequest,
    ModelResponse, ModelUsage, ProviderApi, ProviderError, ReasoningEffort, StopReason,
    UserContent,
};
use moros_core::session::{EventStore, NewEvent, SessionImageInput};
use serde_json::{Value as JsonValue, json};
use tempfile::TempDir;
use tokio::sync::{Barrier, oneshot};
use tokio_util::sync::CancellationToken;

type LlmFuture = Pin<Box<dyn Future<Output = Result<ModelResponse, ProviderError>> + Send>>;
type LlmStep = Box<dyn Fn(ModelRequest, CompleteOptions) -> LlmFuture + Send + Sync>;
type CompactFuture = Pin<Box<dyn Future<Output = Result<CompactionResult, String>> + Send>>;

struct ScriptLlm {
    calls: StdMutex<Vec<ModelRequest>>,
    steps: StdMutex<VecDeque<LlmStep>>,
}

impl ScriptLlm {
    fn new(steps: Vec<LlmStep>) -> Arc<Self> {
        Arc::new(Self {
            calls: StdMutex::new(Vec::new()),
            steps: StdMutex::new(steps.into()),
        })
    }

    fn responses(responses: Vec<ModelResponse>) -> Arc<Self> {
        Self::new(responses.into_iter().map(step_response).collect())
    }

    fn calls(&self) -> Vec<ModelRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl LoopLlm for ScriptLlm {
    fn complete<'a>(
        &'a self,
        request: &'a ModelRequest,
        options: CompleteOptions,
    ) -> Pin<Box<dyn Future<Output = Result<ModelResponse, ProviderError>> + Send + 'a>> {
        self.calls.lock().unwrap().push(request.clone());
        let step = self.steps.lock().unwrap().pop_front();
        let request = request.clone();
        Box::pin(async move {
            match step {
                Some(step) => step(request, options).await,
                None => Err(ProviderError::new("No scripted response")),
            }
        })
    }
}

fn step_response(response: ModelResponse) -> LlmStep {
    Box::new(move |_, _| {
        let response = response.clone();
        Box::pin(async move { Ok(response) })
    })
}

fn gated_step(
    started_tx: oneshot::Sender<()>,
    release_rx: oneshot::Receiver<ModelResponse>,
) -> LlmStep {
    let started = Arc::new(StdMutex::new(Some(started_tx)));
    let release = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
    Box::new(move |_, _| {
        let started = Arc::clone(&started);
        let release = Arc::clone(&release);
        Box::pin(async move {
            if let Some(tx) = started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            match release.lock().await.take() {
                Some(rx) => rx.await.map_err(|_| ProviderError::new("gate dropped")),
                None => Err(ProviderError::new("gate dropped")),
            }
        })
    })
}

fn step_error(message: &'static str) -> LlmStep {
    Box::new(move |_, _| Box::pin(async move { Err(ProviderError::new(message)) }))
}

type ToolHandler =
    Box<dyn Fn(ToolInvocation, String, CancellationToken) -> ToolExecuteFuture + Send + Sync>;

struct TestTools {
    safe: Box<dyn Fn(&ToolInvocation) -> bool + Send + Sync>,
    execute: ToolHandler,
}

impl TestTools {
    fn new<F>(execute: F) -> Self
    where
        F: Fn(ToolInvocation, String, CancellationToken) -> ToolExecuteFuture
            + Send
            + Sync
            + 'static,
    {
        Self {
            safe: Box::new(|_| false),
            execute: Box::new(execute),
        }
    }

    fn with_safe<F>(mut self, safe: F) -> Self
    where
        F: Fn(&ToolInvocation) -> bool + Send + Sync + 'static,
    {
        self.safe = Box::new(safe);
        self
    }
}

impl LoopToolExecutor for TestTools {
    fn execute(
        &self,
        invocation: ToolInvocation,
        corr: String,
        signal: CancellationToken,
    ) -> ToolExecuteFuture {
        (self.execute)(invocation, corr, signal)
    }

    fn is_concurrency_safe(&self, invocation: &ToolInvocation) -> bool {
        (self.safe)(invocation)
    }
}

fn ok_tools() -> Arc<TestTools> {
    Arc::new(TestTools::new(|_, _, _| {
        let outcome = ToolOutcome {
            content: "ok".to_owned(),
            ..ToolOutcome::default()
        };
        Box::pin(async move { Ok(outcome) }) as ToolExecuteFuture
    }))
}

fn text_tools(content: &'static str) -> Arc<TestTools> {
    Arc::new(TestTools::new(move |_, _, _| {
        Box::pin(async move {
            Ok(ToolOutcome {
                content: content.to_owned(),
                ..ToolOutcome::default()
            })
        }) as ToolExecuteFuture
    }))
}

type CompactHandler =
    Box<dyn Fn(usize, Vec<CanonicalMessage>, Vec<u64>) -> CompactFuture + Send + Sync>;

struct TestCompactor {
    calls: StdMutex<Vec<(Vec<CanonicalMessage>, Vec<u64>)>>,
    handler: CompactHandler,
}

impl TestCompactor {
    fn new<F>(handler: F) -> Arc<Self>
    where
        F: Fn(usize, Vec<CanonicalMessage>, Vec<u64>) -> CompactFuture + Send + Sync + 'static,
    {
        Arc::new(Self {
            calls: StdMutex::new(Vec::new()),
            handler: Box::new(handler),
        })
    }

    fn calls(&self) -> Vec<(Vec<CanonicalMessage>, Vec<u64>)> {
        self.calls.lock().unwrap().clone()
    }
}

impl LoopCompactor for TestCompactor {
    fn compact<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        _context_window: u64,
        _signal: Option<CancellationToken>,
        event_seqs: &'a [u64],
    ) -> Pin<Box<dyn Future<Output = Result<CompactionResult, String>> + Send + 'a>> {
        let index = {
            let mut calls = self.calls.lock().unwrap();
            calls.push((messages.to_vec(), event_seqs.to_vec()));
            calls.len() - 1
        };
        (self.handler)(index, messages.to_vec(), event_seqs.to_vec())
    }
}

fn unchanged_compaction(messages: Vec<CanonicalMessage>, seqs: Vec<u64>) -> CompactionResult {
    CompactionResult {
        messages,
        compacted: false,
        seqs: Some(seqs),
        tokens_before: None,
        tokens_after: None,
        covered: None,
        from_seq: None,
        to_seq: None,
        summary_chars: None,
        degraded: false,
    }
}

fn unchanged_compactor() -> Arc<TestCompactor> {
    TestCompactor::new(|_, messages, seqs| {
        Box::pin(async move { Ok(unchanged_compaction(messages, seqs)) })
    })
}

fn base_request() -> ModelRequest {
    ModelRequest {
        provider: "test".to_owned(),
        model: "test-model".to_owned(),
        api: ProviderApi::ChatCompletions,
        base_url: "https://test.invalid".to_owned(),
        proxy_mode: None,
        http_proxy: None,
        api_key: "test".to_owned(),
        headers: None,
        timeout_ms: None,
        stream_idle_timeout_sec: None,
        max_tokens: 100,
        reasoning_effort: Some(ReasoningEffort::Off),
        messages: Vec::new(),
        tools: None,
    }
}

fn tool_call(id: &str, name: &str, args: JsonValue) -> CanonicalToolCall {
    CanonicalToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments: args.as_object().cloned().unwrap_or_default(),
        item_id: None,
    }
}

fn response(text: &str, calls: Vec<CanonicalToolCall>, stop: StopReason) -> ModelResponse {
    ModelResponse {
        text: text.to_owned(),
        reasoning: None,
        tool_calls: calls,
        usage: Some(ModelUsage {
            input_tokens: 1,
            output_tokens: 1,
            cache_read_tokens: None,
            cache_write_tokens: None,
        }),
        stop_reason: stop,
    }
}

fn done(text: &str) -> ModelResponse {
    response(text, Vec::new(), StopReason::EndTurn)
}

fn tool_step(id: &str) -> ModelResponse {
    response(
        "",
        vec![tool_call(id, "read", json!({ "path": "a.txt" }))],
        StopReason::ToolUse,
    )
}

fn todo_call() -> ModelResponse {
    response(
        "",
        vec![tool_call(
            "todo-1",
            "todo",
            json!({
                "todos": [
                    { "content": "设计接口", "status": "in_progress" },
                    { "content": "运行测试", "status": "pending" }
                ]
            }),
        )],
        StopReason::ToolUse,
    )
}

async fn make_events() -> (TempDir, EventStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = EventStore::new(dir.path().join("stream.jsonl"));
    (dir, store)
}

fn new_loop(
    llm: Arc<ScriptLlm>,
    tools: Arc<TestTools>,
    events: &EventStore,
    max_turns: usize,
) -> AgentLoop {
    AgentLoop::new(LoopOptions::new(
        llm,
        base_request(),
        tools,
        events.clone(),
        10_000,
        max_turns,
    ))
}

fn user_texts(request: &ModelRequest) -> Vec<&str> {
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            CanonicalMessage::User {
                content: UserContent::Text(text),
            } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn system_texts(request: &ModelRequest) -> String {
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            CanonicalMessage::System { content } => Some(content.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

fn tool_messages(request: &ModelRequest) -> Vec<(String, String, Option<bool>)> {
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            CanonicalMessage::Tool {
                tool_call_id,
                content,
                is_error,
            } => Some((tool_call_id.clone(), content.clone(), *is_error)),
            _ => None,
        })
        .collect()
}

fn roles(request: &ModelRequest) -> Vec<&'static str> {
    request
        .messages
        .iter()
        .map(|message| match message {
            CanonicalMessage::System { .. } => "system",
            CanonicalMessage::User { .. } => "user",
            CanonicalMessage::Assistant { .. } => "assistant",
            CanonicalMessage::Tool { .. } => "tool",
        })
        .collect()
}

#[tokio::test]
async fn background_notices_fail_does_not_consume_and_new_notice_waits_for_next_run() {
    let (_dir, events) = make_events().await;
    let first = "cf478a86-afd2-4bb4-8d7e-f5709d3050e8";
    let second = "b802a957-215c-4a62-ba7a-d6e610a31367";
    let finish = |task_id: &str| {
        NewEvent::new(Event::BackgroundTaskFinished {
            payload: BackgroundTaskFinishedPayload {
                task_id: task_id.to_owned(),
                status: BackgroundTaskStatus::Exited,
                exit_code: 3,
            },
        })
    };
    events.append(finish(first)).await.unwrap();

    let events_for_step = events.clone();
    let second_step: LlmStep = Box::new(move |_, _| {
        let events = events_for_step.clone();
        let event = finish(second);
        Box::pin(async move {
            events.append(event).await.unwrap();
            Ok(done("ok"))
        })
    });
    let model = ScriptLlm::new(vec![
        step_error("offline"),
        second_step,
        step_response(done("ok")),
        step_response(done("ok")),
    ]);

    for offset in 0..4 {
        let result = new_loop(model.clone(), ok_tools(), &events, 3)
            .run("check", &[], None)
            .await
            .unwrap();
        if offset == 0 {
            assert_eq!(result.error.as_deref(), Some("offline"));
        }
    }

    let calls = model.calls();
    let prompts: Vec<String> = calls.iter().map(system_texts).collect();
    assert!(prompts[0].contains(first));
    assert_eq!(prompts[1], prompts[0]);
    assert!(!prompts[1].contains(second));
    assert!(prompts[2].contains(second));
    assert!(!prompts[2].contains(first));
    assert_eq!(prompts[3], "");

    let records = events.read(Default::default()).await.unwrap();
    let user_inputs = records
        .iter()
        .filter(|record| matches!(record.event, Event::UserInput { .. }))
        .count();
    assert_eq!(user_inputs, 4);
    let consumed: Vec<Option<Vec<String>>> = records
        .iter()
        .filter_map(|record| match &record.event {
            Event::LlmResponse { payload } => Some(payload.consumed_task_ids.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        consumed,
        vec![
            Some(vec![first.to_owned()]),
            Some(vec![second.to_owned()]),
            None,
        ]
    );
}

#[tokio::test]
async fn read_only_tools_run_in_parallel_and_results_follow_model_order() {
    let (_dir, events) = make_events().await;
    let barrier = Arc::new(Barrier::new(3));
    let events_for_tool = events.clone();
    let tools = Arc::new(
        TestTools::new(move |invocation, corr, _signal| {
            let events = events_for_tool.clone();
            let barrier = Arc::clone(&barrier);
            let id = invocation.id.clone();
            let name = invocation.name.clone();
            Box::pin(async move {
                barrier.wait().await;
                events
                    .append(
                        NewEvent::new(Event::ToolResult {
                            payload: ToolResultPayload {
                                tool: name.clone(),
                                result: name.clone(),
                                is_error: name == "read",
                                tool_call_id: id,
                                elapsed_ms: Some(1),
                                spill_path: None,
                                truncated: None,
                                images: None,
                            },
                        })
                        .with_corr(corr),
                    )
                    .await
                    .unwrap();
                Ok(ToolOutcome {
                    content: name.clone(),
                    is_error: name == "read",
                    ..ToolOutcome::default()
                })
            }) as ToolExecuteFuture
        })
        .with_safe(|invocation| matches!(invocation.name.as_str(), "read" | "glob" | "grep")),
    );
    let model = ScriptLlm::responses(vec![
        response(
            "",
            vec![
                tool_call("call-0", "read", json!({})),
                tool_call("call-1", "glob", json!({})),
                tool_call("call-2", "grep", json!({})),
            ],
            StopReason::ToolUse,
        ),
        done("done"),
    ]);
    let compactor = unchanged_compactor();
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        tools.clone(),
        events.clone(),
        10_000,
        3,
    );
    options.max_consecutive_failures = 2;
    options.compactor = Some(Arc::clone(&compactor) as Arc<dyn LoopCompactor>);
    let agent = AgentLoop::new(options);
    let result = agent.run("start", &[], None).await.unwrap();

    let calls = model.calls();
    assert_eq!(calls.len(), 2);
    let sent_tools = tool_messages(&calls[1]);
    assert_eq!(
        sent_tools
            .iter()
            .map(|(_, content, _)| content.as_str())
            .collect::<Vec<_>>(),
        vec!["read", "glob", "grep"]
    );
    assert_eq!(sent_tools[0].2, Some(true));
    let records = events.read(Default::default()).await.unwrap();
    let replayed = replay_messages(&records, None).await.unwrap();
    assert_eq!(replayed.messages, result.messages);
    assert_eq!(replayed.consecutive_failures, 0);
    assert_eq!(calls[0].messages.len(), 1);
    let compactor_calls = compactor.calls();
    assert_eq!(compactor_calls[1].1[2..5], replayed.seqs[2..5]);
}

#[tokio::test]
async fn recovered_partial_parallel_response_settles_tools_in_model_order() {
    let (_dir, events) = make_events().await;
    events
        .append(NewEvent::new(Event::UserInput {
            payload: moros_core::events::UserInputPayload {
                text: "original".to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        }))
        .await
        .unwrap();
    events
        .append(
            NewEvent::new(Event::LlmResponse {
                payload: LlmResponsePayload {
                    text: String::new(),
                    reasoning: None,
                    tool_calls: vec![
                        serde_json::to_value(tool_call("call-0", "read", json!({}))).unwrap(),
                        serde_json::to_value(tool_call("call-1", "grep", json!({}))).unwrap(),
                    ],
                    consumed_task_ids: None,
                    usage: Usage::default(),
                    stop_reason: "tool_use".to_owned(),
                },
            })
            .with_corr("recovered-run"),
        )
        .await
        .unwrap();
    events
        .append(
            NewEvent::new(Event::ToolResult {
                payload: ToolResultPayload {
                    tool: "grep".to_owned(),
                    result: "second result".to_owned(),
                    is_error: false,
                    tool_call_id: "call-1".to_owned(),
                    elapsed_ms: Some(1),
                    spill_path: None,
                    truncated: None,
                    images: None,
                },
            })
            .with_corr("recovered-run"),
        )
        .await
        .unwrap();
    let model = ScriptLlm::responses(vec![done("done")]);
    let agent = new_loop(
        model.clone(),
        text_tools("unexpected execution"),
        &events,
        3,
    );
    let result = agent.run("resume", &[], None).await.unwrap();

    let calls = model.calls();
    assert_eq!(
        roles(&calls[0]),
        vec!["user", "assistant", "tool", "tool", "user"]
    );
    let sent_tools = tool_messages(&calls[0]);
    assert_eq!(
        sent_tools[0],
        (
            "call-0".to_owned(),
            "Tool call was cancelled before execution.".to_owned(),
            Some(true)
        )
    );
    assert_eq!(sent_tools[1].1, "second result");
    let records = events.read(Default::default()).await.unwrap();
    let replayed = replay_messages(&records, None).await.unwrap();
    assert_eq!(replayed.messages, result.messages);
}

#[tokio::test]
async fn mixed_tool_batches_parallelize_safe_calls_with_exclusive_barriers() {
    for exclusive in [
        "write",
        "edit",
        "bash",
        "mcp__demo__read",
        "todo",
        "ask_user",
        "unknown",
    ] {
        let (_dir, events) = make_events().await;
        let trace = Arc::new(StdMutex::new(Vec::<String>::new()));
        let barrier = Arc::new(Barrier::new(2));
        let trace_for_tool = Arc::clone(&trace);
        let barrier_for_tool = Arc::clone(&barrier);
        let tools = Arc::new(
            TestTools::new(move |invocation, _corr, _signal| {
                let trace = Arc::clone(&trace_for_tool);
                let barrier = Arc::clone(&barrier_for_tool);
                let name = invocation.name.clone();
                Box::pin(async move {
                    trace.lock().unwrap().push(name.clone());
                    if matches!(name.as_str(), "read" | "glob" | "grep") {
                        barrier.wait().await;
                    } else {
                        tokio::task::yield_now().await;
                    }
                    trace.lock().unwrap().push("done".to_owned());
                    Ok(ToolOutcome {
                        content: name,
                        ..ToolOutcome::default()
                    })
                }) as ToolExecuteFuture
            })
            .with_safe(|invocation| matches!(invocation.name.as_str(), "read" | "glob" | "grep")),
        );
        let names = ["read", "glob", exclusive, "read", "grep"];
        let model = ScriptLlm::responses(vec![
            response(
                "",
                names
                    .iter()
                    .enumerate()
                    .map(|(index, name)| tool_call(&format!("call-{index}"), name, json!({})))
                    .collect(),
                StopReason::ToolUse,
            ),
            done("done"),
        ]);
        let agent = new_loop(model, tools, &events, 3);
        agent.run("start", &[], None).await.unwrap();
        let trace = trace.lock().unwrap().clone();
        let mut first: Vec<&str> = trace[0..4].iter().map(String::as_str).collect();
        first.sort_unstable();
        assert_eq!(first, vec!["done", "done", "glob", "read"]);
        assert_eq!(trace[4], exclusive);
        assert_eq!(trace[5], "done");
        let mut last: Vec<&str> = trace[6..10].iter().map(String::as_str).collect();
        last.sort_unstable();
        assert_eq!(last, vec!["done", "done", "grep", "read"]);
    }
}

#[tokio::test]
async fn parallel_errors_keep_other_results_and_trigger_circuit_break_once() {
    let (_dir, events) = make_events().await;
    let tools = Arc::new(
        TestTools::new(|invocation, _corr, _signal| {
            let name = invocation.name.clone();
            Box::pin(async move {
                if name != "glob" {
                    Err(name)
                } else {
                    Ok(ToolOutcome {
                        content: "ok".to_owned(),
                        ..ToolOutcome::default()
                    })
                }
            }) as ToolExecuteFuture
        })
        .with_safe(|invocation| matches!(invocation.name.as_str(), "read" | "glob" | "grep")),
    );
    let model = ScriptLlm::responses(vec![
        response(
            "",
            vec![
                tool_call("call-0", "read", json!({})),
                tool_call("call-1", "grep", json!({})),
                tool_call("call-2", "glob", json!({})),
            ],
            StopReason::ToolUse,
        ),
        done("done"),
    ]);
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        tools,
        events.clone(),
        10_000,
        3,
    );
    options.max_consecutive_failures = 2;
    let agent = AgentLoop::new(options);
    let result = agent.run("start", &[], None).await.unwrap();
    assert!(result.paused);
    assert_eq!(model.calls().len(), 1);
    let contents: Vec<&str> = result.messages[2..]
        .iter()
        .filter_map(|message| match message {
            CanonicalMessage::Tool { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(contents, vec!["read", "grep", "ok"]);
    let records = events.read(Default::default()).await.unwrap();
    let breakpoints: Vec<_> = records
        .iter()
        .filter_map(|record| match &record.event {
            Event::BreakpointPaused { payload } => Some(payload.reason),
            _ => None,
        })
        .collect();
    assert_eq!(breakpoints, vec![BreakpointReason::CircuitBreak]);
    let replayed = replay_messages(&records, None).await.unwrap();
    assert!(replayed.pending_calls.is_empty());
}

#[tokio::test]
async fn abort_notifies_parallel_tools_settles_remaining_and_writes_aborted_once() {
    let (_dir, events) = make_events().await;
    let started = Arc::new(StdMutex::new(Vec::<String>::new()));
    let stopped = Arc::new(StdMutex::new(Vec::<String>::new()));
    let barrier = Arc::new(Barrier::new(4));
    let loop_slot: Arc<StdMutex<Option<Weak<AgentLoop>>>> = Arc::new(StdMutex::new(None));
    let started_for_tool = Arc::clone(&started);
    let stopped_for_tool = Arc::clone(&stopped);
    let barrier_for_tool = Arc::clone(&barrier);
    let slot_for_tool = Arc::clone(&loop_slot);
    let tools = Arc::new(
        TestTools::new(move |invocation, _corr, signal| {
            let id = invocation.id.clone();
            let started = Arc::clone(&started_for_tool);
            let stopped = Arc::clone(&stopped_for_tool);
            let barrier = Arc::clone(&barrier_for_tool);
            let slot = Arc::clone(&slot_for_tool);
            Box::pin(async move {
                started.lock().unwrap().push(id.clone());
                barrier.wait().await;
                if id == "call-0"
                    && let Some(agent) = slot.lock().unwrap().as_ref().and_then(Weak::upgrade)
                {
                    agent.abort(Some(AbortReason::User));
                }
                barrier.wait().await;
                if signal.is_cancelled() {
                    stopped.lock().unwrap().push(id);
                }
                Err("aborted".to_owned())
            }) as ToolExecuteFuture
        })
        .with_safe(|_| true),
    );
    let calls = (0..8)
        .map(|index| tool_call(&format!("call-{index}"), "read", json!({})))
        .collect();
    let model = ScriptLlm::responses(vec![response("", calls, StopReason::ToolUse), done("done")]);
    let agent = Arc::new(new_loop(model.clone(), tools, &events, 3));
    *loop_slot.lock().unwrap() = Some(Arc::downgrade(&agent));
    let result = agent.run("start", &[], None).await.unwrap();

    let started = started.lock().unwrap().clone();
    let stopped = stopped.lock().unwrap().clone();
    assert!(started.len() > 1 && started.len() < 8);
    let mut stopped_sorted = stopped.clone();
    stopped_sorted.sort();
    let mut started_sorted = started.clone();
    started_sorted.sort();
    assert_eq!(stopped_sorted, started_sorted);
    assert_eq!(model.calls().len(), 1);
    assert!(result.paused);
    let records = events.read(Default::default()).await.unwrap();
    let mut ids: Vec<String> = records
        .iter()
        .filter_map(|record| match &record.event {
            Event::ToolResult { payload } => Some(payload.tool_call_id.clone()),
            _ => None,
        })
        .collect();
    ids.sort();
    let mut expected: Vec<String> = (0..8).map(|index| format!("call-{index}")).collect();
    expected.sort();
    assert_eq!(ids, expected);
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(record.event, Event::BreakpointPaused { .. }))
            .count(),
        0
    );
    assert!(matches!(
        records.last().map(|record| &record.event),
        Some(Event::RunAborted { payload })
            if payload.reason == Some(AbortReason::User)
    ));
}

#[tokio::test]
async fn model_failure_returns_error_instead_of_normal_completion() {
    let (_dir, events) = make_events().await;
    let model = ScriptLlm::new(vec![step_error("provider exploded")]);
    let agent = new_loop(model, ok_tools(), &events, 0);
    let result = agent.run("hello", &[], None).await.unwrap();
    assert_eq!(result.error.as_deref(), Some("provider exploded"));
    assert_eq!(
        result.error_info.as_ref().map(|info| info.message.as_str()),
        Some("provider exploded")
    );
    assert!(!result.paused);
    assert_eq!(result.turns, 0);
    let records = events.read(Default::default()).await.unwrap();
    assert!(records.iter().any(|record| matches!(
        &record.event,
        Event::Error { payload } if payload.kind == "llm"
    )));
}

async fn abort_during_model_request(
    reason: Option<AbortReason>,
    partial_text: Option<&'static str>,
) -> Vec<EventRecord> {
    let (_dir, events) = make_events().await;
    let (started_tx, started_rx) = oneshot::channel::<()>();
    let started_tx = Arc::new(StdMutex::new(Some(started_tx)));
    let step: LlmStep = Box::new(move |_request, options| {
        if let Some(callback) = &options.on_text
            && let Some(text) = partial_text
        {
            callback(text);
        }
        if let Some(tx) = started_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let signal = options.signal.expect("signal");
        Box::pin(async move {
            signal.cancelled().await;
            Err(ProviderError::new("aborted"))
        })
    });
    let model = ScriptLlm::new(vec![step]);
    let agent = Arc::new(new_loop(model, ok_tools(), &events, 0));
    let agent_for_run = Arc::clone(&agent);
    let running = tokio::spawn(async move { agent_for_run.run("hello", &[], None).await });
    started_rx.await.unwrap();
    agent.abort(reason);
    let result = running.await.unwrap().unwrap();
    assert!(!result.paused);
    events.read(Default::default()).await.unwrap()
}

#[tokio::test]
async fn user_abort_writes_run_aborted_reason() {
    let records = abort_during_model_request(Some(AbortReason::User), None).await;
    assert!(matches!(
        records.last().map(|record| &record.event),
        Some(Event::RunAborted { payload })
            if payload.reason == Some(AbortReason::User)
    ));
    assert!(
        !records
            .iter()
            .any(|record| matches!(record.event, Event::Error { .. }))
    );
}

#[tokio::test]
async fn session_and_missing_abort_reasons_map_to_session_and_external() {
    let session_records = abort_during_model_request(Some(AbortReason::Session), None).await;
    assert!(matches!(
        session_records.last().map(|record| &record.event),
        Some(Event::RunAborted { payload })
            if payload.reason == Some(AbortReason::Session)
    ));
    let external_records = abort_during_model_request(None, None).await;
    assert!(matches!(
        external_records.last().map(|record| &record.event),
        Some(Event::RunAborted { payload })
            if payload.reason == Some(AbortReason::External)
    ));
}

#[tokio::test]
async fn abort_persists_partial_streamed_response_with_aborted_stop_reason() {
    let records = abort_during_model_request(Some(AbortReason::User), Some("已经生成的部分")).await;
    let partial = records
        .iter()
        .find_map(|record| match &record.event {
            Event::LlmResponse { payload } => Some(payload),
            _ => None,
        })
        .expect("partial response");
    assert_eq!(partial.text, "已经生成的部分");
    assert_eq!(partial.stop_reason, "aborted");
    assert_eq!(
        records.last().map(|record| &record.event),
        Some(&Event::RunAborted {
            payload: moros_core::events::RunAbortedPayload {
                reason: Some(AbortReason::User),
            },
        })
    );
}

#[tokio::test]
async fn turn_limit_settles_pending_calls_and_next_run_is_not_blocked_by_history() {
    let (_dir, events) = make_events().await;
    let calls = vec![
        tool_call("call-a", "read", json!({ "path": "a" })),
        tool_call("call-b", "read", json!({ "path": "b" })),
    ];
    let first_model = ScriptLlm::responses(vec![response("", calls, StopReason::ToolUse)]);
    let executed = Arc::new(AtomicUsize::new(0));
    let executed_for_tool = Arc::clone(&executed);
    let tools = Arc::new(TestTools::new(move |_, _, _| {
        executed_for_tool.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            Ok(ToolOutcome {
                content: "ok".to_owned(),
                ..ToolOutcome::default()
            })
        }) as ToolExecuteFuture
    }));
    let first = new_loop(first_model, tools.clone(), &events, 1);
    let first_result = first.run("hello", &[], None).await.unwrap();
    assert!(first_result.paused);
    assert_eq!(executed.load(Ordering::SeqCst), 0);
    let records = events.read(Default::default()).await.unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(record.event, Event::ToolResult { .. }))
            .count(),
        2
    );

    let second_model = ScriptLlm::responses(vec![done("done")]);
    let second = new_loop(second_model.clone(), tools, &events, 1);
    let second_result = second.run("again", &[], None).await.unwrap();
    assert!(!second_result.paused);
    let calls = second_model.calls();
    assert_eq!(calls.len(), 1);
    let sent_tools = tool_messages(&calls[0]);
    assert_eq!(
        sent_tools
            .iter()
            .map(|(id, _, _)| id.as_str())
            .collect::<Vec<_>>(),
        vec!["call-a", "call-b"]
    );
}

#[tokio::test]
async fn queued_input_during_request_goes_to_next_request_and_rejects_concurrent_run() {
    let (_dir, events) = make_events().await;
    let (started_tx, started_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<ModelResponse>();
    let first_step = gated_step(started_tx, release_rx);
    let model = ScriptLlm::new(vec![first_step, step_response(done("done"))]);
    let committed = Arc::new(AtomicUsize::new(0));
    let consumed = Arc::new(StdMutex::new(Vec::<String>::new()));
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        ok_tools(),
        events.clone(),
        10_000,
        3,
    );
    let committed_for_cb = Arc::clone(&committed);
    options.on_input_committed = Some(Arc::new(move || {
        committed_for_cb.fetch_add(1, Ordering::SeqCst);
    }));
    let consumed_for_cb = Arc::clone(&consumed);
    options.on_input_consumed = Some(Arc::new(move |id| {
        consumed_for_cb.lock().unwrap().push(id.to_owned());
    }));
    let agent = Arc::new(AgentLoop::new(options));
    let agent_for_run = Arc::clone(&agent);
    let running = tokio::spawn(async move { agent_for_run.run("original", &[], None).await });
    started_rx.await.unwrap();
    assert_eq!(committed.load(Ordering::SeqCst), 1);
    assert!(agent.enqueue_input(AgentLoopInput {
        id: "queued-1".to_owned(),
        text: "during run".to_owned(),
        images: Vec::new(),
    }));
    let calls = model.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(user_texts(&calls[0]), vec!["original"]);
    let concurrent = agent.run("second", &[], None).await.unwrap_err();
    assert_eq!(concurrent, "Agent loop is already running");
    release_tx.send(done("first response")).unwrap();
    running.await.unwrap().unwrap();

    let calls = model.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(user_texts(&calls[1]), vec!["original", "during run"]);
    assert_eq!(*consumed.lock().unwrap(), vec!["queued-1".to_owned()]);
    let records = events.read(Default::default()).await.unwrap();
    let inputs: Vec<String> = records
        .iter()
        .filter_map(|record| match &record.event {
            Event::UserInput { payload } => Some(payload.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(inputs, vec!["original", "during run"]);
}

#[tokio::test]
async fn input_during_compaction_reaches_upcoming_request() {
    let (_dir, events) = make_events().await;
    let (started_tx, started_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<ModelResponse>();
    let first_step = gated_step(started_tx, release_rx);
    let model = ScriptLlm::new(vec![first_step, step_response(done("done"))]);
    let (compact_started_tx, compact_started_rx) = oneshot::channel::<()>();
    let compact_started_tx = Arc::new(StdMutex::new(Some(compact_started_tx)));
    let (compact_release_tx, compact_release_rx) = oneshot::channel::<()>();
    let compact_release_rx = Arc::new(tokio::sync::Mutex::new(Some(compact_release_rx)));
    let compactor = TestCompactor::new(move |index, messages, seqs| {
        let started = Arc::clone(&compact_started_tx);
        let release = Arc::clone(&compact_release_rx);
        Box::pin(async move {
            if index == 1 {
                if let Some(tx) = started.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = release.lock().await.take() {
                    let _ = rx.await;
                }
            }
            Ok(unchanged_compaction(messages, seqs))
        })
    });
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        ok_tools(),
        events.clone(),
        10_000,
        4,
    );
    options.compactor = Some(compactor as Arc<dyn LoopCompactor>);
    let agent = Arc::new(AgentLoop::new(options));
    let agent_for_run = Arc::clone(&agent);
    let running = tokio::spawn(async move { agent_for_run.run("original", &[], None).await });
    started_rx.await.unwrap();
    assert!(agent.enqueue_input(AgentLoopInput {
        id: "queued-before-compact".to_owned(),
        text: "before compact".to_owned(),
        images: Vec::new(),
    }));
    release_tx.send(done("first response")).unwrap();
    compact_started_rx.await.unwrap();
    assert!(agent.enqueue_input(AgentLoopInput {
        id: "queued-during-compact".to_owned(),
        text: "during compact".to_owned(),
        images: Vec::new(),
    }));
    compact_release_tx.send(()).unwrap();
    running.await.unwrap().unwrap();

    let calls = model.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        user_texts(&calls[1]),
        vec!["original", "before compact", "during compact"]
    );
}

#[tokio::test]
async fn queued_input_waits_until_current_tool_batch_finishes() {
    let (_dir, events) = make_events().await;
    let model = ScriptLlm::responses(vec![
        response(
            "",
            vec![tool_call("call-1", "read", json!({ "path": "a" }))],
            StopReason::ToolUse,
        ),
        done("done"),
    ]);
    let (tool_started_tx, tool_started_rx) = oneshot::channel::<()>();
    let tool_started_tx = Arc::new(StdMutex::new(Some(tool_started_tx)));
    let (tool_release_tx, tool_release_rx) = oneshot::channel::<()>();
    let tool_release_rx = Arc::new(tokio::sync::Mutex::new(Some(tool_release_rx)));
    let tools = Arc::new(TestTools::new(move |_, _, _| {
        let started = Arc::clone(&tool_started_tx);
        let release = Arc::clone(&tool_release_rx);
        Box::pin(async move {
            if let Some(tx) = started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = release.lock().await.take() {
                let _ = rx.await;
            }
            Ok(ToolOutcome {
                content: "tool result".to_owned(),
                ..ToolOutcome::default()
            })
        }) as ToolExecuteFuture
    }));
    let agent = Arc::new(new_loop(model.clone(), tools, &events, 3));
    let agent_for_run = Arc::clone(&agent);
    let running = tokio::spawn(async move { agent_for_run.run("original", &[], None).await });
    tool_started_rx.await.unwrap();
    assert!(agent.enqueue_input(AgentLoopInput {
        id: "queued-2".to_owned(),
        text: "after tools".to_owned(),
        images: Vec::new(),
    }));
    assert_eq!(model.calls().len(), 1);
    tool_release_tx.send(()).unwrap();
    running.await.unwrap().unwrap();

    let calls = model.calls();
    assert_eq!(roles(&calls[1]), vec!["user", "assistant", "tool", "user"]);
    assert_eq!(user_texts(&calls[1]), vec!["original", "after tools"]);
}

#[tokio::test]
async fn queued_images_are_stored_loaded_and_attached_to_next_request() {
    let (_dir, events) = make_events().await;
    let (started_tx, started_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<ModelResponse>();
    let first_step = gated_step(started_tx, release_rx);
    let model = ScriptLlm::new(vec![first_step, step_response(done("done"))]);
    let stored = Arc::new(StdMutex::new(Vec::<String>::new()));
    let stored_for_cb = Arc::clone(&stored);
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        ok_tools(),
        events.clone(),
        10_000,
        3,
    );
    options.store_images = Some(Arc::new(move |images| {
        let stored = Arc::clone(&stored_for_cb);
        Box::pin(async move {
            stored
                .lock()
                .unwrap()
                .extend(images.into_iter().map(|image| image.data));
            Ok(vec![moros_core::events::UserInputImage {
                attachment_id: "queued-image".to_owned(),
                media_type: ImageMediaType::Gif,
                width: 1,
                height: 1,
                bytes: 3,
                source_url: None,
            }])
        })
    }));
    options.load_image = Some(Arc::new(|_image| Box::pin(async { Ok("AQID".to_owned()) })));
    let agent = Arc::new(AgentLoop::new(options));
    let agent_for_run = Arc::clone(&agent);
    let running = tokio::spawn(async move { agent_for_run.run("original", &[], None).await });
    started_rx.await.unwrap();
    assert!(agent.enqueue_input(AgentLoopInput {
        id: "queued-image-message".to_owned(),
        text: "look at this".to_owned(),
        images: vec![SessionImageInput {
            media_type: ImageMediaType::Gif,
            data: "AQID".to_owned(),
            width: 1,
            height: 1,
            source_url: None,
        }],
    }));
    release_tx.send(done("first response")).unwrap();
    running.await.unwrap().unwrap();

    assert_eq!(*stored.lock().unwrap(), vec!["AQID".to_owned()]);
    let calls = model.calls();
    let last = calls[1].messages.last().unwrap();
    let CanonicalMessage::User {
        content: UserContent::Parts(parts),
    } = last
    else {
        panic!("expected multimodal user message");
    };
    assert_eq!(
        parts,
        &vec![
            CanonicalPart::Text {
                text: "look at this".to_owned()
            },
            CanonicalPart::Image {
                media_type: ImageMediaType::Gif,
                data: "AQID".to_owned()
            }
        ]
    );
    let records = events.read(Default::default()).await.unwrap();
    let last_input = records
        .iter()
        .rev()
        .find_map(|record| match &record.event {
            Event::UserInput { payload } => Some(payload),
            _ => None,
        })
        .unwrap();
    assert_eq!(last_input.text, "look at this");
    assert_eq!(
        last_input.images.as_ref().unwrap()[0].attachment_id,
        "queued-image"
    );
}

#[tokio::test]
async fn enqueue_is_rejected_when_current_request_uses_last_turn() {
    let (_dir, events) = make_events().await;
    let (started_tx, started_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<ModelResponse>();
    let first_step = gated_step(started_tx, release_rx);
    let model = ScriptLlm::new(vec![first_step]);
    let agent = Arc::new(new_loop(model, ok_tools(), &events, 1));
    let agent_for_run = Arc::clone(&agent);
    let running = tokio::spawn(async move { agent_for_run.run("original", &[], None).await });
    started_rx.await.unwrap();
    assert!(!agent.enqueue_input(AgentLoopInput {
        id: "queued-3".to_owned(),
        text: "next run".to_owned(),
        images: Vec::new(),
    }));
    release_tx.send(done("done")).unwrap();
    running.await.unwrap().unwrap();
}

#[tokio::test]
async fn compaction_result_is_written_back_and_not_repeated_in_same_turn() {
    let (_dir, events) = make_events().await;
    events
        .append(NewEvent::new(Event::UserInput {
            payload: moros_core::events::UserInputPayload {
                text: "earlier question".to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        }))
        .await
        .unwrap();
    events
        .append(NewEvent::new(Event::LlmResponse {
            payload: LlmResponsePayload {
                text: "earlier answer".to_owned(),
                reasoning: None,
                tool_calls: Vec::new(),
                consumed_task_ids: None,
                usage: Usage::default(),
                stop_reason: "end_turn".to_owned(),
            },
        }))
        .await
        .unwrap();
    let compacted_count = Arc::new(AtomicUsize::new(0));
    let compacted_for_handler = Arc::clone(&compacted_count);
    let compactor = TestCompactor::new(move |_index, messages, seqs| {
        let compacted_count = Arc::clone(&compacted_for_handler);
        Box::pin(async move {
            let first_is_user = matches!(messages.first(), Some(CanonicalMessage::User { .. }));
            if !first_is_user {
                return Ok(unchanged_compaction(messages, seqs));
            }
            compacted_count.fetch_add(1, Ordering::SeqCst);
            Ok(CompactionResult {
                messages: vec![CanonicalMessage::System {
                    content: "summary".to_owned(),
                }],
                compacted: true,
                seqs: Some(vec![seqs.last().copied().unwrap_or(0)]),
                tokens_before: None,
                tokens_after: None,
                covered: None,
                from_seq: None,
                to_seq: None,
                summary_chars: None,
                degraded: false,
            })
        })
    });
    let model = ScriptLlm::responses(vec![
        response(
            "",
            vec![tool_call("call-1", "read", json!({}))],
            StopReason::ToolUse,
        ),
        done("done"),
    ]);
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        ok_tools(),
        events.clone(),
        10_000,
        0,
    );
    options.compactor = Some(compactor as Arc<dyn LoopCompactor>);
    let agent = AgentLoop::new(options);
    let result = agent.run("", &[], None).await.unwrap();

    assert!(!result.paused);
    assert_eq!(compacted_count.load(Ordering::SeqCst), 1);
    let calls = model.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].messages.len(), 3);
    assert_eq!(
        calls[1].messages[0],
        CanonicalMessage::System {
            content: "summary".to_owned()
        }
    );
}

#[tokio::test]
async fn todo_reminder_injects_once_via_system_channel_and_not_events() {
    let (_dir, events) = make_events().await;
    let model = ScriptLlm::responses(vec![
        todo_call(),
        tool_step("read-1"),
        tool_step("read-2"),
        done("c"),
    ]);
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        text_tools("Task list updated (2 tasks)."),
        events.clone(),
        10_000,
        0,
    );
    options.todo_reminder = Some(moros_core::agent_loop::TodoReminderOptions {
        interval_steps: 2,
        max_chars: None,
    });
    let agent = AgentLoop::new(options);
    agent.run("start", &[], None).await.unwrap();

    let calls = model.calls();
    let reminders: Vec<_> = calls
        .iter()
        .filter(|call| system_texts(call).contains("<system-reminder>"))
        .collect();
    assert_eq!(reminders.len(), 1);
    let reminder = system_texts(reminders[0]);
    assert!(reminder.contains("设计接口"));
    let records = events.read(Default::default()).await.unwrap();
    assert!(!records.iter().any(|record| matches!(
        &record.event,
        Event::UserInput { payload } if payload.text.contains("<system-reminder>")
    )));
}

#[tokio::test]
async fn todo_reminder_keeps_compactor_message_and_seq_lengths_aligned() {
    let (_dir, events) = make_events().await;
    let diffs = Arc::new(StdMutex::new(Vec::<isize>::new()));
    let diffs_for_compactor = Arc::clone(&diffs);
    let compactor = TestCompactor::new(move |_index, messages, seqs| {
        diffs_for_compactor
            .lock()
            .unwrap()
            .push(messages.len() as isize - seqs.len() as isize);
        Box::pin(async move { Ok(unchanged_compaction(messages, seqs)) })
    });
    let model = ScriptLlm::responses(vec![
        todo_call(),
        tool_step("read-1"),
        tool_step("read-2"),
        done("c"),
    ]);
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        text_tools("Task list updated (2 tasks)."),
        events.clone(),
        10_000,
        0,
    );
    options.compactor = Some(compactor as Arc<dyn LoopCompactor>);
    options.todo_reminder = Some(moros_core::agent_loop::TodoReminderOptions {
        interval_steps: 1,
        max_chars: None,
    });
    AgentLoop::new(options)
        .run("start", &[], None)
        .await
        .unwrap();
    let diffs = diffs.lock().unwrap().clone();
    assert!(diffs.len() >= 3);
    assert!(diffs.iter().all(|diff| *diff == 0));
}

#[tokio::test]
async fn todo_reminder_is_not_injected_without_configuration() {
    let (_dir, events) = make_events().await;
    let model = ScriptLlm::responses(vec![
        todo_call(),
        tool_step("read-1"),
        tool_step("read-2"),
        done("b"),
    ]);
    let agent = new_loop(model.clone(), text_tools("ok"), &events, 0);
    agent.run("start", &[], None).await.unwrap();
    assert!(
        model
            .calls()
            .iter()
            .all(|call| !system_texts(call).contains("<system-reminder>"))
    );
}

#[tokio::test]
async fn pause_waits_at_checkpoint_and_resume_continues_with_breakpoint_events() {
    let (_dir, events) = make_events().await;
    let model = ScriptLlm::responses(vec![done("ok")]);
    let agent = Arc::new(new_loop(model.clone(), ok_tools(), &events, 0));
    assert!(agent.pause());
    let agent_for_run = Arc::clone(&agent);
    let running = tokio::spawn(async move { agent_for_run.run("hello", &[], None).await });
    for _ in 0..200 {
        let records = events.read(Default::default()).await.unwrap();
        if records.iter().any(|record| {
            matches!(
                &record.event,
                Event::BreakpointPaused { payload } if payload.reason == BreakpointReason::User
            )
        }) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(model.calls().is_empty());
    assert!(agent.resume());
    let result = running.await.unwrap().unwrap();
    assert!(!result.paused);
    assert_eq!(model.calls().len(), 1);
    let records = events.read(Default::default()).await.unwrap();
    let breakpoints: Vec<_> = records
        .iter()
        .filter_map(|record| match &record.event {
            Event::BreakpointPaused { payload } => Some(("paused", payload.reason)),
            Event::BreakpointResumed { payload } => Some(("resumed", payload.reason)),
            _ => None,
        })
        .collect();
    assert_eq!(
        breakpoints,
        vec![
            ("paused", BreakpointReason::User),
            ("resumed", BreakpointReason::User)
        ]
    );
}

#[tokio::test]
async fn breakpoint_disabled_makes_pause_and_resume_noop() {
    let (_dir, events) = make_events().await;
    let model = ScriptLlm::responses(vec![done("ok")]);
    let mut options = LoopOptions::new(
        model.clone(),
        base_request(),
        ok_tools(),
        events.clone(),
        10_000,
        0,
    );
    options.breakpoint = false;
    let agent = AgentLoop::new(options);
    assert!(!agent.pause());
    assert!(!agent.resume());
    let result = agent.run("hello", &[], None).await.unwrap();
    assert!(!result.paused);
    let records = events.read(Default::default()).await.unwrap();
    assert!(!records.iter().any(|record| matches!(
        record.event,
        Event::BreakpointPaused { .. } | Event::BreakpointResumed { .. }
    )));
}

#[tokio::test]
async fn replacement_input_restores_only_history_before_target_and_validates_errors() {
    let (_dir, events) = make_events().await;
    events
        .append(NewEvent::new(Event::UserInput {
            payload: moros_core::events::UserInputPayload {
                text: "old".to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        }))
        .await
        .unwrap();
    events
        .append(NewEvent::new(Event::LlmResponse {
            payload: LlmResponsePayload {
                text: "old answer".to_owned(),
                reasoning: None,
                tool_calls: Vec::new(),
                consumed_task_ids: None,
                usage: Usage::default(),
                stop_reason: "end_turn".to_owned(),
            },
        }))
        .await
        .unwrap();
    let model = ScriptLlm::responses(vec![done("new answer")]);
    let agent = new_loop(model.clone(), ok_tools(), &events, 0);
    let result = agent.run("new", &[], Some(1)).await.unwrap();
    let calls = model.calls();
    assert_eq!(user_texts(&calls[0]), vec!["new"]);
    assert_eq!(result.messages.len(), 2);
    let records = events.read(Default::default()).await.unwrap();
    let replacement = records
        .iter()
        .filter_map(|record| match &record.event {
            Event::UserInput { payload } if payload.text == "new" => Some(payload),
            _ => None,
        })
        .next()
        .unwrap();
    assert_eq!(replacement.replaces_input_seq, Some(1));

    let invalid = new_loop(ScriptLlm::responses(vec![]), ok_tools(), &events, 0)
        .run("", &[], Some(1))
        .await
        .unwrap_err();
    assert_eq!(invalid, "Replacement input must include text or images");
    let missing = new_loop(ScriptLlm::responses(vec![]), ok_tools(), &events, 0)
        .run("new", &[], Some(999))
        .await
        .unwrap_err();
    assert_eq!(missing, "No active user input at seq 999");
}

#[tokio::test]
async fn replacement_rejects_unfinished_tool_calls_before_target() {
    let (_dir, events) = make_events().await;
    events
        .append(NewEvent::new(Event::UserInput {
            payload: moros_core::events::UserInputPayload {
                text: "first".to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        }))
        .await
        .unwrap();
    events
        .append(NewEvent::new(Event::LlmResponse {
            payload: LlmResponsePayload {
                text: String::new(),
                reasoning: None,
                tool_calls: vec![
                    serde_json::to_value(tool_call("call-1", "read", json!({}))).unwrap(),
                ],
                consumed_task_ids: None,
                usage: Usage::default(),
                stop_reason: "tool_use".to_owned(),
            },
        }))
        .await
        .unwrap();
    events
        .append(NewEvent::new(Event::UserInput {
            payload: moros_core::events::UserInputPayload {
                text: "second".to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        }))
        .await
        .unwrap();
    let agent = new_loop(ScriptLlm::responses(vec![]), ok_tools(), &events, 0);
    let error = agent.run("new", &[], Some(3)).await.unwrap_err();
    assert_eq!(
        error,
        "The conversation before this message contains unfinished tool calls"
    );
}
