use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::fs;
use tokio_util::sync::CancellationToken;

use moros_core::events::{
    Event, EventRecord, FileChangeOp, ImageMediaType, Mode, QuestionOutcome, ReviewDecision, Risk,
    RollbackScope,
};
use moros_core::harness::{
    ApprovalDecision, ApprovalMode, ApprovalRequest, CommandReviewer, HookEventName, HookInput,
    HookOutcome, HookRunFuture, HookRunner, PipelineEventFuture, PipelineEventSink,
    PipelineOptions, QuestionAnswer, QuestionItem, QuestionOption, QuestionOutcome as Outcome,
    QuestionRequest, QuestionResult, RequestApproval, ReviewRequest, ReviewVerdict, SnapshotFuture,
    SnapshotPhase, SnapshotRecord, SnapshotStore, ToolPipeline,
};
use moros_core::session::AttachmentStore;
use moros_core::tools::{
    RequestUserInput, Tool, ToolContext, ToolError, ToolFuture, ToolImageInput, ToolResource,
    ToolResult, ToolRisk, ToolRiskLevel,
};

const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[derive(Default)]
struct TestEventSink {
    state: Mutex<SinkState>,
}

#[derive(Default)]
struct SinkState {
    events: Vec<EventRecord>,
    seq: u64,
}

impl TestEventSink {
    fn records(&self) -> Vec<EventRecord> {
        self.state.lock().unwrap().events.clone()
    }

    fn events(&self) -> Vec<Event> {
        self.records()
            .into_iter()
            .map(|record| record.event)
            .collect()
    }
}

impl PipelineEventSink for TestEventSink {
    fn last_seq(&self) -> u64 {
        self.state.lock().unwrap().seq
    }

    fn append<'a>(&'a self, corr: Option<String>, event: Event) -> PipelineEventFuture<'a> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.seq += 1;
            let record = EventRecord {
                seq: state.seq,
                ts: format!("2026-12-20T00:00:00.{:03}Z", state.seq),
                corr,
                event,
            };
            state.events.push(record.clone());
            Ok(record)
        })
    }
}

struct FailingEventSink;

impl PipelineEventSink for FailingEventSink {
    fn last_seq(&self) -> u64 {
        0
    }

    fn append<'a>(&'a self, _corr: Option<String>, _event: Event) -> PipelineEventFuture<'a> {
        Box::pin(async { Err("sink down".to_owned()) })
    }
}

#[derive(Default)]
struct TestSnapshotStore {
    state: Mutex<StoreState>,
}

#[derive(Default)]
struct StoreState {
    objects: HashMap<String, Vec<u8>>,
    records: HashMap<String, Vec<SnapshotRecord>>,
}

impl TestSnapshotStore {
    fn records(&self, session_id: &str) -> Vec<SnapshotRecord> {
        self.state
            .lock()
            .unwrap()
            .records
            .get(session_id)
            .cloned()
            .unwrap_or_default()
    }
}

impl SnapshotStore for TestSnapshotStore {
    fn put<'a>(&'a self, content: &'a [u8]) -> SnapshotFuture<'a, String> {
        let hash = format!("{:x}", Sha256::digest(content));
        Box::pin(async move {
            self.state
                .lock()
                .unwrap()
                .objects
                .insert(hash.clone(), content.to_vec());
            Ok(hash)
        })
    }

    fn get<'a>(&'a self, hash: &'a str) -> SnapshotFuture<'a, Vec<u8>> {
        Box::pin(async move {
            self.state
                .lock()
                .unwrap()
                .objects
                .get(hash)
                .cloned()
                .ok_or_else(|| format!("unknown snapshot object {hash}"))
        })
    }

    fn append_record<'a>(
        &'a self,
        session_id: &'a str,
        record: SnapshotRecord,
    ) -> SnapshotFuture<'a, ()> {
        Box::pin(async move {
            self.state
                .lock()
                .unwrap()
                .records
                .entry(session_id.to_owned())
                .or_default()
                .push(record);
            Ok(())
        })
    }

    fn read_records<'a>(&'a self, session_id: &'a str) -> SnapshotFuture<'a, Vec<SnapshotRecord>> {
        Box::pin(async move {
            Ok(self
                .state
                .lock()
                .unwrap()
                .records
                .get(session_id)
                .cloned()
                .unwrap_or_default())
        })
    }
}

