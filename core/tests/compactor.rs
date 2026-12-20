use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moros_core::compaction::{
    CompactionEventFuture, CompactionEventSink, CompactionOptions, CompactionResult,
    ContextCompactor, SummaryGenerator,
};
use moros_core::events::{CompactionDonePayload, CompactionStartPayload, ErrorPayload, Event};
use moros_core::llm::{CanonicalMessage, CanonicalToolCall, UserContent};
use tokio_util::sync::CancellationToken;

const DROPPED_SUMMARY: &str = "Earlier messages were dropped to fit the context window.";

#[derive(Default)]
struct RecordingSink {
    events: Mutex<Vec<Event>>,
    fail_index: Option<usize>,
}

impl RecordingSink {
    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }
}

impl CompactionEventSink for RecordingSink {
    fn append<'a>(&'a self, event: Event) -> CompactionEventFuture<'a> {
        let result = {
            let mut events = self.events.lock().unwrap();
            let index = events.len();
            if self.fail_index == Some(index) {
                Err(format!("append {index} failed"))
            } else {
                events.push(event);
                Ok(())
            }
        };
        Box::pin(async move { result })
    }
}

struct RecordingSummary {
    result: Result<String, String>,
    calls: Mutex<Vec<(Vec<CanonicalMessage>, Option<CancellationToken>)>>,
}

impl RecordingSummary {
    fn ok(text: &str) -> Arc<Self> {
        Arc::new(Self {
            result: Ok(text.to_owned()),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn err(message: &str) -> Arc<Self> {
        Arc::new(Self {
            result: Err(message.to_owned()),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn calls(&self) -> Vec<(Vec<CanonicalMessage>, Option<CancellationToken>)> {
        self.calls.lock().unwrap().clone()
    }
}

impl SummaryGenerator for RecordingSummary {
    fn summarize<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        signal: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>> {
        self.calls.lock().unwrap().push((messages.to_vec(), signal));
        let result = self.result.clone();
        Box::pin(async move { result })
    }
}

struct GateSummary {
    calls: Mutex<Vec<(Vec<CanonicalMessage>, Option<CancellationToken>)>>,
}

impl GateSummary {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
        })
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn last_signal(&self) -> Option<CancellationToken> {
        self.calls
            .lock()
            .unwrap()
            .last()
            .and_then(|(_, signal)| signal.clone())
    }
}

impl SummaryGenerator for GateSummary {
    fn summarize<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        signal: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>> {
        self.calls
            .lock()
            .unwrap()
            .push((messages.to_vec(), signal.clone()));
        Box::pin(async move {
            match signal {
                Some(token) => {
                    token.cancelled().await;
                    Err("summary cancelled".to_owned())
                }
                None => std::future::pending::<Result<String, String>>().await,
            }
        })
    }
}

fn options(compact_at: f64, keep_recent: f64, summary_timeout_sec: f64) -> CompactionOptions {
    CompactionOptions {
        compact_at,
        keep_recent,
        summary_timeout_sec,
    }
}

fn user_text(chars: usize, ch: char) -> CanonicalMessage {
    CanonicalMessage::User {
        content: UserContent::Text(ch.to_string().repeat(chars)),
    }
}

fn assistant_text(chars: usize, ch: char) -> CanonicalMessage {
    CanonicalMessage::Assistant {
        content: ch.to_string().repeat(chars),
        tool_calls: None,
    }
}

fn assistant_with_calls(content: &str, calls: Vec<CanonicalToolCall>) -> CanonicalMessage {
    CanonicalMessage::Assistant {
        content: content.to_owned(),
        tool_calls: Some(calls),
    }
}

fn tool_call(id: &str, name: &str) -> CanonicalToolCall {
    CanonicalToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments: serde_json::Map::new(),
        item_id: None,
    }
}

fn tool_result(id: &str, chars: usize, ch: char) -> CanonicalMessage {
    CanonicalMessage::Tool {
        tool_call_id: id.to_owned(),
        content: ch.to_string().repeat(chars),
        is_error: None,
    }
}

fn expect_start(event: &Event, expected_count: u64) -> &CompactionStartPayload {
    match event {
        Event::CompactionStart { payload } => {
            assert_eq!(payload.message_count, expected_count);
            payload
        }
        other => panic!("expected compaction.start, got {other:?}"),
    }
}

fn expect_done(event: &Event) -> &CompactionDonePayload {
    match event {
        Event::CompactionDone { payload } => payload,
        other => panic!("expected compaction.done, got {other:?}"),
    }
}

fn expect_error(event: &Event) -> &ErrorPayload {
    match event {
        Event::Error { payload } => payload,
        other => panic!("expected error event, got {other:?}"),
    }
}

fn assert_unchanged(result: &CompactionResult, messages: &[CanonicalMessage]) {
    assert_eq!(
        result,
        &CompactionResult {
            messages: messages.to_vec(),
            compacted: false,
            seqs: None,
            tokens_before: None,
            tokens_after: None,
            covered: None,
            from_seq: None,
            to_seq: None,
            summary_chars: None,
            degraded: false,
        }
    );
}

#[tokio::test]
async fn compacts_old_messages_and_returns_aligned_seqs_and_events() {
    let generator = RecordingSummary::ok("summary");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.0), generator.clone(), sink.clone());
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let result = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap();

    assert!(result.compacted);
    assert_eq!(result.messages.len(), 2);
    assert_eq!(
        result.messages[0],
        CanonicalMessage::System {
            content: "Earlier conversation summary:\nsummary".to_owned()
        }
    );
    assert_eq!(result.messages[1], assistant_text(100, 'b'));
    assert_eq!(result.seqs, Some(vec![1, 2]));
    assert_eq!(result.tokens_before, Some(50));
    assert_eq!(result.tokens_after, Some(35));
    assert_eq!(result.covered, Some(1));
    assert_eq!(result.from_seq, Some(1));
    assert_eq!(result.to_seq, Some(1));
    assert_eq!(result.summary_chars, Some(7));
    assert!(!result.degraded);

    let calls = generator.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, vec![user_text(100, 'a')]);
    assert_eq!(calls[0].1, None);

