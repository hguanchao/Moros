//! 提问协调：宿主/界面侧人工问卷挂起队列、快照查询、回答/跳过/超时/取消（原 `packages/core/src/harness/question-broker.ts`）。
//!
//! 本模块只负责“把结构化提问挂起并等待一次结果”，不做问题参数校验、答案完整性校验、
//! 事件落盘或 UI 草稿状态：`ask_user` 工具生成请求并消费结果，宿主 UI 消费 `pending()` 并回传答案，
//! 管线负责把 `question.asked` / `question.answered` 写入事件流。

use std::fmt;
use std::future::{Future, pending};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub use crate::events::{
    Question as QuestionItem, QuestionAnswer, QuestionOption, QuestionOutcome,
};

/// 默认自动超时毫秒数：60 秒（对齐原 TS `options.timeoutMs ?? 60_000`）；`0` 关闭。
pub const DEFAULT_QUESTION_TIMEOUT_MS: u64 = 60_000;

/// 模型向用户提出的结构化问题；选项由模型给，Other 由宿主运行时追加。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRequest {
    pub id: String,
    pub tool_call_id: String,
    pub questions: Vec<QuestionItem>,
}

/// 宿主返回的问卷结果；非 `answered` 结局的 `answers` 为空。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionResult {
    pub id: String,
    pub outcome: QuestionOutcome,
    pub answers: Vec<QuestionAnswer>,
}

/// 提问协调错误；`Display` 文案对齐原 TS 抛错，`Aborted` 为 broker 释放后的 fail-closed 结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionBrokerError {
    AlreadyPending(String),
    Aborted,
}

impl fmt::Display for QuestionBrokerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QuestionBrokerError::AlreadyPending(id) => {
                write!(formatter, "Question {id} is already pending")
            }
            QuestionBrokerError::Aborted => write!(formatter, "Question request was cancelled"),
        }
    }
}

impl std::error::Error for QuestionBrokerError {}

/// Broker 选项；`timeout_ms = 0` 关闭自动超时（桌面/CLI 由回合取消信号或显式回复收尾）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestionBrokerOptions {
    pub timeout_ms: u64,
}

impl Default for QuestionBrokerOptions {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_QUESTION_TIMEOUT_MS,
        }
    }
}

impl QuestionBrokerOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_timeout_ms(timeout_ms: u64) -> Self {
        Self { timeout_ms }
    }
}

/// 等待问卷结果的 future；`request` 调用时已同步入表，await 只等待结果。
pub type QuestionRequestFuture =
    Pin<Box<dyn Future<Output = Result<QuestionResult, QuestionBrokerError>> + Send + 'static>>;

struct PendingQuestion {
    request: Arc<QuestionRequest>,
    session_id: String,
    generation: u64,
    sender: Option<oneshot::Sender<QuestionResult>>,
    stop: CancellationToken,
}

impl Drop for PendingQuestion {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct State {
    pending: Vec<PendingQuestion>,
    next_generation: u64,
}

impl State {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
            next_generation: 1,
        }
    }
}

struct Inner {
    state: Mutex<State>,
    timeout_ms: u64,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn remove_where(
        &self,
        predicate: impl Fn(&PendingQuestion) -> bool,
    ) -> Option<PendingQuestion> {
        let mut state = self.lock();
        let index = state.pending.iter().position(predicate)?;
        Some(state.pending.remove(index))
    }

    fn complete_removed(
        &self,
        mut entry: PendingQuestion,
        outcome: QuestionOutcome,
        answers: Vec<QuestionAnswer>,
    ) {
        let id = entry.request.id.clone();
        let sender = entry.sender.take();
        entry.stop.cancel();
        drop(entry);
        if let Some(sender) = sender {
            let _ = sender.send(QuestionResult {
                id,
                outcome,
                answers,
            });
        }
    }