enum Behavior {
    Echo,
    Shell,
    ReadFile,
    WriteFile,
    StreamAndReply {
        chunks: Vec<&'static str>,
        reply: &'static str,
    },
    ErrorResult(&'static str),
    Throw(&'static str),
    Ask(QuestionRequest),
    Image,
}

struct TestTool {
    name: &'static str,
    resource: ToolResource,
    risk: Option<ToolRisk>,
    command_key: Option<&'static str>,
    path_key: Option<&'static str>,
    behavior: Behavior,
    executions: Arc<AtomicUsize>,
}

impl TestTool {
    fn new(name: &'static str, resource: ToolResource, behavior: Behavior) -> Self {
        Self {
            name,
            resource,
            risk: None,
            command_key: None,
            path_key: None,
            behavior,
            executions: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn echo(name: &'static str) -> Self {
        Self::new(name, ToolResource::Read, Behavior::Echo)
    }

    fn read(name: &'static str) -> Self {
        let mut tool = Self::new(name, ToolResource::Read, Behavior::ReadFile);
        tool.path_key = Some("path");
        tool
    }

    fn write(name: &'static str) -> Self {
        let mut tool = Self::new(name, ToolResource::Write, Behavior::WriteFile);
        tool.path_key = Some("path");
        tool
    }

    fn shell(name: &'static str) -> Self {
        let mut tool = Self::new(name, ToolResource::Shell, Behavior::Shell);
        tool.command_key = Some("command");
        tool
    }

    fn streaming(chunks: Vec<&'static str>, reply: &'static str) -> Self {
        Self::new(
            "stream",
            ToolResource::Read,
            Behavior::StreamAndReply { chunks, reply },
        )
    }

    fn error_result(name: &'static str, message: &'static str) -> Self {
        Self::new(name, ToolResource::Read, Behavior::ErrorResult(message))
    }

    fn throwing(name: &'static str, message: &'static str) -> Self {
        Self::new(name, ToolResource::Read, Behavior::Throw(message))
    }

    fn ask(request: QuestionRequest) -> Self {
        Self::new("ask_user", ToolResource::Read, Behavior::Ask(request))
    }

    fn image() -> Self {
        Self::new("image", ToolResource::Read, Behavior::Image)
    }

    fn with_risk(mut self, level: ToolRiskLevel, rule: &'static str) -> Self {
        self.risk = Some(ToolRisk { level, rule });
        self
    }
}

impl Tool for TestTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "test tool"
    }

    fn parameters(&self) -> Map<String, Value> {
        Map::new()
    }

    fn resource(&self) -> ToolResource {
        self.resource
    }

    fn risk(&self) -> Option<ToolRisk> {
        self.risk
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        match &self.behavior {
            Behavior::Echo if arguments.get("text").and_then(Value::as_str).is_none() => {
                return Err("missing text".to_owned());
            }
            Behavior::ReadFile | Behavior::WriteFile
                if arguments.get("path").and_then(Value::as_str).is_none() =>
            {
                return Err("missing path".to_owned());
            }
            Behavior::Shell if arguments.get("command").and_then(Value::as_str).is_none() => {
                return Err("missing command".to_owned());
            }
            _ => {}
        }
        Ok(arguments.clone())
    }

    fn paths(&self, arguments: &Map<String, Value>) -> Vec<String> {
        self.path_key
            .and_then(|key| arguments.get(key))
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
        if let (Some(key), Some(first)) = (self.path_key, resolved_paths.first()) {
            updated.insert(key.to_owned(), Value::String(first.clone()));
        }
        updated
    }

    fn command(&self, arguments: &Map<String, Value>) -> Option<String> {
        self.command_key
            .and_then(|key| arguments.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            self.executions.fetch_add(1, Ordering::SeqCst);
            match &self.behavior {
                Behavior::Echo => {
                    let text = arguments
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| ToolError::new("missing text"))?;
                    Ok(ToolResult::text(text))
                }
                Behavior::Shell => {
                    let command = arguments
                        .get("command")
                        .and_then(Value::as_str)
                        .ok_or_else(|| ToolError::new("missing command"))?;
                    Ok(ToolResult::text(format!("ran: {command}")))
                }
                Behavior::ReadFile => {
                    let path = arguments
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| ToolError::new("missing path"))?;
                    let content = fs::read_to_string(path)
                        .await
                        .map_err(|error| ToolError::new(error.to_string()))?;
                    Ok(ToolResult::text(content))
                }
                Behavior::WriteFile => {
                    let path = arguments
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| ToolError::new("missing path"))?;
                    match arguments.get("content").and_then(Value::as_str) {
                        Some(content) => {
                            fs::write(path, content)
                                .await
                                .map_err(|error| ToolError::new(error.to_string()))?;
                        }
                        None => match fs::remove_file(path).await {
                            Ok(()) => {}
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) => return Err(ToolError::new(error.to_string())),
                        },
                    }
                    let reported = arguments
                        .get("report_as")
                        .and_then(Value::as_str)
                        .unwrap_or(path);
                    Ok(ToolResult {
                        content: "done".to_owned(),
                        changed_paths: vec![reported.to_owned()],
                        ..ToolResult::default()
                    })
                }
                Behavior::StreamAndReply { chunks, reply } => {
                    let writer = context
                        .write_output
                        .as_ref()
                        .ok_or_else(|| ToolError::new("no write output"))?;
                    for chunk in chunks {
                        writer.write((*chunk).to_owned()).await;
                    }
                    Ok(ToolResult::text(*reply))
                }
                Behavior::ErrorResult(message) => Ok(ToolResult::error(*message)),
                Behavior::Throw(message) => Err(ToolError::new(*message)),
                Behavior::Ask(request) => {
                    let channel = context
                        .request_user_input
                        .as_ref()
                        .ok_or_else(|| ToolError::new("no ui"))?;
                    let answer = channel
                        .request(
                            request.clone(),
                            context.session_id.clone(),
                            context.signal.clone(),
                        )
                        .await?;
                    let text = serde_json::to_string(&answer)
                        .map_err(|error| ToolError::new(error.to_string()))?;
                    Ok(ToolResult::text(text))
                }
                Behavior::Image => Ok(ToolResult {
                    content: "image ready".to_owned(),
                    images: vec![ToolImageInput {
                        media_type: ImageMediaType::Png,
                        data: PNG_BASE64.to_owned(),
                        width: 1,
                        height: 1,
                    }],
                    ..ToolResult::default()
                }),
            }
        })
    }
}

fn new_options(
    root: &Path,
    mode: Mode,
    approval: ApprovalMode,
    tools: Vec<Arc<dyn Tool>>,
) -> (PipelineOptions, Arc<TestEventSink>, Arc<TestSnapshotStore>) {
    let events = Arc::new(TestEventSink::default());
    let snapshots = Arc::new(TestSnapshotStore::default());
    let options = PipelineOptions::new(
        "session-1",
        root,
        mode,
        approval,
        events.clone(),
        snapshots.clone(),
        tools,
    );
    (options, events, snapshots)
}

fn tool_arc(tool: TestTool) -> (Arc<dyn Tool>, Arc<AtomicUsize>) {
    let executions = Arc::clone(&tool.executions);
    (Arc::new(tool), executions)
}

fn approval_recorder(
    decision: ApprovalDecision,
) -> (RequestApproval, Arc<Mutex<Vec<ApprovalRequest>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let callback = RequestApproval::new(move |request, _session_id, _signal| {
        captured.lock().unwrap().push(request);
        async move { Ok(decision) }
    });
    (callback, requests)
}

fn failing_approval(message: &'static str) -> RequestApproval {
    RequestApproval::new(
        move |_request, _session_id, _signal| async move { Err(message.to_owned()) },
    )
}

fn review_recorder(
    decision: ReviewDecision,
    reason: &'static str,
    model: Option<&'static str>,
) -> (
    CommandReviewer,
    Arc<AtomicBool>,
    Arc<Mutex<Vec<ReviewRequest>>>,
) {
    let called = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let called_clone = Arc::clone(&called);
    let seen_clone = Arc::clone(&seen);
    let reviewer: CommandReviewer = Arc::new(move |request, _signal| {
        called_clone.store(true, Ordering::SeqCst);
        seen_clone.lock().unwrap().push(request);
        let verdict = ReviewVerdict {
            decision,
            reason: reason.to_owned(),
            model: model.map(str::to_owned),
        };
        Box::pin(async move { verdict })
    });
    (reviewer, called, seen)
}

type HookRecord = (
    HookEventName,
    Option<String>,
    Option<Value>,
    Option<Value>,
    Option<bool>,
);

struct RecordingHooks {
    deny_pre: bool,
    inputs: Mutex<Vec<HookRecord>>,
}

impl RecordingHooks {
    fn new(deny_pre: bool) -> Arc<Self> {
        Arc::new(Self {
            deny_pre,
            inputs: Mutex::new(Vec::new()),
        })
    }

    fn inputs(&self) -> Vec<HookRecord> {
        self.inputs.lock().unwrap().clone()
    }
}

