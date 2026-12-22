//! 从事件流重建模型上下文。
//!
//! 对应原 `loop/message-replay.ts`。Agent Loop 恢复与手动压缩共用这一份重放逻辑，
//! 保证两条路径对同一事件流得到完全相同的消息序列与事件序号；`compaction.done`
//! 只折叠模型可见消息，原始事件流保持不变。

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value as JsonValue;

use super::image_budget::{ImageBudget, plan_image_retention};
use crate::events::{BreakpointReason, Event, EventRecord, UserInputImage};
use crate::llm::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, UserContent, image_omitted_placeholder,
};

/// 一次工具调用的模型侧形态（来自 `llm.response` 的 `toolCalls`）。
pub type ToolInvocation = CanonicalToolCall;

/// 图片加载结果：附件元数据对应的 Base64 数据或错误文本。
pub type LoadImageFuture = Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;

/// 按附件元数据读取 Base64 图片的注入回调；预算外的图片不会调用它。
pub type LoadImageFn = Arc<dyn Fn(&UserInputImage) -> LoadImageFuture + Send + Sync>;

/// 尚未配对工具结果的调用。
#[derive(Debug, Clone, PartialEq)]
pub struct PendingCall {
    pub corr: String,
    pub invocation: ToolInvocation,
}

/// 重放结果：消息、每条消息对应的事件序号，以及运行控制所需的计数。
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayedContext {
    pub messages: Vec<CanonicalMessage>,
    /// 与 `messages` 一一对应的事件 seq；折叠后的摘要使用区间末条事件的 seq。
    pub seqs: Vec<u64>,
    pub turns: u64,
    pub pending_calls: Vec<PendingCall>,
    pub last_seq: u64,
    pub consecutive_failures: usize,
}

struct StoredToolResult {
    content: String,
    is_error: bool,
    tool: String,
    images: Option<Vec<UserInputImage>>,
    seq: u64,
}

struct PendingState {
    call: PendingCall,
    result: Option<StoredToolResult>,
}

impl PendingState {
    fn into_call(self) -> PendingCall {
        self.call
    }
}

/// 默认连续失败上限，与 TS `replayMessages` 的默认参数一致。
pub const DEFAULT_MAX_CONSECUTIVE_FAILURES: usize = 5;

/// 把完整事件流重放为模型消息序列；连续失败上限使用默认值 5。
pub async fn replay_messages(
    records: &[EventRecord],
    load_image: Option<&LoadImageFn>,
) -> Result<ReplayedContext, String> {
    replay_messages_with_limit(records, load_image, DEFAULT_MAX_CONSECUTIVE_FAILURES).await
}