    fn finish_id(&self, id: &str, outcome: QuestionOutcome, answers: Vec<QuestionAnswer>) -> bool {
        let Some(entry) = self.remove_where(|entry| entry.request.id == id) else {
            return false;
        };
        self.complete_removed(entry, outcome, answers);
        true
    }

    fn finish_identity(
        &self,
        id: &str,
        generation: u64,
        outcome: QuestionOutcome,
        answers: Vec<QuestionAnswer>,
    ) -> bool {
        let Some(entry) =
            self.remove_where(|entry| entry.request.id == id && entry.generation == generation)
        else {
            return false;
        };
        self.complete_removed(entry, outcome, answers);
        true
    }

    fn discard_identity(&self, id: &str, generation: u64) {
        let mut state = self.lock();
        if let Some(index) = state
            .pending
            .iter()
            .position(|entry| entry.request.id == id && entry.generation == generation)
        {
            drop(state.pending.remove(index));
        }
    }
}

fn ready_future(result: Result<QuestionResult, QuestionBrokerError>) -> QuestionRequestFuture {
    Box::pin(async move { result })
}

/// 请求 future 被丢弃时的兜底清理；只持 `Weak`，不阻止 broker 释放。
struct PendingRequestGuard {
    inner: Option<Weak<Inner>>,
    id: String,
    generation: u64,
}

impl PendingRequestGuard {
    fn disarm(&mut self) {
        self.inner = None;
    }
}

impl Drop for PendingRequestGuard {
    fn drop(&mut self) {
        if let Some(weak) = self.inner.take()
            && let Some(inner) = weak.upgrade()
        {
            inner.discard_identity(&self.id, self.generation);
        }
    }
}

fn spawn_waiter(
    inner: Weak<Inner>,
    id: String,
    generation: u64,
    timeout_ms: u64,
    signal: Option<CancellationToken>,
    stop: CancellationToken,
) {
    tokio::spawn(async move {
        let timeout = async move {
            if timeout_ms > 0 {
                tokio::time::sleep(Duration::from_millis(timeout_ms)).await;
            } else {
                pending::<()>().await;
            }
        };
        let cancelled = async move {
            match signal {
                Some(token) => token.cancelled().await,
                None => pending::<()>().await,
            }
        };
        tokio::pin!(timeout);
        tokio::pin!(cancelled);
        tokio::select! {
            _ = &mut timeout => {
                if let Some(inner) = inner.upgrade() {
                    inner.finish_identity(&id, generation, QuestionOutcome::Timeout, Vec::new());
                }
            }
            _ = &mut cancelled => {
                if let Some(inner) = inner.upgrade() {
                    inner.finish_identity(&id, generation, QuestionOutcome::Declined, Vec::new());
                }
            }
            _ = stop.cancelled() => {}
        }
    });
}

/// 宿主侧结构化提问协调器；克隆代价仅为 `Arc` 引用计数增加。
#[derive(Clone)]
pub struct QuestionBroker {
    inner: Arc<Inner>,
}

impl Default for QuestionBroker {
    fn default() -> Self {
        Self::new(QuestionBrokerOptions::default())
    }
}

