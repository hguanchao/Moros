//! LSP 管理器：配置单飞加载、按文件选择 server、按 server id 懒缓存 client 与关闭清理。
//!
//! 对应原 `packages/core/src/lsp/manager.ts`。配置只加载一次；client 按需创建且不主动启动，
//! 真正进程由 `LspClient` 在首次请求时按需拉起。

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::OnceCell;
use tokio::task::JoinSet;

use crate::lsp::client::{LspClient, LspClientOptions};
use crate::lsp::config::{
    LspConfigFile, LspConfigOptions, LspServerConfig, LspTrustCallback, LspWarningCallback,
    language_id_for_file, load_lsp_config,
};
use crate::tools::ToolFuture;
use crate::tools::builtins::lsp::{
    LspClient as ToolLspClient, LspDocumentContext as ToolLspDocumentContext,
    LspManager as ToolLspManager,
};

/// `LspManager::new` 的选项，对应原 TS `LspManagerOptions`。
#[derive(Clone)]
pub struct LspManagerOptions {
    pub home_dir: PathBuf,
    pub project_root: PathBuf,
    pub request_timeout_ms: u64,
    pub max_results: usize,
    pub env: Option<HashMap<String, String>>,
    pub is_trusted: Option<LspTrustCallback>,
    pub on_warning: Option<LspWarningCallback>,
}

impl LspManagerOptions {
    pub fn new(
        home_dir: impl Into<PathBuf>,
        project_root: impl Into<PathBuf>,
        request_timeout_ms: u64,
        max_results: usize,
    ) -> Self {
        Self {
            home_dir: home_dir.into(),
            project_root: project_root.into(),
            request_timeout_ms,
            max_results,
            env: None,
            is_trusted: None,
            on_warning: None,
        }
    }