/// 把完整事件流重放为模型消息序列，并指定连续失败上限。
pub async fn replay_messages_with_limit(
    records: &[EventRecord],
    load_image: Option<&LoadImageFn>,
    max_consecutive_failures: usize,
) -> Result<ReplayedContext, String> {
    let mut messages = Vec::new();
    let mut seqs = Vec::new();
    let mut pending: Vec<PendingState> = Vec::new();
    let retained_images = plan_retained_images(records);
    let mut turns = 0u64;
    let mut consecutive_failures = 0usize;

    for record in records {
        match &record.event {
            Event::UserInput { payload } => {
                flush_results(
                    &mut pending,
                    &mut messages,
                    &mut seqs,
                    &mut consecutive_failures,
                    load_image,
                    &retained_images,
                )
                .await?;
                let images = payload.images.as_deref().unwrap_or(&[]);
                messages.push(
                    create_user_message(
                        &payload.text,
                        images,
                        load_image,
                        Some(&|image| retained_images.contains(&image.attachment_id)),
                    )
                    .await?,
                );
                seqs.push(record.seq);
            }
            Event::LlmResponse { payload } => {
                flush_results(
                    &mut pending,
                    &mut messages,
                    &mut seqs,
                    &mut consecutive_failures,
                    load_image,
                    &retained_images,
                )
                .await?;
                turns += 1;
                let tool_calls = parse_tool_calls(&payload.tool_calls);
                messages.push(CanonicalMessage::Assistant {
                    content: payload.text.clone(),
                    tool_calls: (!tool_calls.is_empty()).then(|| tool_calls.clone()),
                });
                seqs.push(record.seq);
                for call in tool_calls {
                    let corr = record.corr.clone().unwrap_or_default();
                    if let Some(existing) = pending
                        .iter_mut()
                        .find(|state| state.call.invocation.id == call.id)
                    {
                        existing.call = PendingCall {
                            corr,
                            invocation: call,
                        };
                    } else {
                        pending.push(PendingState {
                            call: PendingCall {
                                corr,
                                invocation: call,
                            },
                            result: None,
                        });
                    }
                }
            }
            Event::ToolResult { payload } => {
                if let Some(state) = pending
                    .iter_mut()
                    .find(|state| state.call.invocation.id == payload.tool_call_id)
                {
                    state.result = Some(StoredToolResult {
                        content: payload.result.clone(),
                        is_error: payload.is_error,
                        tool: payload.tool.clone(),
                        images: payload.images.clone(),
                        seq: record.seq,
                    });
                } else {
                    consecutive_failures = if payload.is_error {
                        consecutive_failures + 1
                    } else {
                        0
                    };
                }
            }
            Event::BreakpointPaused { payload }
                if payload.reason == BreakpointReason::CircuitBreak =>
            {
                flush_results(
                    &mut pending,
                    &mut messages,
                    &mut seqs,
                    &mut consecutive_failures,
                    load_image,
                    &retained_images,
                )
                .await?;
                consecutive_failures = max_consecutive_failures;
            }
            _ => {}
        }
    }
    flush_results(
        &mut pending,
        &mut messages,
        &mut seqs,
        &mut consecutive_failures,
        load_image,
        &retained_images,
    )
    .await?;

    let (messages, seqs) = fold_compacted(messages, seqs, records);
    Ok(ReplayedContext {
        messages,
        seqs,
        turns,
        pending_calls: pending.into_iter().map(PendingState::into_call).collect(),
        last_seq: records.last().map_or(0, |record| record.seq),
        consecutive_failures,
    })
}

/// 并行工具按完成顺序落盘；消息与连续失败计数都按模型的调用顺序还原。
async fn flush_results(
    pending: &mut Vec<PendingState>,
    messages: &mut Vec<CanonicalMessage>,
    seqs: &mut Vec<u64>,
    consecutive_failures: &mut usize,
    load_image: Option<&LoadImageFn>,
    retained_images: &HashSet<String>,
) -> Result<(), String> {
    let mut remaining = Vec::with_capacity(pending.len());
    for mut state in pending.drain(..) {
        let Some(result) = state.result.take() else {
            remaining.push(state);
            continue;
        };
        let tool_call_id = state.call.invocation.id.clone();
        messages.push(CanonicalMessage::Tool {
            tool_call_id,
            content: result.content,
            is_error: result.is_error.then_some(true),
        });
        seqs.push(result.seq);
        if let Some(images) = result.images.as_deref().filter(|images| !images.is_empty()) {
            let text = format!("Tool {} returned {} image(s).", result.tool, images.len());
            messages.push(
                create_user_message(
                    &text,
                    images,
                    load_image,
                    Some(&|image| retained_images.contains(&image.attachment_id)),
                )
                .await?,
            );
            seqs.push(result.seq);
        }
        *consecutive_failures = if result.is_error {
            *consecutive_failures + 1
        } else {
            0
        };
    }
    *pending = remaining;
    Ok(())
}

