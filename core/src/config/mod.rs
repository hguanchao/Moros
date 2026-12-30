//! 配置加载、归档与写入。

pub mod bootstrap;
pub mod keys;
pub mod loader;
pub mod model_catalog;
pub mod model_discovery;
pub mod model_ref;
pub mod resolve_providers;
pub mod schema;
pub mod secrets;
pub mod settings;
pub mod writer;

use serde::{Deserialize, Serialize};

/// 一条配置校验/剥离诊断；`path` / `reason` 文案直接展示给桌面端与日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigSkip {
    pub path: String,
    pub reason: String,
}

pub use bootstrap::{BootstrapResult, ensure_config_files};
pub use keys::{ConfigKeyConflict, normalize_config_keys};
pub use loader::{ConfigLoaderError, ConfigLoaderOptions, LoadedConfig, load_config};
pub use model_discovery::{
    DiscoverModelsError, DiscoverModelsRequest, DiscoverProviderModelsInput,
    DiscoverProviderModelsOptions, DiscoveredModel, TestModelRequest, TestModelResult,
    discover_provider_models,
};
pub use model_ref::{ModelRef, parse_model_ref};
pub use resolve_providers::{
    ProviderResolutionOptions, ProviderResolveError, ResolvedProvider, fallback_api_key,
    is_local_endpoint, resolve_active_provider,
};
pub use schema::{
    AppConfig, ApprovalPolicy, ClientIdentity, CodeThemeDark, CodeThemeLight, CollapseTiming,
    CollapsedReplies, CompactionConfig, LimitsConfig, LspConfig, MemoryConfig, MemoryMode,
    ModelCapability, ModelConfig, ModelCost, ModelInputType, ModelReasoningEffort, ParsedConfig,
    ParsedProvidersFile, ProviderApi, ProviderConfig, ProvidersFile, ProxyMode, ReasoningEffort,
    RetryConfig, UiConfig, UiLanguage, UiNotify, UiTheme, WorkStepDetail, parse_config,
    parse_config_with_mcp_servers, parse_model, parse_provider, parse_providers_file,
};
pub use secrets::{
    SecretCommandError, SecretError, SecretResolverOptions, redact_secrets, resolve_secret,
    run_secret_command,
};
pub use settings::{
    ProviderDraft, ProviderView, SecretSource, SecretView, SettingsError, SettingsSnapshot,
    delete_provider, parse_provider_draft, parse_settings_patch, read_settings, rename_provider,
    reveal_provider_secret, upsert_provider, write_settings,
};
pub use writer::{
    CompactionSettingsPatch, ConfigWriterError, GlobalConfigPatch, LimitsSettingsPatch,
    LspSettingsPatch, McpServersPatch, MemorySettingsPatch, RetrySettingsPatch, SettingEdit,
    SettingsPatch, TrustsPatch, UiSettingsPatch, update_global_config, update_global_mcp_servers,
    update_global_settings, update_global_trusts,
};