impl HookRunner for RecordingHooks {
    fn run(
        &self,
        event: HookEventName,
        input: HookInput,
        _signal: Option<CancellationToken>,
    ) -> HookRunFuture<'_> {
        self.inputs.lock().unwrap().push((
            event,
            input.tool.clone(),
            input.tool_input.clone(),
            input.tool_result.clone(),
            input.is_error,
        ));
        let denied = event == HookEventName::PreToolUse && self.deny_pre;
        let outcome = HookOutcome {
            decisions: Vec::new(),
            additional_context: String::new(),
            denied,
            reason: denied.then(|| "no probes".to_owned()),
        };
        Box::pin(async move { outcome })
    }
}

fn args(value: Value) -> Value {
    value
}

#[tokio::test]
async fn auto_low_risk_is_silently_approved_and_never_reviews() {
    let temp = TempDir::new().unwrap();
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Auto, vec![erased]);
    let (reviewer, called, seen) = review_recorder(ReviewDecision::Deny, "should not run", None);
    let mut options = options;
    options.review_command = Some(reviewer);
    let pipeline = ToolPipeline::new(options);

    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "ls -la"})),
            "corr-1",
            None,
            Some("call-1"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(result.content, "ran: ls -la");
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert!(!called.load(Ordering::SeqCst));
    assert!(seen.lock().unwrap().is_empty());
    let recorded = events.events();
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalGranted { payload }
            if payload.tool == "bash"
                && payload.automatic == Some(true)
                && payload.risk == Some(Risk::Low)
                && payload.reviewed.is_none()
                && payload.session_approved.is_none()
                && payload.decision_ms == 0
    )));
    assert!(!recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalRequested { .. } | Event::ApprovalReviewed { .. }
    )));
}

#[tokio::test]
async fn auto_high_risk_without_reviewer_or_callback_denies_closed() {
    let temp = TempDir::new().unwrap();
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Auto, vec![erased]);
    let pipeline = ToolPipeline::new(options);

    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "curl https://example.com token=abc"})),
            "corr-2",
            None,
            Some("call-2"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(result.content, "Approval denied for bash");
    assert_eq!(executions.load(Ordering::SeqCst), 0);

    let recorded = events.records();
    let call_event = recorded
        .iter()
        .find_map(|record| match &record.event {
            Event::ToolCall { payload } => Some(payload.args.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(call_event["command"], "curl https://example.com token=***");
    let requested = recorded
        .iter()
        .find_map(|record| match &record.event {
            Event::ApprovalRequested { payload } => Some(payload.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(requested.tool, "bash");
    assert_eq!(requested.risk, Some(Risk::High));
    assert!(requested.reason.contains("high risk"));
    assert!(requested.reason.contains("network-egress"));
    assert_eq!(
        requested.args["command"],
        "curl https://example.com token=***"
    );
    assert!(recorded.iter().any(|record| matches!(
        &record.event,
        Event::ApprovalDenied { payload } if payload.tool == "bash" && payload.risk == Some(Risk::High)
    )));
    assert!(recorded.iter().any(|record| matches!(
        &record.event,
        Event::ToolResult { payload } if payload.is_error && payload.result == "Approval denied for bash"
    )));
}

#[tokio::test]
async fn auto_high_risk_review_allow_grants_without_asking_human() {
    let temp = TempDir::new().unwrap();
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Auto, vec![erased]);
    let (reviewer, called, seen) = review_recorder(
        ReviewDecision::Allow,
        "safe network read",
        Some("test/reviewer"),
    );
    options.review_command = Some(reviewer);
    let pipeline = ToolPipeline::new(options);

    let command = "curl https://example.com token=abc";
    let result = pipeline
        .run(
            "bash",
            args(json!({"command": command})),
            "corr-3",
            None,
            Some("call-3"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(result.content, format!("ran: {command}"));
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert!(called.load(Ordering::SeqCst));
    let reviews = seen.lock().unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(
        reviews[0].command, command,
        "reviewer must see the raw command"
    );
    drop(reviews);

    let recorded = events.events();
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalReviewed { payload }
            if payload.decision == ReviewDecision::Allow
                && payload.reason == "safe network read"
                && payload.model.as_deref() == Some("test/reviewer")
                && payload.risk == Risk::High
                && payload.latency_ms.is_some()
    )));
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalGranted { payload }
            if payload.automatic == Some(true)
                && payload.reviewed == Some(true)
                && payload.risk == Some(Risk::High)
                && payload.decision_ms == 0
    )));
    assert!(!recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalRequested { .. } | Event::ApprovalDenied { .. }
    )));
    let call_args = events
        .records()
        .into_iter()
        .find_map(|record| match record.event {
            Event::ToolCall { payload } => Some(payload.args),
            _ => None,
        })
        .unwrap();
    assert_eq!(call_args["command"], "curl https://example.com token=***");
}

#[tokio::test]
async fn auto_high_risk_review_deny_or_error_falls_back_to_human_with_note() {
    let temp = TempDir::new().unwrap();

    // Reviewer denies -> human sees reviewer note and denies.
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Auto, vec![erased]);
    let (reviewer, _, _) = review_recorder(ReviewDecision::Deny, "danger", None);
    let (approval, requests) = approval_recorder(ApprovalDecision::Deny);
    options.review_command = Some(reviewer);
    options.request_approval = Some(approval);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "curl https://example.com"})),
            "corr-4",
            None,
            Some("call-4"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(result.content, "Approval denied for bash");
    assert_eq!(executions.load(Ordering::SeqCst), 0);
    let review_request = requests.lock().unwrap()[0].clone();
    assert!(review_request.reason.contains("; reviewer: danger"));
    let recorded = events.events();
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalReviewed { payload } if payload.decision == ReviewDecision::Deny && payload.reason == "danger"
    )));
    let position = |wanted: fn(&Event) -> bool| recorded.iter().position(wanted).unwrap();
    let reviewed = position(|event| matches!(event, Event::ApprovalReviewed { .. }));
    let requested = position(|event| matches!(event, Event::ApprovalRequested { .. }));
    let denied = position(|event| matches!(event, Event::ApprovalDenied { .. }));
    assert!(reviewed < requested && requested < denied);

    // Reviewer errors -> human sees note and allows.
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Auto, vec![erased]);
    let (reviewer, _, _) = review_recorder(ReviewDecision::Error, "reviewer exploded", None);
    let (approval, requests) = approval_recorder(ApprovalDecision::Allow);
    options.review_command = Some(reviewer);
    options.request_approval = Some(approval);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "curl https://example.com"})),
            "corr-5",
            None,
            Some("call-5"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert!(
        requests.lock().unwrap()[0]
            .reason
            .contains("; reviewer: reviewer exploded")
    );
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::ApprovalReviewed { payload }
            if payload.decision == ReviewDecision::Error && payload.reason == "reviewer exploded"
    )));
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::ApprovalGranted { payload }
            if payload.automatic.is_none() && payload.reviewed.is_none() && payload.risk == Some(Risk::High)
    )));
}

