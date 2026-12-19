//! LLM 协议接入层。

pub mod adapter;
pub mod client;
pub mod client_identity;
pub mod google_endpoint;
pub mod http;
pub mod image_limits;
pub mod json;
pub mod messages;
pub mod protocol;
pub mod retry;
pub mod sse;
pub mod types;

pub use adapter::anthropic_messages::{ANTHROPIC_MESSAGES_ADAPTER, AnthropicMessagesAdapter};
pub use adapter::chat_completions::{CHAT_COMPLETIONS_ADAPTER, ChatCompletionsAdapter};
pub use adapter::google_generative_ai::{GOOGLE_GENERATIVE_AI_ADAPTER, GoogleGenerativeAiAdapter};
pub use adapter::responses::{RESPONSES_ADAPTER, ResponsesAdapter};
pub use client::{CompleteOptions, LlmClient, RetryNotice, StreamDeltaCallback};
pub use client_identity::{ClientIdentity, client_identity_user_agent, request_client_headers};
pub use google_endpoint::{google_base_url, google_model_id};
pub use http::{CLIENT_USER_AGENT, HttpRequestSpec, HttpTransport, HttpTransportOptions};
pub use image_limits::{
    MAX_IMAGE_BYTES, MAX_IMAGE_BYTES_PER_REQUEST, MAX_IMAGES_PER_REQUEST, format_image_bytes,
    image_byte_length, image_omitted_placeholder,
};
pub use json::{JsonObject, as_object, object_at, parse_json_object, string_at};
pub use messages::{MessageValidationError, validate_image_part, validate_messages};
pub use protocol::{ProtocolAdapter, StreamCallbacks};
pub use retry::{
    ProviderError, RetryCallback, RetryLimits, RetryNow, RetryOptions, RetryRandom, RetryRuntime,
    RetrySleep, is_retryable, with_retry,
};
pub use sse::{SseChunkSource, SseMessage, SseOptions, SseStream};
pub use types::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, ImageMediaType, LlmClientOptions,
    ModelRequest, ModelResponse, ModelTool, ModelUsage, ProviderApi, ProxyMode, ReasoningEffort,
    StopReason, UserContent,
};
