//! 上下文压缩器：按上下文预算折叠旧消息，摘要失败时降级丢弃并保留近期上下文。
//!
//! 对应原 `compaction/compactor.ts`：只负责选切点、调用摘要器、写入压缩事件与返回
//! 新消息数组；模型调用与事件持久化分别通过 [`SummaryGenerator`] 与
//! [`CompactionEventSink`] 注入。

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::config::CompactionConfig;
use crate::events::{CompactionDonePayload, CompactionStartPayload, ErrorPayload, Event};
use crate::llm::{CanonicalMessage, CanonicalPart, UserContent};
use crate::tools::tool_utils::is_js_whitespace;

const ABORT_ERROR: &str = "Operation aborted";
const TIMEOUT_ERROR: &str = "Compaction summary timed out";
const DROPPED_SUMMARY: &str = "Earlier messages were dropped to fit the context window.";

/// 压缩触发阈值与近期保留比例。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompactionOptions {
    /// 当前估算 token 达到 `contextWindow * compactAt` 时触发；为 0 表示仅在强制时压缩。
    pub compact_at: f64,
    /// 保留近期原文的上下文窗口比例。
    pub keep_recent: f64,
    /// 摘要模型调用的超时秒数；非正数表示不设超时。
    pub summary_timeout_sec: f64,
}

impl Default for CompactionOptions {
    fn default() -> Self {
        Self::from(CompactionConfig::default())
    }
}

impl From<CompactionConfig> for CompactionOptions {
    fn from(config: CompactionConfig) -> Self {
        Self {
            compact_at: config.compact_at,
            keep_recent: config.keep_recent,
            summary_timeout_sec: config.summary_timeout_sec,
        }
    }
}

impl From<&CompactionConfig> for CompactionOptions {
    fn from(config: &CompactionConfig) -> Self {
        Self {
            compact_at: config.compact_at,
            keep_recent: config.keep_recent,
            summary_timeout_sec: config.summary_timeout_sec,
        }
    }
}

/// 一次压缩的结果；未压缩时只有 `messages` 与 `compacted=false`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionResult {
    pub messages: Vec<CanonicalMessage>,
    pub compacted: bool,
    /// 与 `messages` 一一对应的事件 seq；调用方传入的 `eventSeqs` 与 `messages` 不等长时缺省。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seqs: Option<Vec<u64>>,
    /// 压缩前的估算 token 数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_before: Option<u64>,
    /// 压缩后的估算 token 数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_after: Option<u64>,
    /// 被摘要替换的消息条数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_chars: Option<u64>,
    /// 摘要失败或为空，旧消息被直接丢弃；`compacted` 仍为 true，但上下文不可恢复。
    #[serde(default, skip_serializing_if = "is_false")]
    pub degraded: bool,
}

impl CompactionResult {
    fn unchanged(messages: &[CanonicalMessage]) -> Self {
        Self {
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
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 事件 sink 的异步写入 future；后续可由事件存储实现借用自身写入。
pub type CompactionEventFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// 压缩事件写入抽象：对应原 TS `EventStore.append`。
pub trait CompactionEventSink: Send + Sync {
    fn append<'a>(&'a self, event: Event) -> CompactionEventFuture<'a>;
}

impl<F> CompactionEventSink for F
where
    F: Fn(Event) -> CompactionEventFuture<'static> + Send + Sync,
{
    fn append<'a>(&'a self, event: Event) -> CompactionEventFuture<'a> {
        self(event)
    }
}

/// 旧消息摘要生成器；由调用方接入具体模型请求。
pub trait SummaryGenerator: Send + Sync {
    fn summarize<'a>(
        &'a self,
        messages: &'a [CanonicalMessage],
        signal: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;
}

/// 按上下文预算压缩旧消息；摘要失败或超时时降级丢弃最旧消息并保留近期上下文。
#[derive(Clone)]
pub struct ContextCompactor {
    options: CompactionOptions,
    generator: Arc<dyn SummaryGenerator>,
    events: Arc<dyn CompactionEventSink>,
}

impl ContextCompactor {
    pub fn new(
        options: CompactionOptions,
        generator: Arc<dyn SummaryGenerator>,
        events: Arc<dyn CompactionEventSink>,
    ) -> Self {
        Self {
            options,
            generator,
            events,
        }
    }

    pub fn options(&self) -> CompactionOptions {
        self.options
    }