    let events = sink.events();
    assert_eq!(events.len(), 2);
    expect_start(&events[0], 2);
    let done = expect_done(&events[1]);
    assert_eq!(done.from_seq, 1);
    assert_eq!(done.to_seq, 1);
    assert_eq!(done.summary_chars, 7);
    assert_eq!(done.compacted_tokens, Some(25));
    assert_eq!(done.summary, "summary");
}

#[tokio::test]
async fn degrades_on_summary_failure_and_keeps_recent_tail() {
    let generator = RecordingSummary::err("summary failed");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.0), generator.clone(), sink.clone());
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let result = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap();

    assert!(result.compacted);
    assert!(result.degraded);
    assert_eq!(result.messages, vec![assistant_text(100, 'b')]);
    assert_eq!(result.seqs, Some(vec![2]));
    assert_eq!(result.tokens_before, Some(50));
    assert_eq!(result.tokens_after, Some(25));
    assert_eq!(result.covered, Some(1));
    assert_eq!(result.from_seq, Some(1));
    assert_eq!(result.to_seq, Some(1));
    assert_eq!(result.summary_chars, Some(DROPPED_SUMMARY.len() as u64));

    let events = sink.events();
    assert_eq!(events.len(), 3);
    expect_start(&events[0], 2);
    let error = expect_error(&events[1]);
    assert_eq!(error.kind, "compaction");
    assert_eq!(error.message, "summary failed");
    assert!(error.recoverable);
    assert_eq!(error.status, None);
    assert_eq!(error.error_type, None);
    let done = expect_done(&events[2]);
    assert_eq!(done.summary, DROPPED_SUMMARY);
    assert_eq!(done.summary_chars, DROPPED_SUMMARY.len() as u64);
    assert_eq!(done.compacted_tokens, Some(25));
    assert_eq!(done.from_seq, 1);
    assert_eq!(done.to_seq, 1);
}

