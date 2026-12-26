//! 审批协调：宿主/界面侧的人工审批挂起队列、单卡快照、订阅与超时取消（原 `packages/core/src/harness/approval-broker.ts`）。
//!
//! 本模块只负责“把请求挂起并等待一次决定”，不做策略求值、风险分级或工具执行：
//! 调用方先按 `policy`/`risk`/`review`/`hooks` 判定是否需要人工审批，再把 `ApprovalRequest` 交给 broker；
//! `allow-session` 的会话放行缓存由后续管线按 `approval_scope` 维护，本模块不保存永久规则。

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::approval_scope::approval_scope;
use super::risk::RiskLevel;

/// 默认自动拒绝等待时间：120 秒（对齐原 TS `timeoutMs ?? 120_000`）。
pub const DEFAULT_APPROVAL_TIMEOUT_MS: u64 = 120_000;

/// 审批卡摘要中参数部分的最大 Unicode 标量数（对齐原 TS `firstLine(..., 120)`）。
const SUMMARY_LIMIT: usize = 120;

/// 一次人工审批请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool: String,
    pub args: Value,
    pub reason: String,
    pub risk: RiskLevel,
}

/// 审批卡展示模型；`summary`/`preview`/`preview_label`/`save_short` 保持可选以对齐 TS 接口契约。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPrompt {
    pub tool: String,
    pub risk: RiskLevel,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_short: Option<String>,
}

/// 管线消费的审批决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalDecision {
    #[serde(rename = "allow")]
    Allow,
    #[serde(rename = "deny")]
    Deny,
    #[serde(rename = "allow-session")]
    AllowSession,
}

/// 界面按钮语义：一次允许 / 本会话记住（映射为 `allow-session`） / 拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalAnswer {
    Once,
    Always,
    Deny,
}

impl From<ApprovalAnswer> for ApprovalDecision {
    fn from(answer: ApprovalAnswer) -> Self {
        match answer {
            ApprovalAnswer::Once => ApprovalDecision::Allow,
            ApprovalAnswer::Always => ApprovalDecision::AllowSession,
            ApprovalAnswer::Deny => ApprovalDecision::Deny,
        }
    }
}

/// 审批协调错误；`Display` 文案对齐原 TS 抛错。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalBrokerError {
    AlreadyPending(String),
    NoLongerPending(String),
    Aborted,
}

impl fmt::Display for ApprovalBrokerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApprovalBrokerError::AlreadyPending(id) => {
                write!(formatter, "Approval {id} is already pending")
            }
            ApprovalBrokerError::NoLongerPending(id) => {
                write!(formatter, "Approval {id} is no longer pending")
            }
            ApprovalBrokerError::Aborted => write!(formatter, "Approval request was cancelled"),
        }
    }
}

impl std::error::Error for ApprovalBrokerError {}

/// Broker 选项；`timeout_ms = 0` 关闭自动拒绝（桌面端由回合取消信号收尾）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalBrokerOptions {
    pub timeout_ms: u64,
}

impl Default for ApprovalBrokerOptions {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_APPROVAL_TIMEOUT_MS,
        }
    }
}

impl ApprovalBrokerOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_timeout_ms(timeout_ms: u64) -> Self {
        Self { timeout_ms }
    }
}

type RequestResult = Result<ApprovalDecision, ApprovalBrokerError>;
type Listener = Arc<dyn Fn(Option<Arc<ApprovalRequest>>) + Send + Sync>;

/// 等待人工审批决定的 future；`request` 调用时已同步入队，await 只等待结果。
pub type ApprovalRequestFuture =
    Pin<Box<dyn Future<Output = Result<ApprovalDecision, ApprovalBrokerError>> + Send + 'static>>;

struct PendingApproval {
    request: Arc<ApprovalRequest>,
    session_id: String,
    prompt: Arc<ApprovalPrompt>,
    display_id: u64,
    sender: Option<oneshot::Sender<RequestResult>>,
    stop: CancellationToken,
}

