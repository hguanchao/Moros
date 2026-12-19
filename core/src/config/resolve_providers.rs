//! 将激活配置解析为 LLM 客户端可直接使用的供应商与模型设置。
//!
//! 对应原 `config/resolve-providers.ts`：显式 `provider.apiKey` 优先，缺失时按协议回退
//! 环境变量；密钥支持 `${ENV}`、`!command` 与字面量。空 API Key 时允许本地端点，或已有
//! 凭据类 header（`authorization` / `api.?key` / `token`）通过。

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::schema::{AppConfig, ModelInputType, ProviderApi, ProvidersFile};
use super::secrets::{SecretError, SecretResolverOptions, resolve_secret};

/// 解析后的激活供应商与模型参数；字段顺序与 TS `ResolvedProvider` 接口一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedProvider {
    pub name: String,
    pub api: ProviderApi,
    pub base_url: String,
    pub api_key: String,
    pub headers: BTreeMap<String, String>,
    pub timeout_ms: u64,
    pub model_id: String,
    pub max_tokens: u64,
    pub context_window: u64,
    pub reasoning: bool,
    pub input: Vec<ModelInputType>,
}

/// 解析激活供应商时可注入的环境变量与取消信号。
#[derive(Debug, Clone, Copy, Default)]
pub struct ProviderResolutionOptions<'a> {
    /// 自定义环境变量表；`None` 时读进程环境。
    pub env: Option<&'a HashMap<String, String>>,
    /// 取消 `!command` 子进程用的取消令牌。
    pub cancel: Option<&'a CancellationToken>,
}

/// `resolve_active_provider` 的失败类型；报错文案与原 TS 错误一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderResolveError {
    /// 配置里的 provider 不存在于注册表。
    UnknownProvider(String),
    /// 配置里的 model 不存在于该 provider 的模型列表。
    UnknownModel { provider: String, model: String },
    /// 需要判断本地端点时 `baseUrl` 不是合法 URL。
    InvalidBaseUrl,
    /// 远端端点既没有 API Key，也没有凭据类 header。
    NoApiKey { provider: String },
    /// 密钥表达式解析失败。
    Secret(SecretError),
}

impl fmt::Display for ProviderResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownProvider(provider) => {
                write!(formatter, "Unknown provider configured: {provider}")
            }
            Self::UnknownModel { provider, model } => {
                write!(formatter, "Unknown model configured: {provider}/{model}")
            }
            Self::InvalidBaseUrl => formatter.write_str("Invalid URL"),
            Self::NoApiKey { provider } => {
                write!(formatter, "Provider {provider} has no API key configured")
            }
            Self::Secret(error) => error.fmt(formatter),
        }
    }
}