#[tokio::test]
async fn returns_unchanged_when_compaction_disabled_or_below_threshold() {
    let generator = RecordingSummary::ok("unused");
    let sink = Arc::new(RecordingSink::default());
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let disabled = ContextCompactor::new(options(0.0, 0.5, 0.0), generator.clone(), sink.clone());
    let result = disabled
        .compact(&messages, 100, None, &[1, 2], false)
        .await
        .unwrap();
    assert_unchanged(&result, &messages);

    let zero_window =
        ContextCompactor::new(options(0.5, 0.5, 0.0), generator.clone(), sink.clone());
    let result = zero_window
        .compact(&messages, 0, None, &[1, 2], true)
        .await
        .unwrap();
    assert_unchanged(&result, &messages);

    let below_threshold =
        ContextCompactor::new(options(0.5, 0.5, 0.0), generator.clone(), sink.clone());
    // 25 + 25 = 50 tokens，阈值 100 * 0.5 = 50 时不算低于阈值，用 102 检验低于阈值。
    let result = below_threshold
        .compact(&messages, 102, None, &[1, 2], false)
        .await
        .unwrap();
    assert_unchanged(&result, &messages);

    assert_eq!(generator.call_count(), 0);
    assert!(sink.events().is_empty());
}

#[tokio::test]
async fn triggers_at_exact_threshold_without_force() {
    let generator = RecordingSummary::ok("summary");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.25, 0.0), generator.clone(), sink.clone());
    // 6 + 4 + 10 = 20 tokens；阈值 40 * 0.5 = 20，刚好达到阈值即压缩；keepTokens=10，
    // 末条消息本身就有 10 tokens，切点落在索引 2。
    let messages = vec![
        user_text(24, 'a'),
        assistant_text(16, 'b'),
        user_text(40, 'c'),
    ];

    let result = compactor
        .compact(&messages, 40, None, &[1, 2, 3], false)
        .await
        .unwrap();

    assert!(result.compacted);
    assert!(!result.degraded);
    assert_eq!(result.messages.len(), 2);
    assert_eq!(result.messages[1], user_text(40, 'c'));
    assert_eq!(result.seqs, Some(vec![2, 3]));
    assert_eq!(result.covered, Some(2));
    let calls = generator.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        vec![user_text(24, 'a'), assistant_text(16, 'b')]
    );
    assert_eq!(calls[0].1, None);
}

#[tokio::test]
async fn returns_unchanged_when_keep_budget_covers_all_messages_or_only_tool_head() {
    let generator = RecordingSummary::ok("unused");
    let sink = Arc::new(RecordingSink::default());

    let covers_all = ContextCompactor::new(options(0.5, 1.0, 0.0), generator.clone(), sink.clone());
    let messages = vec![user_text(24, 'a'), assistant_text(20, 'b')];
    let result = covers_all
        .compact(&messages, 100, None, &[1, 2], false)
        .await
        .unwrap();
    assert_unchanged(&result, &messages);

    let tool_tail = ContextCompactor::new(options(0.5, 0.1, 0.0), generator.clone(), sink.clone());
    let messages = vec![user_text(400, 'a'), tool_result("call_1", 400, 'c')];
    // 触发阈值（200 >= 50），但切点落在 tool 结果并一路回退到 0，整段不能压缩。
    let result = tool_tail
        .compact(&messages, 100, None, &[1, 2], false)
        .await
        .unwrap();
    assert_unchanged(&result, &messages);

    assert_eq!(generator.call_count(), 0);
    assert!(sink.events().is_empty());
}

#[tokio::test]
async fn keeps_assistant_tool_call_pair_when_cut_lands_on_tool_results() {
    let generator = RecordingSummary::ok("summary");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.25, 0.0), generator.clone(), sink.clone());
    let assistant = assistant_with_calls(
        "bbbb",
        vec![tool_call("call_1", "x"), tool_call("call_2", "y")],
    );
    let tool_one = tool_result("call_1", 120, 'c');
    let tool_two = tool_result("call_2", 240, 'd');
    let messages = vec![
        user_text(400, 'a'),
        assistant.clone(),
        tool_one.clone(),
        tool_two.clone(),
    ];

    let result = compactor
        .compact(&messages, 240, None, &[1, 2, 3, 4], false)
        .await
        .unwrap();

    assert!(result.compacted);
    assert_eq!(result.covered, Some(1));
    assert_eq!(result.messages.len(), 4);
    assert_eq!(result.messages[1], assistant);
    assert_eq!(result.messages[2], tool_one);
    assert_eq!(result.messages[3], tool_two);
    assert_eq!(result.seqs, Some(vec![1, 2, 3, 4]));
    let calls = generator.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, vec![user_text(400, 'a')]);
    let events = sink.events();
    expect_start(&events[0], 4);
    let done = expect_done(&events[1]);
    assert_eq!(done.compacted_tokens, Some(100));
    assert_eq!(done.from_seq, 1);
    assert_eq!(done.to_seq, 1);
}

