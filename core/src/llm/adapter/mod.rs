//! 各供应商协议适配器。

pub mod anthropic_messages;
pub mod chat_completions;
pub mod google_generative_ai;
pub mod responses;
pub mod shared;

pub use anthropic_messages::{ANTHROPIC_MESSAGES_ADAPTER, AnthropicMessagesAdapter};
pub use chat_completions::{CHAT_COMPLETIONS_ADAPTER, ChatCompletionsAdapter};
pub use google_generative_ai::{GOOGLE_GENERATIVE_AI_ADAPTER, GoogleGenerativeAiAdapter};
pub use responses::{RESPONSES_ADAPTER, ResponsesAdapter};
