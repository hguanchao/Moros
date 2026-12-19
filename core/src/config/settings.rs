//! 设置快照与供应商注册表管理（对应原 `config/settings.ts`）。
//!
//! 设置页读写全局 `~/.moros/config.toml` 与 `~/.moros/providers.json`：
//! 读取快照时把密钥脱敏；写回时保留 `providers.json` 的字段顺序与未知字段，
//! 写后清理已经失效的默认供应商/模型引用。`config.toml` 的局部补写复用
//! `config/writer.rs`，本模块只负责 schema 校验、供应商合并与快照组装。

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};
use tokio::fs;
use url::Url;

use super::ConfigSkip;
use super::loader::{ConfigLoaderError, ConfigLoaderOptions, load_config};
use super::schema::{AppConfig, ModelConfig, ProviderApi, parse_model, parse_providers_file};
use super::writer::{
    CompactionSettingsPatch, ConfigWriterError, GlobalConfigPatch, LimitsSettingsPatch,
    LspSettingsPatch, MemorySettingsPatch, RetrySettingsPatch, SettingEdit, SettingsPatch,
    UiSettingsPatch, update_global_config, update_global_settings,
};
use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::is_missing_path;

/// zod `.int()` 的安全整数上限。
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
/// `ProviderSchema` 中 `timeoutMs` 的默认值。
const DEFAULT_TIMEOUT_MS: u64 = 120_000;

const REASONING_EFFORTS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const APPROVAL_POLICIES: &[&str] = &["ask", "auto", "yolo"];
const CLIENT_IDENTITIES: &[&str] = &[
    "default",
    "codex",
    "claude-code",
    "opencode",
    "zcode",
    "antigravity",
];
const PROXY_MODES: &[&str] = &["system", "direct", "manual"];
const MEMORY_MODES: &[&str] = &["incremental", "explicit_only", "off"];
const UI_THEMES: &[&str] = &["auto", "light", "dark"];
const UI_LANGUAGES: &[&str] = &["auto", "zh-CN", "en"];
const UI_NOTIFY_MODES: &[&str] = &["auto", "bell", "desktop", "off"];
const WORK_STEP_DETAILS: &[&str] = &["minimal", "standard", "detailed", "full"];

const SETTINGS_PATCH_KEYS: &[&str] = &[
    "provider",
    "model",
    "reasoningEffort",
    "approval",
    "clientIdentity",
    "shellPath",
    "proxyMode",
    "httpProxy",
    "limits",
    "retry",
    "memory",
    "lsp",
    "compaction",
    "ui",
];
const PROVIDER_DRAFT_KEYS: &[&str] =
    &["api", "baseUrl", "apiKey", "headers", "timeoutMs", "models"];

/// 设置/供应商操作错误；文件类错误保留与 TS 一致的展示文案与原始 cause。
#[derive(Debug)]
pub enum SettingsError {
    Message(String),
    Validation(String),
    CannotReadProviderRegistry {
        path: PathBuf,
        source: Box<dyn Error + Send + Sync>,
    },
    Loader(ConfigLoaderError),
    Writer(ConfigWriterError),
    WriteProviders(io::Error),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(message) | Self::Validation(message) => formatter.write_str(message),
            Self::CannotReadProviderRegistry { path, .. } => {
                write!(
                    formatter,
                    "Cannot read provider registry {}",
                    path.display()
                )
            }
            Self::Loader(error) => error.fmt(formatter),
            Self::Writer(error) => error.fmt(formatter),
            Self::WriteProviders(error) => error.fmt(formatter),
        }
    }
}

impl Error for SettingsError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Message(_) | Self::Validation(_) => None,
            Self::CannotReadProviderRegistry { source, .. } => {
                Some(source.as_ref() as &(dyn Error + 'static))
            }
            Self::Loader(error) => Some(error),
            Self::Writer(error) => Some(error),
            Self::WriteProviders(error) => Some(error),
        }
    }
}

impl From<ConfigLoaderError> for SettingsError {
    fn from(error: ConfigLoaderError) -> Self {
        Self::Loader(error)
    }
}

impl From<ConfigWriterError> for SettingsError {
    fn from(error: ConfigWriterError) -> Self {
        Self::Writer(error)
    }
}

/// 密钥来源：空、环境变量（`${NAME}`）、命令（`!command`）或明文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretSource {
    Empty,
    Env,
    Command,
    Literal,
}

/// 设置页可见的密钥脱敏结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecretView {
    pub display: String,
    pub source: SecretSource,
}

/// 设置页可见的供应商视图；不含明文密钥，敏感 header 已脱敏。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub name: String,
    pub api: ProviderApi,
    pub base_url: String,
    pub timeout_ms: u64,
    pub models: Vec<ModelConfig>,
    pub api_key: SecretView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
}