#[tokio::test]
async fn maps_seqs_for_unordered_parallel_events_and_omits_unaligned_mapping() {
    let messages = vec![
        user_text(100, 'a'),
        assistant_text(100, 'b'),
        user_text(100, 'c'),
    ];

    let run = |seqs: Vec<u64>| {
        let generator = RecordingSummary::ok("summary");
        let sink = Arc::new(RecordingSink::default());
        let compactor = ContextCompactor::new(options(0.5, 0.25, 0.0), generator, sink.clone());
        let seqs_for_call = seqs;
        let local_messages = messages.clone();
        async move {
            let result = compactor
                .compact(&local_messages, 100, None, &seqs_for_call, false)
                .await
                .unwrap();
            (result, sink.events())
        }
    };

    // 前两条被压缩，区间最大 seq 为 9 而不是末条 seq 5；近期消息保留自己的 seq 2。
    let (result, events) = run(vec![9, 5, 2]).await;
    assert_eq!(result.seqs, Some(vec![9, 2]));
    assert_eq!(result.from_seq, Some(9));
    assert_eq!(result.to_seq, Some(9));
    let done = expect_done(&events[1]);
    assert_eq!(done.from_seq, 9);
    assert_eq!(done.to_seq, 9);

    // 与 messages 不等长的映射不返回 seqs，避免错位写入。
    let (result, events) = run(vec![7]).await;
    assert_eq!(result.seqs, None);
    assert_eq!(result.from_seq, Some(7));
    assert_eq!(result.to_seq, Some(7));
    let done = expect_done(&events[1]);
    assert_eq!(done.from_seq, 7);
    assert_eq!(done.to_seq, 7);

    let (result, events) = run(vec![]).await;
    assert_eq!(result.seqs, None);
    assert_eq!(result.from_seq, Some(0));
    assert_eq!(result.to_seq, Some(0));
    let done = expect_done(&events[1]);
    assert_eq!(done.from_seq, 0);
    assert_eq!(done.to_seq, 0);
}

#[tokio::test]
async fn trims_summary_with_js_whitespace_and_uses_utf16_summary_chars() {
    let generator = RecordingSummary::ok("\u{feff}😀\u{feff}");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.0), generator, sink.clone());
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let result = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap();

    assert!(!result.degraded);
    assert_eq!(
        result.messages[0],
        CanonicalMessage::System {
            content: "Earlier conversation summary:\n😀".to_owned()
        }
    );
    assert_eq!(result.summary_chars, Some(2));
    let events = sink.events();
    let done = expect_done(&events[1]);
    assert_eq!(done.summary, "😀");
    assert_eq!(done.summary_chars, 2);
}

#[tokio::test]
async fn degrades_on_whitespace_only_summary_without_error_event() {
    let generator = RecordingSummary::ok("\u{feff} \n\t");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.0), generator, sink.clone());
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let result = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap();

    assert!(result.compacted);
    assert!(result.degraded);
    assert_eq!(result.messages, vec![assistant_text(100, 'b')]);
    assert_eq!(result.seqs, Some(vec![2]));
    let events = sink.events();
    assert_eq!(events.len(), 2);
    expect_start(&events[0], 2);
    let done = expect_done(&events[1]);
    assert_eq!(done.summary, DROPPED_SUMMARY);
    assert_eq!(done.summary_chars, DROPPED_SUMMARY.len() as u64);
}

