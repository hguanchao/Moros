//! 供应商模型发现（对应原 `config/model-discovery.ts` 与 `llm/google-endpoint.ts` 的端点辅助）。
//!
//! 只向供应商的 `/models` 端点发一次 GET，不修改任何配置。解析规则、错误文案、
//! 认证头、超时与取消语义均保持与原 TypeScript 实现一致。

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::schema::{ModelInputType, ModelReasoningEffort, ProviderApi};
use super::secrets::{SecretError, SecretResolverOptions, resolve_secret};
use crate::llm::google_endpoint::{google_base_url, google_model_id};

const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_ERROR_DETAIL_UNITS: usize = 300;
const MAX_REDIRECTS: usize = 20;

const MODEL_INPUT_TYPES: [ModelInputType; 4] = [
    ModelInputType::Text,
    ModelInputType::Image,
    ModelInputType::Video,
    ModelInputType::Pdf,
];

const MODEL_INPUT_PREFIXES: [&str; 4] = ["text", "image", "video", "pdf"];

const REASONING_EFFORTS: [ModelReasoningEffort; 6] = [
    ModelReasoningEffort::Minimal,
    ModelReasoningEffort::Low,
    ModelReasoningEffort::Medium,
    ModelReasoningEffort::High,
    ModelReasoningEffort::Xhigh,
    ModelReasoningEffort::Max,
];

/// 供应商 `/models` 接口返回的模型条目；能力字段取决于上游是否提供。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 上下文窗口（`context_window` / `context_length`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// 最大生成 Token（`max_output_tokens`）：写入模型表单的 `maxTokens`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<ModelInputType>>,
    /// 上游是否声明支持推理；仅在严格为 `true` 时出现。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts: Option<Vec<ModelReasoningEffort>>,
}

/// 读取供应商可用模型的输入；API Key 支持 `${ENV}` 与 `!command` 表达式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverProviderModelsInput {
    pub api: ProviderApi,
    pub base_url: String,
    pub api_key: String,
    pub timeout_ms: Option<u64>,
}

/// UI 发起的模型发现请求：可直接提供密钥，或复用已保存供应商的密钥。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverModelsRequest {
    pub api: ProviderApi,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// UI 发起的模型连通性测试请求；密钥可直传，也可复用已保存供应商的密钥。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestModelRequest {
    pub api: ProviderApi,
    pub base_url: String,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_proxy: Option<String>,
}

/// 模型连通性测试结果：成功时带截断后的响应预览，失败时带错误原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestModelResult {
    pub ok: bool,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 可注入的环境变量与取消令牌；`None` 时分别读取进程环境与不取消。
#[derive(Debug, Clone, Copy, Default)]
pub struct DiscoverProviderModelsOptions<'a> {
    pub env: Option<&'a HashMap<String, String>>,
    pub cancel: Option<&'a CancellationToken>,
}

/// 模型发现失败类型；`Display` 文案与原 TS 抛出的错误文案一致。
#[derive(Debug)]
pub enum DiscoverModelsError {
    /// Base URL 无法被 URL 解析器解析。
    InvalidBaseUrl,
    /// Base URL 协议不是 http/https。
    UnsupportedBaseUrlScheme,
    /// 去除首尾空白后 API Key 为空。
    MissingApiKey,
    /// `${ENV}` / `!command` 密钥解析失败。
    Secret(SecretError),
    /// 共享 HTTP 客户端初始化失败（正常环境不会发生）。
    ClientInit(String),
    /// 请求发送、重定向或读取响应失败（超时/取消由外层单独归类）。
    Request(reqwest::Error),
    /// 整体请求超过超时时间，且外部取消令牌未触发。
    Timeout,
    /// 外部取消令牌触发。
    Aborted,
    /// 供应商返回非 2xx 状态。
    HttpStatus { status: u16, detail: String },
    /// 2xx 响应体不是有效 JSON（含响应体读取失败）。
    InvalidJson,
    /// 解析后没有任何有效模型。
    NoModels,
}

impl fmt::Display for DiscoverModelsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBaseUrl => formatter.write_str("请填写有效的 Base URL"),
            Self::UnsupportedBaseUrlScheme => {
                formatter.write_str("Base URL 必须是 HTTP 或 HTTPS 地址")
            }
            Self::MissingApiKey => formatter.write_str("请先填写 API Key"),
            Self::Secret(error) => error.fmt(formatter),
            Self::ClientInit(message) => {
                write!(formatter, "Failed to initialize HTTP client: {message}")
            }
            Self::Request(error) => error.fmt(formatter),
            Self::Timeout => formatter.write_str("获取模型超时，请检查网络或 Base URL"),
            Self::Aborted => formatter.write_str("Model discovery aborted"),
            Self::HttpStatus { status, detail } if detail.is_empty() => {
                write!(formatter, "获取模型失败（HTTP {status}）")
            }
            Self::HttpStatus { status, detail } => {
                write!(formatter, "获取模型失败（HTTP {status}）：{detail}")
            }
            Self::InvalidJson => formatter.write_str("模型列表响应不是有效 JSON"),
            Self::NoModels => formatter.write_str("供应商未返回可用模型"),
        }
    }
}