impl QuestionBroker {
    pub fn new(options: QuestionBrokerOptions) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State::new()),
                timeout_ms: options.timeout_ms,
            }),
        }
    }

    /// 同步登记挂起提问并返回等待结果的 future。
    ///
    /// 重复 id 返回立即失败的 future（优先于已取消信号检查，不占槽位）；已取消信号返回立即
    /// `declined` 的 future 且不入表；broker 被释放时等待方收到 `Aborted`。
    pub fn request(
        &self,
        request: QuestionRequest,
        signal: Option<CancellationToken>,
        session_id: Option<&str>,
    ) -> QuestionRequestFuture {
        let id = request.id.clone();
        let (sender, receiver) = oneshot::channel();
        let (generation, stop) = {
            let mut state = self.inner.lock();
            if state.pending.iter().any(|entry| entry.request.id == id) {
                return ready_future(Err(QuestionBrokerError::AlreadyPending(id)));
            }
            if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
                return ready_future(Ok(QuestionResult {
                    id,
                    outcome: QuestionOutcome::Declined,
                    answers: Vec::new(),
                }));
            }
            let generation = state.next_generation;
            state.next_generation += 1;
            let stop = CancellationToken::new();
            state.pending.push(PendingQuestion {
                request: Arc::new(request),
                session_id: session_id.unwrap_or_default().to_owned(),
                generation,
                sender: Some(sender),
                stop: stop.clone(),
            });
            (generation, stop)
        };
        if self.inner.timeout_ms > 0 || signal.is_some() {
            spawn_waiter(
                Arc::downgrade(&self.inner),
                id.clone(),
                generation,
                self.inner.timeout_ms,
                signal,
                stop,
            );
        }
        let guard = PendingRequestGuard {
            inner: Some(Arc::downgrade(&self.inner)),
            id,
            generation,
        };
        Box::pin(async move {
            let mut guard = guard;
            let result = receiver.await;
            guard.disarm();
            match result {
                Ok(result) => Ok(result),
                Err(_) => Err(QuestionBrokerError::Aborted),
            }
        })
    }

    /// 最新（最后插入）的挂起提问。
    pub fn pending(&self) -> Option<Arc<QuestionRequest>> {
        self.inner
            .lock()
            .pending
            .last()
            .map(|entry| Arc::clone(&entry.request))
    }

    /// 按插入顺序返回全部挂起提问。
    pub fn pending_all(&self) -> Vec<Arc<QuestionRequest>> {
        self.inner
            .lock()
            .pending
            .iter()
            .map(|entry| Arc::clone(&entry.request))
            .collect()
    }

    /// 最新挂起提问的请求 id（字符串，不是显示序号）。
    pub fn pending_id(&self) -> Option<String> {
        self.inner
            .lock()
            .pending
            .last()
            .map(|entry| entry.request.id.clone())
    }

    /// 以 `answered` 回传答案并清掉挂起项；缺失或已结算 id 静默忽略。
    pub fn respond(&self, id: &str, answers: Vec<QuestionAnswer>) {
        let _ = self.inner.finish_id(id, QuestionOutcome::Answered, answers);
    }

    /// 以 `declined` 跳过提问并清掉挂起项；缺失或已结算 id 静默忽略。
    pub fn decline(&self, id: &str) {
        let _ = self
            .inner
            .finish_id(id, QuestionOutcome::Declined, Vec::new());
    }

    /// 会话中止时以 `declined` 清掉该会话全部挂起提问，按插入顺序结算，不影响其它会话。
    pub fn cancel_session(&self, session_id: &str) {
        let removed = {
            let mut state = self.inner.lock();
            let mut removed = Vec::new();
            let mut index = 0;
            while index < state.pending.len() {
                if state.pending[index].session_id == session_id {
                    removed.push(state.pending.remove(index));
                } else {
                    index += 1;
                }
            }
            removed
        };
        for entry in removed {
            self.inner
                .complete_removed(entry, QuestionOutcome::Declined, Vec::new());
        }
    }
}

