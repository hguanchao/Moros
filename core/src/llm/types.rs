//! LLM 协议无关的规范消息、请求与响应类型。
//!
//! 对应原 `llm/types.ts`：纯数据类型，不包含消息校验、请求构造或 I/O。

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

pub use crate::config::schema::{ProviderApi, ProxyMode, ReasoningEffort};
pub use crate::events::ImageMediaType;

use super::json::JsonObject;
pub use super::retry::RetryOptions;
use super::retry::{RetryLimits, RetryNow, RetryRandom, RetrySleep};

/// 规范消息中的文本或图片部件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum CanonicalPart {
    Text {
        text: String,
    },
    Image {
        #[serde(rename = "mediaType")]
        media_type: ImageMediaType,
        data: String,
    },
}

/// 用户消息内容：纯文本或部件数组。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserContent {
    Text(String),
    Parts(Vec<CanonicalPart>),
}

/// 与具体供应商协议无关的规范消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum CanonicalMessage {
    System {
        content: String,
    },
    User {
        content: UserContent,
    },
    Assistant {
        content: String,
        #[serde(rename = "toolCalls", default, skip_serializing_if = "Option::is_none")]
        tool_calls: Option<Vec<CanonicalToolCall>>,
    },
    Tool {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        content: String,
        #[serde(rename = "isError", default, skip_serializing_if = "Option::is_none")]
        is_error: Option<bool>,
    },
}

/// 模型发起的一次工具调用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanonicalToolCall {
    pub id: String,
    pub name: String,
    pub arguments: JsonObject,
    /// Responses 协议下 `function_call` 的原始 item id（`fc_xxx`），与 `id`（call_id）不同。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
}

/// 请求中声明的工具定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelTool {
    pub name: String,
    pub description: String,
    pub parameters: JsonObject,
}

/// 一次模型请求的完整参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRequest {
    pub provider: String,
    pub model: String,
    pub api: ProviderApi,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_mode: Option<ProxyMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_proxy: Option<String>,
    pub api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_idle_timeout_sec: Option<u64>,
    pub max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    pub messages: Vec<CanonicalMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ModelTool>>,
}

/// Token 用量；缓存字段仅在上游报告时出现。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
}

/// 模型响应结束原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Error,
}

/// 规范化后的模型响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelResponse {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    pub tool_calls: Vec<CanonicalToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ModelUsage>,
    pub stop_reason: StopReason,
}

/// LLM 客户端可选运行时注入。
#[derive(Clone, Default)]
pub struct LlmClientOptions {
    /// HTTP 代理解析使用的环境变量来源。
    pub env: Option<HashMap<String, String>>,
    pub now: Option<RetryNow>,
    pub random: Option<RetryRandom>,
    pub sleep: Option<RetrySleep>,
    /// 客户端默认重试上限；未填字段回退到 3 次 / 60s。
    pub retry: RetryLimits,
}