/// 设置页快照：配置、脱敏后的供应商列表、丢弃诊断与两个配置文件路径。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    pub config: AppConfig,
    pub providers: Vec<ProviderView>,
    pub skipped: Vec<ConfigSkip>,
    pub config_path: String,
    pub providers_path: String,
}

/// 供应商新增/编辑草稿；未给出的字段沿用原值，`api_key: "***"` 保留原密钥。
///
/// 由 [`parse_provider_draft`] 解析后的草稿中 `timeout_ms` 恒为 `Some(120_000)`
/// （对齐 `ProviderDraftSchema` 保留的默认值）；手工构造为 `None` 时合并同样按
/// 120000 覆盖原值。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDraft {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<ProviderApi>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ModelConfig>>,
}

fn config_path(home_dir: &Path) -> PathBuf {
    home_dir.join(".moros").join("config.toml")
}

fn providers_path(home_dir: &Path) -> PathBuf {
    home_dir.join(".moros").join("providers.json")
}

/// 读取设置快照（密钥脱敏）。
pub async fn read_settings(home_dir: &Path) -> Result<SettingsSnapshot, SettingsError> {
    let loaded = load_config(&ConfigLoaderOptions {
        home_dir: home_dir.to_path_buf(),
        project_root: None,
    })
    .await?;
    let providers = loaded
        .providers
        .providers
        .iter()
        .map(|(name, provider)| ProviderView {
            name: name.clone(),
            api: provider.api,
            base_url: provider.base_url.clone(),
            timeout_ms: provider.timeout_ms,
            models: provider.models.clone(),
            api_key: describe_secret(&provider.api_key),
            headers: provider.headers.as_ref().map(mask_headers),
        })
        .collect();
    Ok(SettingsSnapshot {
        config: loaded.config,
        providers,
        skipped: loaded.skipped,
        config_path: config_path(home_dir).to_string_lossy().into_owned(),
        providers_path: providers_path(home_dir).to_string_lossy().into_owned(),
    })
}

/// 校验并写回全局设置补丁，随后返回最新设置快照。
pub async fn write_settings(
    home_dir: &Path,
    patch: &SettingsPatch,
) -> Result<SettingsSnapshot, SettingsError> {
    validate_settings_patch(patch).map_err(SettingsError::Validation)?;
    update_global_settings(patch, home_dir).await?;
    read_settings(home_dir).await
}

/// 读取供应商原始密钥表达式（`${ENV}` / `!command` 原样返回）。
pub async fn reveal_provider_secret(home_dir: &Path, name: &str) -> Result<String, SettingsError> {
    let providers = read_providers_json(home_dir).await?;
    let Some(provider) = providers.get(name).filter(|value| is_truthy(value)) else {
        return Err(SettingsError::Message(format!("Unknown provider: {name}")));
    };
    let Some(object) = provider.as_object() else {
        return Ok(String::new());
    };
    match object.get("apiKey") {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.clone()),
        Some(other) => Ok(other.to_string()),
    }
}

/// 新增或更新供应商；未给出的字段沿用原值，`api_key: "***"` 时保留原密钥。
pub async fn upsert_provider(
    home_dir: &Path,
    name: &str,
    draft: &ProviderDraft,
) -> Result<SettingsSnapshot, SettingsError> {
    if name.trim().is_empty() {
        return Err(SettingsError::Message(
            "Provider name must not be empty".to_string(),
        ));
    }
    validate_provider_draft(draft).map_err(SettingsError::Validation)?;

    let mut providers = read_providers_json(home_dir).await?;
    let existing = providers.get(name).cloned();
    let mut merged = match &existing {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };

    // 与 `stripUndefined(ProviderDraftSchema.parse(draft))` 去掉 apiKey 后的字段顺序一致。
    if let Some(api) = &draft.api {
        merged.insert(
            "api".to_string(),
            Value::String(provider_api_str(*api).to_string()),
        );
    }
    if let Some(base_url) = &draft.base_url {
        merged.insert("baseUrl".to_string(), Value::String(base_url.clone()));
    }
    if let Some(headers) = &draft.headers {
        let mut object = Map::new();
        for (key, value) in headers {
            object.insert(key.clone(), Value::String(value.clone()));
        }
        merged.insert("headers".to_string(), Value::Object(object));
    }
    // `.partial()` 保留了 ProviderSchema 的 timeoutMs 默认值：缺省也覆盖为 120000。
    let timeout_ms = draft.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    merged.insert("timeoutMs".to_string(), Value::Number(timeout_ms.into()));

    if let Some(api_key) = &draft.api_key
        && api_key != "***"
    {
        merged.insert("apiKey".to_string(), Value::String(api_key.clone()));
    }
    if !merged.contains_key("apiKey") {
        merged.insert("apiKey".to_string(), Value::String(String::new()));
    }

    let models_value = if let Some(models) = &draft.models {
        serde_json::to_value(models).map_err(|error| SettingsError::Message(error.to_string()))?
    } else {
        match existing
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|map| map.get("models"))
        {
            None | Some(Value::Null) => Value::Array(Vec::new()),
            Some(value) => value.clone(),
        }
    };
    // TS 侧先 delete merged.models 再赋回，模型数组固定移到对象末尾。
    remove_map_key(&mut merged, "models");
    merged.insert("models".to_string(), models_value);

    providers.insert(name.to_string(), Value::Object(merged));
    validate_target_provider(&providers, name)?;
    write_providers_json(home_dir, providers).await?;
    clear_invalid_default_selection(home_dir).await?;
    read_settings(home_dir).await
}

