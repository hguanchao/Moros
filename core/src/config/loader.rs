//! 配置装载（对应原 `config/loader.ts`）。
//!
//! 读取用户级 `providers.json`、`config.toml` 与可选的项目级 `.moros/project.toml`：
//! 缺失文件按空配置处理，读取/语法损坏抛出带路径前缀的错误；项目配置在合并时覆盖用户配置，
//! 嵌套表深合并、数组与标量整体替换。`mcpServers` 只允许用户级，项目里出现时丢弃并记入
//! `skipped`。

use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::fs;

use super::ConfigSkip;
use super::keys::{ConfigKeyConflict, normalize_config_keys};
use super::schema::{
    AppConfig, ParsedProvidersFile, ProvidersFile, parse_config_with_mcp_servers,
    parse_providers_file,
};
use crate::support::fs_error::is_missing_path;

/// 配置装载入参（对应 `ConfigLoaderOptions`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLoaderOptions {
    pub home_dir: PathBuf,
    pub project_root: Option<PathBuf>,
}

/// 装载结果（对应 `LoadedConfig`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedConfig {
    pub config: AppConfig,
    pub providers: ProvidersFile,
    pub skipped: Vec<ConfigSkip>,
}

/// 配置装载错误；文件类错误保留路径前缀文案与原始 cause。
#[derive(Debug)]
pub enum ConfigLoaderError {
    CannotLoadProviders {
        path: PathBuf,
        source: Box<dyn Error + Send + Sync>,
    },
    CannotReadConfig {
        path: PathBuf,
        source: Box<dyn Error + Send + Sync>,
    },
    InvalidToml {
        path: PathBuf,
        source: Box<dyn Error + Send + Sync>,
    },
    ConfigKeyConflict(ConfigKeyConflict),
    Schema(String),
}

impl fmt::Display for ConfigLoaderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CannotLoadProviders { path, .. } => {
                write!(
                    formatter,
                    "Cannot load configuration file {}",
                    path.display()
                )
            }
            Self::CannotReadConfig { path, .. } => {
                write!(
                    formatter,
                    "Cannot read configuration file {}",
                    path.display()
                )
            }
            Self::InvalidToml { path, .. } => {
                write!(
                    formatter,
                    "Invalid TOML configuration in {}",
                    path.display()
                )
            }
            Self::ConfigKeyConflict(error) => error.fmt(formatter),
            Self::Schema(message) => formatter.write_str(message),
        }
    }
}

impl Error for ConfigLoaderError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::CannotLoadProviders { source, .. }
            | Self::CannotReadConfig { source, .. }
            | Self::InvalidToml { source, .. } => Some(source.as_ref() as &(dyn Error + 'static)),
            Self::ConfigKeyConflict(error) => Some(error),
            Self::Schema(_) => None,
        }
    }
}

/// 装载完整配置：先解析 providers，再读并合并 global / project TOML。
///
/// 不在装载时校验当前 provider/model 是否存在（ADR-15：使用期由
/// `resolveActiveProvider` 与 `assertRegisteredModel` 校验，避免 `/model` 无法自救）。
pub async fn load_config(options: &ConfigLoaderOptions) -> Result<LoadedConfig, ConfigLoaderError> {
    let providers_path = options.home_dir.join(".moros").join("providers.json");
    let providers_value = read_providers_file(&providers_path).await?;
    let ParsedProvidersFile {
        providers,
        mut skipped,
    } = parse_providers_file(&providers_value).map_err(ConfigLoaderError::Schema)?;

    let global_path = options.home_dir.join(".moros").join("config.toml");
    let global_table = read_toml_if_exists(&global_path).await?;
    let project_table = match &options.project_root {
        Some(project_root) => {
            read_toml_if_exists(&project_root.join(".moros").join("project.toml")).await?
        }
        None => Map::new(),
    };

    let mut normalized_global = normalize_table(global_table)?;
    let mut normalized_project = normalize_table(project_table)?;
    let global_mcp_servers = normalized_global.remove("mcpServers");
    let project_mcp_servers = normalized_project.remove("mcpServers");
    deep_merge(&mut normalized_global, normalized_project);

    let parsed_config = parse_config_with_mcp_servers(
        &Value::Object(normalized_global),
        global_mcp_servers.as_ref(),
    )
    .map_err(ConfigLoaderError::Schema)?;

    skipped.extend(parsed_config.skipped);
    if project_mcp_servers.is_some() {
        skipped.push(ConfigSkip {
            path: "mcp_servers".to_string(),
            reason: "MCP servers are user-level only; a project config cannot add or replace them"
                .to_string(),
        });
    }

    Ok(LoadedConfig {
        config: parsed_config.config,
        providers,
        skipped,
    })
}