#[tokio::test]
async fn ask_approval_supports_allow_allow_session_deny_and_missing_callback() {
    let temp = TempDir::new().unwrap();

    // Allow once -> asked, then runs.
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (mut options, _events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Ask, vec![erased]);
    let (approval, requests) = approval_recorder(ApprovalDecision::Allow);
    options.request_approval = Some(approval);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "ls"})),
            "corr-6",
            None,
            Some("call-6"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert_eq!(requests.lock().unwrap()[0].risk, Risk::Low);

    // Allow-session -> second identical command skips callback and emits sessionApproved.
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Ask, vec![erased]);
    let (approval, requests) = approval_recorder(ApprovalDecision::AllowSession);
    options.request_approval = Some(approval);
    let pipeline = ToolPipeline::new(options);
    let first = pipeline
        .run(
            "bash",
            args(json!({"command": "ls"})),
            "corr-7",
            None,
            Some("call-7"),
        )
        .await
        .unwrap();
    assert!(!first.is_error);
    assert_eq!(requests.lock().unwrap().len(), 1);
    let second = pipeline
        .run(
            "bash",
            args(json!({"command": "ls"})),
            "corr-8",
            None,
            Some("call-8"),
        )
        .await
        .unwrap();
    assert!(!second.is_error);
    assert_eq!(executions.load(Ordering::SeqCst), 2);
    assert_eq!(
        requests.lock().unwrap().len(),
        1,
        "session approval must skip callback"
    );
    let recorded = events.events();
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalGranted { payload } if payload.session_approved == Some(true) && payload.automatic.is_none()
    )));
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalGranted { payload }
            if payload.session_approved == Some(true)
                && payload.automatic == Some(true)
                && payload.decision_ms == 0
    )));

    // Deny and missing callback both fail closed.
    for callback in [None, Some(failing_approval("ui closed"))] {
        let (erased, executions) = tool_arc(TestTool::shell("bash"));
        let (mut options, events, _) =
            new_options(temp.path(), Mode::Creator, ApprovalMode::Ask, vec![erased]);
        options.request_approval = callback;
        let pipeline = ToolPipeline::new(options);
        let result = pipeline
            .run(
                "bash",
                args(json!({"command": "ls"})),
                "corr-9",
                None,
                Some("call-9"),
            )
            .await
            .unwrap();
        assert!(result.is_error);
        assert_eq!(result.content, "Approval denied for bash");
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert!(events.events().iter().any(|event| matches!(
            event,
            Event::ApprovalDenied { payload } if payload.tool == "bash"
        )));
    }
}

