//! models.dev 模型目录的解析、缓存刷新与查询（对应原 `config/model-catalog/metadata.ts`）。
//!
//! 内置快照以 `snapshot.json` 编译期嵌入并懒解析；查询优先使用新鲜磁盘缓存并合并字段，
//! 缓存缺失或过期时非阻塞触发后台刷新，失败静默。

pub use super::fill::{
    MetadataFillable, ModelCatalog, ModelMetadata, ReasoningEffortLevel, apply_model_metadata,
};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::time::timeout;

use crate::config::schema::{ModelInputType, ModelReasoningEffort};
use crate::support::atomic_write_file;

const DEFAULT_CATALOG_URL: &str = "https://models.dev/api.json";
const DEFAULT_FETCH_TIMEOUT_MS: u64 = 10_000;
/// 在线缓存默认有效期：24 小时。
const DEFAULT_CACHE_TTL_MS: u64 = 24 * 60 * 60 * 1000;

const INPUT_PRIORITY: [ModelInputType; 4] = [
    ModelInputType::Text,
    ModelInputType::Image,
    ModelInputType::Video,
    ModelInputType::Pdf,
];

const EFFORT_PRIORITY: [ReasoningEffortLevel; 6] = [
    ModelReasoningEffort::Minimal,
    ModelReasoningEffort::Low,
    ModelReasoningEffort::Medium,
    ModelReasoningEffort::High,
    ModelReasoningEffort::Xhigh,
    ModelReasoningEffort::Max,
];

const BUNDLED_MODEL_CATALOG_JSON: &str = include_str!("snapshot.json");

static BUNDLED_CATALOG: OnceLock<ModelCatalog> = OnceLock::new();
static HTTP_CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
static IN_FLIGHT: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// 编译期内嵌的 models.dev 快照；首次调用时解析一次。
pub fn bundled_model_catalog() -> &'static ModelCatalog {
    BUNDLED_CATALOG.get_or_init(|| {
        serde_json::from_str(BUNDLED_MODEL_CATALOG_JSON)
            .expect("bundled model catalog JSON must be valid")
    })
}

/// 把 models.dev 的模态值（如 text / image/png / pdf）映射到本地输入类型枚举。
fn to_input_type(value: &str) -> Option<ModelInputType> {
    let normalized = value.trim().to_lowercase();
    if normalized.starts_with("text") {
        Some(ModelInputType::Text)
    } else if normalized.starts_with("image") {
        Some(ModelInputType::Image)
    } else if normalized.starts_with("video") {
        Some(ModelInputType::Video)
    } else if normalized == "pdf" || normalized.ends_with("/pdf") {
        Some(ModelInputType::Pdf)
    } else {
        None
    }
}

/// 等价于 `typeof value === "number" && Number.isInteger(value) && value > 0`。
fn positive_int(value: Option<&Value>) -> Option<u64> {
    let number = value?.as_number()?;
    if let Some(integer) = number.as_u64() {
        return (integer > 0).then_some(integer);
    }
    let float = number.as_f64()?;
    if float.is_finite() && float > 0.0 && float.fract() == 0.0 && float < u64::MAX as f64 {
        Some(float as u64)
    } else {
        None
    }
}

/// 把 models.dev `api.json` 解析为按模型 ID 索引的紧凑查找表。
///
/// 同一模型 ID 可能出现在多个供应商下，逐字段合并，先出现且非空的字段优先，
/// 避免某个供应商的缺失值覆盖另一个供应商已有的值。
pub fn parse_catalog(payload: &Value) -> ModelCatalog {
    let Value::Object(providers) = payload else {
        return ModelCatalog::new();
    };
    let mut catalog = ModelCatalog::new();
    for provider in providers.values() {
        let Value::Object(provider) = provider else {
            continue;
        };
        let Some(Value::Object(models)) = provider.get("models") else {
            continue;
        };
        for (id, raw) in models {
            if id.is_empty() {
                continue;
            }
            let Value::Object(raw) = raw else {
                continue;
            };
            let normalized = normalize_entry(raw);
            if let Some(current) = catalog.get_mut(id) {
                merge_into(current, normalized);
            } else {
                catalog.insert(id.clone(), normalized);
            }
        }
    }
    catalog
}

fn normalize_entry(raw: &Map<String, Value>) -> ModelMetadata {
    let mut metadata = ModelMetadata::default();
    if let Some(name) = raw.get("name").and_then(Value::as_str) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            metadata.name = Some(trimmed.to_string());
        }
    }

    if let Some(limit) = raw.get("limit").and_then(Value::as_object) {
        if let Some(context) = positive_int(limit.get("context")) {
            metadata.context_window = Some(context);
        }
        if let Some(output) = positive_int(limit.get("output")) {
            metadata.max_tokens = Some(output);
        }
    }

    if let Some(modalities) = raw.get("modalities").and_then(Value::as_object)
        && let Some(inputs) = modalities.get("input").and_then(Value::as_array)
    {
        let mut present = [false; 4];
        for value in inputs {
            if let Some(mapped) = value.as_str().and_then(to_input_type) {
                let index = match mapped {
                    ModelInputType::Text => 0,
                    ModelInputType::Image => 1,
                    ModelInputType::Video => 2,
                    ModelInputType::Pdf => 3,
                };
                present[index] = true;
            }
        }
        let input: Vec<ModelInputType> = INPUT_PRIORITY
            .iter()
            .zip(present)
            .filter_map(|(kind, present)| present.then_some(*kind))
            .collect();
        if !input.is_empty() {
            metadata.input = Some(input);
        }
    }

    let efforts = extract_efforts(raw);
    if !efforts.is_empty() {
        metadata.reasoning_efforts = Some(efforts);
    }

    metadata
}