    /// 压缩旧消息。`force` 为 true 时忽略阈值（用于手动 `/compact`）。
    ///
    /// 返回 `Err` 仅发生在事件写入失败或外部 `signal` 取消；摘要失败、空摘要或超时
    /// 会降级返回 `Ok(CompactionResult { degraded: true, .. })`。外部取消时不写
    /// `compaction.done`，也不修改调用方消息。
    pub async fn compact(
        &self,
        messages: &[CanonicalMessage],
        context_window: u64,
        signal: Option<CancellationToken>,
        event_seqs: &[u64],
        force: bool,
    ) -> Result<CompactionResult, String> {
        if (self.options.compact_at == 0.0 && !force) || context_window == 0 {
            return Ok(CompactionResult::unchanged(messages));
        }
        let current_tokens = estimate_tokens(messages);
        if !force && (current_tokens as f64) < context_window as f64 * self.options.compact_at {
            return Ok(CompactionResult::unchanged(messages));
        }

        let keep_tokens = (context_window as f64 * self.options.keep_recent)
            .floor()
            .max(1.0) as u64;
        let mut first_recent = messages.len();
        let mut recent_tokens = 0u64;
        while first_recent > 0 && recent_tokens < keep_tokens {
            first_recent -= 1;
            recent_tokens += estimate_tokens(std::slice::from_ref(&messages[first_recent]));
        }
        if first_recent == 0 {
            return Ok(CompactionResult::unchanged(messages));
        }
        // 边界不能切在 assistant(toolCalls) 与它的 tool 结果之间：tool 消息单独留在近期段时，
        // Anthropic 会报「tool_result 没有前置 tool_use」、Chat Completions 会报孤立 tool 消息。
        while first_recent > 0 && is_tool(&messages[first_recent]) {
            first_recent -= 1;
        }
        if first_recent == 0 {
            return Ok(CompactionResult::unchanged(messages));
        }

        let old_messages = &messages[..first_recent];
        let compacted_tokens = estimate_tokens(old_messages);
        let recent_messages = &messages[first_recent..];

        if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return Err(ABORT_ERROR.to_owned());
        }
        // 摘要生成要调用一次模型，耗时可感知：先落一条开始事件，界面据此显示「正在压缩上下文」。
        self.events
            .append(Event::CompactionStart {
                payload: CompactionStartPayload {
                    message_count: messages.len() as u64,
                },
            })
            .await?;

        let mut degraded = false;
        let summary = match run_summary(
            self.generator.as_ref(),
            old_messages,
            self.options.summary_timeout_sec,
            signal.as_ref(),
        )
        .await
        {
            Ok(summary) => Some(summary),
            Err(SummaryFailure::Aborted) => {
                self.events
                    .append(compaction_error_event(ABORT_ERROR.to_owned()))
                    .await?;
                return Err(ABORT_ERROR.to_owned());
            }
            Err(SummaryFailure::Error(message)) => {
                degraded = true;
                self.events.append(compaction_error_event(message)).await?;
                None
            }
        };
        let summary = summary
            .map(|text| text.trim_matches(is_js_whitespace).to_owned())
            .filter(|text| !text.is_empty());
        if summary.is_none() {
            degraded = true;
        }

        // 并行工具的消息按调用顺序排列，最后完成的结果可能在前面，所以取区间最大 seq。
        let from_seq = event_seqs.first().copied().unwrap_or(0);
        let to_seq = event_seqs
            .iter()
            .take(first_recent)
            .copied()
            .max()
            .unwrap_or(0);
        // seq 只在调用方传入了与 messages 等长的映射时才可用，避免错位写进 compaction.done。
        let seqs_aligned = event_seqs.len() == messages.len();

        let (result, result_seqs, folded) = if let Some(summary) = summary {
            let mut result = Vec::with_capacity(recent_messages.len() + 1);
            result.push(CanonicalMessage::System {
                content: format!("Earlier conversation summary:\n{summary}"),
            });
            result.extend_from_slice(recent_messages);
            let seqs = seqs_aligned.then(|| {
                let mut seqs = Vec::with_capacity(recent_messages.len() + 1);
                seqs.push(to_seq);
                seqs.extend_from_slice(&event_seqs[first_recent..]);
                seqs
            });
            (result, seqs, summary)
        } else {
            // 摘要失败时丢弃最旧消息保底；用固定说明作为折叠文本，重放时同样按它折叠。
            let folded = DROPPED_SUMMARY.to_owned();
            let mut drop_count = 0usize;
            let mut retained_tokens = recent_tokens;
            while recent_messages.len() - drop_count > 1 && retained_tokens > keep_tokens {
                retained_tokens -=
                    estimate_tokens(std::slice::from_ref(&recent_messages[drop_count]));
                drop_count += 1;
            }
            // 二次收窄同样不能从 tool 结果开头。
            while drop_count < recent_messages.len() && is_tool(&recent_messages[drop_count]) {
                drop_count += 1;
            }
            let result = recent_messages[drop_count..].to_vec();
            let seqs = seqs_aligned.then(|| event_seqs[first_recent + drop_count..].to_vec());
            (result, seqs, folded)
        };

