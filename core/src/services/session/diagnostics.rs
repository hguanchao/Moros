use super::*;

impl SessionService {
    /// 导出会话为 JSON / Markdown / 自包含 HTML；格式按目标扩展名选择。
    ///
    /// 目标默认是主工作区根下的 `moros-<session.id>.md`；默认及相对路径都经过会话
    /// 全部工作区根的路径沙箱校验。仅当 `allow_outside_sandbox` 为真且显式传入绝对
    /// 路径时跳过沙箱。导出只读取事件快照，不占租约、不修改会话。
    pub async fn export_session(
        &self,
        session: &Session,
        target: Option<&str>,
        allow_outside_sandbox: bool,
    ) -> Result<SessionExportResult, SessionServiceError> {
        let meta = session.meta();
        let default_filename = format!("moros-{}.md", meta.id);
        let requested = target.unwrap_or(&default_filename);
        let path = if allow_outside_sandbox && target.is_some_and(is_absolute_export_target) {
            resolve_project_path(Path::new(requested))
        } else {
            let roots = session_workspace_roots(session);
            let options = PathSandboxOptions {
                allow_missing_leaf: true,
                ..PathSandboxOptions::default()
            };
            PathBuf::from(
                resolve_sandbox_path(&roots, requested, &options)
                    .await
                    .map_err(|error| SessionServiceError::Export(error.to_string()))?,
            )
        };
        let format = match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("json") => SessionExportFormat::Json,
            Some("html") | Some("htm") => SessionExportFormat::Html,
            _ => SessionExportFormat::Markdown,
        };
        let events = session.events().snapshot().await?;
        let export_meta = SessionExportMeta {
            id: meta.id.clone(),
            title: meta.title.clone(),
            project_root: meta.project_root.clone(),
            mode: meta.mode,
            created_at: meta.created_at.clone(),
        };
        let content = render_session_export(&export_meta, &events, format);
        let created = !path.exists();
        let path_string = path.to_string_lossy().into_owned();
        atomic_write_file(&path, content.as_bytes())
            .await
            .map_err(|error| SessionServiceError::Export(error.to_string()))?;
        Ok(SessionExportResult {
            path: path_string,
            format,
            bytes: content.len(),
            created,
        })
    }

    /// 校验事件并返回按事件顺序排列的原始回放记录；按完整会话 ID 只读打开，不占租约。
    pub async fn replay(&self, session_id: &str) -> Result<Vec<EventRecord>, SessionServiceError> {
        let session = self.sessions.open(session_id).await?;
        self.read_events(&session, EventReadOptions::default())
            .await
    }

    /// 聚合会话用量：上下文占用取最近一次请求的输入 token，缓存命中率取累计缓存读取 / 累计总输入。
    pub async fn get_session_metrics(
        &self,
        session: &Session,
    ) -> Result<SessionMetrics, SessionServiceError> {
        let events = session.events().snapshot().await?;
        let mut metrics = SessionMetrics::default();
        for record in events.as_slice() {
            let Event::LlmResponse { payload } = &record.event else {
                continue;
            };
            let usage = &payload.usage;
            metrics.input_tokens = metrics.input_tokens.saturating_add(usage.input_tokens);
            metrics.output_tokens = metrics.output_tokens.saturating_add(usage.output_tokens);
            metrics.cache_read_tokens = metrics
                .cache_read_tokens
                .saturating_add(usage.cache_read_tokens.unwrap_or(0));
            metrics.cache_write_tokens = metrics
                .cache_write_tokens
                .saturating_add(usage.cache_write_tokens.unwrap_or(0));
            metrics.context_used = usage.input_tokens;
        }
        metrics.cache_hit_rate = if metrics.input_tokens > 0 {
            (metrics.cache_read_tokens as f64 / metrics.input_tokens as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Ok(metrics)
    }

    /// 项目审计：按项目聚合全部会话事件，Creator 保留全部事件，Standard 仅保留错误/限流/审批拒绝；
    /// 可选正则匹配单条记录 JSON（`sid, seq, type, summary`）。只读打开会话，不占租约。
    pub async fn read_audit(
        &self,
        project_root: &Path,
        grep: Option<&str>,
    ) -> Result<Vec<AuditRecord>, SessionServiceError> {
        let root = resolve_project_path(project_root);
        let matcher = grep
            .map(|pattern| {
                Regex::new(pattern).map_err(|error| {
                    SessionServiceError::Audit(format!("Invalid regular expression: {error}"))
                })
            })
            .transpose()?;
        let metas = self.sessions.list(Some(&root)).await;
        let mut records = Vec::new();
        for meta in metas {
            let session = self.sessions.open(&meta.id).await?;
            let events = session.events().snapshot().await?;
            let full = meta.mode == Mode::Creator;
            for record in events.as_slice() {
                let kind = event_type(&record.event);
                if !full && !matches!(kind, "error" | "limit.blocked" | "approval.denied") {
                    continue;
                }
                let audit = AuditRecord {
                    sid: meta.id.clone(),
                    seq: record.seq,
                    event_type: kind.to_owned(),
                    summary: audit_summary(&record.event),
                };
                if let Some(matcher) = &matcher {
                    let text = serde_json::to_string(&audit)
                        .map_err(|error| SessionServiceError::Audit(error.to_string()))?;
                    if !matcher.is_match(&text) {
                        continue;
                    }
                }
                records.push(audit);
            }
        }
        Ok(records)
    }

    /// 环境诊断：只读聚合配置选择校验、供应商凭据可用性、MCP 配置与本机工具探测。
    /// 配置加载失败不抛出，错误文案进入 `errors`，仍返回环境探测结果。
    pub async fn doctor(&self, project_root: Option<&Path>) -> DiagnosticReport {
        let mut config_loaded = false;
        let mut providers = Vec::new();
        let mut mcp_servers = Vec::new();
        let mut errors = Vec::new();
        match self.load_config_for_project(project_root).await {
            Ok(loaded) => {
                config_loaded = true;
                if let Some(provider_name) = loaded
                    .config
                    .provider
                    .as_deref()
                    .filter(|name| !name.is_empty())
                {
                    match loaded.providers.providers.get(provider_name) {
                        None => {
                            errors.push(format!("Unknown provider configured: {provider_name}"))
                        }
                        Some(provider) => {
                            if let Some(model_id) = loaded
                                .config
                                .model
                                .as_deref()
                                .filter(|model| !model.is_empty())
                                && !provider.models.iter().any(|model| model.id == model_id)
                            {
                                errors.push(format!(
                                    "Unknown model configured: {provider_name}/{model_id}"
                                ));
                            }
                        }
                    }
                }
                for skip in &loaded.skipped {
                    errors.push(format!(
                        "Skipped invalid config entry at {}: {}",
                        skip.path, skip.reason
                    ));
                }
                let env = self.env.as_ref();
                providers = loaded
                    .providers
                    .providers
                    .iter()
                    .map(|(name, provider)| DiagnosticProvider {
                        name: name.clone(),
                        available: provider_has_configured_credential(provider, env),
                        model_count: provider.models.len(),
                    })
                    .collect();
                mcp_servers = loaded
                    .config
                    .mcp_servers
                    .iter()
                    .map(|server| DiagnosticMcpServer {
                        name: server.name.clone(),
                        server_type: server.server_type,
                        enabled: !server.disabled,
                    })
                    .collect();
            }
            Err(error) => errors.push(error.to_string()),
        }
        let environment = detect_environment(EnvironmentOptions {
            env: self.env.clone(),
            ..Default::default()
        })
        .await;
        DiagnosticReport {
            core_version: VERSION.to_owned(),
            config_loaded,
            providers,
            mcp_servers,
            environment,
            errors,
        }
    }
}