fn parse_effort(value: &str) -> Option<ReasoningEffortLevel> {
    match value {
        "minimal" => Some(ModelReasoningEffort::Minimal),
        "low" => Some(ModelReasoningEffort::Low),
        "medium" => Some(ModelReasoningEffort::Medium),
        "high" => Some(ModelReasoningEffort::High),
        "xhigh" => Some(ModelReasoningEffort::Xhigh),
        "max" => Some(ModelReasoningEffort::Max),
        _ => None,
    }
}

/// 优先取 reasoning_options 中 type=effort 的具体档位；只有布尔支持时保守填 medium。
fn extract_efforts(raw: &Map<String, Value>) -> Vec<ReasoningEffortLevel> {
    let mut present = [false; 6];
    if let Some(options) = raw.get("reasoning_options").and_then(Value::as_array) {
        for option in options {
            let Some(option) = option.as_object() else {
                continue;
            };
            if option.get("type").and_then(Value::as_str) != Some("effort") {
                continue;
            }
            let Some(values) = option.get("values").and_then(Value::as_array) else {
                continue;
            };
            for value in values {
                let Some(value) = value.as_str() else {
                    continue;
                };
                if let Some(effort) = parse_effort(value)
                    && let Some(index) = EFFORT_PRIORITY.iter().position(|level| *level == effort)
                {
                    present[index] = true;
                }
            }
        }
    }
    let efforts: Vec<ReasoningEffortLevel> = EFFORT_PRIORITY
        .iter()
        .zip(present)
        .filter_map(|(level, present)| present.then_some(*level))
        .collect();
    if !efforts.is_empty() {
        return efforts;
    }
    if raw.get("reasoning") == Some(&Value::Bool(true)) {
        vec![ModelReasoningEffort::Medium]
    } else {
        Vec::new()
    }
}

fn merge_into(current: &mut ModelMetadata, next: ModelMetadata) {
    if current.name.is_none() {
        current.name = next.name;
    }
    if current.context_window.is_none() {
        current.context_window = next.context_window;
    }
    if current.max_tokens.is_none() {
        current.max_tokens = next.max_tokens;
    }
    if current.input.is_none() {
        current.input = next.input;
    }
    if current.reasoning_efforts.is_none() {
        current.reasoning_efforts = next.reasoning_efforts;
    }
}

