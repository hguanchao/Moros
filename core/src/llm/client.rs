//! LLM 请求编排入口。
//!
//! 对应原 `llm/client.ts`：按协议选择适配器、校验消息、合并重试上限，并把
//! HTTP 传输、重试与 SSE 流解析串成一次完整模型请求。

use std::sync::Arc;

use reqwest::header::HeaderMap;
use tokio_util::sync::CancellationToken;

use super::adapter::{
    ANTHROPIC_MESSAGES_ADAPTER, AnthropicMessagesAdapter, CHAT_COMPLETIONS_ADAPTER,
    ChatCompletionsAdapter, GOOGLE_GENERATIVE_AI_ADAPTER, GoogleGenerativeAiAdapter,
    RESPONSES_ADAPTER, ResponsesAdapter,
};
use super::http::{HttpRequestSpec, HttpTransport, HttpTransportOptions};
use super::json::JsonObject;
use super::messages::validate_messages;
use super::protocol::{ProtocolAdapter, StreamCallbacks};
use super::retry::{
    ProviderError, RetryCallback, RetryLimits, RetryOptions, RetryRuntime, with_retry,
};
use super::sse::SseChunkSource;
use super::types::{LlmClientOptions, ModelRequest, ModelResponse, ProviderApi};

/// 流式文本 / 推理增量回调。重试时每次 attempt 都会重新借用，因此使用共享 `Fn`。
pub type StreamDeltaCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// 流式中断重试前的清场通知。
pub type RetryNotice = Arc<dyn Fn() + Send + Sync>;

/// 单次模型请求的取消、重试覆盖与流式回调。
#[derive(Clone, Default)]
pub struct CompleteOptions {
    pub signal: Option<CancellationToken>,
    /// 覆盖客户端默认重试上限；未填字段沿用客户端默认值。
    pub retry: RetryLimits,
    pub on_text: Option<StreamDeltaCallback>,
    /// 推理模型的推理增量；与正文分开推送，不进入最终文本。
    pub on_reasoning: Option<StreamDeltaCallback>,
    /// 仅在流空闲超时 / 流提前结束这类不完整流错误触发重试前调用。
    pub on_retry: Option<RetryNotice>,
}

#[derive(Clone, Copy)]
struct ResolvedRetryLimits {
    max_retries: u32,
    max_delay_ms: u64,
}

/// 通过协议分派协调消息校验、HTTP 传输与重试的模型客户端。
#[derive(Clone)]
pub struct LlmClient {
    transport: HttpTransport,
    runtime: RetryRuntime,
    default_retry: ResolvedRetryLimits,
}

impl Default for LlmClient {
    fn default() -> Self {
        Self::new(LlmClientOptions::default())
    }
}

impl LlmClient {
    pub fn new(options: LlmClientOptions) -> Self {
        let LlmClientOptions {
            env,
            now,
            random,
            sleep,
            retry,
        } = options;
        Self {
            transport: HttpTransport::new(HttpTransportOptions { env }),
            runtime: RetryRuntime { now, random, sleep },
            default_retry: ResolvedRetryLimits {
                max_retries: retry.max_retries.unwrap_or(3),
                max_delay_ms: retry.max_delay_ms.unwrap_or(60_000),
            },
        }
    }

    /// 完成一次模型响应；文本与推理增量可选地经回调返回，最终结果包含完整规范数据。
    pub async fn complete(
        &self,
        request: &ModelRequest,
        options: CompleteOptions,
    ) -> Result<ModelResponse, ProviderError> {
        validate_messages(&request.messages)
            .map_err(|error| ProviderError::new(error.to_string()).with_retryable(false))?;
        let adapter = adapter_for(request.api);
        let CompleteOptions {
            signal,
            retry,
            on_text,
            on_reasoning,
            on_retry,
        } = options;
        let retry = RetryOptions {
            max_retries: retry.max_retries.unwrap_or(self.default_retry.max_retries),
            max_delay_ms: retry
                .max_delay_ms
                .unwrap_or(self.default_retry.max_delay_ms),
            cancel: signal.clone(),
            on_retry: on_retry.map(retry_notice),
        };
        let transport = self.transport.clone();
        let runtime = self.runtime.clone();

        with_retry(
            move || {
                let adapter = adapter;
                let signal = signal.clone();
                let transport = transport.clone();
                let on_text = on_text.clone();
                let on_reasoning = on_reasoning.clone();
                async move {
                    let spec = request_spec(&adapter, request)?;
                    transport
                        .with_response(
                            request,
                            spec,
                            signal.as_ref(),
                            |response, response_signal| async move {
                                let mut text_callback =
                                    on_text.map(|callback| move |piece: &str| callback(piece));
                                let mut reasoning_callback =
                                    on_reasoning.map(|callback| move |piece: &str| callback(piece));
                                let callbacks = StreamCallbacks {
                                    on_text: text_callback
                                        .as_mut()
                                        .map(|callback| callback as &mut (dyn FnMut(&str) + Send)),
                                    on_reasoning: reasoning_callback
                                        .as_mut()
                                        .map(|callback| callback as &mut (dyn FnMut(&str) + Send)),
                                };
                                adapter
                                    .parse(response, request, callbacks, Some(&response_signal))
                                    .await
                            },
                        )
                        .await
                }
            },
            retry,
            runtime,
        )
        .await
    }
}