impl Drop for PendingApproval {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

enum Notification {
    Broadcast {
        listener_ids: Vec<u64>,
        request: Option<Arc<ApprovalRequest>>,
    },
    Direct {
        listener_id: u64,
        request: Option<Arc<ApprovalRequest>>,
    },
}

struct State {
    pending: Vec<PendingApproval>,
    next_display_id: u64,
    listeners: Vec<(u64, Listener)>,
    next_listener_id: u64,
    notifications: VecDeque<Notification>,
    delivering: bool,
}

impl State {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
            next_display_id: 1,
            listeners: Vec::new(),
            next_listener_id: 1,
            notifications: VecDeque::new(),
            delivering: false,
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

    fn drain_notifications(&self) {
        struct DeliveryGuard<'a> {
            inner: &'a Inner,
            active: bool,
        }

        impl Drop for DeliveryGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    self.inner.lock().delivering = false;
                }
            }
        }

        let mut guard = DeliveryGuard {
            inner: self,
            active: true,
        };
        loop {
            let work = {
                let mut state = self.lock();
                let Some(notification) = state.notifications.pop_front() else {
                    state.delivering = false;
                    guard.active = false;
                    return;
                };
                match notification {
                    Notification::Broadcast {
                        listener_ids,
                        request,
                    } => {
                        let mut work = Vec::with_capacity(listener_ids.len());
                        for listener_id in listener_ids {
                            if let Some((_, listener)) =
                                state.listeners.iter().find(|(id, _)| *id == listener_id)
                            {
                                work.push((Arc::clone(listener), request.clone()));
                            }
                        }
                        work
                    }
                    Notification::Direct {
                        listener_id,
                        request,
                    } => state
                        .listeners
                        .iter()
                        .find(|(id, _)| *id == listener_id)
                        .map(|(_, listener)| vec![(Arc::clone(listener), request)])
                        .unwrap_or_default(),
                }
            };
            for (listener, request) in work {
                listener(request);
            }
        }
    }

    fn complete_removed(
        &self,
        mut entry: PendingApproval,
        result: Option<RequestResult>,
        should_drain: bool,
    ) {
        let sender = entry.sender.take();
        entry.stop.cancel();
        drop(entry);
        if let (Some(sender), Some(result)) = (sender, result) {
            let _ = sender.send(result);
        }
        if should_drain {
            self.drain_notifications();
        }
    }

    fn remove_where(
        &self,
        predicate: impl Fn(&PendingApproval) -> bool,
    ) -> Option<(PendingApproval, bool)> {
        let mut state = self.lock();
        let index = state.pending.iter().position(predicate)?;
        Some(remove_index_locked(&mut state, index))
    }

    fn finish_pending(&self, id: &str, decision: ApprovalDecision) -> bool {
        let Some((entry, should_drain)) = self.remove_where(|entry| entry.request.id == id) else {
            return false;
        };
        self.complete_removed(entry, Some(Ok(decision)), should_drain);
        true
    }

    fn finish_pending_identity(
        &self,
        id: &str,
        display_id: u64,
        decision: ApprovalDecision,
    ) -> bool {
        let Some((entry, should_drain)) =
            self.remove_where(|entry| entry.request.id == id && entry.display_id == display_id)
        else {
            return false;
        };
        self.complete_removed(entry, Some(Ok(decision)), should_drain);
        true
    }

    fn abort_pending_identity(&self, id: &str, display_id: u64) -> bool {
        let Some((entry, should_drain)) =
            self.remove_where(|entry| entry.request.id == id && entry.display_id == display_id)
        else {
            return false;
        };
        self.complete_removed(entry, Some(Err(ApprovalBrokerError::Aborted)), should_drain);
        true
    }

    fn discard_pending(&self, id: &str, display_id: u64) {
        let Some((entry, should_drain)) =
            self.remove_where(|entry| entry.request.id == id && entry.display_id == display_id)
        else {
            return;
        };
        self.complete_removed(entry, None, should_drain);
    }
}

fn enqueue_broadcast_locked(state: &mut State) -> bool {
    if state.listeners.is_empty() {
        return false;
    }
    let request = state.pending.last().map(|entry| Arc::clone(&entry.request));
    let listener_ids = state.listeners.iter().map(|(id, _)| *id).collect();
    state.notifications.push_back(Notification::Broadcast {
        listener_ids,
        request,
    });
    true
}