/// 重命名供应商；保留原配置的全部字段（含密钥与 headers）。
pub async fn rename_provider(
    home_dir: &Path,
    from: &str,
    to: &str,
) -> Result<SettingsSnapshot, SettingsError> {
    let next_name = to.trim();
    if next_name.is_empty() {
        return Err(SettingsError::Message(
            "Provider name must not be empty".to_string(),
        ));
    }
    let mut providers = read_providers_json(home_dir).await?;
    let Some(provider) = providers
        .get(from)
        .filter(|value| is_truthy(value))
        .cloned()
    else {
        return Err(SettingsError::Message(format!("Unknown provider: {from}")));
    };
    if from != next_name && providers.contains_key(next_name) {
        return Err(SettingsError::Message(format!(
            "Provider {next_name} already exists"
        )));
    }
    remove_map_key(&mut providers, from);
    providers.insert(next_name.to_string(), provider);
    validate_target_provider(&providers, next_name)?;
    write_providers_json(home_dir, providers).await?;

    // 若该供应商是当前激活项，同步更新 config.toml 的 provider 引用。
    if from != next_name {
        let loaded = load_config(&ConfigLoaderOptions {
            home_dir: home_dir.to_path_buf(),
            project_root: None,
        })
        .await?;
        if loaded.config.provider.as_deref() == Some(from) {
            update_global_config(
                &GlobalConfigPatch {
                    provider: Some(next_name.to_string()),
                    model: None,
                    reasoning_effort: None,
                },
                home_dir,
            )
            .await?;
        }
    }
    clear_invalid_default_selection(home_dir).await?;
    read_settings(home_dir).await
}

/// 删除供应商；不存在时返回 `Unknown provider`。
pub async fn delete_provider(
    home_dir: &Path,
    name: &str,
) -> Result<SettingsSnapshot, SettingsError> {
    let mut providers = read_providers_json(home_dir).await?;
    if !providers.get(name).is_some_and(is_truthy) {
        return Err(SettingsError::Message(format!("Unknown provider: {name}")));
    }
    remove_map_key(&mut providers, name);
    write_providers_json(home_dir, providers).await?;
    clear_invalid_default_selection(home_dir).await?;
    read_settings(home_dir).await
}

/// 供应商注册表变更后清理失效的默认模型引用。
async fn clear_invalid_default_selection(home_dir: &Path) -> Result<(), SettingsError> {
    let loaded = load_config(&ConfigLoaderOptions {
        home_dir: home_dir.to_path_buf(),
        project_root: None,
    })
    .await?;
    let provider = loaded.config.provider.as_deref();
    let model = loaded.config.model.as_deref();
    if provider.is_none() && model.is_none() {
        return Ok(());
    }
    let registered = match (provider, model) {
        (Some(provider_name), Some(model_name)) => loaded
            .providers
            .providers
            .get(provider_name)
            .is_some_and(|config| {
                config
                    .models
                    .iter()
                    .any(|candidate| candidate.id == model_name)
            }),
        _ => false,
    };
    if !registered {
        let patch = SettingsPatch {
            provider: Some(SettingEdit::Delete),
            model: Some(SettingEdit::Delete),
            ..SettingsPatch::default()
        };
        update_global_settings(&patch, home_dir).await?;
    }
    Ok(())
}

/// 读取原始 `providers.json` 的 `providers` 对象；缺失或形状不符时返回空表。
async fn read_providers_json(home_dir: &Path) -> Result<Map<String, Value>, SettingsError> {
    let path = providers_path(home_dir);
    let content = match fs::read_to_string(&path).await {
        Ok(content) => content,
        Err(error) if is_missing_path(&error) => return Ok(Map::new()),
        Err(error) => {
            return Err(SettingsError::CannotReadProviderRegistry {
                path,
                source: Box::new(error),
            });
        }
    };
    match serde_json::from_str::<Value>(&content) {
        Ok(Value::Object(mut root)) => match root.remove("providers") {
            Some(Value::Object(providers)) => Ok(providers),
            _ => Ok(Map::new()),
        },
        Ok(_) => Ok(Map::new()),
        Err(error) => Err(SettingsError::CannotReadProviderRegistry {
            path,
            source: Box::new(error),
        }),
    }
}

