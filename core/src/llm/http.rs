//! LLM HTTP 传输层。
//!
//! 对应原 `llm/http.ts`：POST 发送、默认 User-Agent、代理选择、整体超时与取消、
//! 非 2xx 错误体解析，以及把成功响应交给流式消费回调。

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use reqwest::{Client, Proxy};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::retry::ProviderError;
use super::types::{ModelRequest, ProxyMode};

/// 客户端标识 UA：如实亮明 Moros 身份与版本。
pub const CLIENT_USER_AGENT: &str = concat!("moros/", env!("CARGO_PKG_VERSION"));

const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MAX_REDIRECTS: usize = 20;
const MAX_MESSAGE_UNITS: usize = 1_000;
const MAX_ERROR_TYPE_UNITS: usize = 200;

/// HTTP 传输选项。
#[derive(Debug, Clone, Default)]
pub struct HttpTransportOptions {
    /// `HTTPS_PROXY` 的可注入来源；`None` 时读取进程环境。
    pub env: Option<HashMap<String, String>>,
}

/// 已由协议层组装好的 HTTP 请求。
#[derive(Debug, Clone)]
pub struct HttpRequestSpec {
    pub url: String,
    pub headers: HeaderMap,
    pub body: String,
}

/// 按代理配置复用 `reqwest::Client` 的 HTTP 传输。
#[derive(Debug, Clone, Default)]
pub struct HttpTransport {
    env: Option<HashMap<String, String>>,
}

impl HttpTransport {
    pub fn new(options: HttpTransportOptions) -> Self {
        Self { env: options.env }
    }

    /// 发送请求、处理非 2xx 错误，并把成功响应交给 `consume`；整体超时覆盖响应流消费。
    pub async fn with_response<T, F, Fut>(
        &self,
        request: &ModelRequest,
        mut spec: HttpRequestSpec,
        cancel: Option<&CancellationToken>,
        consume: F,
    ) -> Result<T, ProviderError>
    where
        F: FnOnce(reqwest::Response, CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, ProviderError>>,
    {
        if !spec.headers.contains_key(USER_AGENT) {
            spec.headers
                .insert(USER_AGENT, HeaderValue::from_static(CLIENT_USER_AGENT));
        }
        let timeout_ms = request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        let combined = cancel.map_or_else(CancellationToken::new, CancellationToken::child_token);
        let signal = combined.clone();
        let HttpRequestSpec { url, headers, body } = spec;
        let work = async move {
            let proxy_url = self.proxy_url(request);
            let client = client_for(proxy_url.as_deref())?;
            let response = client
                .post(&url)
                .headers(headers)
                .body(body)
                .send()
                .await
                .map_err(map_request_error)?;
            let status = response.status();
            if !status.is_success() {
                let response_headers = response.headers().clone();
                let raw_bytes = response.bytes().await.map_err(map_request_error)?;
                let raw_text = String::from_utf8_lossy(&raw_bytes);
                let raw = raw_text.as_ref();
                let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
                let failure = provider_failure(raw);
                let mut error = ProviderError::new(failure.message)
                    .with_status(status.as_u16())
                    .with_headers(response_headers);
                if let Some(error_type) = failure.error_type {
                    error = error.with_error_type(error_type);
                }
                return Err(error);
            }
            if matches!(status.as_u16(), 204 | 205) {
                return Err(
                    ProviderError::new("Provider response has no body").with_retryable(true)
                );
            }
            consume(response, signal).await
        };
        tokio::pin!(work);
        let timeout = tokio::time::sleep(Duration::from_millis(timeout_ms));
        tokio::pin!(timeout);
        tokio::select! {
            biased;
            _ = wait_cancel(cancel.cloned()) => {
                combined.cancel();
                Err(abort_error())
            }
            _ = &mut timeout => {
                combined.cancel();
                Err(timeout_error())
            }
            result = &mut work => result,
        }
    }

    fn proxy_url(&self, request: &ModelRequest) -> Option<String> {
        if request.proxy_mode == Some(ProxyMode::Direct) {
            return None;
        }
        if let Some(proxy) = &request.http_proxy {
            return Some(proxy.clone());
        }
        match &self.env {
            Some(env) => env.get("HTTPS_PROXY").cloned(),
            None => std::env::var("HTTPS_PROXY").ok(),
        }
    }
}

static HTTP_CLIENTS: OnceLock<Mutex<HashMap<Option<String>, Client>>> = OnceLock::new();

fn client_for(proxy_url: Option<&str>) -> Result<Client, ProviderError> {
    let key = proxy_url.map(str::to_string);
    let clients = HTTP_CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(client) = lock_clients(clients).get(&key).cloned() {
        return Ok(client);
    }

    let mut builder = Client::builder().redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS));
    builder = match proxy_url {
        Some(url) => {
            let proxy = Proxy::all(url).map_err(map_request_error)?;
            builder.proxy(proxy)
        }
        None => builder.no_proxy(),
    };
    let client = builder.build().map_err(map_request_error)?;
    let mut clients = lock_clients(clients);
    Ok(clients.entry(key).or_insert(client).clone())
}

