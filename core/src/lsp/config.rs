//! LSP 配置层：schema 校验、默认 server 表、信任门控加载与语言映射。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::support::fs_error::is_missing_path;

const SERVER_FIELDS: &[&str] = &[
    "id",
    "languageIds",
    "extensions",
    "command",
    "args",
    "initializationOptions",
    "settings",
];

const CONFIG_FIELDS: &[&str] = &["enabled", "defaults", "servers"];

/// 文件扩展名到 LSP languageId 的静态映射（全小写，含前导点）。
const LANGUAGE_IDS: &[(&str, &str)] = &[
    (".ts", "typescript"),
    (".tsx", "typescriptreact"),
    (".mts", "typescript"),
    (".cts", "typescript"),
    (".js", "javascript"),
    (".jsx", "javascriptreact"),
    (".mjs", "javascript"),
    (".cjs", "javascript"),
    (".json", "json"),
    (".jsonc", "jsonc"),
    (".md", "markdown"),
    (".css", "css"),
    (".scss", "scss"),
    (".less", "less"),
    (".html", "html"),
    (".vue", "vue"),
    (".py", "python"),
    (".pyi", "python"),
    (".rs", "rust"),
    (".go", "go"),
    (".c", "c"),
    (".h", "c"),
    (".cc", "cpp"),
    (".cpp", "cpp"),
    (".cxx", "cpp"),
    (".hpp", "cpp"),
    (".hh", "cpp"),
    (".hxx", "cpp"),
    (".java", "java"),
    (".cs", "csharp"),
    (".rb", "ruby"),
    (".php", "php"),
    (".sh", "shellscript"),
    (".sql", "sql"),
];

/// 单个 LSP server 的配置。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LspServerConfig {
    pub id: String,
    pub language_ids: Vec<String>,
    pub extensions: Vec<String>,
    pub command: String,
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initialization_options: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Map<String, Value>>,
}

impl<'de> Deserialize<'de> for LspServerConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_lsp_server_config(&value).map_err(serde::de::Error::custom)
    }
}

/// 单个 `lsp.json` 文件的配置。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LspConfigFile {
    pub enabled: bool,
    pub defaults: bool,
    pub servers: Vec<LspServerConfig>,
}

impl Default for LspConfigFile {
    fn default() -> Self {
        Self {
            enabled: true,
            defaults: true,
            servers: Vec::new(),
        }
    }
}

impl<'de> Deserialize<'de> for LspConfigFile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_lsp_config_file(&value).map_err(serde::de::Error::custom)
    }
}

/// 异步工作区信任判定。
///
/// 为 `Fn(&Path) -> Future<Output = Result<bool, String>>` 提供 blanket impl：
/// `Ok(true)` 信任、`Ok(false)` 跳过项目配置、`Err(message)` 告警并跳过。
pub trait LspTrustVerifier: Send + Sync {
    fn is_trusted<'a>(
        &'a self,
        project_root: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>>;
}

impl<F, Fut> LspTrustVerifier for F
where
    F: Fn(&Path) -> Fut + Send + Sync,
    Fut: Future<Output = Result<bool, String>> + Send + 'static,
{
    fn is_trusted<'a>(
        &'a self,
        project_root: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>> {
        let future = (self)(project_root);
        Box::pin(future)
    }
}

pub type LspTrustCallback = Arc<dyn LspTrustVerifier>;
pub type LspWarningCallback = Arc<dyn Fn(String) + Send + Sync>;

/// `load_lsp_config` 的可注入选项，对应原 TS `LoadLspConfigOptions`。
#[derive(Clone)]
pub struct LspConfigOptions {
    pub home_dir: PathBuf,
    pub project_root: PathBuf,
    pub is_trusted: Option<LspTrustCallback>,
    pub on_warning: Option<LspWarningCallback>,
}

impl LspConfigOptions {
    pub fn new(home_dir: impl Into<PathBuf>, project_root: impl Into<PathBuf>) -> Self {
        Self {
            home_dir: home_dir.into(),
            project_root: project_root.into(),
            is_trusted: None,
            on_warning: None,
        }
    }

    pub fn with_is_trusted<F, Fut>(mut self, is_trusted: F) -> Self
    where
        F: Fn(&Path) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<bool, String>> + Send + 'static,
    {
        self.is_trusted = Some(Arc::new(is_trusted));
        self
    }