/// 以 2 空格缩进 JSON + 结尾换行原子写回 `providers.json`。
async fn write_providers_json(
    home_dir: &Path,
    providers: Map<String, Value>,
) -> Result<(), SettingsError> {
    let mut root = Map::new();
    root.insert("providers".to_string(), Value::Object(providers));
    let mut text = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|error| SettingsError::Message(error.to_string()))?;
    text.push('\n');
    atomic_write_file(&providers_path(home_dir), text)
        .await
        .map_err(SettingsError::WriteProviders)
}

/// 校验候选注册表中目标供应商仍被保留；否则按 TS 文案报 `Invalid provider`。
fn validate_target_provider(
    providers: &Map<String, Value>,
    name: &str,
) -> Result<(), SettingsError> {
    let mut root = Map::new();
    root.insert("providers".to_string(), Value::Object(providers.clone()));
    let parsed = parse_providers_file(&Value::Object(root)).map_err(SettingsError::Message)?;
    if parsed.providers.providers.contains_key(name) {
        return Ok(());
    }
    let target_path = format!("providers.{name}");
    let reason = parsed
        .skipped
        .iter()
        .find(|skip| skip.path == target_path)
        .map(|skip| skip.reason.clone())
        .unwrap_or_else(|| "invalid provider".to_string());
    Err(SettingsError::Message(format!(
        "Invalid provider {name}: {reason}"
    )))
}

/// 按原顺序删除 Map 中的键（`serde_json::Map` 的 `remove` 在保序模式下可能交换尾部）。
fn remove_map_key(map: &mut Map<String, Value>, key: &str) -> Option<Value> {
    if !map.contains_key(key) {
        return None;
    }
    let mut next = Map::new();
    let mut removed = None;
    for (existing_key, value) in std::mem::take(map) {
        if existing_key == key {
            removed = Some(value);
        } else {
            next.insert(existing_key, value);
        }
    }
    *map = next;
    removed
}

fn describe_secret(value: &str) -> SecretView {
    if value.is_empty() {
        return SecretView {
            display: String::new(),
            source: SecretSource::Empty,
        };
    }
    if is_env_placeholder(value) {
        return SecretView {
            display: value.to_string(),
            source: SecretSource::Env,
        };
    }
    if value.starts_with('!') {
        return SecretView {
            display: value.to_string(),
            source: SecretSource::Command,
        };
    }
    SecretView {
        display: "***".to_string(),
        source: SecretSource::Literal,
    }
}

fn is_env_placeholder(value: &str) -> bool {
    let Some(inner) = value
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return false;
    };
    let mut chars = inner.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn mask_headers(headers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    headers
        .iter()
        .map(|(key, value)| {
            let masked = if header_is_secret(key) {
                "***".to_string()
            } else {
                value.clone()
            };
            (key.clone(), masked)
        })
        .collect()
}

/// 等价于 `/api.?key|authorization|cookie|secret|token|password/i`。
fn header_is_secret(key: &str) -> bool {
    let lower = key.to_lowercase();
    if ["authorization", "cookie", "secret", "token", "password"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return true;
    }
    let mut offset = 0;
    while let Some(position) = lower[offset..].find("api") {
        let rest = &lower[offset + position + 3..];
        if rest.starts_with("key") {
            return true;
        }
        if let Some(character) = rest.chars().next()
            && !matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}')
            && rest[character.len_utf8()..].starts_with("key")
        {
            return true;
        }
        offset += position + 3;
    }
    false
}

fn provider_api_str(api: ProviderApi) -> &'static str {
    match api {
        ProviderApi::AnthropicMessages => "anthropic-messages",
        ProviderApi::ChatCompletions => "chat-completions",
        ProviderApi::Responses => "responses",
        ProviderApi::GoogleGenerativeAi => "google-generative-ai",
    }
}

fn parse_provider_api(value: &str) -> Option<ProviderApi> {
    match value {
        "anthropic-messages" => Some(ProviderApi::AnthropicMessages),
        "chat-completions" => Some(ProviderApi::ChatCompletions),
        "responses" => Some(ProviderApi::Responses),
        "google-generative-ai" => Some(ProviderApi::GoogleGenerativeAi),
        _ => None,
    }
}

