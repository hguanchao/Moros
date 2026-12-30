//! 应用配置与供应商注册表 schema（对应原 `config/schema.ts`）。
//!
//! 配置本身逐项强校验（类型、枚举、范围、URL）；`providers.json` 与 MCP 表逐条容错：
//! 坏条目跳过并写入 `skipped`，不影响其余条目。`parse_model` / `parse_provider` 是带
//! 范围校验的入口，直接 `serde_json::from_value` 到结构体不会做额外范围检查。

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use url::Url;

use super::ConfigSkip;
use crate::mcp::{McpServerConfig, parse_mcp_servers};

/// zod `.optional()` 拒绝显式 `null`，serde `Option` 默认把它当 `None`；
/// 字段加 `#[serde(default, deserialize_with = "deserialize_some")]` 后，
/// 缺字段走默认、显式 `null` 触发类型错误，保持与原契约一致。
fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelInputType {
    Text,
    Image,
    Video,
    Pdf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelCapability {
    StructuredOutput,
    WebSearch,
    MidConversationSystem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    #[default]
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ReasoningEffort {
    /// 配置文件中使用的规范小写取值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderApi {
    AnthropicMessages,
    ChatCompletions,
    Responses,
    GoogleGenerativeAi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalPolicy {
    #[default]
    Ask,
    Auto,
    Yolo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClientIdentity {
    #[default]
    Default,
    Codex,
    ClaudeCode,
    Opencode,
    Zcode,
    Antigravity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    System,
    Direct,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryMode {
    #[default]
    Incremental,
    ExplicitOnly,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiTheme {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UiLanguage {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiNotify {
    #[default]
    Auto,
    Bell,
    Desktop,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkStepDetail {
    Minimal,
    #[default]
    Standard,
    Detailed,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollapseTiming {
    Never,
    Immediately,
    AfterToolCall,
    #[default]
    AfterAnswer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CollapsedReplies {
    #[default]
    All,
    Last,
    Key,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeThemeLight {
    #[default]
    GithubLight,
    OneLight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeThemeDark {
    #[default]
    GithubDark,
    OneDark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCost {
    pub input: f64,
    pub output: f64,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub cache_read: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub cache_write: Option<f64>,
}

fn default_model_input() -> Vec<ModelInputType> {
    vec![ModelInputType::Text]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelConfig {
    pub id: String,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub context_window: Option<u64>,
    pub max_tokens: u64,
    pub reasoning: bool,
    /// 旧版单档位字段；新配置使用 `reasoning_efforts`。
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning_efforts: Option<Vec<ModelReasoningEffort>>,
    #[serde(default = "default_model_input")]
    pub input: Vec<ModelInputType>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub capabilities: Option<Vec<ModelCapability>>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub cost: Option<ModelCost>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    pub api: ProviderApi,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default = "default_provider_timeout_ms")]
    pub timeout_ms: u64,
    pub models: Vec<ModelConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderBase {
    api: ProviderApi,
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default, deserialize_with = "deserialize_some")]
    headers: Option<BTreeMap<String, String>>,
    #[serde(default = "default_provider_timeout_ms")]
    timeout_ms: u64,
}

impl ProviderBase {
    fn into_provider(self, models: Vec<ModelConfig>) -> ProviderConfig {
        ProviderConfig {
            api: self.api,
            base_url: self.base_url,
            api_key: self.api_key,
            headers: self.headers,
            timeout_ms: self.timeout_ms,
            models,
        }
    }
}

fn default_provider_timeout_ms() -> u64 {
    120_000
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProvidersFile {
    pub providers: BTreeMap<String, ProviderConfig>,
}

/// `parse_providers_file` 的结果：通过校验的注册表与被跳过条目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedProvidersFile {
    pub providers: ProvidersFile,
    pub skipped: Vec<ConfigSkip>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LimitsConfig {
    pub max_turns: u64,
    pub spill_threshold: u64,
    pub stream_idle_timeout_sec: f64,
    pub review_timeout_sec: u64,
    pub max_parallel_tool_calls: u64,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_turns: 0,
            spill_threshold: 32 * 1024,
            stream_idle_timeout_sec: 0.0,
            review_timeout_sec: 90,
            max_parallel_tool_calls: 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryConfig {
    pub enabled: bool,
    pub mode: MemoryMode,
    pub window_messages: u64,
    pub max_inject_chars: u64,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: MemoryMode::Incremental,
            window_messages: 50,
            max_inject_chars: 4_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LspConfig {
    pub enabled: bool,
    pub request_timeout_ms: u64,
    pub max_results: u64,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            request_timeout_ms: 3_000,
            max_results: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RetryConfig {
    pub max_retries: u64,
    pub max_delay_ms: u64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            max_delay_ms: 60_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompactionConfig {
    pub compact_at: f64,
    pub keep_recent: f64,
    pub summary_timeout_sec: f64,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            compact_at: 0.8,
            keep_recent: 0.25,
            summary_timeout_sec: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiConfig {
    pub theme: UiTheme,
    pub language: UiLanguage,
    pub notify: UiNotify,
    pub font_size: u64,
    pub work_step_detail: WorkStepDetail,
    pub collapse_timing: CollapseTiming,
    pub collapsed_replies: CollapsedReplies,
    pub code_workspace: bool,
    pub code_theme_light: CodeThemeLight,
    pub code_theme_dark: CodeThemeDark,
    pub code_line_numbers: bool,
    pub code_wrap: bool,
    pub code_font_size: u64,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: UiTheme::Auto,
            language: UiLanguage::Auto,
            notify: UiNotify::Auto,
            font_size: 14,
            work_step_detail: WorkStepDetail::Standard,
            collapse_timing: CollapseTiming::AfterAnswer,
            collapsed_replies: CollapsedReplies::All,
            code_workspace: true,
            code_theme_light: CodeThemeLight::GithubLight,
            code_theme_dark: CodeThemeDark::GithubDark,
            code_line_numbers: true,
            code_wrap: true,
            code_font_size: 12,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawConfig {
    #[serde(default, deserialize_with = "deserialize_some")]
    provider: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    model: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    compact_model: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    review_model: Option<String>,
    reasoning_effort: ReasoningEffort,
    approval: ApprovalPolicy,
    client_identity: ClientIdentity,
    #[serde(default, deserialize_with = "deserialize_some")]
    shell_path: Option<String>,
    proxy_mode: ProxyMode,
    #[serde(default, deserialize_with = "deserialize_some")]
    http_proxy: Option<String>,
    limits: LimitsConfig,
    memory: MemoryConfig,
    lsp: LspConfig,
    retry: RetryConfig,
    compaction: CompactionConfig,
    ui: UiConfig,
    #[serde(default, deserialize_with = "deserialize_some")]
    trusts: Option<BTreeMap<String, bool>>,
}

impl RawConfig {
    fn into_app_config(self, mcp_servers: Vec<McpServerConfig>) -> AppConfig {
        AppConfig {
            provider: self.provider,
            model: self.model,
            compact_model: self.compact_model,
            review_model: self.review_model,
            reasoning_effort: self.reasoning_effort,
            approval: self.approval,
            client_identity: self.client_identity,
            shell_path: self.shell_path,
            proxy_mode: self.proxy_mode,
            http_proxy: self.http_proxy,
            limits: self.limits,
            memory: self.memory,
            lsp: self.lsp,
            retry: self.retry,
            compaction: self.compaction,
            ui: self.ui,
            trusts: self.trusts,
            mcp_servers,
        }
    }
}

/// 应用配置；MCP server 表由 `parse_mcp_servers` 单独解析后挂在 `mcp_servers`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub provider: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub compact_model: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub review_model: Option<String>,
    pub reasoning_effort: ReasoningEffort,
    pub approval: ApprovalPolicy,
    pub client_identity: ClientIdentity,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub shell_path: Option<String>,
    pub proxy_mode: ProxyMode,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub http_proxy: Option<String>,
    pub limits: LimitsConfig,
    pub memory: MemoryConfig,
    pub lsp: LspConfig,
    pub retry: RetryConfig,
    pub compaction: CompactionConfig,
    pub ui: UiConfig,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub trusts: Option<BTreeMap<String, bool>>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
}

/// `parse_config` 的结果：校验后的配置与被剥离未知键 / 跳过 MCP 条目的诊断。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedConfig {
    pub config: AppConfig,
    pub skipped: Vec<ConfigSkip>,
}

fn validate_http_url(value: &str, field: &str) -> Result<(), String> {
    let url = Url::parse(value).map_err(|_| format!("invalid URL at {field}"))?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(())
    } else {
        Err(format!("{field} must use http or https at {field}"))
    }
}

fn validate_model(model: &ModelConfig) -> Result<(), String> {
    if model.id.is_empty() {
        return Err("id must not be empty at id".to_string());
    }
    if model.context_window == Some(0) {
        return Err("contextWindow must be positive at contextWindow".to_string());
    }
    if model.max_tokens == 0 {
        return Err("maxTokens must be positive at maxTokens".to_string());
    }
    if let Some(cost) = &model.cost {
        validate_non_negative_f64(cost.input, "cost.input")?;
        validate_non_negative_f64(cost.output, "cost.output")?;
        if let Some(cache_read) = cost.cache_read {
            validate_non_negative_f64(cache_read, "cost.cacheRead")?;
        }
        if let Some(cache_write) = cost.cache_write {
            validate_non_negative_f64(cache_write, "cost.cacheWrite")?;
        }
    }
    Ok(())
}

/// 校验并规范化一个模型配置；未知字段按 TS zod 行为剥离。
pub fn parse_model(value: &Value) -> Result<ModelConfig, String> {
    let model: ModelConfig =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    validate_model(&model)?;
    Ok(model)
}

fn parse_provider_base(value: &Value) -> Result<ProviderBase, String> {
    let Some(object) = value.as_object() else {
        return Err("expected an object".to_string());
    };
    let mut base = Map::new();
    for key in ["api", "baseUrl", "apiKey", "headers", "timeoutMs"] {
        if let Some(field) = object.get(key) {
            base.insert(key.to_string(), field.clone());
        }
    }
    let base: ProviderBase =
        serde_json::from_value(Value::Object(base)).map_err(|error| error.to_string())?;
    validate_http_url(&base.base_url, "baseUrl")?;
    if base.timeout_ms == 0 {
        return Err("timeoutMs must be positive at timeoutMs".to_string());
    }
    Ok(base)
}

/// 校验一个完整供应商配置（含 `models` 数组，模型数组允许为空）。
pub fn parse_provider(value: &Value) -> Result<ProviderConfig, String> {
    let base = parse_provider_base(value)?;
    let Some(raw_models) = value.as_object().and_then(|object| object.get("models")) else {
        return Err("missing field `models`".to_string());
    };
    let Some(raw_models) = raw_models.as_array() else {
        return Err("expected array at models".to_string());
    };
    let mut models = Vec::with_capacity(raw_models.len());
    for (index, raw_model) in raw_models.iter().enumerate() {
        let model =
            parse_model(raw_model).map_err(|reason| format!("models[{index}]: {reason}"))?;
        models.push(model);
    }
    Ok(base.into_provider(models))
}

/// 校验供应商注册表（逐条容错）；顶层 `providers` 缺失或不是对象时抛错。
pub fn parse_providers_file(value: &Value) -> Result<ParsedProvidersFile, String> {
    let Some(providers) = value
        .as_object()
        .and_then(|object| object.get("providers"))
        .and_then(Value::as_object)
    else {
        return Err("providers.json must contain an object field `providers`".to_string());
    };

    let mut skipped = Vec::new();
    let mut registry = BTreeMap::new();
    for (provider_id, raw) in providers {
        let provider_path = format!("providers.{provider_id}");
        let base = match parse_provider_base(raw) {
            Ok(base) => base,
            Err(reason) => {
                skipped.push(ConfigSkip {
                    path: provider_path,
                    reason,
                });
                continue;
            }
        };
        let Some(raw_models) = raw
            .as_object()
            .and_then(|object| object.get("models"))
            .and_then(Value::as_array)
        else {
            skipped.push(ConfigSkip {
                path: provider_path,
                reason: "No valid models".to_string(),
            });
            continue;
        };
        let mut models = Vec::new();
        let mut model_skips = Vec::new();
        let mut ids = HashSet::new();
        for (index, raw_model) in raw_models.iter().enumerate() {
            let path = format!("providers.{provider_id}.models[{index}]");
            let model = match parse_model(raw_model) {
                Ok(model) => model,
                Err(reason) => {
                    model_skips.push(ConfigSkip { path, reason });
                    continue;
                }
            };
            if !ids.insert(model.id.clone()) {
                model_skips.push(ConfigSkip {
                    path,
                    reason: format!("Duplicate model id: {}", model.id),
                });
                continue;
            }
            models.push(model);
        }
        if !raw_models.is_empty() && models.is_empty() {
            // 整供应商跳过时模型级 skip 是冗余细节，只留条目级一条。
            skipped.push(ConfigSkip {
                path: provider_path,
                reason: "All models invalid".to_string(),
            });
            continue;
        }
        skipped.extend(model_skips);
        registry.insert(provider_id.clone(), base.into_provider(models));
    }
    Ok(ParsedProvidersFile {
        providers: ProvidersFile {
            providers: registry,
        },
        skipped,
    })
}

fn validate_non_negative_f64(value: f64, field: &str) -> Result<(), String> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(format!("{field} must be a non-negative number at {field}"))
    }
}

fn validate_unit_interval(value: f64, field: &str) -> Result<(), String> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        Ok(())
    } else {
        Err(format!("{field} must be between 0 and 1"))
    }
}

fn validate_raw_config(config: &RawConfig) -> Result<(), String> {
    if let Some(proxy) = &config.http_proxy {
        let url = Url::parse(proxy).map_err(|_| "invalid URL at httpProxy".to_string())?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("httpProxy must use HTTP or HTTPS".to_string());
        }
    }
    validate_non_negative_f64(
        config.limits.stream_idle_timeout_sec,
        "limits.streamIdleTimeoutSec",
    )?;
    if !(1..=600).contains(&config.limits.review_timeout_sec) {
        return Err("limits.reviewTimeoutSec must be between 1 and 600".to_string());
    }
    if !(1..=32).contains(&config.limits.max_parallel_tool_calls) {
        return Err("limits.maxParallelToolCalls must be between 1 and 32".to_string());
    }
    if !(1..=500).contains(&config.memory.window_messages) {
        return Err("memory.windowMessages must be between 1 and 500".to_string());
    }
    if !(512..=25_000).contains(&config.memory.max_inject_chars) {
        return Err("memory.maxInjectChars must be between 512 and 25000".to_string());
    }
    if !(200..=30_000).contains(&config.lsp.request_timeout_ms) {
        return Err("lsp.requestTimeoutMs must be between 200 and 30000".to_string());
    }
    if !(1..=500).contains(&config.lsp.max_results) {
        return Err("lsp.maxResults must be between 1 and 500".to_string());
    }
    validate_unit_interval(config.compaction.compact_at, "compaction.compactAt")?;
    validate_unit_interval(config.compaction.keep_recent, "compaction.keepRecent")?;
    validate_non_negative_f64(
        config.compaction.summary_timeout_sec,
        "compaction.summaryTimeoutSec",
    )?;
    if !(12..=20).contains(&config.ui.font_size) {
        return Err("ui.fontSize must be between 12 and 20".to_string());
    }
    if !(11..=18).contains(&config.ui.code_font_size) {
        return Err("ui.codeFontSize must be between 11 and 18".to_string());
    }
    Ok(())
}

const KNOWN_TOP_KEYS: &[&str] = &[
    "provider",
    "model",
    "compactModel",
    "reviewModel",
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
    "trusts",
    "mcpServers",
];

const CONFIG_GROUPS: &[(&str, &[&str])] = &[
    (
        "limits",
        &[
            "maxTurns",
            "spillThreshold",
            "streamIdleTimeoutSec",
            "reviewTimeoutSec",
            "maxParallelToolCalls",
        ],
    ),
    ("retry", &["maxRetries", "maxDelayMs"]),
    (
        "memory",
        &["enabled", "mode", "windowMessages", "maxInjectChars"],
    ),
    ("lsp", &["enabled", "requestTimeoutMs", "maxResults"]),
    (
        "compaction",
        &["compactAt", "keepRecent", "summaryTimeoutSec"],
    ),
    (
        "ui",
        &[
            "theme",
            "language",
            "notify",
            "fontSize",
            "workStepDetail",
            "collapseTiming",
            "collapsedReplies",
            "codeWorkspace",
            "codeThemeLight",
            "codeThemeDark",
            "codeLineNumbers",
            "codeWrap",
            "codeFontSize",
        ],
    ),
];

/// 校验合并后的配置；`mcp_servers` 为 `None` 时与 TS 默认参数一致，回退读取
/// `value.mcpServers`（显式传 `Some(&Value::Null)` 表示字段值为 null）。
pub fn parse_config_with_mcp_servers(
    value: &Value,
    mcp_servers: Option<&Value>,
) -> Result<ParsedConfig, String> {
    let mcp_servers = mcp_servers.or_else(|| {
        value
            .as_object()
            .and_then(|object| object.get("mcpServers"))
    });
    let Some(source) = value.as_object() else {
        return Err("configuration must be an object".to_string());
    };
    let raw: RawConfig =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    validate_raw_config(&raw)?;

    let mut skipped = Vec::new();
    for key in source.keys() {
        if !KNOWN_TOP_KEYS.contains(&key.as_str()) {
            skipped.push(ConfigSkip {
                path: key.clone(),
                reason: "Unknown config key (stripped)".to_string(),
            });
        }
    }
    for (group, keys) in CONFIG_GROUPS {
        let Some(raw_group) = source.get(*group).and_then(Value::as_object) else {
            continue;
        };
        for key in raw_group.keys() {
            if !keys.contains(&key.as_str()) {
                skipped.push(ConfigSkip {
                    path: format!("{group}.{key}"),
                    reason: "Unknown config key (stripped)".to_string(),
                });
            }
        }
    }

    let mcp = parse_mcp_servers(mcp_servers);
    skipped.extend(mcp.skipped);
    Ok(ParsedConfig {
        config: raw.into_app_config(mcp.servers),
        skipped,
    })
}

/// 校验合并后的配置；MCP 表从 `value.mcpServers` 读取。
pub fn parse_config(value: &Value) -> Result<ParsedConfig, String> {
    parse_config_with_mcp_servers(value, None)
}
