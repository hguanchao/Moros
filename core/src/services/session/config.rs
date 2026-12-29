use super::*;

impl SessionService {
    /// 读取脱敏的模型目录与当前配置选择；指定项目根时合并该项目配置。
    pub async fn list_models(
        &self,
        project_root: Option<&Path>,
    ) -> Result<ModelCatalog, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let providers = loaded
            .providers
            .providers
            .iter()
            .map(|(name, provider)| ModelCatalogProvider {
                name: name.clone(),
                models: provider
                    .models
                    .iter()
                    .map(|model| ModelCatalogModel {
                        id: model.id.clone(),
                        name: model.name.clone().filter(|name| !name.is_empty()),
                        max_tokens: model.max_tokens,
                        context_window: model.context_window,
                        reasoning: model.reasoning,
                        reasoning_efforts: model.reasoning_efforts.clone(),
                        input: model.input.clone(),
                        capabilities: model.capabilities.clone(),
                    })
                    .collect(),
            })
            .collect();
        let selected = match (
            loaded.config.provider.as_deref(),
            loaded.config.model.as_deref(),
        ) {
            (Some(provider), Some(model)) if !provider.is_empty() && !model.is_empty() => {
                Some(SelectedModel {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                })
            }
            _ => None,
        };
        Ok(ModelCatalog {
            providers,
            selected,
        })
    }

    /// 选择会话后续请求使用的模型；仅存于当前进程，不写配置文件。
    pub async fn select_model(
        &self,
        session: &Session,
        provider: &str,
        model: &str,
    ) -> Result<(), SessionServiceError> {
        let project_root = session.meta().project_root.clone();
        let loaded = self
            .load_config_for_project(Some(Path::new(&project_root)))
            .await?;
        assert_registered_model(&loaded, provider, model)?;
        lock_unpoisoned(&self.overlays).models.insert(
            session.meta().id.clone(),
            SelectedModel {
                provider: provider.to_owned(),
                model: model.to_owned(),
            },
        );
        Ok(())
    }

    /// 读取会话当前模型：会话覆盖优先，否则回退配置默认；覆盖失效时清除并连带清除推理强度。
    pub async fn get_selected_model(
        &self,
        session: &Session,
    ) -> Result<Option<SelectedModel>, SessionServiceError> {
        let project_root = session.meta().project_root.clone();
        let loaded = self
            .load_config_for_project(Some(Path::new(&project_root)))
            .await?;
        let session_id = session.meta().id.clone();
        let override_model = lock_unpoisoned(&self.overlays)
            .models
            .get(&session_id)
            .cloned();
        if let Some(selected) = override_model {
            if is_registered_model(&loaded, &selected.provider, &selected.model) {
                return Ok(Some(selected));
            }
            let mut overlays = lock_unpoisoned(&self.overlays);
            if overlays.models.get(&session_id) == Some(&selected) {
                overlays.models.remove(&session_id);
                overlays.efforts.remove(&session_id);
            }
        }
        let Some(provider) = loaded
            .config
            .provider
            .as_deref()
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };
        let Some(model) = loaded
            .config
            .model
            .as_deref()
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };
        Ok(
            is_registered_model(&loaded, provider, model).then(|| SelectedModel {
                provider: provider.to_owned(),
                model: model.to_owned(),
            }),
        )
    }

    /// 把全局默认模型选择写回 `~/.moros/config.toml`（`provider` 与 `model` 键）。
    ///
    /// 校验规则与 `select_model` 一致，但只针对全局配置；会话内覆盖不受影响。
    /// 写回成功后清空配置缓存，后续读取立即可见。
    pub async fn set_default_model(
        &self,
        provider: &str,
        model: &str,
    ) -> Result<(), SessionServiceError> {
        self.with_settings_write(async || {
            let loaded = self.load_config_for_project(None).await?;
            assert_registered_model(&loaded, provider, model)?;
            update_global_config(
                &GlobalConfigPatch {
                    provider: Some(provider.to_owned()),
                    model: Some(model.to_owned()),
                    reasoning_effort: None,
                },
                &self.home_dir,
            )
            .await?;
            self.invalidate_config_cache();
            Ok(())
        })
        .await
    }

    /// 把全局默认推理强度写回 `~/.moros/config.toml`（`reasoning_effort` 键）。
    ///
    /// 会话内覆盖不受影响；写回成功后清空配置缓存。仅 `reasoning = true` 的模型实际生效。
    pub async fn set_default_effort(
        &self,
        effort: ReasoningEffort,
    ) -> Result<(), SessionServiceError> {
        self.with_settings_write(async || {
            let patch = GlobalConfigPatch {
                reasoning_effort: Some(effort.as_str().to_owned()),
                ..GlobalConfigPatch::default()
            };
            update_global_config(&patch, &self.home_dir).await?;
            self.invalidate_config_cache();
            Ok(())
        })
        .await
    }

    /// 返回脱敏的三层合并配置摘要；`project_root` 缺省时仅用全局层。
    /// 存在受保护资源且未信任的项目只返回全局层，与 `#getConfig` 口径一致。
    pub async fn get_config_summary(
        &self,
        project_root: Option<&Path>,
    ) -> Result<ConfigSummary, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let config = &loaded.config;
        Ok(ConfigSummary {
            provider: config.provider.clone(),
            model: config.model.clone(),
            approval: config.approval,
            reasoning_effort: config.reasoning_effort,
            shell_path: config.shell_path.clone(),
            http_proxy: config.http_proxy.clone(),
            memory: config.memory.clone(),
            limits: config.limits.clone(),
            retry: config.retry.clone(),
            compaction: config.compaction.clone(),
            ui: config.ui.clone(),
            providers: loaded.providers.providers.keys().cloned().collect(),
            mcp_servers: config
                .mcp_servers
                .iter()
                .map(|server| ConfigSummaryMcpServer {
                    name: server.name.clone(),
                    server_type: server.server_type,
                    enabled: !server.disabled,
                })
                .collect(),
            skipped: loaded.skipped.clone(),
        })
    }

    /// 读取全局设置快照（密钥脱敏），供设置页渲染；直接读盘，不受配置缓存影响。
    pub async fn get_settings(&self) -> Result<SettingsSnapshot, SessionServiceError> {
        Ok(read_settings(&self.home_dir).await?)
    }

    /// 加载并校验配置与供应商注册表；对外返回的供应商凭据一律脱敏。
    ///
    /// 与运行路径共用 `loaded_configs` 缓存及工作区信任门控；脱敏只作用于返回副本，
    /// 不修改缓存中的原始配置。仅 `providers` 经过 `redact_secrets` 并重新校验，
    /// `config` 与 `skipped` 保持装载结果原样（与 TS `loadConfig` 契约一致）。
    pub async fn load_config(
        &self,
        project_root: Option<&Path>,
    ) -> Result<LoadedConfig, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let providers_value = serde_json::to_value(&loaded.providers).map_err(|error| {
            SessionServiceError::Config(ConfigLoaderError::Schema(error.to_string()))
        })?;
        let providers = parse_providers_file(&redact_secrets(providers_value))
            .map_err(|error| SessionServiceError::Config(ConfigLoaderError::Schema(error)))?
            .providers;
        Ok(LoadedConfig {
            config: loaded.config.clone(),
            providers,
            skipped: loaded.skipped.clone(),
        })
    }

    /// 读取用户级个性化指令；等待在途保存落盘，避免保存后立即读取拿到旧内容。
    pub async fn get_user_instructions(
        &self,
    ) -> Result<UserInstructionsSnapshot, SessionServiceError> {
        let _guard = self.user_instructions_write.lock().await;
        Ok(read_user_instructions(&self.home_dir).await?)
    }

    /// 仅当文件仍匹配 `expected_revision` 时原子保存用户级指令；同一 Core 实例内串行执行。
    pub async fn save_user_instructions(
        &self,
        content: &str,
        expected_revision: Option<&str>,
    ) -> Result<UserInstructionsSnapshot, SessionServiceError> {
        let _guard = self.user_instructions_write.lock().await;
        Ok(write_user_instructions(&self.home_dir, content, expected_revision).await?)
    }

    /// 写回全局设置补丁并失效配置缓存；与默认模型/档位写回共用同一串行队列。
    pub async fn update_settings(
        &self,
        patch: &SettingsPatch,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = write_settings(&self.home_dir, patch).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 读取供应商原始密钥表达式（`${ENV}` / `!command` 原样返回）。
    pub async fn reveal_provider_secret(&self, name: &str) -> Result<String, SessionServiceError> {
        Ok(crate::config::reveal_provider_secret(&self.home_dir, name).await?)
    }

    /// 新增或更新供应商；`api_key: "***"` 保留原密钥，成功后失效配置缓存。
    pub async fn upsert_provider(
        &self,
        name: &str,
        draft: &ProviderDraft,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = crate::config::upsert_provider(&self.home_dir, name, draft).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 删除供应商；成功后失效配置缓存并返回最新设置快照。
    pub async fn delete_provider(
        &self,
        name: &str,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = crate::config::delete_provider(&self.home_dir, name).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 重命名供应商（保留原配置、密钥与 headers）；成功后失效配置缓存。
    pub async fn rename_provider(
        &self,
        from: &str,
        to: &str,
    ) -> Result<SettingsSnapshot, SessionServiceError> {
        self.with_settings_write(async || {
            let snapshot = crate::config::rename_provider(&self.home_dir, from, to).await?;
            self.invalidate_config_cache();
            Ok(snapshot)
        })
        .await
    }

    /// 读取供应商 `/models` 接口的可用模型；未提供 API Key 时复用已保存供应商的密钥。
    pub async fn discover_models(
        &self,
        input: &DiscoverModelsRequest,
    ) -> Result<Vec<DiscoveredModel>, SessionServiceError> {
        let mut api_key = input.api_key.as_deref().unwrap_or("").trim().to_string();
        if api_key.is_empty() {
            let Some(provider_name) = input.provider_name.as_deref() else {
                return Err(DiscoverModelsError::MissingApiKey.into());
            };
            api_key = crate::config::reveal_provider_secret(&self.home_dir, provider_name)
                .await?
                .trim()
                .to_string();
            if api_key.is_empty() {
                return Err(DiscoverModelsError::MissingApiKey.into());
            }
        }
        let provider_input = DiscoverProviderModelsInput {
            api: input.api,
            base_url: input.base_url.clone(),
            api_key,
            timeout_ms: input.timeout_ms,
        };
        Ok(crate::config::discover_provider_models(
            &provider_input,
            &DiscoverProviderModelsOptions::default(),
        )
        .await?)
    }

    /// 按模型 ID 查询 models.dev 元数据；优先读本地缓存，缓存过期时后台刷新。
    pub async fn lookup_model_metadata(&self, id: &str) -> Option<ModelMetadata> {
        crate::config::model_catalog::lookup_model_metadata(
            id,
            &LookupCatalogOptions {
                cache_path: Some(self.home_dir.join("model-catalog.json")),
                ..LookupCatalogOptions::default()
            },
        )
        .await
    }

    /// 发起一次最小模型请求验证连通性；成功返回截断预览，失败返回已脱敏错误。
    pub async fn test_model(&self, input: &TestModelRequest) -> TestModelResult {
        let started = Instant::now();
        let mut api_key = input.api_key.as_deref().unwrap_or("").trim().to_string();
        if api_key.is_empty() {
            let Some(provider_name) = input.provider_name.as_deref() else {
                return test_model_failure(started, "请先填写 API Key");
            };
            match crate::config::reveal_provider_secret(&self.home_dir, provider_name).await {
                Ok(secret) => api_key = secret.trim().to_string(),
                Err(error) => return test_model_failure(started, error.to_string()),
            }
            if api_key.is_empty() {
                return test_model_failure(started, "请先填写 API Key");
            }
        }
        match resolve_secret(&api_key, &SecretResolverOptions::default()).await {
            Ok(resolved) => api_key = resolved,
            Err(error) => return test_model_failure(started, error.to_string()),
        }
        let loaded = match load_config(&ConfigLoaderOptions {
            home_dir: self.home_dir.clone(),
            project_root: None,
        })
        .await
        {
            Ok(loaded) => loaded,
            Err(error) => return test_model_failure(started, error.to_string()),
        };
        let mut provider_headers = BTreeMap::new();
        if let Some(provider_name) = input.provider_name.as_deref()
            && let Some(provider) = loaded.providers.providers.get(provider_name)
            && let Some(headers) = &provider.headers
        {
            for (name, value) in headers {
                match resolve_secret(value, &SecretResolverOptions::default()).await {
                    Ok(resolved) => {
                        provider_headers.insert(name.clone(), resolved);
                    }
                    Err(error) => return test_model_failure(started, error.to_string()),
                }
            }
        }
        let (proxy_mode, http_proxy) = test_model_proxy(input, &loaded.config);
        let request = ModelRequest {
            provider: input
                .provider_name
                .clone()
                .unwrap_or_else(|| "test".to_string()),
            model: input.model_id.clone(),
            api: input.api,
            base_url: input.base_url.clone(),
            proxy_mode,
            http_proxy,
            api_key,
            headers: request_client_headers(&provider_headers, loaded.config.client_identity),
            timeout_ms: input.timeout_ms,
            stream_idle_timeout_sec: None,
            max_tokens: 16,
            reasoning_effort: Some(ReasoningEffort::Off),
            messages: vec![CanonicalMessage::User {
                content: UserContent::Text("Reply with OK.".to_string()),
            }],
            tools: None,
        };
        let client = LlmClient::new(LlmClientOptions {
            retry: RetryLimits {
                max_retries: Some(0),
                max_delay_ms: Some(0),
            },
            ..LlmClientOptions::default()
        });
        match client.complete(&request, CompleteOptions::default()).await {
            Ok(response) => {
                let text: String = response.text.trim().chars().take(200).collect();
                TestModelResult {
                    ok: true,
                    duration_ms: elapsed_millis(started),
                    text: (!text.is_empty()).then_some(text),
                    error: None,
                }
            }
            Err(error) => test_model_failure(started, error.to_string()),
        }
    }

    /// 串行执行全局配置写操作，避免并发读-改-写丢失更新。
    pub(super) async fn with_settings_write<T, F>(
        &self,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce() -> Result<T, SessionServiceError>,
    {
        let _guard = self.settings_writes.lock().await;
        operation().await
    }

    /// 覆盖会话后续请求使用的推理强度；仅内存生效，不写配置。
    pub fn select_effort(&self, session: &Session, effort: ReasoningEffort) {
        lock_unpoisoned(&self.overlays)
            .efforts
            .insert(session.meta().id.clone(), effort);
    }

    /// 读取会话已覆盖的推理强度；未覆盖时回退配置默认值。
    pub fn get_selected_effort(&self, session: &Session) -> Option<ReasoningEffort> {
        lock_unpoisoned(&self.overlays)
            .efforts
            .get(&session.meta().id)
            .copied()
    }

    /// 覆盖会话后续工具调用使用的审批档位；仅内存生效，不写配置。
    pub fn set_session_approval(&self, session: &Session, mode: ApprovalMode) {
        self.set_session_approval_by_id(&session.meta().id, session.meta().mode, mode);
    }

    /// 按会话 ID 覆盖审批档位；供运行中回合（此时会话对象被 `run_session` 借用）动态切换策略。
    pub fn set_session_approval_by_id(
        &self,
        session_id: &str,
        session_mode: Mode,
        mode: ApprovalMode,
    ) {
        lock_unpoisoned(&self.overlays)
            .approvals
            .insert(session_id.to_owned(), mode);
        if let Some(pipeline) = lock_unpoisoned(&self.session_pipelines)
            .get(session_id)
            .cloned()
        {
            pipeline.set_policy(session_mode, mode);
        }
    }

    /// 读取会话已覆盖的审批档位；未覆盖时回退配置默认值。
    pub fn get_selected_approval(&self, session: &Session) -> Option<ApprovalMode> {
        lock_unpoisoned(&self.overlays)
            .approvals
            .get(&session.meta().id)
            .copied()
    }

    /// 按全局/项目配置解析当前激活供应商；未选择 provider/model 返回 `None`，
    /// 解析失败返回结构化 `ProviderResolve` 错误。返回值含明文密钥，仅供调用方建立客户端。
    pub async fn resolve_provider(
        &self,
        project_root: Option<&Path>,
    ) -> Result<Option<ResolvedProvider>, SessionServiceError> {
        let loaded = self.load_config_for_project(project_root).await?;
        let options = ProviderResolutionOptions {
            env: self.env.as_ref(),
            cancel: None,
        };
        Ok(resolve_active_provider(&loaded.config, &loaded.providers, &options).await?)
    }
}