#[tokio::test]
async fn yolo_still_honors_denylist_and_policy_denials() {
    let temp = TempDir::new().unwrap();
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "sudo rm -rf \"/\""})),
            "corr-10",
            None,
            Some("call-10"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(result.content, "Command blocked by built-in denylist");
    assert_eq!(executions.load(Ordering::SeqCst), 0);
    let recorded = events.events();
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::LimitBlocked { payload }
            if payload.kind.as_deref() == Some("denylist")
                && payload.rule == Some(moros_core::events::LimitRule::Denylist)
                && payload.message.as_deref() == Some("Command blocked by built-in denylist")
                && payload.command.as_deref() == Some("sudo rm -rf \"/\"")
    )));
    assert!(!recorded.iter().any(|event| matches!(
        event,
        Event::ApprovalRequested { .. } | Event::ApprovalGranted { .. }
    )));

    // background_start denylist event omits the command.
    let (erased, _) = tool_arc(TestTool::shell("background_start"));
    let (options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    pipeline
        .run(
            "background_start",
            args(json!({"command": "rm -rf /"})),
            "corr-11",
            None,
            Some("call-11"),
        )
        .await
        .unwrap();
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::LimitBlocked { payload } if payload.command.is_none() && payload.kind.as_deref() == Some("denylist")
    )));

    // Standard mode denies shell/write by policy even under yolo.
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (options, events, _) = new_options(
        temp.path(),
        Mode::Standard,
        ApprovalMode::Yolo,
        vec![erased],
    );
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "ls"})),
            "corr-12",
            None,
            Some("call-12"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(result.content, "Tool bash is not allowed in standard mode");
    assert_eq!(executions.load(Ordering::SeqCst), 0);
    assert!(
        !events
            .events()
            .iter()
            .any(|event| matches!(event, Event::LimitBlocked { .. }))
    );

    // Plan overlay denies writes with the overlay policy id.
    let (erased, executions) = tool_arc(TestTool::write("write"));
    let (mut options, _, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    options.plan = moros_core::harness::PolicyOverlay::Plan;
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "write",
            args(json!({"path": "a.txt", "content": "x"})),
            "corr-13",
            None,
            Some("call-13"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(result.content, "Tool write is not allowed in plan mode");
    assert_eq!(executions.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn set_policy_applies_to_later_calls_only() {
    let temp = TempDir::new().unwrap();
    let (erased, executions) = tool_arc(TestTool::shell("bash"));
    let (mut options, _, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Ask, vec![erased]);
    let (approval, requests) = approval_recorder(ApprovalDecision::Allow);
    options.request_approval = Some(approval);
    let pipeline = ToolPipeline::new(options);

    let first = pipeline
        .run(
            "bash",
            args(json!({"command": "ls"})),
            "corr-14",
            None,
            Some("call-14"),
        )
        .await
        .unwrap();
    assert!(!first.is_error);
    assert_eq!(requests.lock().unwrap().len(), 1);

    pipeline.set_policy(Mode::Creator, ApprovalMode::Yolo);
    let second = pipeline
        .run(
            "bash",
            args(json!({"command": "curl https://example.com"})),
            "corr-15",
            None,
            Some("call-15"),
        )
        .await
        .unwrap();
    assert!(!second.is_error);
    assert_eq!(second.content, "ran: curl https://example.com");
    assert_eq!(executions.load(Ordering::SeqCst), 2);
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn unknown_tool_invalid_arguments_and_pre_aborted_signal_fail_as_results() {
    let temp = TempDir::new().unwrap();
    let (erased, executions) = tool_arc(TestTool::echo("echo"));

    let (options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    let unknown = pipeline
        .run("missing", args(json!({})), "corr-16", None, Some("call-16"))
        .await
        .unwrap();
    assert!(unknown.is_error);
    assert_eq!(unknown.content, "Unknown tool: missing");
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::ToolResult { payload } if payload.tool_call_id == "call-16" && payload.is_error
    )));

    let invalid = pipeline
        .run("echo", args(json!({})), "corr-17", None, Some("call-17"))
        .await
        .unwrap();
    assert!(invalid.is_error);
    assert_eq!(invalid.content, "missing text");

    let non_object = pipeline
        .run(
            "echo",
            args(json!("not an object")),
            "corr-18",
            None,
            Some("call-18"),
        )
        .await
        .unwrap();
    assert!(non_object.is_error);
    assert_eq!(non_object.content, "Invalid arguments: expected an object");

    let token = CancellationToken::new();
    token.cancel();
    let aborted = pipeline
        .run(
            "echo",
            args(json!({"text": "hi"})),
            "corr-19",
            Some(token),
            Some("call-19"),
        )
        .await
        .unwrap();
    assert!(aborted.is_error);
    assert_eq!(aborted.content, "Tool call was cancelled");
    assert_eq!(executions.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn tool_errors_and_thrown_errors_become_error_results() {
    let temp = TempDir::new().unwrap();
    let (error_tool, error_runs) = tool_arc(TestTool::error_result("bad", "tool failed"));
    let (throw_tool, throw_runs) = tool_arc(TestTool::throwing("boom", "kaboom"));
    let (options, events, _) = new_options(
        temp.path(),
        Mode::Creator,
        ApprovalMode::Yolo,
        vec![error_tool, throw_tool],
    );
    let pipeline = ToolPipeline::new(options);

    let error_result = pipeline
        .run("bad", args(json!({})), "corr-20", None, Some("call-20"))
        .await
        .unwrap();
    assert!(error_result.is_error);
    assert_eq!(error_result.content, "tool failed");
    assert_eq!(error_runs.load(Ordering::SeqCst), 1);

    let thrown = pipeline
        .run("boom", args(json!({})), "corr-21", None, Some("call-21"))
        .await
        .unwrap();
    assert!(thrown.is_error);
    assert_eq!(thrown.content, "kaboom");
    assert_eq!(throw_runs.load(Ordering::SeqCst), 1);
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::ToolResult { payload }
            if payload.tool == "boom" && payload.is_error && payload.result == "kaboom"
    )));
}

#[tokio::test]
async fn hooks_deny_before_execution_and_ignore_post_errors() {
    let temp = TempDir::new().unwrap();
    let (erased, executions) = tool_arc(TestTool::echo("echo"));
    let hooks = RecordingHooks::new(true);
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    options.hooks = Some(hooks.clone());
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "echo",
            args(json!({"text": "probe"})),
            "corr-22",
            None,
            Some("call-22"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert!(result.content.contains("no probes"));
    assert_eq!(executions.load(Ordering::SeqCst), 0);
    let inputs = hooks.inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].0, HookEventName::PreToolUse);
    assert_eq!(inputs[0].1.as_deref(), Some("echo"));
    assert_eq!(inputs[0].2.as_ref().unwrap()["text"], "probe");
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::LimitBlocked { payload }
            if payload.kind.as_deref() == Some("hook")
                && payload.rule == Some(moros_core::events::LimitRule::RateLimit)
                && payload.message.as_deref() == Some("no probes")
                && payload.command.is_none()
    )));

    // PostToolUse still sees error results from a throwing tool.
    let (erased, _) = tool_arc(TestTool::throwing("boom", "kaboom"));
    let hooks = RecordingHooks::new(false);
    let (mut options, _, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    options.hooks = Some(hooks.clone());
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run("boom", args(json!({})), "corr-23", None, Some("call-23"))
        .await
        .unwrap();
    assert!(result.is_error);
    let inputs = hooks.inputs();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[1].0, HookEventName::PostToolUse);
    assert_eq!(inputs[1].2.as_ref().unwrap(), &Value::Object(Map::new()));
    assert_eq!(inputs[1].3, Some(Value::String("kaboom".to_owned())));
    assert_eq!(inputs[1].4, Some(true));
}

#[tokio::test]
async fn sandbox_rejects_missing_read_and_outside_paths() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    fs::write(temp.path().join("outside.txt"), "secret")
        .await
        .unwrap();
    let (erased, executions) = tool_arc(TestTool::read("read"));
    let (options, events, _) = new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);

    let missing = pipeline
        .run(
            "read",
            args(json!({"path": "missing.txt"})),
            "corr-24",
            None,
            Some("call-24"),
        )
        .await
        .unwrap();
    assert!(missing.is_error);
    assert_eq!(missing.content, "Path does not exist: missing.txt");

    let escape = pipeline
        .run(
            "read",
            args(json!({"path": "../outside.txt"})),
            "corr-25",
            None,
            Some("call-25"),
        )
        .await
        .unwrap();
    assert!(escape.is_error);
    assert!(!escape.content.is_empty());
    assert_ne!(escape.content, "Path does not exist: ../outside.txt");
    assert_eq!(executions.load(Ordering::SeqCst), 0);
    assert!(
        !events
            .events()
            .iter()
            .any(|event| matches!(event, Event::LimitBlocked { .. }))
    );

    // Existing file inside workspace is readable.
    fs::write(root.join("inside.txt"), "hello").await.unwrap();
    let inside = pipeline
        .run(
            "read",
            args(json!({"path": "inside.txt"})),
            "corr-26",
            None,
            Some("call-26"),
        )
        .await
        .unwrap();
    assert!(!inside.is_error);
    assert_eq!(inside.content, "hello");
    assert_eq!(executions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn tool_output_streams_to_callback_and_appends_final_text() {
    let temp = TempDir::new().unwrap();
    let (erased, _) = tool_arc(TestTool::streaming(vec!["hello", " world"], "done"));
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let chunks: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&chunks);
    options.on_tool_output = Some(Arc::new(move |call_id: &str, chunk: &str| {
        captured
            .lock()
            .unwrap()
            .push((call_id.to_owned(), chunk.to_owned()));
    }));
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run("stream", args(json!({})), "corr-27", None, Some("call-27"))
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(result.content, "hello world\ndone");
    assert_eq!(
        *chunks.lock().unwrap(),
        vec![
            ("call-27".to_owned(), "hello".to_owned()),
            ("call-27".to_owned(), " world".to_owned()),
        ]
    );
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::ToolResult { payload } if payload.result == "hello world\ndone"
    )));
}