/// 建立提问协调器。
pub fn create_question_broker(options: QuestionBrokerOptions) -> QuestionBroker {
    QuestionBroker::new(options)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample_request() -> QuestionRequest {
        QuestionRequest {
            id: "q1".to_owned(),
            tool_call_id: "call-q1".to_owned(),
            questions: vec![QuestionItem {
                header: "方案".to_owned(),
                question: "用哪种方案？".to_owned(),
                options: vec![
                    QuestionOption {
                        label: "A".to_owned(),
                        description: Some("简洁".to_owned()),
                    },
                    QuestionOption {
                        label: "B".to_owned(),
                        description: None,
                    },
                ],
                multi_select: false,
            }],
        }
    }

    #[test]
    fn default_options_and_errors_match_ts_contract() {
        assert_eq!(DEFAULT_QUESTION_TIMEOUT_MS, 60_000);
        assert_eq!(
            QuestionBrokerOptions::default().timeout_ms,
            DEFAULT_QUESTION_TIMEOUT_MS
        );
        assert_eq!(
            QuestionBrokerOptions::new(),
            QuestionBrokerOptions::default()
        );
        assert_eq!(QuestionBrokerOptions::with_timeout_ms(0).timeout_ms, 0);

        let broker = QuestionBroker::default();
        assert!(broker.pending().is_none());
        assert!(broker.pending_all().is_empty());
        assert_eq!(broker.pending_id(), None);
        broker.respond("missing", Vec::new());
        broker.decline("missing");
        broker.cancel_session("missing");
        assert!(broker.pending_all().is_empty());

        assert_eq!(
            QuestionBrokerError::AlreadyPending("q1".to_owned()).to_string(),
            "Question q1 is already pending"
        );
        assert_eq!(
            QuestionBrokerError::Aborted.to_string(),
            "Question request was cancelled"
        );
    }

    #[test]
    fn question_types_serde_match_ts_camel_case_wire_names() {
        let request = sample_request();
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({
                "id": "q1",
                "toolCallId": "call-q1",
                "questions": [{
                    "header": "方案",
                    "question": "用哪种方案？",
                    "options": [
                        {"label": "A", "description": "简洁"},
                        {"label": "B"}
                    ],
                    "multiSelect": false
                }]
            })
        );
        let decoded: QuestionRequest = serde_json::from_value(json!({
            "id": "q1",
            "toolCallId": "call-q1",
            "questions": [{
                "header": "方案",
                "question": "用哪种方案？",
                "options": [{"label": "A", "description": "简洁"}, {"label": "B"}],
                "multiSelect": false
            }]
        }))
        .unwrap();
        assert_eq!(decoded, request);

        let result = QuestionResult {
            id: "q1".to_owned(),
            outcome: QuestionOutcome::Answered,
            answers: vec![
                QuestionAnswer {
                    question: "用哪种方案？".to_owned(),
                    selected: vec!["A".to_owned(), "Other".to_owned()],
                    custom: Some("或者 C".to_owned()),
                },
                QuestionAnswer {
                    question: "第二题？".to_owned(),
                    selected: vec!["B".to_owned()],
                    custom: None,
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({
                "id": "q1",
                "outcome": "answered",
                "answers": [
                    {"question": "用哪种方案？", "selected": ["A", "Other"], "custom": "或者 C"},
                    {"question": "第二题？", "selected": ["B"]}
                ]
            })
        );
        let decoded: QuestionResult = serde_json::from_value(json!({
            "id": "q1",
            "outcome": "declined",
            "answers": []
        }))
        .unwrap();
        assert_eq!(decoded.outcome, QuestionOutcome::Declined);
        assert!(decoded.answers.is_empty());
    }

    #[test]
    fn pending_entry_drop_cancels_stop_token_and_drops_sender() {
        let stop = CancellationToken::new();
        let stop_probe = stop.clone();
        let (sender, receiver) = oneshot::channel();
        let entry = PendingQuestion {
            request: Arc::new(sample_request()),
            session_id: "s1".to_owned(),
            generation: 1,
            sender: Some(sender),
            stop,
        };
        assert!(!stop_probe.is_cancelled());
        drop(entry);
        assert!(stop_probe.is_cancelled());
        assert!(receiver.blocking_recv().is_err());
    }

    #[test]
    fn question_outcomes_serialize_snake_case_including_no_ui() {
        for (outcome, wire) in [
            (QuestionOutcome::Answered, "answered"),
            (QuestionOutcome::Declined, "declined"),
            (QuestionOutcome::Timeout, "timeout"),
            (QuestionOutcome::NoUi, "no_ui"),
        ] {
            assert_eq!(
                serde_json::to_string(&outcome).unwrap(),
                format!("\"{wire}\"")
            );
            assert_eq!(
                serde_json::from_str::<QuestionOutcome>(&format!("\"{wire}\"")).unwrap(),
                outcome
            );
        }
    }
}