async fn read_providers_file(path: &Path) -> Result<Value, ConfigLoaderError> {
    let content = match fs::read_to_string(path).await {
        Ok(content) => content,
        Err(error) if is_missing_path(&error) => {
            let mut root = Map::new();
            root.insert("providers".to_string(), Value::Object(Map::new()));
            return Ok(Value::Object(root));
        }
        Err(error) => {
            return Err(ConfigLoaderError::CannotLoadProviders {
                path: path.to_path_buf(),
                source: Box::new(error),
            });
        }
    };

    serde_json::from_str(&content).map_err(|error| ConfigLoaderError::CannotLoadProviders {
        path: path.to_path_buf(),
        source: Box::new(error),
    })
}

async fn read_toml_if_exists(path: &Path) -> Result<Map<String, Value>, ConfigLoaderError> {
    let content = match fs::read_to_string(path).await {
        Ok(content) => content,
        Err(error) if is_missing_path(&error) => return Ok(Map::new()),
        Err(error) => {
            return Err(ConfigLoaderError::CannotReadConfig {
                path: path.to_path_buf(),
                source: Box::new(error),
            });
        }
    };

    let parsed: toml::Value =
        toml::from_str(&content).map_err(|error| invalid_toml(path, error))?;
    let toml::Value::Table(table) = parsed else {
        return Err(invalid_toml(path, io::Error::other("expected a table")));
    };

    let mut result = Map::new();
    for (key, value) in table {
        let json = toml_value_to_json(value)
            .map_err(|message| invalid_toml(path, io::Error::other(message)))?;
        result.insert(key, json);
    }
    Ok(result)
}

fn invalid_toml(path: &Path, source: impl Error + Send + Sync + 'static) -> ConfigLoaderError {
    ConfigLoaderError::InvalidToml {
        path: path.to_path_buf(),
        source: Box::new(source),
    }
}

fn toml_value_to_json(value: toml::Value) -> Result<Value, String> {
    match value {
        toml::Value::String(text) => Ok(Value::String(text)),
        toml::Value::Integer(number) => Ok(Value::Number(number.into())),
        toml::Value::Float(number) => serde_json::Number::from_f64(number)
            .map(Value::Number)
            .ok_or_else(|| "non-finite TOML floats are not supported".to_string()),
        toml::Value::Boolean(flag) => Ok(Value::Bool(flag)),
        toml::Value::Datetime(datetime) => Ok(Value::String(datetime.to_string())),
        toml::Value::Array(items) => items
            .into_iter()
            .map(toml_value_to_json)
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        toml::Value::Table(table) => {
            let mut map = Map::new();
            for (key, value) in table {
                map.insert(key, toml_value_to_json(value)?);
            }
            Ok(Value::Object(map))
        }
    }
}

fn normalize_table(table: Map<String, Value>) -> Result<Map<String, Value>, ConfigLoaderError> {
    match normalize_config_keys(Value::Object(table))
        .map_err(ConfigLoaderError::ConfigKeyConflict)?
    {
        Value::Object(normalized) => Ok(normalized),
        _ => unreachable!("normalizing an object always returns an object"),
    }
}

/// 深合并：两边都是对象时递归合并，否则 override 整体替换 base；已有的键保持原位。
fn deep_merge(base: &mut Map<String, Value>, overrides: Map<String, Value>) {
    for (key, value) in overrides {
        match value {
            Value::Object(override_object) => {
                if let Some(Value::Object(base_object)) = base.get_mut(&key) {
                    deep_merge(base_object, override_object);
                } else {
                    base.insert(key, Value::Object(override_object));
                }
            }
            value => {
                base.insert(key, value);
            }
        }
    }
}