#[tokio::test]
async fn degraded_fallback_drops_oldest_until_keep_budget_and_syncs_seqs() {
    let generator = RecordingSummary::err("summary failed");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.0), generator, sink.clone());
    // 50 + 20 + 10 = 80 >= 阈值 20；keepTokens=20：近期为 [20, 10]=30，降级需丢掉最旧 20。
    let messages = vec![user_text(200, 'a'), user_text(80, 'b'), user_text(40, 'c')];

    let result = compactor
        .compact(&messages, 40, None, &[11, 22, 33], false)
        .await
        .unwrap();

    assert!(result.compacted);
    assert!(result.degraded);
    assert_eq!(result.messages, vec![user_text(40, 'c')]);
    assert_eq!(result.seqs, Some(vec![33]));
    assert_eq!(result.covered, Some(1));
    assert_eq!(result.from_seq, Some(11));
    assert_eq!(result.to_seq, Some(11));
    assert_eq!(result.tokens_before, Some(80));
    assert_eq!(result.tokens_after, Some(10));
    let events = sink.events();
    assert_eq!(events.len(), 3);
    expect_error(&events[1]);
    let done = expect_done(&events[2]);
    assert_eq!(done.from_seq, 11);
    assert_eq!(done.to_seq, 11);
    assert_eq!(done.compacted_tokens, Some(50));
    assert_eq!(done.summary, DROPPED_SUMMARY);
}

#[tokio::test]
async fn degraded_fallback_drops_leading_tool_results_after_trimming() {
    let generator = RecordingSummary::err("summary failed");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.125, 0.0), generator, sink.clone());
    // 20 + 2 + 10 = 32 >= 阈值 20；keepTokens=5：切点落在 tool 结果并回退到 assistant；
    // 降级裁剪先丢 assistant，再清理开头的孤立 tool 结果。
    let messages = vec![
        user_text(80, 'a'),
        assistant_with_calls("bbbb", vec![tool_call("call_1", "x")]),
        tool_result("call_1", 40, 'c'),
    ];

    let result = compactor
        .compact(&messages, 40, None, &[100, 200, 300], false)
        .await
        .unwrap();

    assert!(result.compacted);
    assert!(result.degraded);
    assert!(result.messages.is_empty());
    assert_eq!(result.seqs, Some(vec![]));
    assert_eq!(result.tokens_after, Some(0));
    assert_eq!(result.covered, Some(1));
    let events = sink.events();
    assert_eq!(events.len(), 3);
    let done = expect_done(&events[2]);
    assert_eq!(done.summary, DROPPED_SUMMARY);
    assert_eq!(done.from_seq, 100);
    assert_eq!(done.to_seq, 100);
}

#[tokio::test]
async fn timeout_marks_degraded_and_cancels_generator_child_signal() {
    let generator = GateSummary::new();
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.02), generator.clone(), sink.clone());
    let external = CancellationToken::new();
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let result = tokio::time::timeout(
        Duration::from_secs(1),
        compactor.compact(&messages, 10, Some(external.clone()), &[1, 2], true),
    )
    .await
    .expect("timeout should settle promptly")
    .unwrap();

    assert!(result.compacted);
    assert!(result.degraded);
    assert_eq!(result.messages, vec![assistant_text(100, 'b')]);
    assert_eq!(result.seqs, Some(vec![2]));
    let events = sink.events();
    assert_eq!(events.len(), 3);
    expect_start(&events[0], 2);
    let error = expect_error(&events[1]);
    assert_eq!(error.kind, "compaction");
    assert_eq!(error.message, "Compaction summary timed out");
    assert!(error.recoverable);
    let done = expect_done(&events[2]);
    assert_eq!(done.summary, DROPPED_SUMMARY);

    assert_eq!(generator.call_count(), 1);
    let signal = generator
        .last_signal()
        .expect("timeout path should pass a signal");
    assert!(signal.is_cancelled());
    assert!(!external.is_cancelled());
}