fn begin_delivery_locked(state: &mut State, queued: bool) -> bool {
    if queued && !state.delivering {
        state.delivering = true;
        true
    } else {
        false
    }
}

fn remove_index_locked(state: &mut State, index: usize) -> (PendingApproval, bool) {
    let entry = state.pending.remove(index);
    let queued = enqueue_broadcast_locked(state);
    let should_drain = begin_delivery_locked(state, queued);
    (entry, should_drain)
}

fn ready_future(result: RequestResult) -> ApprovalRequestFuture {
    Box::pin(async move { result })
}

/// 请求 future 被丢弃时的兜底清理；只持 `Weak`，不阻止 broker 释放。
struct PendingRequestGuard {
    inner: Option<Weak<Inner>>,
    id: String,
    display_id: u64,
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
            inner.discard_pending(&self.id, self.display_id);
        }
    }
}

fn spawn_waiter(
    inner: Weak<Inner>,
    id: String,
    display_id: u64,
    timeout_ms: u64,
    signal: Option<CancellationToken>,
    stop: CancellationToken,
) {
    tokio::spawn(async move {
        let timeout = async move {
            if timeout_ms > 0 {
                tokio::time::sleep(Duration::from_millis(timeout_ms)).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let cancelled = async move {
            match signal {
                Some(token) => token.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(timeout);
        tokio::pin!(cancelled);
        tokio::select! {
            _ = &mut timeout => {
                if let Some(inner) = inner.upgrade() {
                    inner.finish_pending_identity(&id, display_id, ApprovalDecision::Deny);
                }
            }
            _ = &mut cancelled => {
                if let Some(inner) = inner.upgrade() {
                    inner.abort_pending_identity(&id, display_id);
                }
            }
            _ = stop.cancelled() => {}
        }
    });
}

fn first_line(text: &str, limit: usize) -> String {
    let line = text.split('\n').next().unwrap_or_default();
    let mut chars = line.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

/// 把审批请求映射为前端审批卡所需的统一提示结构（summary/preview/saveShort）。
pub fn approval_prompt(request: &ApprovalRequest) -> ApprovalPrompt {
    to_prompt(request)
}

fn to_prompt(request: &ApprovalRequest) -> ApprovalPrompt {
    let args = match &request.args {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    let summary_args = args.replace('\n', " ");
    ApprovalPrompt {
        tool: request.tool.clone(),
        risk: request.risk,
        detail: request.reason.clone(),
        summary: Some(format!(
            "{} · {}",
            request.tool,
            first_line(&summary_args, SUMMARY_LIMIT)
        )),
        preview: Some(args),
        preview_label: Some("Arguments".to_owned()),
        save_short: Some(approval_scope(&request.tool, &request.args).label),
    }
}

/// 宿主侧人工审批协调器；克隆代价仅为 `Arc` 引用计数增加。
#[derive(Clone)]
pub struct ApprovalBroker {
    inner: Arc<Inner>,
}

impl Default for ApprovalBroker {
    fn default() -> Self {
        Self::new(ApprovalBrokerOptions::default())
    }
}

impl ApprovalBroker {
    pub fn new(options: ApprovalBrokerOptions) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State::new()),
                timeout_ms: options.timeout_ms,
            }),
        }
    }

    /// 立刻挂起请求并返回等待决策的 future；重复 id 或已取消信号返回立即失败的 future。
    pub fn request(
        &self,
        request: ApprovalRequest,
        signal: Option<CancellationToken>,
        session_id: Option<&str>,
    ) -> ApprovalRequestFuture {
        let request_id = request.id.clone();
        let prompt = Arc::new(to_prompt(&request));
        let request = Arc::new(request);
        let (sender, receiver) = oneshot::channel();
        let (display_id, stop, should_drain) = {
            let mut state = self.inner.lock();
            if state
                .pending
                .iter()
                .any(|entry| entry.request.id == request_id)
            {
                return ready_future(Err(ApprovalBrokerError::AlreadyPending(request_id)));
            }
            if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
                return ready_future(Err(ApprovalBrokerError::Aborted));
            }
            let display_id = state.next_display_id;
            state.next_display_id += 1;
            let stop = CancellationToken::new();
            state.pending.push(PendingApproval {
                request,
                session_id: session_id.unwrap_or_default().to_owned(),
                prompt,
                display_id,
                sender: Some(sender),
                stop: stop.clone(),
            });
            let queued = enqueue_broadcast_locked(&mut state);
            let should_drain = begin_delivery_locked(&mut state, queued);
            (display_id, stop, should_drain)
        };
        if self.inner.timeout_ms > 0 || signal.is_some() {
            spawn_waiter(
                Arc::downgrade(&self.inner),
                request_id.clone(),
                display_id,
                self.inner.timeout_ms,
                signal,
                stop,
            );
        }
        if should_drain {
            self.inner.drain_notifications();
        }
        let inner = Arc::downgrade(&self.inner);
        let guard = PendingRequestGuard {
            inner: Some(inner),
            id: request_id,
            display_id,
        };
        Box::pin(async move {
            let mut guard = guard;
            let result = receiver.await.unwrap_or(Err(ApprovalBrokerError::Aborted));
            guard.disarm();
            result
        })
    }

    /// 最新（最后插入）的挂起请求。
    pub fn current(&self) -> Option<Arc<ApprovalRequest>> {
        self.inner
            .lock()
            .pending
            .last()
            .map(|entry| Arc::clone(&entry.request))
    }

    /// 最新挂起请求的审批卡展示模型。
    pub fn pending(&self) -> Option<Arc<ApprovalPrompt>> {
        self.inner
            .lock()
            .pending
            .last()
            .map(|entry| Arc::clone(&entry.prompt))
    }

    /// 按插入顺序返回所有挂起请求的展示模型。
    pub fn pending_all(&self) -> Vec<Arc<ApprovalPrompt>> {
        self.inner
            .lock()
            .pending
            .iter()
            .map(|entry| Arc::clone(&entry.prompt))
            .collect()
    }

    /// 最新挂起请求的显示序号（从 1 递增，不复用）。
    pub fn pending_id(&self) -> Option<u64> {
        self.inner
            .lock()
            .pending
            .last()
            .map(|entry| entry.display_id)
    }

    /// 订阅审批状态；立即收到当前最新请求（无挂起为 `None`），丢弃返回的订阅守卫即取消订阅。
    #[must_use = "dropping the subscription immediately unsubscribes"]
    pub fn subscribe(
        &self,
        listener: impl Fn(Option<Arc<ApprovalRequest>>) + Send + Sync + 'static,
    ) -> ApprovalSubscription {
        let listener: Listener = Arc::new(listener);
        let (listener_id, should_drain) = {
            let mut state = self.inner.lock();
            let listener_id = state.next_listener_id;
            state.next_listener_id += 1;
            state.listeners.push((listener_id, listener));
            let request = state.pending.last().map(|entry| Arc::clone(&entry.request));
            state.notifications.push_back(Notification::Direct {
                listener_id,
                request,
            });
            let should_drain = begin_delivery_locked(&mut state, true);
            (listener_id, should_drain)
        };
        if should_drain {
            self.inner.drain_notifications();
        }
        ApprovalSubscription {
            inner: Some(Arc::clone(&self.inner)),
            listener_id,
        }
    }

    /// 按请求 id 回传管线决定；不存在或已决时返回 `NoLongerPending`。
    pub fn respond(&self, id: &str, decision: ApprovalDecision) -> Result<(), ApprovalBrokerError> {
        if self.inner.finish_pending(id, decision) {
            Ok(())
        } else {
            Err(ApprovalBrokerError::NoLongerPending(id.to_owned()))
        }
    }

    /// 按界面按钮语义决议：`id` 为 `None` 取最新，否则按 `displayId` 精确查找；竞态缺失静默忽略。
    pub fn resolve(&self, answer: ApprovalAnswer, id: Option<u64>) {
        let decision: ApprovalDecision = answer.into();
        let removed = {
            let mut state = self.inner.lock();
            let index = match id {
                Some(display_id) => state
                    .pending
                    .iter()
                    .position(|entry| entry.display_id == display_id),
                None => state.pending.len().checked_sub(1),
            };
            let Some(index) = index else {
                return;
            };
            remove_index_locked(&mut state, index)
        };
        self.inner
            .complete_removed(removed.0, Some(Ok(decision)), removed.1);
    }

    /// 以 `deny` 结束当前所有挂起请求（按插入顺序）。
    pub fn deny_all(&self) {
        let ids = {
            let state = self.inner.lock();
            state
                .pending
                .iter()
                .map(|entry| entry.request.id.clone())
                .collect::<Vec<_>>()
        };
        for id in ids {
            self.inner.finish_pending(&id, ApprovalDecision::Deny);
        }
    }

    /// 只把指定会话当前挂起的请求以 `allow` 放行（不产生会话级永久放行规则）。
    pub fn allow_session(&self, session_id: &str) {
        let ids = {
            let state = self.inner.lock();
            state
                .pending
                .iter()
                .filter(|entry| entry.session_id == session_id)
                .map(|entry| entry.request.id.clone())
                .collect::<Vec<_>>()
        };
        for id in ids {
            self.inner.finish_pending(&id, ApprovalDecision::Allow);
        }
    }
}

