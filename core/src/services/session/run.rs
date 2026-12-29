use super::*;

impl SessionService {
    /// 解析会话当前运行时：合并模型/推理强度/审批覆盖，解析激活供应商并接线摘要压缩器。
    pub(super) async fn resolve_runtime(
        &self,
        session: &Session,
        signal: Option<&CancellationToken>,
    ) -> Result<SessionRuntime, SessionServiceError> {
        let project_root = resolve_project_path(Path::new(&session.meta().project_root));
        let loaded = self.load_config_for_project(Some(&project_root)).await?;
        let session_id = session.meta().id.clone();
        let (model, effort, approval) = {
            let mut overlays = lock_unpoisoned(&self.overlays);
            let selected = overlays.models.get(&session_id).cloned();
            let model = selected
                .as_ref()
                .filter(|model| is_registered_model(&loaded, &model.provider, &model.model))
                .cloned();
            let invalid = selected.is_some() && model.is_none();
            if invalid {
                overlays.models.remove(&session_id);
                overlays.efforts.remove(&session_id);
            }
            let effort = if invalid {
                None
            } else {
                overlays.efforts.get(&session_id).copied()
            };
            let approval = overlays.approvals.get(&session_id).copied();
            (model, effort, approval)
        };
        let mut config = loaded.config.clone();
        if let Some(model) = model {
            config.provider = Some(model.provider);
            config.model = Some(model.model);
        }
        if let Some(effort) = effort {
            config.reasoning_effort = effort;
        }
        if let Some(approval) = approval {
            config.approval = approval_policy_from_mode(approval);
        }
        let options = ProviderResolutionOptions {
            env: self.env.as_ref(),
            cancel: signal,
        };
        let active = resolve_active_provider(&config, &loaded.providers, &options)
            .await?
            .ok_or_else(|| {
                SessionServiceError::Runtime(
                    "No active provider and model are configured".to_owned(),
                )
            })?;
        if active.context_window == 0 {
            return Err(SessionServiceError::Runtime(format!(
                "Model {}/{} must define a positive contextWindow",
                active.name, active.model_id
            )));
        }
        let llm = LlmClient::new(LlmClientOptions {
            env: self.env.clone(),
            retry: RetryLimits {
                max_retries: Some(u32::try_from(config.retry.max_retries).unwrap_or(u32::MAX)),
                max_delay_ms: Some(config.retry.max_delay_ms),
            },
            ..LlmClientOptions::default()
        });
        let request = model_request(&active, &config, Vec::new());
        let mut summary_request = request.clone();
        if let Some(raw) = config
            .compact_model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let parsed = parse_model_ref(raw, |name| loaded.providers.providers.contains_key(name));
            if !parsed.model.is_empty() {
                let provider = parsed.provider.unwrap_or(active.name.as_str()).to_owned();
                let mut aux_config = config.clone();
                aux_config.provider = Some(provider.clone());
                aux_config.model = Some(parsed.model.to_owned());
                let aux_options = ProviderResolutionOptions {
                    env: self.env.as_ref(),
                    cancel: None,
                };
                match resolve_active_provider(&aux_config, &loaded.providers, &aux_options).await {
                    Ok(Some(aux)) => {
                        summary_request = model_request(&aux, &config, Vec::new());
                    }
                    Ok(None) => {
                        if let Some(on_warning) = &self.on_warning {
                            on_warning(&format!(
                                "Compaction model is unavailable: {provider}/{}",
                                parsed.model
                            ));
                        }
                    }
                    Err(error) => {
                        if let Some(on_warning) = &self.on_warning {
                            on_warning(&format!("Compaction model is unavailable: {error}"));
                        }
                    }
                }
            }
        }
        let store = session.events().clone();
        let sink = Arc::new(move |event: Event| -> CompactionEventFuture<'static> {
            let store = store.clone();
            Box::pin(async move {
                store
                    .append(NewEvent::new(event))
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })
        }) as Arc<dyn CompactionEventSink>;
        let compactor = ContextCompactor::new(
            CompactionOptions::from(&config.compaction),
            Arc::new(LlmSummaryGenerator {
                llm: llm.clone(),
                request: summary_request,
            }),
            sink,
        );
        Ok(SessionRuntime {
            project_root,
            providers: loaded.providers.clone(),
            config,
            active,
            llm,
            request,
            compactor,
        })
    }

    /// 只读审查：在一次性标准模式会话里运行审查指令，完成后删除该会话。
    ///
    /// 空 `prompt` 使用默认审查范围；成功返回最后一条助手报告、回合数与结束原因。
    /// 运行错误优先返回；未中止但报告为空时报 `The review produced no report`；
    /// 调用方取消优先映射 [`ReviewStopReason::Aborted`]，其次 `paused` 映射
    /// [`ReviewStopReason::Steps`]，否则 [`ReviewStopReason::Done`]。
    pub async fn review_session(
        &self,
        project_root: impl AsRef<Path>,
        prompt: &str,
        options: ReviewSessionOptions,
    ) -> Result<ReviewSessionResult, SessionServiceError> {
        let mut session = self
            .create_session(
                project_root,
                CreateSessionOptions {
                    mode: Some(Mode::Standard),
                    title: Some("Code review".to_owned()),
                    ..Default::default()
                },
            )
            .await?;
        let session_id = session.meta().id.clone();
        let outcome = async {
            let trimmed = prompt.trim();
            let scope = if trimmed.is_empty() {
                DEFAULT_REVIEW_SCOPE
            } else {
                trimmed
            };
            let instruction = format!("{REVIEW_INSTRUCTION}\n\nReview scope:\n{scope}");
            let signal = options.signal.clone();
            let result = self
                .run_session_internal(
                    &mut session,
                    &instruction,
                    RunSessionOptions {
                        signal: signal.clone(),
                        on_text: options.on_text,
                        on_retry: options.on_retry,
                        internal_workspace: options.internal_workspace,
                        ..Default::default()
                    },
                    false,
                )
                .await?;
            let report = last_assistant_text(&result.messages);
            if let Some(error) = result.error {
                return Err(SessionServiceError::Runtime(error));
            }
            let aborted = signal.as_ref().is_some_and(CancellationToken::is_cancelled);
            if !aborted && report.trim().is_empty() {
                return Err(SessionServiceError::Runtime(
                    "The review produced no report".to_owned(),
                ));
            }
            let stop_reason = if aborted {
                ReviewStopReason::Aborted
            } else if result.paused {
                ReviewStopReason::Steps
            } else {
                ReviewStopReason::Done
            };
            Ok(ReviewSessionResult {
                report,
                turns: result.turns,
                stop_reason,
            })
        }
        .await;
        self.forget_approved_scopes(&session_id);
        session.events().close().await;
        let _ = self.sessions.delete(&session_id).await;
        outcome
    }

    /// 运行一次会话：执行用户提示钩子、解析运行时、装配工具/管线/系统提示并驱动主循环。
    ///
    /// 与手动压缩和管理写操作互斥；同会话已有活动循环时返回错误。运行期间可通过
    /// `options.signal` 取消；结束后清理循环/管线注册表并刷盘事件。
    pub async fn run_session(
        &self,
        session: &mut Session,
        text: &str,
        options: RunSessionOptions,
    ) -> Result<LoopResult, SessionServiceError> {
        self.run_session_internal(session, text, options, true)
            .await
    }

    pub(super) async fn run_session_internal(
        &self,
        session: &mut Session,
        text: &str,
        options: RunSessionOptions,
        background_enabled: bool,
    ) -> Result<LoopResult, SessionServiceError> {
        if options.replaces_input_seq.is_some()
            && options
                .signal
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(SessionServiceError::Runtime("Operation aborted".to_owned()));
        }
        self.with_session_run(session, async |current| {
            self.run_session_with_hooks(current, text, options, background_enabled)
                .await
        })
        .await
    }

    pub(super) async fn run_session_with_hooks(
        &self,
        session: &mut Session,
        text: &str,
        options: RunSessionOptions,
        background_enabled: bool,
    ) -> Result<LoopResult, SessionServiceError> {
        let meta = session.meta().clone();
        let prompt_hook = self
            .run_hooks(
                HookEventName::UserPromptSubmit,
                HookTriggerInput {
                    session_id: meta.id.clone(),
                    project_root: PathBuf::from(&meta.project_root),
                    cwd: std::env::current_dir().ok(),
                    timestamp: None,
                    prompt: Some(text.to_owned()),
                    tool: None,
                    tool_input: None,
                    tool_result: None,
                    is_error: None,
                    reason: None,
                    final_text: None,
                },
                options.signal.clone(),
            )
            .await;
        if prompt_hook.denied {
            return Err(SessionServiceError::Runtime(
                prompt_hook
                    .reason
                    .unwrap_or_else(|| "Prompt blocked by UserPromptSubmit hook".to_owned()),
            ));
        }
        let hook_context = (!prompt_hook.additional_context.is_empty())
            .then(|| prompt_hook.additional_context.clone());
        let result = self
            .run_session_unlocked(
                session,
                text,
                options.clone(),
                hook_context,
                background_enabled,
            )
            .await?;
        let stop_hook = self
            .run_hooks(
                HookEventName::Stop,
                HookTriggerInput {
                    session_id: meta.id.clone(),
                    project_root: PathBuf::from(&meta.project_root),
                    cwd: std::env::current_dir().ok(),
                    timestamp: None,
                    prompt: None,
                    tool: None,
                    tool_input: None,
                    tool_result: None,
                    is_error: None,
                    reason: None,
                    final_text: Some(last_assistant_text(&result.messages)),
                },
                options.signal.clone(),
            )
            .await;
        if stop_hook.denied
            && let Some(on_warning) = options.on_warning.as_ref().or(self.on_warning.as_ref())
        {
            on_warning(
                &stop_hook
                    .reason
                    .unwrap_or_else(|| "Stop hook blocked completion".to_owned()),
            );
        }
        Ok(result)
    }

    pub(super) async fn run_session_unlocked(
        &self,
        session: &Session,
        text: &str,
        options: RunSessionOptions,
        hook_context: Option<String>,
        background_enabled: bool,
    ) -> Result<LoopResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if lock_unpoisoned(&self.session_loops).contains_key(&session_id) {
            return Err(SessionServiceError::Runtime(
                "Agent loop is already running".to_owned(),
            ));
        }
        let signal = options.signal.clone();
        let runtime = self.resolve_runtime(session, signal.as_ref()).await?;
        let project_root = runtime.project_root.clone();
        let config = runtime.config.clone();
        let meta = session.meta().clone();
        let workspace_root = meta
            .workspace_root
            .as_deref()
            .map(|root| resolve_project_path(Path::new(root)))
            .unwrap_or_else(|| project_root.clone());
        let session_roots = session_workspace_roots(session);
        let normalized_project = normalize_project_root(&project_root);
        let normalized_workspace = normalize_project_root(&workspace_root);
        let extra_roots: Vec<PathBuf> = unique_workspace_roots(None, Some(&session_roots))
            .into_iter()
            .filter(|root| {
                let normalized = normalize_project_root(root);
                normalized != normalized_project && normalized != normalized_workspace
            })
            .collect();
        let instruction_roots = unique_workspace_roots(Some(&project_root), Some(&extra_roots));
        let workspace_directories =
            unique_workspace_roots(Some(&workspace_root), Some(&extra_roots));
        let pipeline_roots = normalize_workspace_roots(&workspace_root, Some(&session_roots))
            .map_err(|error| SessionServiceError::Runtime(error.to_string()))?;
        if !options.images.is_empty() && !runtime.active.input.contains(&ModelInputType::Image) {
            return Err(SessionServiceError::Runtime(format!(
                "Model {}/{} does not accept image input",
                runtime.active.name, runtime.active.model_id
            )));
        }
        let image_attachments = store_images_for_session(session.directory(), &options.images)
            .await
            .map_err(SessionServiceError::Runtime)?;
        let plan = self.is_session_plan(session);
        let spec = self.get_active_spec(session);
        let overlay = if spec.is_some() {
            PolicyOverlay::Spec
        } else if plan {
            PolicyOverlay::Plan
        } else {
            PolicyOverlay::None
        };
        let skills = self
            .list_skills(Some(&project_root), Some(&instruction_roots))
            .await?;
        let mut mcp_tools: Vec<Arc<dyn Tool>> = Vec::new();
        if !options.subagent
            && let Some((_, manager)) = self
                .ensure_mcp_manager(&project_root, Some(&workspace_directories))
                .await
        {
            manager.start();
            manager.await_startup().await;
            for (server, info) in manager.tool_infos() {
                let name = mcp_tool_name(&server, &info.name);
                let description = match info.description.trim() {
                    "" => format!("[MCP {server}] remote tool {}", info.name),
                    description => format!("[MCP {server}] {description}"),
                };
                mcp_tools.push(Arc::new(McpToolAdapter {
                    name,
                    description,
                    parameters: info.input_schema,
                    server: server.clone(),
                    tool: info.name,
                    manager: Arc::clone(&manager),
                }) as Arc<dyn Tool>);
            }
        }
        let lsp_manager = self.lsp_managers.get_manager(&workspace_root, &config.lsp);
        let task_runner: Option<TaskRunner> = (!options.subagent).then(|| {
            let service = self.clone();
            let parent = session.clone();
            let project_root = project_root.clone();
            let internal_workspace = options.internal_workspace;
            let on_subagent = options.on_subagent.clone();
            let runner: TaskRunner = Arc::new(
                move |task: String,
                      context: ToolContext|
                      -> ToolFuture<'static, Result<ToolResult, ToolError>> {
                    let service = service.clone();
                    let parent = parent.clone();
                    let project_root = project_root.clone();
                    let on_subagent = on_subagent.clone();
                    Box::pin(async move {
                        match service
                            .run_subagent(
                                &parent,
                                &project_root,
                                &task,
                                SubagentInvocation {
                                    tool_call_id: context.tool_call_id,
                                    signal: context.signal,
                                    internal_workspace,
                                    on_subagent,
                                    task_id: None,
                                    defer_events: false,
                                },
                            )
                            .await
                        {
                            Ok(result) => Ok(result.into_tool_result()),
                            Err(error) => Err(ToolError::new(error)),
                        }
                    })
                },
            );
            runner
        });
        let mut local_tools = create_builtin_tools(BuiltinToolOptions {
            shell_path: config.shell_path.clone(),
            platform: None,
            env: self.env.clone(),
            timeout_ms: None,
            task_runner,
            proxy_mode: Some(config.proxy_mode),
            http_proxy: config.http_proxy.clone(),
            lsp_manager: lsp_manager.map(|manager| manager as Arc<dyn ToolLspManager>),
        });
        let memory_enabled = config.memory.enabled && config.memory.mode != MemoryMode::Off;
        if !options.subagent && memory_enabled {
            let store: Arc<dyn MemoryStore> = Arc::new(FileMemoryStore::new(self.home_dir.clone()));
            local_tools.extend(create_memory_tools(store, meta.project_root.clone()));
        }
        if !options.subagent {
            if let Some(manager) = &self.background_tasks {
                local_tools.extend(create_background_task_tools(
                    Arc::clone(manager),
                    BackgroundTaskOptions {
                        shell_path: config.shell_path.clone(),
                        platform: None,
                        env: self.env.clone(),
                    },
                ));
            }
            if let Some(manager) = &self.subagent_tasks {
                local_tools.extend(create_subagent_task_tools(Arc::clone(manager)));
            }
        }
        if !skills.is_empty() {
            local_tools.push(Arc::new(SkillTool::new(
                skills.clone(),
                |skill: SkillSummary| async move {
                    read_skill_body(&skill).await.map_err(ToolError::new)
                },
            )) as Arc<dyn Tool>);
        }
        if plan {
            local_tools.push(Arc::new(PlanTool) as Arc<dyn Tool>);
        }
        if let Some(spec) = &spec {
            local_tools
                .push(Arc::new(SpecTool::new(spec.slug.clone(), spec.stage)) as Arc<dyn Tool>);
        }
        if self.request_user_input.is_some() {
            local_tools.push(Arc::new(AskUserTool::new()) as Arc<dyn Tool>);
        }
        if options.subagent {
            local_tools.retain(|tool| tool.name() != "ask_user");
        }
        let local_summaries: Vec<ToolSummary> = local_tools
            .iter()
            .map(|tool| ToolSummary {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
            })
            .collect();
        let mcp_summaries: Vec<ToolSummary> = mcp_tools
            .iter()
            .map(|tool| ToolSummary {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
            })
            .collect();
        let mut tools = local_tools;
        tools.extend(mcp_tools.iter().cloned());
        let tool_schemas: Vec<ModelTool> = tools
            .iter()
            .map(|tool| ModelTool {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
                parameters: tool.parameters(),
            })
            .collect();
        let pipeline = self
            .create_run_pipeline(RunPipelineInput {
                session,
                runtime: &runtime,
                workspace_root: &workspace_root,
                roots: pipeline_roots,
                tools: tools.clone(),
                overlay,
                options: &options,
            })
            .await?;
        let warning_callback = options
            .on_warning
            .clone()
            .or_else(|| self.on_warning.clone());
        let mut trust_gated = false;
        for root in &instruction_roots {
            if self.is_trust_gated(root).await? {
                trust_gated = true;
            }
        }
        let trusted_project = !trust_gated;
        let on_skip = warning_callback.clone().map(|callback| {
            Arc::new(move |message: &str| callback(message))
                as crate::instructions::InstructionSkipCallback
        });
        let instructions = load_workspace_instructions(&WorkspaceInstructionsOptions {
            home_dir: self.home_dir.clone(),
            project_root: project_root.clone(),
            roots: instruction_roots,
            include_project: trusted_project,
            on_skip,
        })
        .await;
        let memory_entries = if memory_enabled && trusted_project && !options.subagent {
            match FileMemoryStore::new(self.home_dir.clone())
                .list(&meta.project_root)
                .await
            {
                Ok(entries) => entries,
                Err(error) => {
                    if let Some(callback) = &warning_callback {
                        callback(&format!("Failed to load memory index: {error}"));
                    }
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let memory_section = FileMemoryStore::format_section(
            &memory_entries,
            usize::try_from(config.memory.max_inject_chars).unwrap_or(usize::MAX),
        );
        let skills_section = format_skills_section(&skills);
        let constraint_section = format_constraint_section(&instructions);
        let (working_directory, working_directories) = if options.internal_workspace {
            (None, None)
        } else {
            (
                Some(workspace_root.to_string_lossy().into_owned()),
                Some(
                    workspace_directories
                        .iter()
                        .map(|root| root.to_string_lossy().into_owned())
                        .collect(),
                ),
            )
        };
        let system_message = build_system_message(&SystemPromptInput {
            tools: local_summaries,
            mcp_tools: mcp_summaries,
            plan,
            spec: spec.as_ref().map(|spec| SpecPrompt {
                slug: spec.slug.clone(),
                stage: spec.stage,
            }),
            skills_section,
            memory_section,
            working_directory,
            working_directories,
            constraint_section,
        });
        let system_message = match hook_context {
            Some(context) if !context.is_empty() => {
                format!("{system_message}\n\n## Hook context\n{context}")
            }
            _ => system_message,
        };
        let tool_map: HashMap<String, Arc<dyn Tool>> = tools
            .iter()
            .map(|tool| (tool.name().to_owned(), Arc::clone(tool)))
            .collect();
        let executor = Arc::new(RunPipelineToolExecutor {
            pipeline: Arc::clone(&pipeline),
            tools: tool_map,
        });
        let context_window = runtime.active.context_window;
        let request = {
            let mut request = runtime.request.clone();
            request.tools = Some(tool_schemas);
            request
        };
        let llm: Arc<dyn LoopLlm> = Arc::new(runtime.llm.clone());
        let mut loop_options = LoopOptions::new(
            llm,
            request,
            executor,
            session.events().clone(),
            context_window,
            usize::try_from(config.limits.max_turns).unwrap_or(usize::MAX),
        );
        loop_options.system_message = Some(system_message);
        loop_options.compactor =
            Some(Arc::new(runtime.compactor.clone()) as Arc<dyn LoopCompactor>);
        loop_options.max_parallel_tool_calls =
            usize::try_from(config.limits.max_parallel_tool_calls).unwrap_or(usize::MAX);
        loop_options.breakpoint = create_policy(session.meta().mode, overlay).breakpoint;
        loop_options.on_text = options.on_text.clone();
        loop_options.on_reasoning = options.on_reasoning.clone();
        loop_options.on_retry = options.on_retry.clone();
        loop_options.on_input_consumed = options.on_input_consumed.clone();
        loop_options.todo_reminder = Some(TodoReminderOptions {
            interval_steps: 8,
            max_chars: Some(4096),
        });
        let committed_callback = options.on_input_committed.clone();
        let title_service = self.clone();
        let title_session = session.clone();
        let title_text = text.to_owned();
        let title_enabled = background_enabled && !options.subagent && !title_text.is_empty();
        loop_options.on_input_committed = Some(Arc::new(move || {
            if let Some(callback) = &committed_callback {
                callback();
            }
            if title_enabled {
                title_service.schedule_derived_title(title_session.clone(), title_text.clone());
            }
        }));
        let store_directory = session.directory().to_path_buf();
        loop_options.store_images = Some(Arc::new(
            move |images: Vec<SessionImageInput>| -> StoreImagesFuture {
                let directory = store_directory.clone();
                Box::pin(async move { store_images_for_session(&directory, &images).await })
            },
        ) as StoreImagesFn);
        let load_directory = session.directory().to_path_buf();
        let load_image: LoadImageFn = Arc::new(move |image: &UserInputImage| {
            let directory = load_directory.clone();
            let attachment_id = image.attachment_id.clone();
            Box::pin(async move {
                let bytes = AttachmentStore::new()
                    .get(&directory, &attachment_id)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(encode_base64(&bytes))
            }) as LoadImageFuture
        });
        loop_options.load_image = Some(load_image);
        let agent_loop = Arc::new(AgentLoop::new(loop_options));
        lock_unpoisoned(&self.session_loops).insert(session_id.clone(), Arc::clone(&agent_loop));
        lock_unpoisoned(&self.session_pipelines).insert(session_id.clone(), Arc::clone(&pipeline));
        let guard = LoopRegistrationGuard {
            service: self,
            session_id: session_id.clone(),
            agent_loop: Arc::clone(&agent_loop),
            pipeline: Arc::clone(&pipeline),
        };
        let listener = signal.as_ref().map(|signal| {
            let stop = CancellationToken::new();
            let wait_stop = stop.clone();
            let wait_signal = signal.clone();
            let weak = Arc::downgrade(&agent_loop);
            let handle = tokio::spawn(async move {
                tokio::select! {
                    _ = wait_signal.cancelled() => {
                        if let Some(agent_loop) = weak.upgrade() {
                            agent_loop.abort(Some(AbortReason::External));
                        }
                    }
                    _ = wait_stop.cancelled() => {}
                }
            });
            (stop, handle)
        });
        let outcome = agent_loop
            .run(text, &image_attachments, options.replaces_input_seq)
            .await;
        if let Some((stop, handle)) = listener {
            stop.cancel();
            let _ = handle.await;
        }
        if background_enabled && outcome.is_ok() && !options.subagent {
            self.schedule_memory_extraction(MemoryExtractionInput {
                session: session.clone(),
                llm: runtime.llm.clone(),
                request: runtime.request.clone(),
                trusted: trusted_project,
                enabled: memory_enabled && config.memory.mode == MemoryMode::Incremental,
                window_messages: config.memory.window_messages,
                explicit: memory_explicit_request(text),
            });
        }
        drop(guard);
        if let Err(error) = session.events().flush_durable().await
            && let Some(on_warning) = options.on_warning.as_ref().or(self.on_warning.as_ref())
        {
            on_warning(&format!("Failed to flush session events: {error}"));
        }
        outcome.map_err(SessionServiceError::Runtime)
    }

    pub(super) async fn is_trust_gated(&self, root: &Path) -> Result<bool, SessionServiceError> {
        let root = resolve_project_path(root);
        if !requires_workspace_trust(&root).await {
            return Ok(false);
        }
        let global = self.load_raw_config(None).await?;
        let session_trusted = lock_unpoisoned(&self.session_trust).clone();
        Ok(
            resolve_workspace_trust(&global.config, &root, Some(&session_trusted)).await
                != Some(true),
        )
    }

    pub(super) async fn create_review_command(
        &self,
        config: &AppConfig,
        providers: &ProvidersFile,
        project_root: &Path,
    ) -> Option<CommandReviewer> {
        let configured = config
            .review_model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let (provider, model) = match configured {
            Some(raw) => {
                let parsed = parse_model_ref(raw, |name| providers.providers.contains_key(name));
                (
                    parsed
                        .provider
                        .map(str::to_owned)
                        .or_else(|| config.provider.clone()),
                    parsed.model.to_owned(),
                )
            }
            None => (
                config.provider.clone(),
                config.model.clone().unwrap_or_default(),
            ),
        };
        let provider = provider?;
        if model.is_empty() {
            return None;
        }
        let mut aux_config = config.clone();
        aux_config.provider = Some(provider.clone());
        aux_config.model = Some(model.clone());
        let resolved = resolve_active_provider(
            &aux_config,
            providers,
            &ProviderResolutionOptions {
                env: self.env.as_ref(),
                cancel: None,
            },
        )
        .await;
        let active = match resolved {
            Ok(Some(active)) => active,
            Ok(None) => {
                if let Some(on_warning) = &self.on_warning {
                    on_warning(&format!(
                        "Reviewer model is unavailable: {provider}/{model}"
                    ));
                }
                return None;
            }
            Err(error) => {
                if let Some(on_warning) = &self.on_warning {
                    on_warning(&format!("Reviewer model is unavailable: {error}"));
                }
                return None;
            }
        };
        if configured.is_some()
            && Some(active.name.as_str()) == config.provider.as_deref()
            && Some(active.model_id.as_str()) == config.model.as_deref()
            && let Some(on_warning) = &self.on_warning
        {
            on_warning(
                "review_model resolves to the session model; the reviewer will grade its own work",
            );
        }
        let mut request = model_request(&active, config, Vec::new());
        request.max_tokens = 512;
        request.reasoning_effort = Some(ReasoningEffort::Off);
        let llm = LlmClient::new(LlmClientOptions {
            env: self.env.clone(),
            retry: RetryLimits {
                max_retries: Some(u32::try_from(config.retry.max_retries).unwrap_or(u32::MAX)),
                max_delay_ms: Some(config.retry.max_delay_ms),
            },
            ..LlmClientOptions::default()
        });
        Some(create_command_reviewer(CommandReviewerOptions {
            llm,
            request,
            model_label: format!("{}/{}", active.name, active.model_id),
            timeout_sec: config.limits.review_timeout_sec,
            project_root: project_root.to_string_lossy().into_owned(),
        }))
    }

    pub(super) async fn create_run_pipeline(
        &self,
        input: RunPipelineInput<'_>,
    ) -> Result<Arc<ToolPipeline>, SessionServiceError> {
        let RunPipelineInput {
            session,
            runtime,
            workspace_root,
            roots,
            tools,
            overlay,
            options,
        } = input;
        let approval = approval_mode_from_policy(runtime.config.approval);
        let review_command = if approval == ApprovalMode::Auto {
            self.create_review_command(&runtime.config, &runtime.providers, workspace_root)
                .await
        } else {
            None
        };
        let session_id = session.meta().id.clone();
        let mut pipeline_options = PipelineOptions::new(
            session_id.clone(),
            workspace_root.to_path_buf(),
            session.meta().mode,
            approval,
            Arc::new(session.events().clone()) as Arc<dyn PipelineEventSink>,
            Arc::new(self.snapshots.clone()) as Arc<dyn SnapshotStore>,
            tools,
        );
        pipeline_options.roots = Some(roots);
        pipeline_options.attachments = Some(AttachmentStore::new());
        pipeline_options.session_directory = Some(session.directory().to_path_buf());
        pipeline_options.request_approval = self.request_approval.clone();
        pipeline_options.review_command = review_command;
        pipeline_options.session_approved = Some(self.approved_scopes_for(&session_id));
        pipeline_options.spill_threshold =
            Some(usize::try_from(runtime.config.limits.spill_threshold).unwrap_or(usize::MAX));
        pipeline_options.spill_directory = Some(std::env::temp_dir().join("moros-spill"));
        pipeline_options.plan = overlay;
        pipeline_options.on_tool_output = options.on_tool_output.clone();
        pipeline_options.hooks = Some(Arc::clone(&self.hooks) as Arc<dyn HookRunner>);
        pipeline_options.request_user_input = self.request_user_input.clone();
        Ok(Arc::new(ToolPipeline::new(pipeline_options)))
    }

    /// 从事件流末尾折叠最近一次实际请求的路由与档位；只补缺失覆盖，
    /// 旧格式（无 provider）终止折叠，失效模型不恢复。
    pub(super) async fn restore_session_runtime(
        &self,
        session: &Session,
    ) -> Result<(), SessionServiceError> {
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.models.contains_key(&session_id)
                && overlays.efforts.contains_key(&session_id)
            {
                return Ok(());
            }
        }
        let events = session.events().load().await?;
        let project_root = session.meta().project_root.clone();
        for record in events.iter().rev() {
            let Event::LlmRequest { payload } = &record.event else {
                continue;
            };
            let Some(provider) = payload.provider.as_deref() else {
                break;
            };
            let loaded = self
                .load_config_for_project(Some(Path::new(&project_root)))
                .await?;
            if !is_registered_model(&loaded, provider, &payload.model) {
                return Ok(());
            }
            let mut overlays = lock_unpoisoned(&self.overlays);
            overlays
                .models
                .entry(session_id.clone())
                .or_insert_with(|| SelectedModel {
                    provider: provider.to_owned(),
                    model: payload.model.clone(),
                });
            if let Some(effort) = payload.reasoning_effort {
                overlays
                    .efforts
                    .entry(session_id)
                    .or_insert_with(|| event_reasoning_effort(effort));
            }
            return Ok(());
        }
        Ok(())
    }
}