impl Error for DiscoverModelsError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Secret(error) => Some(error),
            Self::Request(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SecretError> for DiscoverModelsError {
    fn from(error: SecretError) -> Self {
        Self::Secret(error)
    }
}

static HTTP_CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();

fn http_client() -> Result<&'static Client, DiscoverModelsError> {
    match HTTP_CLIENT.get_or_init(|| {
        Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS))
            .build()
            .map_err(|error| error.to_string())
    }) {
        Ok(client) => Ok(client),
        Err(message) => Err(DiscoverModelsError::ClientInit(message.clone())),
    }
}

/// 从供应商的 `/models` 接口读取模型列表；只发 GET，不修改任何配置。
///
/// 返回去重后的模型条目并保留供应商返回顺序；超时覆盖连接、响应头与响应体读取。
pub async fn discover_provider_models(
    input: &DiscoverProviderModelsInput,
    options: &DiscoverProviderModelsOptions<'_>,
) -> Result<Vec<DiscoveredModel>, DiscoverModelsError> {
    let base_url = if input.api == ProviderApi::GoogleGenerativeAi {
        google_base_url(&input.base_url)
    } else {
        input.base_url.clone()
    };
    let endpoint = models_endpoint(&base_url)?;
    let raw_key = input.api_key.trim();
    if raw_key.is_empty() {
        return Err(DiscoverModelsError::MissingApiKey);
    }
    let secret_options = SecretResolverOptions {
        env: options.env,
        cancel: options.cancel,
    };
    let api_key = resolve_secret(raw_key, &secret_options).await?;

    let client = http_client()?;
    let timeout_ms = input.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    let request = async {
        let mut builder = client
            .get(&endpoint)
            .header(reqwest::header::ACCEPT, "application/json");
        builder = match input.api {
            ProviderApi::AnthropicMessages => builder
                .header("x-api-key", api_key.as_str())
                .header("anthropic-version", "2023-06-01"),
            ProviderApi::GoogleGenerativeAi => builder.header("x-goog-api-key", api_key.as_str()),
            ProviderApi::ChatCompletions | ProviderApi::Responses => {
                builder.header("authorization", format!("Bearer {api_key}"))
            }
        };
        let response = builder.send().await.map_err(DiscoverModelsError::Request)?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await;
        if (200..300).contains(&status) {
            let bytes = bytes.map_err(|_| DiscoverModelsError::InvalidJson)?;
            Ok::<_, DiscoverModelsError>((status, bytes))
        } else {
            Ok::<_, DiscoverModelsError>((status, bytes.unwrap_or_default()))
        }
    };

    let outcome = if let Some(cancel) = options.cancel {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(DiscoverModelsError::Aborted),
            result = tokio::time::timeout(Duration::from_millis(timeout_ms), request) => result,
        }
    } else {
        tokio::time::timeout(Duration::from_millis(timeout_ms), request).await
    };
    let (status, body) = match outcome {
        Ok(result) => result?,
        Err(_elapsed) => {
            if options.cancel.is_some_and(|cancel| cancel.is_cancelled()) {
                return Err(DiscoverModelsError::Aborted);
            }
            return Err(DiscoverModelsError::Timeout);
        }
    };

    if (200..300).contains(&status) {
        let text = String::from_utf8_lossy(&body);
        let payload: Value =
            serde_json::from_str(&text).map_err(|_| DiscoverModelsError::InvalidJson)?;
        let models =
            extract_discovered_models(&payload, input.api == ProviderApi::GoogleGenerativeAi);
        if models.is_empty() {
            return Err(DiscoverModelsError::NoModels);
        }
        Ok(models)
    } else {
        let detail = error_detail(&body);
        Err(DiscoverModelsError::HttpStatus { status, detail })
    }
}

/// 规范化 Base URL 并拼接 `/models`；拒绝非 HTTP(S) 协议。
fn models_endpoint(value: &str) -> Result<String, DiscoverModelsError> {
    let mut url = Url::parse(value.trim()).map_err(|_| DiscoverModelsError::InvalidBaseUrl)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(DiscoverModelsError::UnsupportedBaseUrlScheme);
    }
    url.set_query(None);
    url.set_fragment(None);
    let path = format!("{}/models", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Ok(url.to_string())
}

/// 兼容 OpenAI `data`、部分供应商的 `models` 字段以及裸数组响应。
fn extract_discovered_models(payload: &Value, google: bool) -> Vec<DiscoveredModel> {
    let candidates: &[Value] = if let Value::Array(items) = payload {
        items
    } else if let Value::Object(object) = payload {
        if let Some(Value::Array(items)) = object.get("data") {
            items
        } else if let Some(Value::Array(items)) = object.get("models") {
            items
        } else {
            &[]
        }
    } else {
        &[]
    };

    let mut models = Vec::new();
    let mut seen = HashSet::new();
    for candidate in candidates {
        let Some(item) = normalize_model(candidate, google) else {
            continue;
        };
        if seen.insert(item.id.clone()) {
            models.push(item);
        }
    }
    models
}