        let summary_chars = js_len(&folded);
        self.events
            .append(Event::CompactionDone {
                payload: CompactionDonePayload {
                    from_seq,
                    to_seq,
                    summary_chars,
                    compacted_tokens: Some(compacted_tokens),
                    summary: folded.clone(),
                },
            })
            .await?;
        let tokens_after = estimate_tokens(&result);
        Ok(CompactionResult {
            messages: result,
            compacted: true,
            seqs: result_seqs,
            tokens_before: Some(current_tokens),
            tokens_after: Some(tokens_after),
            covered: Some(old_messages.len() as u64),
            from_seq: Some(from_seq),
            to_seq: Some(to_seq),
            summary_chars: Some(summary_chars),
            degraded,
        })
    }
}

fn is_tool(message: &CanonicalMessage) -> bool {
    matches!(message, CanonicalMessage::Tool { .. })
}

fn compaction_error_event(message: String) -> Event {
    Event::Error {
        payload: ErrorPayload {
            kind: "compaction".to_owned(),
            message,
            recoverable: true,
            status: None,
            error_type: None,
        },
    }
}

enum SummaryFailure {
    Aborted,
    Error(String),
}

async fn run_summary(
    generator: &dyn SummaryGenerator,
    messages: &[CanonicalMessage],
    timeout_sec: f64,
    signal: Option<&CancellationToken>,
) -> Result<String, SummaryFailure> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(SummaryFailure::Aborted);
    }
    let timeout = timeout_duration(timeout_sec);
    let deadline = CancellationToken::new();
    let combined = match (timeout.is_some(), signal) {
        (true, Some(parent)) => Some(parent.child_token()),
        (true, None) => Some(deadline.clone()),
        (false, signal) => signal.cloned(),
    };
    let future = generator.summarize(messages, combined.clone());
    match (timeout, signal) {
        (Some(duration), Some(signal)) => {
            tokio::select! {
                biased;
                _ = signal.cancelled() => Err(SummaryFailure::Aborted),
                _ = tokio::time::sleep(duration) => {
                    cancel_summary_token(&combined);
                    Err(SummaryFailure::Error(TIMEOUT_ERROR.to_owned()))
                }
                result = future => finish_summary(result, Some(signal)),
            }
        }
        (Some(duration), None) => {
            tokio::select! {
                biased;
                _ = tokio::time::sleep(duration) => {
                    cancel_summary_token(&combined);
                    Err(SummaryFailure::Error(TIMEOUT_ERROR.to_owned()))
                }
                result = future => finish_summary(result, None),
            }
        }
        (None, Some(signal)) => {
            tokio::select! {
                biased;
                _ = signal.cancelled() => Err(SummaryFailure::Aborted),
                result = future => finish_summary(result, Some(signal)),
            }
        }
        (None, None) => finish_summary(future.await, None),
    }
}

fn finish_summary(
    result: Result<String, String>,
    signal: Option<&CancellationToken>,
) -> Result<String, SummaryFailure> {
    match result {
        Ok(summary) => Ok(summary),
        Err(_) if signal.is_some_and(CancellationToken::is_cancelled) => {
            Err(SummaryFailure::Aborted)
        }
        Err(error) => Err(SummaryFailure::Error(error)),
    }
}

fn cancel_summary_token(token: &Option<CancellationToken>) {
    if let Some(token) = token {
        token.cancel();
    }
}

fn timeout_duration(timeout_sec: f64) -> Option<Duration> {
    if timeout_sec > 0.0 {
        Duration::try_from_secs_f64(timeout_sec).ok()
    } else {
        None
    }
}

fn js_len(value: &str) -> u64 {
    value.encode_utf16().count() as u64
}