    pub fn with_on_warning<F>(mut self, on_warning: F) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        self.on_warning = Some(Arc::new(on_warning));
        self
    }
}

/// 内置默认 LSP server 列表（每次调用返回新副本）。
pub fn default_lsp_servers() -> Vec<LspServerConfig> {
    fn server(
        id: &str,
        language_ids: &[&str],
        extensions: &[&str],
        command: &str,
        args: &[&str],
    ) -> LspServerConfig {
        LspServerConfig {
            id: id.to_owned(),
            language_ids: language_ids
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            extensions: extensions.iter().map(|value| (*value).to_owned()).collect(),
            command: command.to_owned(),
            args: args.iter().map(|value| (*value).to_owned()).collect(),
            initialization_options: None,
            settings: None,
        }
    }

    vec![
        server(
            "typescript",
            &[
                "typescript",
                "typescriptreact",
                "javascript",
                "javascriptreact",
            ],
            &[".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"],
            "typescript-language-server",
            &["--stdio"],
        ),
        server(
            "python",
            &["python"],
            &[".py", ".pyi"],
            "pyright-langserver",
            &["--stdio"],
        ),
        server("rust", &["rust"], &[".rs"], "rust-analyzer", &[]),
        server("go", &["go"], &[".go"], "gopls", &[]),
        server(
            "clangd",
            &["c", "cpp", "objc", "objcpp"],
            &[".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".hh", ".hxx"],
            "clangd",
            &[],
        ),
    ]
}

/// 用户级与项目级 `lsp.json` 路径；仅项目级做词法绝对化。
pub fn lsp_config_paths(home_dir: &Path, project_root: &Path) -> [PathBuf; 2] {
    let project_root =
        std::path::absolute(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    [
        home_dir.join(".moros").join("lsp.json"),
        project_root.join(".moros").join("lsp.json"),
    ]
}

/// 校验并解析单个 server 配置。
pub fn parse_lsp_server_config(value: &Value) -> Result<LspServerConfig, String> {
    let Some(object) = value.as_object() else {
        return Err("expected an object".to_owned());
    };
    reject_unknown_keys(object, SERVER_FIELDS)?;
    let id = required_non_empty_string(object, "id")?;
    let language_ids = string_array_field(object, "languageIds", true)?;
    let extensions = string_array_field(object, "extensions", true)?;
    let command = required_non_empty_string(object, "command")?;
    let args = string_array_field(object, "args", false)?;
    let initialization_options = object_field(object, "initializationOptions")?.cloned();
    let settings = object_field(object, "settings")?.cloned();
    Ok(LspServerConfig {
        id,
        language_ids,
        extensions,
        command,
        args,
        initialization_options,
        settings,
    })
}

/// 校验并解析单个 `lsp.json` 文件内容。
pub fn parse_lsp_config_file(value: &Value) -> Result<LspConfigFile, String> {
    let Some(object) = value.as_object() else {
        return Err("expected an object".to_owned());
    };
    reject_unknown_keys(object, CONFIG_FIELDS)?;
    let enabled = match object.get("enabled") {
        None => true,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("enabled must be a boolean".to_owned()),
    };
    let defaults = match object.get("defaults") {
        None => true,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("defaults must be a boolean".to_owned()),
    };
    let servers = match object.get("servers") {
        None => Vec::new(),
        Some(value) => {
            let Some(items) = value.as_array() else {
                return Err("servers must be an array".to_owned());
            };
            let mut servers = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let server = parse_lsp_server_config(item)
                    .map_err(|message| format!("servers[{index}]: {message}"))?;
                servers.push(server);
            }
            servers
        }
    };
    Ok(LspConfigFile {
        enabled,
        defaults,
        servers,
    })
}

/// 加载用户级与信任后的项目级配置，合并并叠加默认 server 表。
///
/// 没有任何有效配置文件时返回默认空配置（`enabled: true, defaults: true, servers: []`），
/// 不合并内置默认表；至少存在一份有效配置且最终 `defaults == true` 时才叠加默认表。
pub async fn load_lsp_config(options: &LspConfigOptions) -> LspConfigFile {
    let paths = lsp_config_paths(&options.home_dir, &options.project_root);
    let mut configs = Vec::new();

    for (index, path) in paths.iter().enumerate() {
        if index == 1 && !workspace_is_trusted(options).await {
            continue;
        }
        let raw = match tokio::fs::read_to_string(path).await {
            Ok(raw) => raw,
            Err(error) => {
                if !is_missing_path(&error) {
                    emit_warning(
                        options,
                        format!("Could not read LSP config {}: {error}", path.display()),
                    );
                }
                continue;
            }
        };
        let value = match serde_json::from_str::<Value>(&raw) {
            Ok(value) => value,
            Err(error) => {
                emit_warning(
                    options,
                    format!("Invalid LSP config {}: {error}", path.display()),
                );
                continue;
            }
        };
        match parse_lsp_config_file(&value) {
            Ok(config) => configs.push(config),
            Err(message) => emit_warning(
                options,
                format!("Invalid LSP config {}: {message}", path.display()),
            ),
        }
    }

    let Some(mut effective) = configs.into_iter().reduce(merge_configs) else {
        return LspConfigFile::default();
    };
    if effective.defaults {
        effective.servers = merge_server_lists(default_lsp_servers(), effective.servers);
    }
    effective
}

/// 按 server `id` 合并：已有 id 保留首次位置并替换值，新 id 追加。
pub fn merge_servers(
    base: &[LspServerConfig],
    overrides: &[LspServerConfig],
) -> Vec<LspServerConfig> {
    merge_server_lists(base.to_vec(), overrides.to_vec())
}

/// 按路径最后一个 `.` 取扩展名并查静态 languageId 映射。
pub fn language_id_for_file(file_path: &Path) -> Option<&'static str> {
    let path = file_path.to_string_lossy();
    let dot = path.rfind('.')?;
    let extension = &path[dot..];
    LANGUAGE_IDS
        .iter()
        .find(|(candidate, _)| extension.eq_ignore_ascii_case(candidate))
        .map(|(_, language_id)| *language_id)
}