fn first_non_null<const N: usize>(values: [Option<&Value>; N]) -> Option<&Value> {
    values.into_iter().flatten().find(|value| !value.is_null())
}

fn normalize_model(candidate: &Value, google: bool) -> Option<DiscoveredModel> {
    if let Value::String(value) = candidate {
        let id = value.trim();
        return (!id.is_empty()).then(|| DiscoveredModel {
            id: id.to_string(),
            name: None,
            context_window: None,
            max_tokens: None,
            input: None,
            reasoning: None,
            reasoning_efforts: None,
        });
    }
    let object = candidate.as_object()?;
    let id_value = first_non_null([object.get("id"), object.get("model"), object.get("name")])?;
    let raw_id = id_value.as_str()?.trim();
    if raw_id.is_empty() {
        return None;
    }
    let id = if google {
        google_model_id(raw_id)
    } else {
        raw_id.to_string()
    };
    let name_value = first_non_null([object.get("displayName"), object.get("display_name")])
        .or_else(|| {
            object
                .get("name")
                .filter(|value| !matches!(value, Value::String(name) if name == raw_id))
        });
    let name = name_value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned);
    let context_window = first_non_null([
        object.get("inputTokenLimit"),
        object.get("context_window"),
        object.get("context_length"),
    ])
    .and_then(positive_int);
    let max_tokens = first_non_null([
        object.get("outputTokenLimit"),
        object.get("max_output_tokens"),
    ])
    .and_then(positive_int);
    let input = extract_inputs(object.get("modalities"));
    let reasoning_efforts = extract_efforts(object);

    Some(DiscoveredModel {
        id,
        name,
        context_window,
        max_tokens,
        input,
        reasoning: matches!(object.get("reasoning"), Some(Value::Bool(true))).then_some(true),
        reasoning_efforts: (!reasoning_efforts.is_empty()).then_some(reasoning_efforts),
    })
}

fn positive_int(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    if let Some(value) = number.as_u64() {
        return (value > 0).then_some(value);
    }
    let value = number.as_f64()?;
    (value.is_finite() && value > 0.0 && value.fract() == 0.0 && value <= u64::MAX as f64)
        .then_some(value as u64)
}

fn extract_inputs(modalities: Option<&Value>) -> Option<Vec<ModelInputType>> {
    let input = modalities?.as_object()?.get("input")?.as_array()?;
    let mut found = [false; 4];
    for value in input {
        let Some(text) = value.as_str() else {
            continue;
        };
        let normalized = text.to_lowercase();
        for (index, prefix) in MODEL_INPUT_PREFIXES.iter().enumerate() {
            if normalized == *prefix
                || normalized
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
            {
                found[index] = true;
            }
        }
    }
    let mapped: Vec<ModelInputType> = MODEL_INPUT_TYPES
        .iter()
        .zip(found)
        .filter_map(|(input_type, seen)| seen.then_some(*input_type))
        .collect();
    (!mapped.is_empty()).then_some(mapped)
}

fn extract_efforts(candidate: &Map<String, Value>) -> Vec<ModelReasoningEffort> {
    let mut found = [false; 6];
    if let Some(levels) = candidate.get("reasoning_levels").and_then(Value::as_array) {
        for value in levels {
            record_effort(value, &mut found);
        }
    }
    if let Some(levels) = candidate
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
    {
        for entry in levels {
            if let Some(object) = entry.as_object()
                && let Some(value) = object.get("effort")
            {
                record_effort(value, &mut found);
            }
        }
    }
    REASONING_EFFORTS
        .iter()
        .zip(found)
        .filter_map(|(effort, seen)| seen.then_some(*effort))
        .collect()
}

fn record_effort(value: &Value, found: &mut [bool; 6]) {
    let Some(level) = value.as_str() else {
        return;
    };
    let index = match level {
        "minimal" => 0,
        "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" => 4,
        "max" => 5,
        _ => return,
    };
    found[index] = true;
}

fn error_detail(body: &[u8]) -> String {
    let raw = String::from_utf8_lossy(body);
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Ok(value) = serde_json::from_str::<Value>(raw)
        && let Some(object) = value.as_object()
    {
        if let Some(Value::String(message)) = object.get("error") {
            return truncate_detail(message);
        }
        if let Some(nested) = object.get("error").and_then(Value::as_object)
            && let Some(Value::String(message)) = nested.get("message")
        {
            return truncate_detail(message);
        }
        if let Some(Value::String(message)) = object.get("message") {
            return truncate_detail(message);
        }
    }
    truncate_detail(raw)
}

/// 按 JS UTF-16 长度截断：超过 300 时取前 299 单元并追加 `…`。
fn truncate_detail(value: &str) -> String {
    if value.encode_utf16().count() <= MAX_ERROR_DETAIL_UNITS {
        return value.to_string();
    }
    let mut truncated = String::new();
    let mut units = 0;
    for ch in value.chars() {
        let width = ch.len_utf16();
        if units + width > MAX_ERROR_DETAIL_UNITS - 1 {
            break;
        }
        truncated.push(ch);
        units += width;
    }
    truncated.push('…');
    truncated
}