    pub fn with_env(mut self, env: HashMap<String, String>) -> Self {
        self.env = Some(env);
        self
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

/// 管理器解析后的文档上下文，对应原 TS `LspDocumentContext`。
#[derive(Clone)]
pub struct LspDocumentContext {
    pub client: Arc<LspClient>,
    pub server: LspServerConfig,
    pub language_id: String,
}

struct ManagerState {
    closed: bool,
    clients: HashMap<String, Arc<LspClient>>,
}

/// 每个项目一份 LSP 连接集合；配置按需单飞加载，client 按 server id 缓存且首次使用时才启动进程。
pub struct LspManager {
    options: LspManagerOptions,
    config: OnceCell<LspConfigFile>,
    state: Mutex<ManagerState>,
}

impl LspManager {
    pub fn new(options: LspManagerOptions) -> Self {
        Self {
            options,
            config: OnceCell::new(),
            state: Mutex::new(ManagerState {
                closed: false,
                clients: HashMap::new(),
            }),
        }
    }

    pub fn max_results(&self) -> usize {
        self.options.max_results
    }

    pub async fn for_file(&self, file_path: &str) -> Result<LspDocumentContext, String> {
        self.resolve_document(file_path).await
    }

    pub async fn close(&self) {
        let clients: Vec<Arc<LspClient>> = {
            let mut state = self.lock_state();
            state.closed = true;
            state.clients.drain().map(|(_, client)| client).collect()
        };
        let mut tasks = JoinSet::new();
        for client in clients {
            tasks.spawn(async move {
                client.close().await;
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    fn lock_state(&self) -> MutexGuard<'_, ManagerState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn load_config(&self) -> &LspConfigFile {
        self.config
            .get_or_init(|| async {
                let mut config_options = LspConfigOptions::new(
                    self.options.home_dir.clone(),
                    self.options.project_root.clone(),
                );
                config_options.is_trusted = self.options.is_trusted.clone();
                config_options.on_warning = self.options.on_warning.clone();
                load_lsp_config(&config_options).await
            })
            .await
    }

    async fn resolve_document(&self, file_path: &str) -> Result<LspDocumentContext, String> {
        if self.lock_state().closed {
            return Err("LSP manager is closed".to_owned());
        }

        let config = self.load_config().await;
        if self.lock_state().closed {
            return Err("LSP manager is closed".to_owned());
        }
        if !config.enabled {
            return Err("LSP is disabled".to_owned());
        }

        let absolute =
            std::path::absolute(Path::new(file_path)).unwrap_or_else(|_| PathBuf::from(file_path));
        let absolute_text = absolute.to_string_lossy();
        let language_id = language_id_for_file(&absolute)
            .map(str::to_owned)
            .or_else(|| extension_language_id(&absolute_text))
            .ok_or_else(|| format!("No LSP language mapping for {absolute_text}"))?;
        let absolute_lower = absolute_text.to_lowercase();
        let server = select_server(&config.servers, &language_id, &absolute_lower)
            .cloned()
            .ok_or_else(|| format!("No LSP server configured for {language_id}"))?;

        let mut state = self.lock_state();
        if state.closed {
            return Err("LSP manager is closed".to_owned());
        }
        let client = match state.clients.get(&server.id) {
            Some(client) => Arc::clone(client),
            None => {
                let client = Arc::new(LspClient::new(self.client_options(&server)));
                state.clients.insert(server.id.clone(), Arc::clone(&client));
                client
            }
        };
        drop(state);

        Ok(LspDocumentContext {
            client,
            server,
            language_id,
        })
    }

    fn client_options(&self, server: &LspServerConfig) -> LspClientOptions {
        let mut options = LspClientOptions::new(
            server.clone(),
            self.options.project_root.clone(),
            self.options.request_timeout_ms,
        );
        if let Some(env) = &self.options.env {
            options = options.with_env(env.clone());
        }
        options.on_warning = self.options.on_warning.clone();
        options
    }
}

impl ToolLspManager for LspManager {
    fn max_results(&self) -> usize {
        self.options.max_results
    }

    fn for_file<'a>(
        &'a self,
        file_path: &'a str,
    ) -> ToolFuture<'a, Result<ToolLspDocumentContext, String>> {
        Box::pin(async move {
            let LspDocumentContext {
                client,
                language_id,
                ..
            } = self.resolve_document(file_path).await?;
            let client: Arc<dyn ToolLspClient> = client;
            Ok(ToolLspDocumentContext {
                client,
                language_id,
            })
        })
    }
}

fn extension_language_id(file_path: &str) -> Option<String> {
    let dot = file_path.rfind('.')?;
    Some(file_path[dot..].to_lowercase())
}

fn select_server<'a>(
    servers: &'a [LspServerConfig],
    language_id: &str,
    absolute_lower: &str,
) -> Option<&'a LspServerConfig> {
    servers.iter().find(|server| {
        server
            .language_ids
            .iter()
            .any(|candidate| candidate == language_id)
            || server
                .extensions
                .iter()
                .any(|extension| absolute_lower.ends_with(&extension.to_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn server(
        id: &str,
        language_ids: &[&str],
        extensions: &[&str],
        command: &str,
    ) -> LspServerConfig {
        LspServerConfig {
            id: id.to_owned(),
            language_ids: language_ids
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            extensions: extensions.iter().map(|value| (*value).to_owned()).collect(),
            command: command.to_owned(),
            args: Vec::new(),
            initialization_options: None,
            settings: None,
        }
    }

    #[test]
    fn extension_fallback_and_server_selection_follow_contract() {
        assert_eq!(
            extension_language_id("src/component.TSX").as_deref(),
            Some(".tsx")
        );
        assert_eq!(extension_language_id("src/.ENV").as_deref(), Some(".env"));
        assert_eq!(extension_language_id("Makefile"), None);

        let servers = vec![
            server("first", &["python"], &[".ts"], "first-lsp"),
            server("second", &["typescript"], &[".py"], "second-lsp"),
        ];
        let selected = select_server(&servers, "typescript", "/p/main.ts").unwrap();
        assert_eq!(selected.id, "first");
        let selected = select_server(&servers, "python", "/p/main.py").unwrap();
        assert_eq!(selected.id, "first");
        assert!(select_server(&servers, "rust", "/p/main.rs").is_none());
        assert!(select_server(&servers, "TypeScript", "/p/main.bin").is_none());
        let selected = select_server(&servers, "unknown", "/p/main.ts").unwrap();
        assert_eq!(selected.id, "first");

        let custom = vec![server("foo", &[], &[".FOO"], "foo-lsp")];
        let selected = select_server(&custom, ".foo", "/p/main.foo").unwrap();
        assert_eq!(selected.id, "foo");
        assert!(select_server(&custom, ".bar", "/p/main.bar").is_none());
    }

    #[test]
    fn manager_client_options_propagate_settings() {
        let project_root = std::env::temp_dir().join("moros manager project");
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&warnings);
        let mut server_config = server("ts", &["typescript"], &[".ts"], "ts-lsp");
        server_config.initialization_options =
            Some(json!({"experiment": true}).as_object().unwrap().clone());
        server_config.settings = Some(
            json!({"typescript": {"inlayHints": true}})
                .as_object()
                .unwrap()
                .clone(),
        );
        let mut env = HashMap::new();
        env.insert("MOROS_LSP_TEST".to_owned(), "1".to_owned());
        let options = LspManagerOptions::new(
            std::env::temp_dir().join("moros manager home"),
            &project_root,
            1_234,
            9,
        )
        .with_env(env.clone())
        .with_on_warning(move |message| captured.lock().unwrap().push(message));
        let manager = LspManager::new(options);
        assert_eq!(manager.max_results(), 9);

        let client_options = manager.client_options(&server_config);
        assert_eq!(client_options.server, server_config);
        assert_eq!(client_options.project_root, project_root);
        assert_eq!(client_options.request_timeout_ms, 1_234);
        assert_eq!(client_options.env, Some(env));
        let callback = client_options.on_warning.as_ref().unwrap();
        callback("warning".to_owned());
        assert_eq!(warnings.lock().unwrap().as_slice(), ["warning"]);
    }
}