/// 按 `compaction.done` 的摘要折叠被压缩区间。
fn fold_compacted(
    messages: Vec<CanonicalMessage>,
    seqs: Vec<u64>,
    records: &[EventRecord],
) -> (Vec<CanonicalMessage>, Vec<u64>) {
    let mut current_messages = messages;
    let mut current_seqs = seqs;
    for record in records {
        let Event::CompactionDone { payload } = &record.event else {
            continue;
        };
        let Some(first) = current_seqs
            .iter()
            .position(|seq| *seq >= payload.from_seq && *seq <= payload.to_seq)
        else {
            continue;
        };
        let mut kept_messages = Vec::with_capacity(current_messages.len());
        let mut kept_seqs = Vec::with_capacity(current_seqs.len());
        for (index, (message, seq)) in current_messages.into_iter().zip(current_seqs).enumerate() {
            if seq < payload.from_seq || seq > payload.to_seq {
                kept_messages.push(message);
                kept_seqs.push(seq);
                continue;
            }
            if index == first {
                kept_messages.push(CanonicalMessage::System {
                    content: format!("Earlier conversation summary:\n{}", payload.summary.trim()),
                });
                kept_seqs.push(payload.to_seq);
            }
        }
        current_messages = kept_messages;
        current_seqs = kept_seqs;
    }
    (current_messages, current_seqs)
}

/// 回放时保留哪些历史图片；只看事件里的 `bytes` 元数据，不读附件。
fn plan_retained_images(records: &[EventRecord]) -> HashSet<String> {
    let mut images: Vec<&UserInputImage> = Vec::new();
    for record in records {
        match &record.event {
            Event::UserInput { payload } => {
                if let Some(list) = &payload.images {
                    images.extend(list.iter());
                }
            }
            Event::ToolResult { payload } => {
                if let Some(list) = &payload.images {
                    images.extend(list.iter());
                }
            }
            _ => {}
        }
    }
    let sizes: Vec<usize> = images.iter().map(|image| image.bytes as usize).collect();
    let keep = plan_image_retention(&sizes, ImageBudget::default());
    keep.into_iter()
        .zip(images)
        .filter(|(keep, _)| *keep)
        .map(|(_, image)| image.attachment_id.clone())
        .collect()
}

/// 构造用户消息；带图时按附件元数据读取图片数据。
pub async fn create_user_message(
    text: &str,
    images: &[UserInputImage],
    load_image: Option<&LoadImageFn>,
    keep_image: Option<&(dyn Fn(&UserInputImage) -> bool + Send + Sync)>,
) -> Result<CanonicalMessage, String> {
    if images.is_empty() {
        return Ok(CanonicalMessage::User {
            content: UserContent::Text(text.to_owned()),
        });
    }
    let mut parts = Vec::with_capacity(images.len() + usize::from(!text.is_empty()));
    if !text.is_empty() {
        parts.push(CanonicalPart::Text {
            text: text.to_owned(),
        });
    }
    for image in images {
        if keep_image.is_some_and(|keep| !keep(image)) {
            parts.push(CanonicalPart::Text {
                text: image_omitted_placeholder(image.media_type, image.bytes as usize),
            });
            continue;
        }
        let Some(loader) = load_image else {
            return Err("Image attachment loader is not configured".to_owned());
        };
        let data = loader(image).await?;
        parts.push(CanonicalPart::Image {
            media_type: image.media_type,
            data,
        });
    }
    Ok(CanonicalMessage::User {
        content: UserContent::Parts(parts),
    })
}

/// 解析 `llm.response` 事件里的工具调用参数；形状不对的条目跳过。
pub fn parse_tool_calls(value: &[JsonValue]) -> Vec<ToolInvocation> {
    let mut calls = Vec::new();
    for item in value {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(id) = object.get("id").and_then(JsonValue::as_str) else {
            continue;
        };
        let Some(name) = object.get("name").and_then(JsonValue::as_str) else {
            continue;
        };
        let Some(arguments) = object.get("arguments").and_then(JsonValue::as_object) else {
            continue;
        };
        let item_id = object
            .get("itemId")
            .and_then(JsonValue::as_str)
            .filter(|item_id| !item_id.is_empty())
            .map(str::to_owned);
        calls.push(CanonicalToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            arguments: arguments.clone(),
            item_id,
        });
    }
    calls
}