/// 校验 http/https URL；错误文案对齐现有 schema 风格。
fn check_http_url(value: &str, path: &str) -> Result<(), String> {
    let url = Url::parse(value).map_err(|_| format!("invalid URL at {path}"))?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(())
    } else {
        Err(format!("{path} must use HTTP or HTTPS"))
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(boolean) => *boolean,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(string) => !string.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn json_safe_u64(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    if let Some(integer) = number.as_u64() {
        return (integer <= MAX_SAFE_INTEGER).then_some(integer);
    }
    let float = number.as_f64()?;
    if float.is_finite() && float >= 0.0 && float.fract() == 0.0 && float <= MAX_SAFE_INTEGER as f64
    {
        Some(float as u64)
    } else {
        None
    }
}

/// 解析 `SettingsPatchSchema` 形状的 JSON 为写回补丁。
pub fn parse_settings_patch(value: &Value) -> Result<SettingsPatch, String> {
    let Some(object) = value.as_object() else {
        return Err("Invalid input: expected object".to_string());
    };
    let unknown: Vec<String> = object
        .keys()
        .filter(|key| !SETTINGS_PATCH_KEYS.contains(&key.as_str()))
        .map(|key| format!("\"{key}\""))
        .collect();
    if !unknown.is_empty() {
        return Err(format!("Unrecognized key: {}", unknown.join(", ")));
    }

    let patch = SettingsPatch {
        provider: parse_nonempty_string_value(object, "provider", "provider")?,
        model: parse_nonempty_string_value(object, "model", "model")?,
        reasoning_effort: parse_enum_value(
            object,
            "reasoningEffort",
            "reasoningEffort",
            REASONING_EFFORTS,
        )?,
        approval: parse_enum_value(object, "approval", "approval", APPROVAL_POLICIES)?,
        client_identity: parse_enum_value(
            object,
            "clientIdentity",
            "clientIdentity",
            CLIENT_IDENTITIES,
        )?,
        shell_path: parse_nullable_string_value(object, "shellPath", "shellPath", false)?,
        proxy_mode: parse_enum_value(object, "proxyMode", "proxyMode", PROXY_MODES)?,
        http_proxy: parse_nullable_string_value(object, "httpProxy", "httpProxy", true)?,
        limits: parse_section(object, "limits", parse_limits_patch)?,
        retry: parse_section(object, "retry", parse_retry_patch)?,
        memory: parse_section(object, "memory", parse_memory_patch)?,
        lsp: parse_section(object, "lsp", parse_lsp_patch)?,
        compaction: parse_section(object, "compaction", parse_compaction_patch)?,
        ui: parse_section(object, "ui", parse_ui_patch)?,
    };
    validate_settings_patch(&patch)?;
    Ok(patch)
}

/// 解析 `ProviderDraftSchema` 形状的 JSON 为供应商草稿。
pub fn parse_provider_draft(value: &Value) -> Result<ProviderDraft, String> {
    let Some(object) = value.as_object() else {
        return Err("Invalid input: expected object".to_string());
    };
    let unknown: Vec<String> = object
        .keys()
        .filter(|key| !PROVIDER_DRAFT_KEYS.contains(&key.as_str()))
        .map(|key| format!("\"{key}\""))
        .collect();
    if !unknown.is_empty() {
        return Err(format!("Unrecognized key: {}", unknown.join(", ")));
    }

    let api = match object.get("api") {
        None => None,
        Some(Value::String(api)) => Some(parse_provider_api(api).ok_or_else(|| {
            "Invalid option at api: expected one of \"anthropic-messages\"|\"chat-completions\"|\"responses\"|\"google-generative-ai\""
                .to_string()
        })?),
        Some(_) => return Err("Invalid input at api: expected string".to_string()),
    };
    let base_url = match object.get("baseUrl") {
        None => None,
        Some(Value::String(base_url)) => {
            check_http_url(base_url, "baseUrl")?;
            Some(base_url.clone())
        }
        Some(_) => return Err("Invalid input at baseUrl: expected string".to_string()),
    };
    let api_key = match object.get("apiKey") {
        None => None,
        Some(Value::String(api_key)) => Some(api_key.clone()),
        Some(_) => return Err("Invalid input at apiKey: expected string".to_string()),
    };
    let headers = match object.get("headers") {
        None => None,
        Some(value) => Some(parse_headers_value(value, "headers")?),
    };
    let timeout_ms = Some(match object.get("timeoutMs") {
        None => DEFAULT_TIMEOUT_MS,
        Some(value) => {
            let Some(timeout) = json_safe_u64(value) else {
                return Err("Invalid input at timeoutMs: expected int".to_string());
            };
            if timeout == 0 {
                return Err("Too small at timeoutMs: expected number to be >0".to_string());
            }
            timeout
        }
    });
    let models = match object.get("models") {
        None => None,
        Some(Value::Array(items)) => {
            let mut models = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let model = parse_model(item)
                    .map_err(|reason| format!("Invalid model at models[{index}]: {reason}"))?;
                models.push(model);
            }
            Some(models)
        }
        Some(_) => return Err("Invalid input at models: expected array".to_string()),
    };

    let draft = ProviderDraft {
        api,
        base_url,
        api_key,
        headers,
        timeout_ms,
        models,
    };
    validate_provider_draft(&draft)?;
    Ok(draft)
}