#[tokio::test]
async fn spill_writes_large_output_and_readback_is_truncated_without_re_spill() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    let spill = temp.path().join("spill");
    let big = "x".repeat(120 * 1024);
    fs::write(root.join("big.txt"), &big).await.unwrap();
    let (erased, _) = tool_arc(TestTool::read("bigread"));
    let (mut options, events, _) =
        new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    options.spill_threshold = Some(1024);
    options.spill_directory = Some(spill.clone());
    let pipeline = ToolPipeline::new(options);

    let first = pipeline
        .run(
            "bigread",
            args(json!({"path": "big.txt"})),
            "corr-28",
            None,
            Some("call-28"),
        )
        .await
        .unwrap();
    assert!(!first.is_error);
    assert!(first.content.contains("Output truncated") || first.content.contains("spill"));
    let spill_path = events
        .records()
        .into_iter()
        .find_map(|record| match record.event {
            Event::ToolResult { payload } => payload.spill_path,
            _ => None,
        })
        .expect("large output should spill");
    assert!(spill_path.contains("spill"));
    assert_eq!(fs::read_to_string(&spill_path).await.unwrap(), big);
    let entries_before = std::fs::read_dir(&spill).unwrap().count();

    let second = pipeline
        .run(
            "bigread",
            args(json!({"path": spill_path})),
            "corr-29",
            None,
            Some("call-29"),
        )
        .await
        .unwrap();
    assert!(!second.is_error);
    assert!(
        second
            .content
            .contains("Output truncated at the configured safety limit.")
    );
    assert!(second.content.len() <= 64 * 1024 + 200);
    let second_record = events
        .records()
        .into_iter()
        .rev()
        .find_map(|record| match record.event {
            Event::ToolResult { payload } => Some(payload),
            _ => None,
        })
        .unwrap();
    assert!(
        second_record.spill_path.is_none(),
        "readback must not spill again"
    );
    assert_eq!(second_record.truncated, Some(true));
    assert_eq!(std::fs::read_dir(&spill).unwrap().count(), entries_before);
}

#[tokio::test]
async fn question_wrapper_emits_asked_and_answered_events() {
    let temp = TempDir::new().unwrap();
    let request = QuestionRequest {
        id: "q-1".to_owned(),
        tool_call_id: "call-q".to_owned(),
        questions: vec![QuestionItem {
            header: "Pick".to_owned(),
            question: "Q?".to_owned(),
            options: vec![QuestionOption {
                label: "A".to_owned(),
                description: None,
            }],
            multi_select: false,
        }],
    };
    let (erased, _) = tool_arc(TestTool::ask(request.clone()));
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let captured = Arc::new(Mutex::new(Vec::<QuestionRequest>::new()));
    let captured_clone = Arc::clone(&captured);
    options.request_user_input = Some(RequestUserInput::new(
        move |request, _session_id, _signal| {
            captured_clone.lock().unwrap().push(request.clone());
            let id = request.id.clone();
            async move {
                Ok(QuestionResult {
                    id,
                    outcome: Outcome::Answered,
                    answers: vec![QuestionAnswer {
                        question: "Q?".to_owned(),
                        selected: vec!["A".to_owned()],
                        custom: None,
                    }],
                })
            }
        },
    ));
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "ask_user",
            args(json!({})),
            "corr-30",
            None,
            Some("call-30"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert!(result.content.contains("q-1"));
    assert!(result.content.contains("answered"));
    assert_eq!(captured.lock().unwrap().len(), 1);
    assert_eq!(captured.lock().unwrap()[0], request);

    let recorded = events.events();
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::QuestionAsked { payload }
            if payload.id == "q-1"
                && payload.tool_call_id == "call-q"
                && payload.questions == request.questions
    )));
    assert!(recorded.iter().any(|event| matches!(
        event,
        Event::QuestionAnswered { payload }
            if payload.id == "q-1"
                && payload.outcome == QuestionOutcome::Answered
                && payload.answers.len() == 1
                && payload.answers[0].selected == vec!["A".to_owned()]
    )));
    let asked_index = recorded
        .iter()
        .position(|event| matches!(event, Event::QuestionAsked { .. }))
        .unwrap();
    let answered_index = recorded
        .iter()
        .position(|event| matches!(event, Event::QuestionAnswered { .. }))
        .unwrap();
    let result_index = recorded
        .iter()
        .position(|event| matches!(event, Event::ToolResult { .. }))
        .unwrap();
    assert!(asked_index < answered_index && answered_index < result_index);
}

#[tokio::test]
async fn question_wrapper_skips_answered_event_when_host_fails() {
    let temp = TempDir::new().unwrap();
    let request = QuestionRequest {
        id: "q-2".to_owned(),
        tool_call_id: "call-q2".to_owned(),
        questions: vec![QuestionItem {
            header: "Pick".to_owned(),
            question: "Q?".to_owned(),
            options: vec![QuestionOption {
                label: "A".to_owned(),
                description: None,
            }],
            multi_select: false,
        }],
    };
    let (erased, _) = tool_arc(TestTool::ask(request));
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    options.request_user_input = Some(RequestUserInput::new(
        move |_request, _session_id, _signal| async { Err(ToolError::new("ui down")) },
    ));
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "ask_user",
            args(json!({})),
            "corr-31",
            None,
            Some("call-31"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(result.content, "ui down");
    let recorded = events.events();
    assert!(
        recorded
            .iter()
            .any(|event| matches!(event, Event::QuestionAsked { .. }))
    );
    assert!(
        !recorded
            .iter()
            .any(|event| matches!(event, Event::QuestionAnswered { .. }))
    );
}

#[tokio::test]
async fn tool_images_are_stored_as_attachments_and_event_holds_metadata_only() {
    let temp = TempDir::new().unwrap();
    let session_dir = temp.path().join("session");
    fs::create_dir_all(&session_dir).await.unwrap();
    let (erased, _) = tool_arc(TestTool::image());
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    options.attachments = Some(AttachmentStore::new());
    options.session_directory = Some(session_dir.clone());
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run("image", args(json!({})), "corr-32", None, Some("call-32"))
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(result.images.len(), 1);
    assert_eq!(result.stored_images.len(), 1);
    let stored = &result.stored_images[0];
    assert_eq!(stored.media_type, ImageMediaType::Png);
    assert_eq!(stored.width, 1);
    assert_eq!(stored.height, 1);
    assert_eq!(stored.bytes, 70);
    let bytes = AttachmentStore::new()
        .get(&session_dir, &stored.attachment_id)
        .await
        .unwrap();
    assert_eq!(bytes.len(), 70);
    let records = events.records();
    let event_json = serde_json::to_string(&records).unwrap();
    assert!(!event_json.contains("iVBORw0KGgo"));
    let result_payload = records
        .iter()
        .find_map(|record| match &record.event {
            Event::ToolResult { payload } => Some(payload),
            _ => None,
        })
        .unwrap();
    let images = result_payload.images.as_ref().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].bytes, 70);
}