fn lock_clients(
    clients: &Mutex<HashMap<Option<String>, Client>>,
) -> MutexGuard<'_, HashMap<Option<String>, Client>> {
    clients
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn map_request_error(error: reqwest::Error) -> ProviderError {
    ProviderError::new(error.to_string())
}

fn abort_error() -> ProviderError {
    ProviderError::new("Request aborted").with_retryable(false)
}

fn timeout_error() -> ProviderError {
    ProviderError::new("Provider request timed out").with_retryable(true)
}

async fn wait_cancel(cancel: Option<CancellationToken>) {
    match cancel {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

struct ProviderFailure {
    message: String,
    error_type: Option<String>,
}

fn provider_failure(raw: &str) -> ProviderFailure {
    let fallback = || ProviderFailure {
        message: format!(
            "Provider request failed ({} bytes)",
            raw.encode_utf16().count()
        ),
        error_type: None,
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return fallback();
    };
    let Some(record) = value.as_object() else {
        return fallback();
    };
    let source = match record.get("error") {
        Some(Value::Object(nested)) => nested,
        _ => record,
    };
    let error_type = string_value(source.get("type")).or_else(|| string_value(source.get("code")));
    let message = string_value(source.get("message")).or(error_type);
    let Some(message) = message else {
        return fallback();
    };
    ProviderFailure {
        message: truncate_utf16(message, MAX_MESSAGE_UNITS),
        error_type: error_type.map(|value| truncate_utf16(value, MAX_ERROR_TYPE_UNITS)),
    }
}

fn string_value(value: Option<&Value>) -> Option<&str> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text),
        _ => None,
    }
}

fn truncate_utf16(value: &str, max_units: usize) -> String {
    if value.encode_utf16().count() <= max_units {
        return value.to_string();
    }
    let units: Vec<u16> = value.encode_utf16().take(max_units).collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_failure_reads_nested_error_fields_and_code_fallback() {
        let failure = provider_failure(
            &json!({"error": {"message": "Insufficient credits", "type": "insufficient_quota"}})
                .to_string(),
        );
        assert_eq!(failure.message, "Insufficient credits");
        assert_eq!(failure.error_type.as_deref(), Some("insufficient_quota"));

        let failure = provider_failure(
            &json!({"error": {"message": "Slow down", "code": "rate_limit"}}).to_string(),
        );
        assert_eq!(failure.message, "Slow down");
        assert_eq!(failure.error_type.as_deref(), Some("rate_limit"));

        let failure = provider_failure(&json!({"error": {"type": "only_type"}}).to_string());
        assert_eq!(failure.message, "only_type");
        assert_eq!(failure.error_type.as_deref(), Some("only_type"));
    }

    #[test]
    fn provider_failure_reads_top_level_fields_and_respects_empty_nested_error() {
        let failure = provider_failure(&json!({"message": "Top", "code": "top_code"}).to_string());
        assert_eq!(failure.message, "Top");
        assert_eq!(failure.error_type.as_deref(), Some("top_code"));

        let raw = json!({"error": {}, "message": "Top"}).to_string();
        let failure = provider_failure(&raw);
        assert_eq!(
            failure.message,
            format!(
                "Provider request failed ({} bytes)",
                raw.encode_utf16().count()
            )
        );
        assert_eq!(failure.error_type, None);
    }

    #[test]
    fn provider_failure_fallback_counts_utf16_units_and_handles_non_objects() {
        let failure = provider_failure("gateway failure");
        assert_eq!(failure.message, "Provider request failed (15 bytes)");
        assert_eq!(failure.error_type, None);

        let failure = provider_failure("😀");
        assert_eq!(failure.message, "Provider request failed (2 bytes)");

        for raw in ["[]", "\"text\"", "null", "42", "{", "{\"message\":\"\"}"] {
            assert_eq!(
                provider_failure(raw).message,
                format!(
                    "Provider request failed ({} bytes)",
                    raw.encode_utf16().count()
                )
            );
        }
    }

    #[test]
    fn provider_failure_truncates_message_and_type_by_utf16_units() {
        let long_message = "😀".repeat(600);
        let long_type = "t".repeat(250);
        let raw = json!({"error": {"message": long_message, "type": long_type}}).to_string();
        let failure = provider_failure(&raw);
        assert_eq!(failure.message.encode_utf16().count(), 1_000);
        assert_eq!(failure.message, "😀".repeat(500));
        assert_eq!(
            failure.error_type.as_deref(),
            Some("t".repeat(200).as_str())
        );

        let odd_message = format!("a{}", "😀".repeat(600));
        let raw = json!({"error": {"message": odd_message}}).to_string();
        let failure = provider_failure(&raw);
        assert_eq!(failure.message.encode_utf16().count(), 1_000);
        assert!(failure.message.ends_with('\u{fffd}'));
    }

    #[test]
    fn client_user_agent_uses_package_version() {
        assert_eq!(
            CLIENT_USER_AGENT,
            format!("moros/{}", crate::support::version::VERSION)
        );
    }
}