fn parse_nonempty_string_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<SettingEdit<String>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => {
            Ok(Some(SettingEdit::Set(value.clone())))
        }
        Some(Value::String(_)) => Err(format!(
            "Too small at {path}: expected string to have >=1 characters"
        )),
        Some(_) => Err(format!("Invalid input at {path}: expected string")),
    }
}

fn parse_enum_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    allowed: &[&str],
) -> Result<Option<SettingEdit<String>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => {
            if allowed.contains(&value.as_str()) {
                Ok(Some(SettingEdit::Set(value.clone())))
            } else {
                Err(format!(
                    "Invalid option at {path}: expected one of {}",
                    allowed.join("|")
                ))
            }
        }
        Some(_) => Err(format!("Invalid input at {path}: expected string")),
    }
}

fn parse_nullable_string_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    require_http_url: bool,
) -> Result<Option<SettingEdit<String>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(SettingEdit::Delete)),
        Some(Value::String(value)) => {
            if require_http_url {
                check_http_url(value, path)?;
            }
            Ok(Some(SettingEdit::Set(value.clone())))
        }
        Some(_) => Err(format!("Invalid input at {path}: expected string or null")),
    }
}

fn parse_section<T, F>(
    object: &Map<String, Value>,
    key: &str,
    parser: F,
) -> Result<Option<T>, String>
where
    F: FnOnce(&Map<String, Value>) -> Result<T, String>,
{
    match object.get(key) {
        None => Ok(None),
        Some(Value::Object(section)) => parser(section).map(Some),
        Some(_) => Err(format!("Invalid input at {key}: expected object")),
    }
}

fn parse_integer_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    min: u64,
    max: Option<u64>,
) -> Result<Option<SettingEdit<u64>>, String> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Some(number) = json_safe_u64(value) else {
        return Err(format!("Invalid input at {path}: expected int"));
    };
    if number < min {
        return Err(format!(
            "Too small at {path}: expected number to be >={min}"
        ));
    }
    if let Some(limit) = max
        && number > limit
    {
        return Err(format!(
            "Too big at {path}: expected number to be <={limit}"
        ));
    }
    Ok(Some(SettingEdit::Set(number)))
}

fn parse_float_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    min: f64,
    max: Option<f64>,
) -> Result<Option<SettingEdit<f64>>, String> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Some(number) = value.as_f64() else {
        return Err(format!("Invalid input at {path}: expected number"));
    };
    if !number.is_finite() {
        return Err(format!("Invalid input at {path}: expected finite number"));
    }
    if number < min {
        return Err(format!(
            "Too small at {path}: expected number to be >={min}"
        ));
    }
    if let Some(limit) = max
        && number > limit
    {
        return Err(format!(
            "Too big at {path}: expected number to be <={limit}"
        ));
    }
    Ok(Some(SettingEdit::Set(number)))
}

fn parse_bool_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<SettingEdit<bool>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(SettingEdit::Set(*value))),
        Some(_) => Err(format!("Invalid input at {path}: expected boolean")),
    }
}

fn parse_limits_patch(object: &Map<String, Value>) -> Result<LimitsSettingsPatch, String> {
    Ok(LimitsSettingsPatch {
        max_turns: parse_integer_value(object, "maxTurns", "limits.maxTurns", 0, None)?,
        spill_threshold: parse_integer_value(
            object,
            "spillThreshold",
            "limits.spillThreshold",
            0,
            None,
        )?,
        stream_idle_timeout_sec: parse_float_value(
            object,
            "streamIdleTimeoutSec",
            "limits.streamIdleTimeoutSec",
            0.0,
            None,
        )?,
        max_parallel_tool_calls: parse_integer_value(
            object,
            "maxParallelToolCalls",
            "limits.maxParallelToolCalls",
            1,
            Some(32),
        )?,
    })
}

fn parse_retry_patch(object: &Map<String, Value>) -> Result<RetrySettingsPatch, String> {
    Ok(RetrySettingsPatch {
        max_retries: parse_integer_value(object, "maxRetries", "retry.maxRetries", 0, None)?,
        max_delay_ms: parse_integer_value(object, "maxDelayMs", "retry.maxDelayMs", 0, None)?,
    })
}