impl Error for ProviderResolveError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Secret(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SecretError> for ProviderResolveError {
    fn from(error: SecretError) -> Self {
        Self::Secret(error)
    }
}

/// 将激活配置解析为供应商与模型设置；未指定 provider 或 model 时返回 `None`。
pub async fn resolve_active_provider(
    config: &AppConfig,
    providers: &ProvidersFile,
    options: &ProviderResolutionOptions<'_>,
) -> Result<Option<ResolvedProvider>, ProviderResolveError> {
    let Some(provider_name) = config.provider.as_deref() else {
        return Ok(None);
    };
    let Some(model_id) = config.model.as_deref() else {
        return Ok(None);
    };
    if provider_name.is_empty() || model_id.is_empty() {
        return Ok(None);
    }

    let provider = providers
        .providers
        .get(provider_name)
        .ok_or_else(|| ProviderResolveError::UnknownProvider(provider_name.to_string()))?;
    let model = provider
        .models
        .iter()
        .find(|candidate| candidate.id == model_id)
        .ok_or_else(|| ProviderResolveError::UnknownModel {
            provider: provider_name.to_string(),
            model: model_id.to_string(),
        })?;

    let fallback_key = fallback_api_key_lookup(provider.api, options.env);
    let configured_key = if provider.api_key.is_empty() {
        fallback_key.unwrap_or_default()
    } else {
        provider.api_key.clone()
    };
    let secret_options = SecretResolverOptions {
        env: options.env,
        cancel: options.cancel,
    };
    let api_key = if configured_key.is_empty() {
        String::new()
    } else {
        resolve_secret(&configured_key, &secret_options).await?
    };

    if api_key.is_empty() {
        // 与原实现一致：先判断本地端点（非法 URL 在此报错），再看凭据类 header。
        let is_local = is_local_endpoint(&provider.base_url)?;
        if !is_local && !has_credential_header(provider.headers.as_ref()) {
            return Err(ProviderResolveError::NoApiKey {
                provider: provider_name.to_string(),
            });
        }
    }

    let mut headers = BTreeMap::new();
    if let Some(configured_headers) = &provider.headers {
        for (name, value) in configured_headers {
            let resolved = resolve_secret(value, &secret_options).await?;
            headers.insert(name.clone(), resolved);
        }
    }

    Ok(Some(ResolvedProvider {
        name: provider_name.to_string(),
        api: provider.api,
        base_url: provider.base_url.clone(),
        api_key,
        headers,
        timeout_ms: provider.timeout_ms,
        model_id: model.id.clone(),
        max_tokens: model.max_tokens,
        context_window: model.context_window.unwrap_or(0),
        reasoning: model.reasoning,
        input: model.input.clone(),
    }))
}

/// 判断 URL 主机名是否属于本机回环地址；非法 URL 返回 `InvalidBaseUrl`。
pub fn is_local_endpoint(base_url: &str) -> Result<bool, ProviderResolveError> {
    let url = Url::parse(base_url).map_err(|_| ProviderResolveError::InvalidBaseUrl)?;
    let raw_hostname = url.host_str().unwrap_or("").to_lowercase();
    let hostname = raw_hostname
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(&raw_hostname);
    Ok(hostname == "localhost"
        || hostname.ends_with(".localhost")
        || hostname == "127.0.0.1"
        || hostname == "::1")
}

fn has_credential_header(headers: Option<&BTreeMap<String, String>>) -> bool {
    headers.is_some_and(|headers| {
        headers
            .iter()
            .any(|(name, value)| !value.is_empty() && is_credential_header_name(name))
    })
}

/// 等价于正则 `/authorization|api.?key|token/i`；`api.?key` 中 `.?` 最多一个非换行字符。
fn is_credential_header_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("authorization") || lower.contains("token") || contains_api_key(&lower)
}

fn contains_api_key(lower: &str) -> bool {
    let mut rest = lower;
    while let Some(index) = rest.find("api") {
        let after = &rest[index + 3..];
        if after.starts_with("key") {
            return true;
        }
        if let Some(first) = after.chars().next()
            && !matches!(first, '\n' | '\r' | '\u{2028}' | '\u{2029}')
            && after[first.len_utf8()..].starts_with("key")
        {
            return true;
        }
        // `find` 命中的 `api` 以 ASCII 'a' 开头，前进一个字节不会切坏 UTF-8。
        rest = &rest[index + 1..];
    }
    false
}

/// 按协议选择默认环境变量；Google 优先 `GEMINI_API_KEY`，并兼容 `GOOGLE_API_KEY`。
pub fn fallback_api_key(api: ProviderApi, env: &HashMap<String, String>) -> Option<String> {
    fallback_api_key_lookup(api, Some(env))
}

fn fallback_api_key_lookup(
    api: ProviderApi,
    env: Option<&HashMap<String, String>>,
) -> Option<String> {
    match api {
        ProviderApi::AnthropicMessages => env_value("ANTHROPIC_API_KEY", env),
        ProviderApi::GoogleGenerativeAi => {
            env_value("GEMINI_API_KEY", env).or_else(|| env_value("GOOGLE_API_KEY", env))
        }
        ProviderApi::ChatCompletions | ProviderApi::Responses => env_value("OPENAI_API_KEY", env),
    }
}

fn env_value(name: &str, env: Option<&HashMap<String, String>>) -> Option<String> {
    match env {
        Some(env) => env.get(name).cloned(),
        None => std::env::var(name).ok(),
    }
}