/// 四个内置协议适配器的静态分发；避免 `dyn ProtocolAdapter` 的泛型 `parse` 不兼容问题。
#[derive(Clone, Copy)]
enum Adapter {
    AnthropicMessages(AnthropicMessagesAdapter),
    ChatCompletions(ChatCompletionsAdapter),
    Responses(ResponsesAdapter),
    GoogleGenerativeAi(GoogleGenerativeAiAdapter),
}

impl ProtocolAdapter for Adapter {
    fn id(&self) -> ProviderApi {
        match self {
            Self::AnthropicMessages(adapter) => adapter.id(),
            Self::ChatCompletions(adapter) => adapter.id(),
            Self::Responses(adapter) => adapter.id(),
            Self::GoogleGenerativeAi(adapter) => adapter.id(),
        }
    }

    fn endpoint(&self, base_url: &str, request: &ModelRequest) -> String {
        match self {
            Self::AnthropicMessages(adapter) => adapter.endpoint(base_url, request),
            Self::ChatCompletions(adapter) => adapter.endpoint(base_url, request),
            Self::Responses(adapter) => adapter.endpoint(base_url, request),
            Self::GoogleGenerativeAi(adapter) => adapter.endpoint(base_url, request),
        }
    }

    fn headers(&self, request: &ModelRequest) -> Result<HeaderMap, ProviderError> {
        match self {
            Self::AnthropicMessages(adapter) => adapter.headers(request),
            Self::ChatCompletions(adapter) => adapter.headers(request),
            Self::Responses(adapter) => adapter.headers(request),
            Self::GoogleGenerativeAi(adapter) => adapter.headers(request),
        }
    }

    fn body(&self, request: &ModelRequest) -> JsonObject {
        match self {
            Self::AnthropicMessages(adapter) => adapter.body(request),
            Self::ChatCompletions(adapter) => adapter.body(request),
            Self::Responses(adapter) => adapter.body(request),
            Self::GoogleGenerativeAi(adapter) => adapter.body(request),
        }
    }

    async fn parse<'a, S>(
        &'a self,
        source: S,
        request: &'a ModelRequest,
        callbacks: StreamCallbacks<'a>,
        cancel: Option<&'a CancellationToken>,
    ) -> Result<ModelResponse, ProviderError>
    where
        S: SseChunkSource + Send + 'a,
    {
        match self {
            Self::AnthropicMessages(adapter) => {
                adapter.parse(source, request, callbacks, cancel).await
            }
            Self::ChatCompletions(adapter) => {
                adapter.parse(source, request, callbacks, cancel).await
            }
            Self::Responses(adapter) => adapter.parse(source, request, callbacks, cancel).await,
            Self::GoogleGenerativeAi(adapter) => {
                adapter.parse(source, request, callbacks, cancel).await
            }
        }
    }
}

fn adapter_for(api: ProviderApi) -> Adapter {
    match api {
        ProviderApi::AnthropicMessages => Adapter::AnthropicMessages(ANTHROPIC_MESSAGES_ADAPTER),
        ProviderApi::ChatCompletions => Adapter::ChatCompletions(CHAT_COMPLETIONS_ADAPTER),
        ProviderApi::Responses => Adapter::Responses(RESPONSES_ADAPTER),
        ProviderApi::GoogleGenerativeAi => {
            Adapter::GoogleGenerativeAi(GOOGLE_GENERATIVE_AI_ADAPTER)
        }
    }
}

fn retry_notice(notify: RetryNotice) -> RetryCallback {
    Arc::new(move |error, _, _| {
        if is_incomplete_stream_error(error) {
            notify();
        }
    })
}

fn is_incomplete_stream_error(error: &ProviderError) -> bool {
    let message = error.message.to_ascii_lowercase();
    message.contains("stream idle timeout") || message.contains("stream ended before")
}

fn request_spec(
    adapter: &Adapter,
    request: &ModelRequest,
) -> Result<HttpRequestSpec, ProviderError> {
    let url = adapter.endpoint(&request.base_url, request);
    let headers = adapter.headers(request)?;
    let body = serde_json::to_string(&adapter.body(request)).map_err(|error| {
        ProviderError::new(format!("Failed to serialize provider request: {error}"))
            .with_retryable(false)
    })?;
    Ok(HttpRequestSpec { url, headers, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_for_maps_every_protocol_to_matching_adapter() {
        for api in [
            ProviderApi::AnthropicMessages,
            ProviderApi::ChatCompletions,
            ProviderApi::Responses,
            ProviderApi::GoogleGenerativeAi,
        ] {
            assert_eq!(adapter_for(api).id(), api);
        }
    }

    #[test]
    fn client_is_send_sync_clone() {
        fn assert_bounds<T: Send + Sync + Clone>() {}
        assert_bounds::<LlmClient>();
        assert_bounds::<CompleteOptions>();
    }

    #[test]
    fn incomplete_stream_error_matches_case_insensitively() {
        for message in [
            "Model stream idle timeout",
            "Chat Completions stream ended before a completion marker",
            "Anthropic stream ended before message_stop",
            "Responses stream ended before response.completed",
            "Google stream ended before a finish reason",
            "provider STREAM IDLE TIMEOUT now",
            "STREAM ENDED BEFORE eof",
        ] {
            assert!(
                is_incomplete_stream_error(&ProviderError::new(message)),
                "should match: {message}"
            );
        }
        for message in [
            "Provider request timed out",
            "Request aborted",
            "Provider response has no body",
            "stream failed",
        ] {
            assert!(
                !is_incomplete_stream_error(&ProviderError::new(message)),
                "should not match: {message}"
            );
        }
    }
}