#[tokio::test]
async fn write_snapshots_before_and_after_then_rolls_back_and_restores_checkpoint() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    fs::write(root.join("a.txt"), "old").await.unwrap();
    let (erased, _) = tool_arc(TestTool::write("write"));
    let (options, events, snapshots) =
        new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);

    let result = pipeline
        .run(
            "write",
            args(json!({"path": "a.txt", "content": "new"})),
            "corr-33",
            None,
            Some("call-33"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(result.content, "done");
    assert_eq!(fs::read_to_string(root.join("a.txt")).await.unwrap(), "new");
    assert_eq!(result.changed_paths.len(), 1);

    let records = events.records();
    assert_eq!(records.len(), 3);
    assert!(matches!(records[0].event, Event::ToolCall { .. }));
    let call_seq = records[0].seq;
    let after_hash = snapshots.put(b"new").await.unwrap();
    let before_hash = snapshots.put(b"old").await.unwrap();
    let file_changed = records
        .iter()
        .find_map(|record| match &record.event {
            Event::FileChanged { payload } => Some(payload.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(file_changed.path, "a.txt");
    assert_eq!(file_changed.op, FileChangeOp::Modify);
    assert_eq!(file_changed.before.as_deref(), Some(before_hash.as_str()));
    assert_eq!(file_changed.after.as_deref(), Some(after_hash.as_str()));
    let snapshot_id = file_changed.snapshot_id.clone();
    assert!(!snapshot_id.is_empty());

    let store_records = snapshots.records("session-1");
    assert_eq!(store_records.len(), 2);
    let before_record = &store_records[0];
    assert_eq!(before_record.id, snapshot_id);
    assert_eq!(before_record.phase, SnapshotPhase::Before);
    assert_eq!(before_record.seq, call_seq);
    assert_eq!(before_record.files.len(), 1);
    assert_eq!(before_record.files[0].path, "a.txt");
    assert_eq!(before_record.files[0].op, FileChangeOp::Modify);
    assert_eq!(
        before_record.files[0].before.as_deref(),
        Some(before_hash.as_str())
    );
    assert!(before_record.files[0].after.is_none());
    let after_record = &store_records[1];
    assert_eq!(after_record.id, snapshot_id);
    assert_eq!(after_record.phase, SnapshotPhase::After);
    assert_eq!(after_record.seq, 2);
    assert_eq!(
        after_record.files[0].after.as_deref(),
        Some(after_hash.as_str())
    );

    // Roll back one step.
    let plan = pipeline.rollback_step(false).await.unwrap();
    assert_eq!(plan.files, vec!["a.txt".to_owned()]);
    assert_eq!(plan.restored, 1);
    assert_eq!(plan.removed, 0);
    assert_eq!(fs::read_to_string(root.join("a.txt")).await.unwrap(), "old");
    let store_records = snapshots.records("session-1");
    assert_eq!(store_records.len(), 3);
    let rollback_record = store_records[2].clone();
    assert_eq!(rollback_record.phase, SnapshotPhase::Rollback);
    assert_eq!(rollback_record.files[0].path, "a.txt");
    assert_eq!(
        rollback_record.files[0].before.as_deref(),
        Some(after_hash.as_str())
    );
    assert_eq!(
        rollback_record.files[0].after.as_deref(),
        Some(before_hash.as_str())
    );
    let recorded = events.records();
    let rollback_events = recorded
        .iter()
        .filter(|record| {
            record.corr.is_none()
                && matches!(
                    record.event,
                    Event::FileChanged { .. } | Event::RollbackDone { .. }
                )
        })
        .collect::<Vec<_>>();
    assert_eq!(rollback_events.len(), 2);
    assert_eq!(rollback_events[0].corr, None);
    assert!(matches!(
        &rollback_events[0].event,
        Event::FileChanged { payload }
            if payload.snapshot_id == rollback_record.id
                && payload.before.as_deref() == Some(after_hash.as_str())
                && payload.after.as_deref() == Some(before_hash.as_str())
                && payload.op == FileChangeOp::Modify
    ));
    assert_eq!(rollback_events[1].corr, None);
    assert!(matches!(
        &rollback_events[1].event,
        Event::RollbackDone { payload } if payload.scope == RollbackScope::Step && payload.files == vec!["a.txt".to_owned()]
    ));

    // Restoring the rollback record re-applies the inverse change.
    let restore = pipeline
        .restore_checkpoint(&rollback_record.id, false)
        .await
        .unwrap();
    assert_eq!(restore.restored, 1);
    assert_eq!(restore.removed, 0);
    assert_eq!(fs::read_to_string(root.join("a.txt")).await.unwrap(), "new");
    assert!(events.records().iter().any(|record| matches!(
        &record.event,
        Event::RollbackDone { payload } if payload.scope == RollbackScope::Checkpoint
    )));
    let error = pipeline
        .restore_checkpoint("missing", false)
        .await
        .unwrap_err();
    assert_eq!(error, "Checkpoint missing does not exist");
}

#[tokio::test]
async fn rollback_dry_run_conflict_cleans_temporaries_and_leaves_files_untouched() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    fs::write(root.join("a.txt"), "old").await.unwrap();
    let (erased, _) = tool_arc(TestTool::write("write"));
    let (options, events, snapshots) =
        new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    pipeline
        .run(
            "write",
            args(json!({"path": "a.txt", "content": "new"})),
            "corr-34",
            None,
            Some("call-34"),
        )
        .await
        .unwrap();
    let event_count_before = events.records().len();

    let dry_plan = pipeline.rollback_step(true).await.unwrap();
    assert_eq!(dry_plan.files, vec!["a.txt".to_owned()]);
    assert_eq!(dry_plan.restored, 1);
    assert_eq!(fs::read_to_string(root.join("a.txt")).await.unwrap(), "new");
    assert_eq!(events.records().len(), event_count_before);
    assert_eq!(snapshots.records("session-1").len(), 2);
    assert_no_rollback_temps(&root);

    // External modification -> conflict, no file overwritten and no temp files left.
    fs::write(root.join("a.txt"), "external").await.unwrap();
    let error = pipeline.rollback_step(false).await.unwrap_err();
    assert_eq!(error, "Rollback conflicts: a.txt");
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).await.unwrap(),
        "external"
    );
    assert_eq!(events.records().len(), event_count_before);
    assert_eq!(snapshots.records("session-1").len(), 2);
    assert_no_rollback_temps(&root);
}

fn assert_no_rollback_temps(directory: &Path) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".rollback"), "leftover temp file: {name}");
    }
}