async fn workspace_is_trusted(options: &LspConfigOptions) -> bool {
    let Some(verifier) = &options.is_trusted else {
        return true;
    };
    match verifier.is_trusted(&options.project_root).await {
        Ok(trusted) => trusted,
        Err(message) => {
            emit_warning(
                options,
                format!("Could not verify workspace trust for LSP config: {message}"),
            );
            false
        }
    }
}

fn emit_warning(options: &LspConfigOptions, message: String) {
    if let Some(on_warning) = &options.on_warning {
        on_warning(message);
    }
}

fn merge_configs(base: LspConfigFile, override_config: LspConfigFile) -> LspConfigFile {
    LspConfigFile {
        enabled: base.enabled && override_config.enabled,
        defaults: base.defaults && override_config.defaults,
        servers: merge_server_lists(base.servers, override_config.servers),
    }
}

fn merge_server_lists(
    base: Vec<LspServerConfig>,
    overrides: Vec<LspServerConfig>,
) -> Vec<LspServerConfig> {
    let mut merged = Vec::with_capacity(base.len() + overrides.len());
    for server in base.into_iter().chain(overrides) {
        let existing = merged
            .iter()
            .position(|entry: &LspServerConfig| entry.id == server.id);
        match existing {
            Some(index) => merged[index] = server,
            None => merged.push(server),
        }
    }
    merged
}

fn reject_unknown_keys(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("Unrecognized key: \"{key}\""));
    }
    Ok(())
}

fn required_non_empty_string(object: &Map<String, Value>, field: &str) -> Result<String, String> {
    let Some(value) = object.get(field) else {
        return Err(format!("{field} is required"));
    };
    let Some(text) = value.as_str() else {
        return Err(format!("{field} must be a string"));
    };
    if text.is_empty() {
        return Err(format!("{field} must be a non-empty string"));
    }
    Ok(text.to_owned())
}

fn string_array_field(
    object: &Map<String, Value>,
    field: &str,
    non_empty_items: bool,
) -> Result<Vec<String>, String> {
    let Some(value) = object.get(field) else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(format!("{field} must be an array of strings"));
    };
    let mut values = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(text) = item.as_str() else {
            return Err(format!("{field}[{index}] must be a string"));
        };
        if non_empty_items && text.is_empty() {
            return Err(format!("{field}[{index}] must be a non-empty string"));
        }
        values.push(text.to_owned());
    }
    Ok(values)
}