fn parse_memory_patch(object: &Map<String, Value>) -> Result<MemorySettingsPatch, String> {
    Ok(MemorySettingsPatch {
        enabled: parse_bool_value(object, "enabled", "memory.enabled")?,
        mode: parse_enum_value(object, "mode", "memory.mode", MEMORY_MODES)?,
        window_messages: parse_integer_value(
            object,
            "windowMessages",
            "memory.windowMessages",
            1,
            Some(500),
        )?,
        max_inject_chars: parse_integer_value(
            object,
            "maxInjectChars",
            "memory.maxInjectChars",
            512,
            Some(25_000),
        )?,
    })
}

fn parse_lsp_patch(object: &Map<String, Value>) -> Result<LspSettingsPatch, String> {
    Ok(LspSettingsPatch {
        enabled: parse_bool_value(object, "enabled", "lsp.enabled")?,
        request_timeout_ms: parse_integer_value(
            object,
            "requestTimeoutMs",
            "lsp.requestTimeoutMs",
            200,
            Some(30_000),
        )?,
        max_results: parse_integer_value(object, "maxResults", "lsp.maxResults", 1, Some(500))?,
    })
}

fn parse_compaction_patch(object: &Map<String, Value>) -> Result<CompactionSettingsPatch, String> {
    Ok(CompactionSettingsPatch {
        compact_at: parse_float_value(object, "compactAt", "compaction.compactAt", 0.0, Some(1.0))?,
        keep_recent: parse_float_value(
            object,
            "keepRecent",
            "compaction.keepRecent",
            0.0,
            Some(1.0),
        )?,
        summary_timeout_sec: parse_float_value(
            object,
            "summaryTimeoutSec",
            "compaction.summaryTimeoutSec",
            0.0,
            None,
        )?,
    })
}

fn parse_ui_patch(object: &Map<String, Value>) -> Result<UiSettingsPatch, String> {
    Ok(UiSettingsPatch {
        theme: parse_enum_value(object, "theme", "ui.theme", UI_THEMES)?,
        language: parse_enum_value(object, "language", "ui.language", UI_LANGUAGES)?,
        notify: parse_enum_value(object, "notify", "ui.notify", UI_NOTIFY_MODES)?,
        font_size: parse_integer_value(object, "fontSize", "ui.fontSize", 12, Some(20))?,
        work_step_detail: parse_enum_value(
            object,
            "workStepDetail",
            "ui.workStepDetail",
            WORK_STEP_DETAILS,
        )?,
    })
}

fn parse_headers_value(value: &Value, path: &str) -> Result<BTreeMap<String, String>, String> {
    let Some(object) = value.as_object() else {
        return Err(format!("Invalid input at {path}: expected object"));
    };
    let mut headers = BTreeMap::new();
    for (key, value) in object {
        let Some(header) = value.as_str() else {
            return Err(format!(
                "Invalid input at {path}.{key}: expected string, received {}",
                json_type_name(value)
            ));
        };
        headers.insert(key.clone(), header.to_string());
    }
    Ok(headers)
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn validate_settings_patch(patch: &SettingsPatch) -> Result<(), String> {
    check_nonempty_string(&patch.provider, "provider")?;
    check_nonempty_string(&patch.model, "model")?;
    check_enum_set(
        &patch.reasoning_effort,
        "reasoningEffort",
        REASONING_EFFORTS,
    )?;
    check_enum_set(&patch.approval, "approval", APPROVAL_POLICIES)?;
    check_enum_set(&patch.client_identity, "clientIdentity", CLIENT_IDENTITIES)?;
    check_nullable_string(&patch.shell_path, "shellPath", false)?;
    check_enum_set(&patch.proxy_mode, "proxyMode", PROXY_MODES)?;
    check_nullable_string(&patch.http_proxy, "httpProxy", true)?;

    if let Some(section) = &patch.limits {
        check_u64(&section.max_turns, "limits.maxTurns", 0, None)?;
        check_u64(&section.spill_threshold, "limits.spillThreshold", 0, None)?;
        check_f64(
            &section.stream_idle_timeout_sec,
            "limits.streamIdleTimeoutSec",
            0.0,
            None,
        )?;
        check_u64(
            &section.max_parallel_tool_calls,
            "limits.maxParallelToolCalls",
            1,
            Some(32),
        )?;
    }
    if let Some(section) = &patch.retry {
        check_u64(&section.max_retries, "retry.maxRetries", 0, None)?;
        check_u64(&section.max_delay_ms, "retry.maxDelayMs", 0, None)?;
    }
    if let Some(section) = &patch.memory {
        check_bool(&section.enabled, "memory.enabled")?;
        check_enum_set(&section.mode, "memory.mode", MEMORY_MODES)?;
        check_u64(
            &section.window_messages,
            "memory.windowMessages",
            1,
            Some(500),
        )?;
        check_u64(
            &section.max_inject_chars,
            "memory.maxInjectChars",
            512,
            Some(25_000),
        )?;
    }
    if let Some(section) = &patch.lsp {
        check_bool(&section.enabled, "lsp.enabled")?;
        check_u64(
            &section.request_timeout_ms,
            "lsp.requestTimeoutMs",
            200,
            Some(30_000),
        )?;
        check_u64(&section.max_results, "lsp.maxResults", 1, Some(500))?;
    }
    if let Some(section) = &patch.compaction {
        check_f64(&section.compact_at, "compaction.compactAt", 0.0, Some(1.0))?;
        check_f64(
            &section.keep_recent,
            "compaction.keepRecent",
            0.0,
            Some(1.0),
        )?;
        check_f64(
            &section.summary_timeout_sec,
            "compaction.summaryTimeoutSec",
            0.0,
            None,
        )?;
    }
    if let Some(section) = &patch.ui {
        check_enum_set(&section.theme, "ui.theme", UI_THEMES)?;
        check_enum_set(&section.language, "ui.language", UI_LANGUAGES)?;
        check_enum_set(&section.notify, "ui.notify", UI_NOTIFY_MODES)?;
        check_u64(&section.font_size, "ui.fontSize", 12, Some(20))?;
        check_enum_set(
            &section.work_step_detail,
            "ui.workStepDetail",
            WORK_STEP_DETAILS,
        )?;
    }
    Ok(())
}

fn check_nonempty_string(edit: &Option<SettingEdit<String>>, path: &str) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(value)) if value.is_empty() => Err(format!(
            "Too small at {path}: expected string to have >=1 characters"
        )),
        Some(SettingEdit::Set(_)) => Ok(()),
    }
}