#[tokio::test]
async fn event_append_failures_propagate_and_skip_remaining_work() {
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let start_generator = RecordingSummary::ok("unused");
    let start_sink = Arc::new(RecordingSink {
        fail_index: Some(0),
        ..Default::default()
    });
    let compactor = ContextCompactor::new(
        options(0.5, 0.5, 0.0),
        start_generator.clone(),
        start_sink.clone(),
    );
    let error = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap_err();
    assert_eq!(error, "append 0 failed");
    assert_eq!(start_generator.call_count(), 0);
    assert!(start_sink.events().is_empty());

    let error_generator = RecordingSummary::err("summary failed");
    let error_sink = Arc::new(RecordingSink {
        fail_index: Some(1),
        ..Default::default()
    });
    let compactor = ContextCompactor::new(
        options(0.5, 0.5, 0.0),
        error_generator.clone(),
        error_sink.clone(),
    );
    let error = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap_err();
    assert_eq!(error, "append 1 failed");
    assert_eq!(error_generator.call_count(), 1);
    assert_eq!(error_sink.events().len(), 1);

    let done_generator = RecordingSummary::ok("summary");
    let done_sink = Arc::new(RecordingSink {
        fail_index: Some(1),
        ..Default::default()
    });
    let compactor = ContextCompactor::new(
        options(0.5, 0.5, 0.0),
        done_generator.clone(),
        done_sink.clone(),
    );
    let error = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap_err();
    assert_eq!(error, "append 1 failed");
    assert_eq!(done_generator.call_count(), 1);
    let events = done_sink.events();
    assert_eq!(events.len(), 1);
    expect_start(&events[0], 2);
}

#[tokio::test]
async fn pre_cancelled_signal_aborts_without_events_or_generator_call() {
    let generator = RecordingSummary::ok("unused");
    let sink = Arc::new(RecordingSink::default());
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.0), generator.clone(), sink.clone());
    let token = CancellationToken::new();
    token.cancel();
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let error = compactor
        .compact(&messages, 10, Some(token), &[1, 2], true)
        .await
        .unwrap_err();

    assert_eq!(error, "Operation aborted");
    assert_eq!(generator.call_count(), 0);
    assert!(sink.events().is_empty());
}

#[tokio::test]
async fn external_cancellation_during_summary_aborts_without_done_event() {
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];
    for timeout_sec in [0.0, 5.0] {
        let generator = GateSummary::new();
        let sink = Arc::new(RecordingSink::default());
        let compactor = Arc::new(ContextCompactor::new(
            options(0.5, 0.5, timeout_sec),
            generator.clone(),
            sink.clone(),
        ));
        let token = CancellationToken::new();
        let task_compactor = compactor.clone();
        let task_messages = messages.clone();
        let task_token = token.clone();
        let handle = tokio::spawn(async move {
            task_compactor
                .compact(&task_messages, 10, Some(task_token), &[1, 2], true)
                .await
        });

        for _ in 0..200 {
            if generator.call_count() > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(generator.call_count(), 1);
        token.cancel();

        let result = tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("external cancellation should settle promptly")
            .unwrap();
        assert_eq!(result, Err("Operation aborted".to_owned()));
        let events = sink.events();
        assert_eq!(events.len(), 2);
        expect_start(&events[0], 2);
        let error = expect_error(&events[1]);
        assert_eq!(error.kind, "compaction");
        assert_eq!(error.message, "Operation aborted");
        assert!(error.recoverable);
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, Event::CompactionDone { .. }))
        );
        let signal = generator
            .last_signal()
            .expect("generator should receive signal");
        assert!(signal.is_cancelled());
    }
}

#[tokio::test]
async fn closure_event_sink_implements_trait() {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let sink_events = recorded.clone();
    let sink: Arc<dyn CompactionEventSink> = Arc::new(move |event: Event| {
        sink_events.lock().unwrap().push(event);
        let future: CompactionEventFuture<'static> = Box::pin(async { Ok(()) });
        future
    });
    let generator = RecordingSummary::ok("summary");
    let compactor = ContextCompactor::new(options(0.5, 0.5, 0.0), generator, sink);
    let messages = vec![user_text(100, 'a'), assistant_text(100, 'b')];

    let result = compactor
        .compact(&messages, 10, None, &[1, 2], true)
        .await
        .unwrap();

    assert!(result.compacted);
    let events = recorded.lock().unwrap();
    assert_eq!(events.len(), 2);
    expect_start(&events[0], 2);
    expect_done(&events[1]);
}