fn merge_metadata(
    current: Option<&ModelMetadata>,
    next: Option<&ModelMetadata>,
) -> Option<ModelMetadata> {
    match (current, next) {
        (None, None) => None,
        (Some(current), None) => Some(current.clone()),
        (None, Some(next)) => Some(next.clone()),
        (Some(current), Some(next)) => Some(ModelMetadata {
            name: current.name.clone().or_else(|| next.name.clone()),
            context_window: current.context_window.or(next.context_window),
            max_tokens: current.max_tokens.or(next.max_tokens),
            input: current.input.clone().or_else(|| next.input.clone()),
            reasoning_efforts: current
                .reasoning_efforts
                .clone()
                .or_else(|| next.reasoning_efforts.clone()),
        }),
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheFile {
    fetched_at: u64,
    catalog: ModelCatalog,
}

async fn read_cache(
    cache_path: &Path,
    now: impl FnOnce() -> u64,
    ttl_ms: u64,
) -> Option<ModelCatalog> {
    let text = tokio::fs::read_to_string(cache_path).await.ok()?;
    let raw: CacheFile = serde_json::from_str(&text).ok()?;
    let age = i128::from(now()) - i128::from(raw.fetched_at);
    if age >= i128::from(ttl_ms) {
        return None;
    }
    Some(raw.catalog)
}

/// 在线刷新选项；`now` 可注入以便测试固定时间。
#[derive(Clone, Default)]
pub struct RefreshCatalogOptions {
    /// 返回当前毫秒时间戳；`None` 时使用系统时间。
    pub now: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    pub cache_path: Option<PathBuf>,
    pub source_url: Option<String>,
    pub timeout_ms: Option<u64>,
}

/// 查询选项；catalog 可覆盖内置快照，用于测试或自定义数据源。
#[derive(Clone, Default)]
pub struct LookupCatalogOptions<'a> {
    /// 返回当前毫秒时间戳；`None` 时使用系统时间。
    pub now: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    pub cache_path: Option<PathBuf>,
    pub source_url: Option<String>,
    pub timeout_ms: Option<u64>,
    /// 覆盖内置快照的模型目录。
    pub catalog: Option<&'a ModelCatalog>,
    /// 缓存有效期，默认 24 小时。
    pub cache_ttl_ms: Option<u64>,
}

fn current_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn now_ms(now: Option<&Arc<dyn Fn() -> u64 + Send + Sync>>) -> u64 {
    match now {
        Some(callback) => {
            let callback: &(dyn Fn() -> u64 + Send + Sync) = callback.as_ref();
            callback()
        }
        None => current_time_millis(),
    }
}

fn http_client() -> Option<&'static Client> {
    HTTP_CLIENT
        .get_or_init(|| {
            Client::builder()
                .no_proxy()
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .ok()
}

async fn fetch_catalog(source_url: &str, timeout_ms: u64) -> Option<ModelCatalog> {
    let client = http_client()?;
    let request = async {
        let response = client.get(source_url).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let bytes = response.bytes().await.ok()?;
        let payload: Value = serde_json::from_slice(&bytes).ok()?;
        Some(parse_catalog(&payload))
    };
    let catalog = timeout(Duration::from_millis(timeout_ms), request)
        .await
        .ok()??;
    if catalog.is_empty() {
        None
    } else {
        Some(catalog)
    }
}

/// 从 models.dev 拉取最新目录，解析后写入本地缓存。
/// 返回是否成功刷新并写入缓存。
pub async fn refresh_model_catalog(options: &RefreshCatalogOptions) -> bool {
    let source_url = options.source_url.as_deref().unwrap_or(DEFAULT_CATALOG_URL);
    let timeout_ms = options.timeout_ms.unwrap_or(DEFAULT_FETCH_TIMEOUT_MS);
    let Some(catalog) = fetch_catalog(source_url, timeout_ms).await else {
        return false;
    };
    if let Some(cache_path) = &options.cache_path {
        let cache = CacheFile {
            fetched_at: now_ms(options.now.as_ref()),
            catalog,
        };
        let Ok(content) = serde_json::to_string(&cache) else {
            return false;
        };
        if atomic_write_file(cache_path, content).await.is_err() {
            return false;
        }
    }
    true
}

fn in_flight() -> &'static Mutex<HashSet<PathBuf>> {
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

fn refresh_once(cache_path: &Path, options: &LookupCatalogOptions<'_>) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let key = cache_path.to_path_buf();
    {
        let mut active = in_flight()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !active.insert(key.clone()) {
            return;
        }
    }
    let refresh_options = RefreshCatalogOptions {
        now: options.now.clone(),
        cache_path: Some(key.clone()),
        source_url: options.source_url.clone(),
        timeout_ms: options.timeout_ms,
    };
    handle.spawn(async move {
        let _ = refresh_model_catalog(&refresh_options).await;
        let mut active = in_flight()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        active.remove(&key);
    });
}

/// 在目录里查单个模型的元数据。
///
/// 先按原始 ID 精确匹配；聚合网关（如 OpenRouter、各类 `auto/` 路由）会在模型名前加
/// 供应商前缀，models.dev 只收录裸模型名。精确匹配失败时对带 `/` 的 ID 取最后一段
/// 再查一次，让 `auto/deepseek-v4.1-flash-1017` 命中 `deepseek-v4.1-flash-1017`。
fn lookup_catalog_entry<'a>(catalog: &'a ModelCatalog, id: &str) -> Option<&'a ModelMetadata> {
    if let Some(exact) = catalog.get(id) {
        return Some(exact);
    }
    let bare = id.rsplit('/').next()?;
    if bare == id {
        return None;
    }
    catalog.get(bare)
}

/// 按模型 ID 查询元数据。
///
/// 优先读新鲜磁盘缓存中的值；未命中或缓存过期时退回内置快照，并在后台触发一次
/// 在线刷新（不阻塞本次结果，失败静默）。注入 `catalog` 可完全绕过内置快照与缓存。
///
/// @returns 命中的元数据，未命中返回 null。
pub async fn lookup_model_metadata(
    id: &str,
    options: &LookupCatalogOptions<'_>,
) -> Option<ModelMetadata> {
    let base: &ModelCatalog = match options.catalog {
        Some(catalog) => catalog,
        None => bundled_model_catalog(),
    };
    let ttl_ms = options.cache_ttl_ms.unwrap_or(DEFAULT_CACHE_TTL_MS);
    if let Some(cache_path) = options.cache_path.as_deref() {
        let cached = read_cache(cache_path, || now_ms(options.now.as_ref()), ttl_ms).await;
        if let Some(cached) = cached {
            // 缓存新鲜：后台不刷新，直接用缓存值，缺失字段再与快照合并。
            return merge_metadata(
                lookup_catalog_entry(base, id),
                lookup_catalog_entry(&cached, id),
            );
        }
        // 缓存缺失或过期：本次用快照应答，同时后台刷新以供下次查询。
        refresh_once(cache_path, options);
    }
    lookup_catalog_entry(base, id).cloned()
}