fn check_nullable_string(
    edit: &Option<SettingEdit<String>>,
    path: &str,
    require_http_url: bool,
) -> Result<(), String> {
    match edit {
        None | Some(SettingEdit::Delete) => Ok(()),
        Some(SettingEdit::Set(value)) => {
            if require_http_url {
                check_http_url(value, path)
            } else {
                Ok(())
            }
        }
    }
}

fn check_enum_set(
    edit: &Option<SettingEdit<String>>,
    path: &str,
    allowed: &[&str],
) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(value)) if allowed.contains(&value.as_str()) => Ok(()),
        Some(SettingEdit::Set(_)) => Err(format!(
            "Invalid option at {path}: expected one of {}",
            allowed.join("|")
        )),
    }
}

fn check_bool(edit: &Option<SettingEdit<bool>>, path: &str) -> Result<(), String> {
    match edit {
        None | Some(SettingEdit::Set(_)) => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
    }
}

fn check_u64(
    edit: &Option<SettingEdit<u64>>,
    path: &str,
    min: u64,
    max: Option<u64>,
) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(number)) => {
            if *number > MAX_SAFE_INTEGER {
                return Err(format!("Invalid input at {path}: expected safe integer"));
            }
            if *number < min {
                return Err(format!(
                    "Too small at {path}: expected number to be >={min}"
                ));
            }
            if let Some(limit) = max
                && *number > limit
            {
                return Err(format!(
                    "Too big at {path}: expected number to be <={limit}"
                ));
            }
            Ok(())
        }
    }
}

fn check_f64(
    edit: &Option<SettingEdit<f64>>,
    path: &str,
    min: f64,
    max: Option<f64>,
) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(number)) => {
            if !number.is_finite() {
                return Err(format!("Invalid input at {path}: expected finite number"));
            }
            if *number < min {
                return Err(format!(
                    "Too small at {path}: expected number to be >={min}"
                ));
            }
            if let Some(limit) = max
                && *number > limit
            {
                return Err(format!(
                    "Too big at {path}: expected number to be <={limit}"
                ));
            }
            Ok(())
        }
    }
}

fn validate_provider_draft(draft: &ProviderDraft) -> Result<(), String> {
    if let Some(base_url) = &draft.base_url {
        check_http_url(base_url, "baseUrl")?;
    }
    if let Some(timeout_ms) = draft.timeout_ms
        && (timeout_ms == 0 || timeout_ms > MAX_SAFE_INTEGER)
    {
        return Err("timeoutMs must be a positive integer at timeoutMs".to_string());
    }
    if let Some(models) = &draft.models {
        for (index, model) in models.iter().enumerate() {
            let value = serde_json::to_value(model).map_err(|error| error.to_string())?;
            parse_model(&value).map_err(|reason| format!("models[{index}]: {reason}"))?;
        }
    }
    Ok(())
}