#[tokio::test]
async fn rollback_task_uses_first_before_snapshot_and_removes_created_files() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    fs::write(root.join("a.txt"), "old").await.unwrap();
    let (erased, _) = tool_arc(TestTool::write("write"));
    let (options, events, _) = new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    pipeline
        .run(
            "write",
            args(json!({"path": "a.txt", "content": "v1"})),
            "corr-35",
            None,
            Some("call-35"),
        )
        .await
        .unwrap();
    pipeline
        .run(
            "write",
            args(json!({"path": "a.txt", "content": "v2"})),
            "corr-36",
            None,
            Some("call-36"),
        )
        .await
        .unwrap();
    let created = pipeline
        .run(
            "write",
            args(json!({"path": "b.txt", "content": "created"})),
            "corr-37",
            None,
            Some("call-37"),
        )
        .await
        .unwrap();
    assert!(!created.is_error);
    assert_eq!(
        fs::read_to_string(root.join("b.txt")).await.unwrap(),
        "created"
    );

    let plan = pipeline.rollback_task(false).await.unwrap();
    assert_eq!(plan.files, vec!["a.txt".to_owned(), "b.txt".to_owned()]);
    assert_eq!(plan.restored, 1);
    assert_eq!(plan.removed, 1);
    assert_eq!(fs::read_to_string(root.join("a.txt")).await.unwrap(), "old");
    assert!(!root.join("b.txt").exists());
    assert!(events.records().iter().any(|record| matches!(
        &record.event,
        Event::RollbackDone { payload }
            if payload.scope == RollbackScope::Task
                && payload.files == vec!["a.txt".to_owned(), "b.txt".to_owned()]
    )));
}

#[tokio::test]
async fn delete_operation_is_snapshotted_and_rollback_restores_it() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    fs::write(root.join("gone.txt"), "keep me").await.unwrap();
    let (erased, _) = tool_arc(TestTool::write("write"));
    let (options, events, _) = new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "write",
            args(json!({"path": "gone.txt"})),
            "corr-38",
            None,
            Some("call-38"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert!(!root.join("gone.txt").exists());
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::FileChanged { payload }
            if payload.op == FileChangeOp::Delete && payload.before.is_some() && payload.after.is_none()
    )));
    let plan = pipeline.rollback_step(false).await.unwrap();
    assert_eq!(plan.restored, 1);
    assert_eq!(
        fs::read_to_string(root.join("gone.txt")).await.unwrap(),
        "keep me"
    );
}

#[tokio::test]
async fn unsnapshotted_changed_path_fails_finalization_with_error_result() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    let (erased, _) = tool_arc(TestTool::write("write"));
    let (options, events, snapshots) =
        new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "write",
            args(json!({"path": "a.txt", "content": "x", "report_as": "b.txt"})),
            "corr-39",
            None,
            Some("call-39"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(
        result.content,
        "A write tool reported a path that was not snapshotted before execution"
    );
    assert!(
        !events
            .events()
            .iter()
            .any(|event| matches!(event, Event::FileChanged { .. }))
    );
    let store_records = snapshots.records("session-1");
    assert_eq!(store_records.len(), 1);
    assert_eq!(store_records[0].phase, SnapshotPhase::Before);
    assert_eq!(fs::read_to_string(root.join("a.txt")).await.unwrap(), "x");
    assert!(!root.join("b.txt").exists());
}

#[tokio::test]
async fn unchanged_write_emits_no_file_changed_or_after_record() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    fs::write(root.join("same.txt"), "same").await.unwrap();
    let (erased, _) = tool_arc(TestTool::write("write"));
    let (options, events, snapshots) =
        new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "write",
            args(json!({"path": "same.txt", "content": "same"})),
            "corr-40",
            None,
            Some("call-40"),
        )
        .await
        .unwrap();
    assert!(!result.is_error);
    assert!(
        !events
            .events()
            .iter()
            .any(|event| matches!(event, Event::FileChanged { .. }))
    );
    let store_records = snapshots.records("session-1");
    assert_eq!(store_records.len(), 1);
    assert_eq!(store_records[0].phase, SnapshotPhase::Before);
}

#[tokio::test]
async fn fixed_tool_risk_overrides_command_risk() {
    let temp = TempDir::new().unwrap();
    let tool = TestTool::shell("bash").with_risk(ToolRiskLevel::High, "custom-rule");
    let (erased, _) = tool_arc(tool);
    let (mut options, events, _) =
        new_options(temp.path(), Mode::Creator, ApprovalMode::Auto, vec![erased]);
    let (reviewer, _, seen) = review_recorder(ReviewDecision::Deny, "no", None);
    options.review_command = Some(reviewer);
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "bash",
            args(json!({"command": "ls"})),
            "corr-41",
            None,
            Some("call-41"),
        )
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap()[0].risk.rule, "custom-rule");
    assert_eq!(seen.lock().unwrap()[0].risk.level, Risk::High);
    assert!(events.events().iter().any(|event| matches!(
        event,
        Event::ApprovalRequested { payload }
            if payload.reason.contains("high risk") && payload.reason.contains("custom-rule")
    )));
}

#[tokio::test]
async fn event_sink_failure_returns_err_instead_of_tool_result() {
    let temp = TempDir::new().unwrap();
    let (erased, _) = tool_arc(TestTool::echo("echo"));
    let events: Arc<dyn PipelineEventSink> = Arc::new(FailingEventSink);
    let snapshots = Arc::new(TestSnapshotStore::default());
    let options = PipelineOptions::new(
        "session-1",
        temp.path(),
        Mode::Creator,
        ApprovalMode::Yolo,
        events,
        snapshots,
        vec![erased],
    );
    let pipeline = ToolPipeline::new(options);
    let error = pipeline
        .run(
            "echo",
            args(json!({"text": "hi"})),
            "corr-42",
            None,
            Some("call-42"),
        )
        .await
        .unwrap_err();
    assert_eq!(error, "sink down");
}

#[tokio::test]
async fn missing_snapshot_target_cleans_temporaries_and_fails() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).await.unwrap();
    fs::write(root.join("a.txt"), "old").await.unwrap();
    let (erased, _) = tool_arc(TestTool::write("write"));
    let (options, _, snapshots) =
        new_options(&root, Mode::Creator, ApprovalMode::Yolo, vec![erased]);
    let pipeline = ToolPipeline::new(options);
    pipeline
        .run(
            "write",
            args(json!({"path": "a.txt", "content": "new"})),
            "corr-43",
            None,
            Some("call-43"),
        )
        .await
        .unwrap();
    // Remove the before object from the store: rollback must fail during preflight without temp leak.
    snapshots.state.lock().unwrap().objects.clear();
    let error = pipeline.rollback_step(false).await.unwrap_err();
    assert!(error.contains("unknown snapshot object"));
    assert_eq!(fs::read_to_string(root.join("a.txt")).await.unwrap(), "new");
    assert_no_rollback_temps(&root);
}