/// 建立审批协调器。
pub fn create_approval_broker(options: ApprovalBrokerOptions) -> ApprovalBroker {
    ApprovalBroker::new(options)
}

/// 订阅守卫；`Drop` 时自动取消订阅。
#[must_use = "dropping the subscription immediately unsubscribes"]
pub struct ApprovalSubscription {
    inner: Option<Arc<Inner>>,
    listener_id: u64,
}

impl Drop for ApprovalSubscription {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            let mut state = inner.lock();
            if let Some(index) = state
                .listeners
                .iter()
                .position(|(id, _)| *id == self.listener_id)
            {
                state.listeners.remove(index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample_request(tool: &str, args: Value) -> ApprovalRequest {
        ApprovalRequest {
            id: "req-1".to_owned(),
            tool: tool.to_owned(),
            args,
            reason: "needs confirmation".to_owned(),
            risk: RiskLevel::Low,
        }
    }

    #[test]
    fn to_prompt_pretty_prints_object_and_summarizes_without_newlines() {
        let args = json!({ "command": "ls -la\nsecond line" });
        let request = sample_request("bash", args.clone());
        let prompt = to_prompt(&request);

        assert_eq!(prompt.tool, "bash");
        assert_eq!(prompt.risk, RiskLevel::Low);
        assert_eq!(prompt.detail, "needs confirmation");
        assert_eq!(prompt.preview_label.as_deref(), Some("Arguments"));
        assert_eq!(
            prompt.save_short.as_deref(),
            Some(approval_scope("bash", &args).label.as_str())
        );
        let preview = prompt.preview.expect("preview");
        assert_eq!(
            preview,
            serde_json::to_string_pretty(&args).expect("pretty json")
        );
        let summary = prompt.summary.expect("summary");
        assert!(summary.starts_with("bash · "));
        assert!(!summary.contains('\n'));
        assert!(summary.contains(r#"ls -la\nsecond line"#));
    }

    #[test]
    fn to_prompt_keeps_raw_string_args_and_truncates_to_120_code_points() {
        let raw = format!("{}\n{}", "命".repeat(60), "b".repeat(70));
        let request = sample_request("write", Value::String(raw.clone()));
        let prompt = to_prompt(&request);

        assert_eq!(prompt.preview.as_deref(), Some(raw.as_str()));
        assert_eq!(prompt.save_short.as_deref(), Some("write"));
        let expected_summary_args = format!("{} {}", "命".repeat(60), "b".repeat(59));
        assert_eq!(
            prompt.summary.as_deref(),
            Some(format!("write · {expected_summary_args}…").as_str())
        );
        assert_eq!(
            prompt.summary.as_deref().unwrap().chars().count(),
            "write · ".chars().count() + 120 + 1
        );
    }

    #[test]
    fn first_line_handles_empty_short_exact_and_overlong_input() {
        assert_eq!(first_line("", 3), "");
        assert_eq!(first_line("abcdef\nignored", 10), "abcdef");
        assert_eq!(first_line("abc", 3), "abc");
        assert_eq!(first_line("abcd", 3), "abc…");
    }

    #[test]
    fn prompt_serde_uses_camel_case_and_skips_missing_optionals() {
        let prompt = ApprovalPrompt {
            tool: "read".to_owned(),
            risk: RiskLevel::Medium,
            detail: "why".to_owned(),
            summary: Some("read · {}".to_owned()),
            preview: Some("{}".to_owned()),
            preview_label: Some("Arguments".to_owned()),
            save_short: Some("read".to_owned()),
        };
        let value = serde_json::to_value(&prompt).expect("serialize prompt");
        assert_eq!(value["previewLabel"], "Arguments");
        assert_eq!(value["saveShort"], "read");
        assert_eq!(value["risk"], "medium");
        assert!(value.get("preview_label").is_none());

        let minimal: ApprovalPrompt = serde_json::from_value(json!({
            "tool": "read",
            "risk": "high",
            "detail": "why"
        }))
        .expect("deserialize minimal prompt");
        assert_eq!(minimal.tool, "read");
        assert_eq!(minimal.risk, RiskLevel::High);
        assert_eq!(minimal.detail, "why");
        assert_eq!(minimal.summary, None);
        assert_eq!(minimal.preview, None);
        assert_eq!(minimal.preview_label, None);
        assert_eq!(minimal.save_short, None);

        let serialized = serde_json::to_value(&minimal).expect("serialize minimal prompt");
        assert!(serialized.get("summary").is_none());
        assert!(serialized.get("preview").is_none());
        assert!(serialized.get("saveShort").is_none());
    }

    #[test]
    fn request_decision_and_answer_wire_names_match_ts() {
        let request = sample_request("bash", json!({ "command": "ls" }));
        let value = serde_json::to_value(&request).expect("serialize request");
        assert_eq!(
            value,
            json!({
                "id": "req-1",
                "tool": "bash",
                "args": { "command": "ls" },
                "reason": "needs confirmation",
                "risk": "low"
            })
        );

        assert_eq!(
            serde_json::to_string(&ApprovalDecision::Allow).unwrap(),
            "\"allow\""
        );
        assert_eq!(
            serde_json::to_string(&ApprovalDecision::Deny).unwrap(),
            "\"deny\""
        );
        assert_eq!(
            serde_json::to_string(&ApprovalDecision::AllowSession).unwrap(),
            "\"allow-session\""
        );
        assert_eq!(
            serde_json::to_string(&ApprovalAnswer::Once).unwrap(),
            "\"once\""
        );
        assert_eq!(
            serde_json::to_string(&ApprovalAnswer::Always).unwrap(),
            "\"always\""
        );
        assert_eq!(
            serde_json::to_string(&ApprovalAnswer::Deny).unwrap(),
            "\"deny\""
        );
    }

    #[test]
    fn answers_map_to_pipeline_decisions() {
        assert_eq!(
            ApprovalDecision::from(ApprovalAnswer::Once),
            ApprovalDecision::Allow
        );
        assert_eq!(
            ApprovalDecision::from(ApprovalAnswer::Always),
            ApprovalDecision::AllowSession
        );
        assert_eq!(
            ApprovalDecision::from(ApprovalAnswer::Deny),
            ApprovalDecision::Deny
        );
    }

    #[test]
    fn errors_display_ts_messages() {
        assert_eq!(
            ApprovalBrokerError::AlreadyPending("a".to_owned()).to_string(),
            "Approval a is already pending"
        );
        assert_eq!(
            ApprovalBrokerError::NoLongerPending("b".to_owned()).to_string(),
            "Approval b is no longer pending"
        );
        assert_eq!(
            ApprovalBrokerError::Aborted.to_string(),
            "Approval request was cancelled"
        );
    }
}