/// 使用字符数近似估算 token 数（UTF-16 code unit 计数对齐 JS `.length`），
/// 避免引入 tokenizer 运行依赖；图片按固定 256 字符计。
pub fn estimate_tokens(messages: &[CanonicalMessage]) -> u64 {
    let mut chars = 0u64;
    for message in messages {
        match message {
            CanonicalMessage::User {
                content: UserContent::Parts(parts),
            } => {
                for part in parts {
                    chars += match part {
                        CanonicalPart::Text { text } => js_len(text),
                        CanonicalPart::Image { .. } => 256,
                    };
                }
            }
            CanonicalMessage::Assistant {
                content,
                tool_calls,
            } => {
                chars += js_len(content);
                if let Some(calls) = tool_calls {
                    for call in calls {
                        chars += js_len(&call.name);
                        chars += serde_json::to_string(&call.arguments)
                            .map(|arguments| js_len(&arguments))
                            .unwrap_or(0);
                    }
                }
            }
            CanonicalMessage::System { content } => chars += js_len(content),
            CanonicalMessage::User {
                content: UserContent::Text(content),
            } => chars += js_len(content),
            CanonicalMessage::Tool { content, .. } => chars += js_len(content),
        }
    }
    chars.div_ceil(4)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::config::CompactionConfig;
    use crate::events::ImageMediaType;
    use crate::llm::CanonicalToolCall;

    fn text_user(text: &str) -> CanonicalMessage {
        CanonicalMessage::User {
            content: UserContent::Text(text.to_owned()),
        }
    }

    #[test]
    fn estimate_tokens_matches_ts_message_shapes() {
        let messages = vec![
            text_user("abcdefgh"),
            CanonicalMessage::User {
                content: UserContent::Parts(vec![
                    CanonicalPart::Text {
                        text: "abcd".to_owned(),
                    },
                    CanonicalPart::Image {
                        media_type: ImageMediaType::Png,
                        data: "ignored".to_owned(),
                    },
                    CanonicalPart::Image {
                        media_type: ImageMediaType::Jpeg,
                        data: "ignored".to_owned(),
                    },
                ]),
            },
            CanonicalMessage::Assistant {
                content: "1234".to_owned(),
                tool_calls: Some(vec![CanonicalToolCall {
                    id: "call_1".to_owned(),
                    name: "read".to_owned(),
                    arguments: json!({"path": "a.rs", "limit": 10})
                        .as_object()
                        .unwrap()
                        .clone(),
                    item_id: None,
                }]),
            },
            CanonicalMessage::Tool {
                tool_call_id: "call_1".to_owned(),
                content: "ok".to_owned(),
                is_error: None,
            },
            CanonicalMessage::System {
                content: "sys".to_owned(),
            },
        ];
        // 8 + (4 + 256 + 256) + (4 + 4 + len({"path":"a.rs","limit":10})=26) + 2 + 3 = 563 → ceil(563/4)=141
        assert_eq!(estimate_tokens(&messages), 141);
        assert_eq!(estimate_tokens(&[]), 0);
        assert_eq!(estimate_tokens(&[text_user("😀😀😀😀")]), 2);
    }

    #[test]
    fn options_default_and_config_conversion() {
        let default = CompactionOptions::default();
        assert_eq!(
            default,
            CompactionOptions {
                compact_at: 0.8,
                keep_recent: 0.25,
                summary_timeout_sec: 0.0,
            }
        );
        let config = CompactionConfig {
            compact_at: 0.5,
            keep_recent: 0.2,
            summary_timeout_sec: 3.0,
        };
        assert_eq!(
            CompactionOptions::from(&config),
            CompactionOptions {
                compact_at: 0.5,
                keep_recent: 0.2,
                summary_timeout_sec: 3.0,
            }
        );
        assert_eq!(
            CompactionOptions::from(config),
            CompactionOptions::from(&CompactionConfig {
                compact_at: 0.5,
                keep_recent: 0.2,
                summary_timeout_sec: 3.0,
            })
        );
    }

    #[test]
    fn result_json_omits_absent_and_false_fields() {
        let unchanged = CompactionResult::unchanged(&[text_user("hi")]);
        assert_eq!(
            serde_json::to_value(&unchanged).unwrap(),
            json!({"messages": [{"role": "user", "content": "hi"}], "compacted": false})
        );
        let degraded = CompactionResult {
            messages: vec![],
            compacted: true,
            seqs: None,
            tokens_before: Some(4),
            tokens_after: Some(0),
            covered: Some(1),
            from_seq: Some(1),
            to_seq: Some(1),
            summary_chars: Some(3),
            degraded: true,
        };
        let value = serde_json::to_value(&degraded).unwrap();
        assert_eq!(value["degraded"], json!(true));
        assert!(value.get("seqs").is_none());
        let parsed: CompactionResult = serde_json::from_value(json!({
            "messages": [],
            "compacted": true
        }))
        .unwrap();
        assert!(!parsed.degraded);
        assert_eq!(parsed.seqs, None);
    }

    #[test]
    fn timeout_duration_handles_zero_negative_and_subsecond() {
        assert_eq!(timeout_duration(0.0), None);
        assert_eq!(timeout_duration(-1.0), None);
        assert_eq!(timeout_duration(0.25), Some(Duration::from_millis(250)));
        assert_eq!(timeout_duration(f64::INFINITY), None);
    }

    #[test]
    fn js_len_counts_utf16_code_units() {
        assert_eq!(js_len("abc"), 3);
        assert_eq!(js_len("你好"), 2);
        assert_eq!(js_len("😀"), 2);
    }
}