fn object_field<'a>(
    object: &'a Map<String, Value>,
    field: &str,
) -> Result<Option<&'a Map<String, Value>>, String> {
    match object.get(field) {
        None => Ok(None),
        Some(Value::Object(value)) => Ok(Some(value)),
        Some(_) => Err(format!("{field} must be an object")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn server(id: &str, command: &str) -> LspServerConfig {
        LspServerConfig {
            id: id.to_owned(),
            language_ids: Vec::new(),
            extensions: Vec::new(),
            command: command.to_owned(),
            args: Vec::new(),
            initialization_options: None,
            settings: None,
        }
    }

    #[test]
    fn default_servers_match_contract() {
        let servers = default_lsp_servers();
        let expected = [
            (
                "typescript",
                vec![
                    "typescript",
                    "typescriptreact",
                    "javascript",
                    "javascriptreact",
                ],
                vec![".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"],
                "typescript-language-server",
                vec!["--stdio"],
            ),
            (
                "python",
                vec!["python"],
                vec![".py", ".pyi"],
                "pyright-langserver",
                vec!["--stdio"],
            ),
            ("rust", vec!["rust"], vec![".rs"], "rust-analyzer", vec![]),
            ("go", vec!["go"], vec![".go"], "gopls", vec![]),
            (
                "clangd",
                vec!["c", "cpp", "objc", "objcpp"],
                vec![".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".hh", ".hxx"],
                "clangd",
                vec![],
            ),
        ];
        assert_eq!(servers.len(), expected.len());
        for (server, (id, language_ids, extensions, command, args)) in servers.iter().zip(expected)
        {
            assert_eq!(server.id, id);
            assert_eq!(server.language_ids, language_ids);
            assert_eq!(server.extensions, extensions);
            assert_eq!(server.command, command);
            assert_eq!(server.args, args);
            assert!(server.initialization_options.is_none());
            assert!(server.settings.is_none());
        }
    }

    #[test]
    fn parse_server_schema_defaults_and_validation() {
        let minimal = parse_lsp_server_config(&json!({"id": "x", "command": "cmd"})).unwrap();
        assert_eq!(
            minimal,
            LspServerConfig {
                id: "x".to_owned(),
                language_ids: Vec::new(),
                extensions: Vec::new(),
                command: "cmd".to_owned(),
                args: Vec::new(),
                initialization_options: None,
                settings: None,
            }
        );

        let full = parse_lsp_server_config(&json!({
            "id": "x",
            "languageIds": ["typescript"],
            "extensions": [".ts"],
            "command": "cmd",
            "args": ["--stdio", ""],
            "initializationOptions": {"strict": true},
            "settings": {"typescript": {"inlayHints": true}}
        }))
        .unwrap();
        assert_eq!(full.language_ids, vec!["typescript"]);
        assert_eq!(full.extensions, vec![".ts"]);
        assert_eq!(full.args, vec!["--stdio", ""]);
        assert_eq!(
            full.initialization_options,
            Some(json!({"strict": true}).as_object().unwrap().clone())
        );
        assert_eq!(
            full.settings,
            Some(
                json!({"typescript": {"inlayHints": true}})
                    .as_object()
                    .unwrap()
                    .clone()
            )
        );

        let cases = [
            (json!({"command": "cmd"}), "id is required"),
            (json!({"id": "x"}), "command is required"),
            (json!({"id": 1, "command": "cmd"}), "id must be a string"),
            (
                json!({"id": "", "command": "cmd"}),
                "id must be a non-empty string",
            ),
            (
                json!({"id": "x", "command": "", "args": ["--stdio"]}),
                "command must be a non-empty string",
            ),
            (
                json!({"id": "x", "command": "cmd", "languageIds": "ts"}),
                "languageIds must be an array of strings",
            ),
            (
                json!({"id": "x", "command": "cmd", "languageIds": [""]}),
                "languageIds[0] must be a non-empty string",
            ),
            (
                json!({"id": "x", "command": "cmd", "extensions": [1]}),
                "extensions[0] must be a string",
            ),
            (
                json!({"id": "x", "command": "cmd", "extensions": [""]}),
                "extensions[0] must be a non-empty string",
            ),
            (
                json!({"id": "x", "command": "cmd", "args": "--stdio"}),
                "args must be an array of strings",
            ),
            (
                json!({"id": "x", "command": "cmd", "args": [1]}),
                "args[0] must be a string",
            ),
            (
                json!({"id": "x", "command": "cmd", "initializationOptions": null}),
                "initializationOptions must be an object",
            ),
            (
                json!({"id": "x", "command": "cmd", "settings": []}),
                "settings must be an object",
            ),
            (
                json!({"id": "x", "command": "cmd", "extra": true}),
                "Unrecognized key: \"extra\"",
            ),
            (json!(["not", "object"]), "expected an object"),
        ];
        for (value, expected) in cases {
            assert_eq!(parse_lsp_server_config(&value).unwrap_err(), expected);
        }
    }

    #[test]
    fn parse_config_file_schema_and_serde_deserialize() {
        let default = parse_lsp_config_file(&json!({})).unwrap();
        assert_eq!(default, LspConfigFile::default());
        assert!(default.enabled);
        assert!(default.defaults);
        assert!(default.servers.is_empty());

        let parsed = parse_lsp_config_file(&json!({
            "enabled": false,
            "defaults": false,
            "servers": [{"id": "x", "command": "cmd"}]
        }))
        .unwrap();
        assert!(!parsed.enabled);
        assert!(!parsed.defaults);
        assert_eq!(parsed.servers, vec![server("x", "cmd")]);

        let cases = [
            (json!({"enabled": "true"}), "enabled must be a boolean"),
            (json!({"defaults": 1}), "defaults must be a boolean"),
            (json!({"servers": {}}), "servers must be an array"),
            (json!({"servers": [{}]}), "servers[0]: id is required"),
            (
                json!({"servers": [{"id": "x", "command": "cmd"}, {"id": "y"}]}),
                "servers[1]: command is required",
            ),
            (json!({"extra": true}), "Unrecognized key: \"extra\""),
            (json!([]), "expected an object"),
            (Value::Null, "expected an object"),
        ];
        for (value, expected) in cases {
            assert_eq!(parse_lsp_config_file(&value).unwrap_err(), expected);
        }

        let from_serde: LspConfigFile =
            serde_json::from_value(json!({"servers": [{"id": "s", "command": "c"}]})).unwrap();
        assert_eq!(
            from_serde,
            LspConfigFile {
                enabled: true,
                defaults: true,
                servers: vec![server("s", "c")],
            }
        );

        let serialized = serde_json::to_value(&from_serde).unwrap();
        assert_eq!(
            serialized,
            json!({
                "enabled": true,
                "defaults": true,
                "servers": [{
                    "id": "s",
                    "languageIds": [],
                    "extensions": [],
                    "command": "c",
                    "args": []
                }]
            })
        );

        let round_trip: LspConfigFile = serde_json::from_value(serialized).unwrap();
        assert_eq!(round_trip, from_serde);

        let error = serde_json::from_value::<LspConfigFile>(json!({
            "servers": [{"id": "s", "command": "c", "extra": 1}]
        }))
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("servers[0]: Unrecognized key: \"extra\"")
        );
    }

    #[test]
    fn lsp_config_paths_resolves_project_only() {
        let paths = lsp_config_paths(Path::new("home"), Path::new("workspace/project"));
        assert_eq!(
            paths[0],
            PathBuf::from("home").join(".moros").join("lsp.json")
        );
        let resolved_project = std::path::absolute(Path::new("workspace/project"))
            .unwrap_or_else(|_| PathBuf::from("workspace/project"));
        assert_eq!(paths[1], resolved_project.join(".moros").join("lsp.json"));

        let home = Path::new("/home/user");
        let project = std::env::temp_dir().join("moros-lsp-project");
        let paths = lsp_config_paths(home, &project);
        assert_eq!(paths[0], home.join(".moros").join("lsp.json"));
        assert_eq!(paths[1], project.join(".moros").join("lsp.json"));
    }

    #[test]
    fn language_mapping_table_and_edge_cases() {
        let expected = [
            (".ts", "typescript"),
            (".tsx", "typescriptreact"),
            (".mts", "typescript"),
            (".cts", "typescript"),
            (".js", "javascript"),
            (".jsx", "javascriptreact"),
            (".mjs", "javascript"),
            (".cjs", "javascript"),
            (".json", "json"),
            (".jsonc", "jsonc"),
            (".md", "markdown"),
            (".css", "css"),
            (".scss", "scss"),
            (".less", "less"),
            (".html", "html"),
            (".vue", "vue"),
            (".py", "python"),
            (".pyi", "python"),
            (".rs", "rust"),
            (".go", "go"),
            (".c", "c"),
            (".h", "c"),
            (".cc", "cpp"),
            (".cpp", "cpp"),
            (".cxx", "cpp"),
            (".hpp", "cpp"),
            (".hh", "cpp"),
            (".hxx", "cpp"),
            (".java", "java"),
            (".cs", "csharp"),
            (".rb", "ruby"),
            (".php", "php"),
            (".sh", "shellscript"),
            (".sql", "sql"),
        ];
        assert_eq!(expected.len(), LANGUAGE_IDS.len());
        for (extension, language_id) in expected {
            let file = format!("src/file{extension}");
            assert_eq!(
                language_id_for_file(Path::new(&file)),
                Some(language_id),
                "extension {extension}"
            );
        }

        assert_eq!(
            language_id_for_file(Path::new("src/App.TSX")),
            Some("typescriptreact")
        );
        assert_eq!(language_id_for_file(Path::new("src/main.RS")), Some("rust"));
        assert_eq!(language_id_for_file(Path::new(".ts")), Some("typescript"));
        assert_eq!(language_id_for_file(Path::new("dir.v1/file")), None);
        assert_eq!(language_id_for_file(Path::new("README")), None);
        assert_eq!(language_id_for_file(Path::new("file.")), None);
        assert_eq!(language_id_for_file(Path::new("archive.tar.gz")), None);
        assert_eq!(
            language_id_for_file(Path::new(r"C:\proj\src\main.rs")),
            Some("rust")
        );
    }

    #[test]
    fn merge_servers_order_replacement_and_config_merge() {
        let base = vec![server("a", "a1"), server("b", "b1"), server("c", "c1")];
        let overrides = vec![server("b", "b2"), server("d", "d1")];
        let merged = merge_servers(&base, &overrides);
        assert_eq!(
            merged,
            vec![
                server("a", "a1"),
                server("b", "b2"),
                server("c", "c1"),
                server("d", "d1"),
            ]
        );
        assert_eq!(
            base,
            vec![server("a", "a1"), server("b", "b1"), server("c", "c1")]
        );
        assert_eq!(overrides, vec![server("b", "b2"), server("d", "d1")]);

        let duplicate_base = vec![server("a", "a1"), server("x", "x1"), server("a", "a2")];
        assert_eq!(
            merge_servers(&duplicate_base, &[]),
            vec![server("a", "a2"), server("x", "x1")]
        );
        assert_eq!(
            merge_servers(
                &[server("a", "a1")],
                &[server("x", "x1"), server("x", "x2")]
            ),
            vec![server("a", "a1"), server("x", "x2")]
        );

        let base_config = LspConfigFile {
            enabled: true,
            defaults: true,
            servers: vec![server("user", "u1"), server("rust", "ru")],
        };
        let override_config = LspConfigFile {
            enabled: false,
            defaults: true,
            servers: vec![server("user", "u2"), server("project", "p")],
        };
        let merged_config = merge_configs(base_config, override_config);
        assert!(!merged_config.enabled);
        assert!(merged_config.defaults);
        assert_eq!(
            merged_config.servers,
            vec![
                server("user", "u2"),
                server("rust", "ru"),
                server("project", "p")
            ]
        );

        let with_defaults = merge_server_lists(default_lsp_servers(), merged_config.servers);
        let ids: Vec<&str> = with_defaults.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "typescript",
                "python",
                "rust",
                "go",
                "clangd",
                "user",
                "project"
            ]
        );
        assert_eq!(with_defaults[2].command, "ru");
        assert_eq!(with_defaults[5].command, "u2");
        assert_eq!(with_defaults[6].command, "p");
    }
}
