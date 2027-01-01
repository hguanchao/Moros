use super::*;

impl SessionService {
    /// 运行一次子代理临时会话并汇总结果（对应 TS `#runSubagent`）。
    ///
    /// 创建 `Creator` 模式且标题为 `Subagent task` 的一次性子会话；子会话不装配
    /// `task`、后台子代理、记忆、MCP 与 `ask_user` 工具。非 `defer_events` 时向父会话写
    /// `subagent.started` / `subagent.finished`；无论成功失败取消都关闭事件流并删除临时会话。
    pub(super) fn run_subagent<'a>(
        &'a self,
        parent: &'a Session,
        project_root: &'a Path,
        task: &'a str,
        invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<SubagentRunResult, String>> + Send + 'a>> {
        Box::pin(async move {
            let inherited_roots = {
                let meta = parent.meta();
                if meta.workspace_root.is_none() {
                    meta.roots
                        .as_ref()
                        .map(|roots| roots.iter().map(PathBuf::from).collect::<Vec<_>>())
                } else {
                    None
                }
            };
            let mut child = self
                .create_session(
                    project_root,
                    CreateSessionOptions {
                        mode: Some(Mode::Creator),
                        title: Some("Subagent task".to_owned()),
                        roots: inherited_roots,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|error| error.to_string())?;
            let child_id = child.meta().id.clone();
            let tool_call_id = invocation
                .task_id
                .clone()
                .or_else(|| invocation.tool_call_id.clone())
                .unwrap_or_else(|| "task".to_owned());
            let started_at = Instant::now();
            if !invocation.defer_events {
                self.append_subagent_event(
                    parent,
                    Event::SubagentStarted {
                        payload: SubagentStartedPayload {
                            tool_call_id: tool_call_id.clone(),
                            task: truncate_utf16(task, 2000),
                            task_id: invocation.task_id.clone(),
                        },
                    },
                )
                .await;
            }

            let steps = Arc::new(AtomicU64::new(0));
            let total_tokens = Arc::new(AtomicU64::new(0));
            // 透传子会话的原始事件到父会话（带 toolCallId 归属），供前端渲染该子代理的完整对话流。
            let forward = if invocation.defer_events {
                None
            } else {
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<EventRecord>();
                let parent_events = parent.clone();
                let forward_tool_call_id = tool_call_id.clone();
                let handle = tokio::spawn(async move {
                    while let Some(record) = rx.recv().await {
                        let Ok(event) = serde_json::to_value(&record) else {
                            continue;
                        };
                        let _ = parent_events
                            .append(NewEvent::new(Event::SubagentEvent {
                                payload: SubagentEventPayload {
                                    tool_call_id: forward_tool_call_id.clone(),
                                    event,
                                },
                            }))
                            .await;
                    }
                });
                Some((tx, handle))
            };
            let subscription = {
                let steps = Arc::clone(&steps);
                let total_tokens = Arc::clone(&total_tokens);
                let forward = forward.as_ref().map(|(tx, _)| tx.clone());
                child.events().subscribe(move |record| {
                    if let Event::LlmResponse { payload } = &record.event {
                        steps.fetch_add(1, Ordering::Relaxed);
                        let tokens = payload
                            .usage
                            .input_tokens
                            .saturating_add(payload.usage.output_tokens);
                        total_tokens.fetch_add(tokens, Ordering::Relaxed);
                    }
                    if let Some(tx) = &forward
                        && !matches!(record.event, Event::SubagentEvent { .. })
                    {
                        let _ = tx.send(record.clone());
                    }
                })
            };
            let stop_progress = CancellationToken::new();
            let progress_handle = invocation.on_subagent.clone().map(|on_subagent| {
                let stop = stop_progress.clone();
                let steps = Arc::clone(&steps);
                let total_tokens = Arc::clone(&total_tokens);
                let tool_call_id = tool_call_id.clone();
                tokio::spawn(async move {
                    let mut interval = tokio::time::interval_at(
                        tokio::time::Instant::now() + Duration::from_millis(500),
                        Duration::from_millis(500),
                    );
                    loop {
                        tokio::select! {
                            _ = stop.cancelled() => break,
                            _ = interval.tick() => on_subagent(SubagentProgress {
                                tool_call_id: tool_call_id.clone(),
                                steps: steps.load(Ordering::Relaxed),
                                total_tokens: total_tokens.load(Ordering::Relaxed),
                                elapsed_ms: u64::try_from(started_at.elapsed().as_millis())
                                    .unwrap_or(u64::MAX),
                            }),
                        }
                    }
                })
            });

            let child_outcome = self
                .run_session(
                    &mut child,
                    task,
                    RunSessionOptions {
                        signal: invocation.signal.clone(),
                        subagent: true,
                        internal_workspace: invocation.internal_workspace,
                        ..Default::default()
                    },
                )
                .await;
            stop_progress.cancel();
            if let Some(handle) = progress_handle {
                let _ = handle.await;
            }
            drop(subscription);
            if let Some((tx, handle)) = forward {
                drop(tx);
                let _ = handle.await;
            }

            let duration_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
            let steps = steps.load(Ordering::Relaxed);
            let total_tokens = total_tokens.load(Ordering::Relaxed);
            let result = match child_outcome {
                Ok(result) => {
                    let final_text = last_assistant_text(&result.messages);
                    let aborted = invocation
                        .signal
                        .as_ref()
                        .is_some_and(CancellationToken::is_cancelled);
                    let failure = result.error.clone();
                    let failed = failure.is_some();
                    let (body, is_error) = if let Some(error) = &failure {
                        (format!("Subagent failed: {error}"), true)
                    } else if aborted && final_text.is_empty() {
                        (
                            "Subagent was cancelled before producing a result.".to_owned(),
                            true,
                        )
                    } else if !final_text.is_empty() {
                        (final_text.clone(), false)
                    } else {
                        (
                            "The subagent finished without a final answer.".to_owned(),
                            false,
                        )
                    };
                    let elapsed_seconds = duration_ms as f64 / 1000.0;
                    let content = format!(
                        "[subagent] steps: {steps} · tokens: {total_tokens} · {elapsed_seconds}s\n\n{body}"
                    );
                    let ok = !aborted && !failed;
                    if !invocation.defer_events {
                        let status = invocation.task_id.as_ref().map(|_| {
                            if aborted {
                                SubagentStatus::Stopped
                            } else if failed {
                                SubagentStatus::Error
                            } else {
                                SubagentStatus::Exited
                            }
                        });
                        self.append_subagent_event(
                            parent,
                            Event::SubagentFinished {
                                payload: SubagentFinishedPayload {
                                    tool_call_id: tool_call_id.clone(),
                                    steps,
                                    total_tokens,
                                    duration_ms,
                                    ok,
                                    paused: result.paused,
                                    preview: truncate_utf16(&final_text, 500),
                                    task_id: invocation.task_id.clone(),
                                    status,
                                },
                            },
                        )
                        .await;
                    }
                    SubagentRunResult {
                        content,
                        is_error,
                        changed_paths: Vec::new(),
                        paused: result.paused,
                        images: Vec::new(),
                        steps,
                        total_tokens,
                        duration_ms,
                        ok,
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    if !invocation.defer_events {
                        let status = invocation.task_id.as_ref().map(|_| SubagentStatus::Error);
                        self.append_subagent_event(
                            parent,
                            Event::SubagentFinished {
                                payload: SubagentFinishedPayload {
                                    tool_call_id: tool_call_id.clone(),
                                    steps: 0,
                                    total_tokens: 0,
                                    duration_ms,
                                    ok: false,
                                    paused: false,
                                    preview: truncate_utf16(&message, 500),
                                    task_id: invocation.task_id.clone(),
                                    status,
                                },
                            },
                        )
                        .await;
                    }
                    SubagentRunResult {
                        content: format!("Subagent failed: {message}"),
                        is_error: true,
                        changed_paths: Vec::new(),
                        paused: false,
                        images: Vec::new(),
                        steps: 0,
                        total_tokens: 0,
                        duration_ms,
                        ok: false,
                    }
                }
            };

            self.forget_approved_scopes(&child_id);
            child.events().close().await;
            let _ = self.sessions.delete(&child_id).await;
            Ok(result)
        })
    }

    pub(super) async fn append_subagent_event(&self, parent: &Session, event: Event) {
        if let Err(error) = parent.append(NewEvent::new(event)).await
            && let Some(on_warning) = &self.on_warning
        {
            on_warning(&format!("Subagent event write failed: {error}"));
        }
    }

    /// 将一次标题派生任务追加到会话 FIFO 队列；首个任务启动单 worker 串行消费。
    pub(super) fn schedule_derived_title(&self, session: Session, text: String) {
        if self.leases.is_disposed() {
            return;
        }
        let session_id = session.meta().id.clone();
        let spawn = {
            let mut queues = lock_unpoisoned(&self.title_tasks);
            if self.leases.is_disposed() {
                return;
            }
            let queue = queues
                .entry(session_id.clone())
                .or_insert_with(|| TitleQueueState {
                    running: false,
                    jobs: VecDeque::new(),
                });
            queue.jobs.push_back(TitleJob { session, text });
            if queue.running {
                false
            } else {
                queue.running = true;
                true
            }
        };
        if spawn {
            let service = self.clone();
            tokio::spawn(async move {
                service.run_title_queue(&session_id).await;
            });
        }
    }

    pub(super) async fn run_title_queue(&self, session_id: &str) {
        loop {
            let job = {
                let mut queues = lock_unpoisoned(&self.title_tasks);
                if self.leases.is_disposed() {
                    queues.remove(session_id);
                    return;
                }
                let Some(queue) = queues.get_mut(session_id) else {
                    return;
                };
                match queue.jobs.pop_front() {
                    Some(job) => Some(job),
                    None => {
                        queues.remove(session_id);
                        None
                    }
                }
            };
            let Some(job) = job else {
                return;
            };
            let session = job.session;
            if let Err(error) = self.run_derived_title(&session, &job.text).await
                && let Some(on_warning) = &self.on_warning
            {
                on_warning(&format!("Session title derivation failed: {error}"));
            }
        }
    }

    pub(super) async fn run_derived_title(
        &self,
        session: &Session,
        text: &str,
    ) -> Result<(), SessionServiceError> {
        if !self.sessions.is_auto_titleable(session).await {
            return Ok(());
        }
        let title = resolve_session_title(DEFAULT_SESSION_TITLE, Some(text));
        if self.leases.is_disposed() {
            return Ok(());
        }
        let mut handle = session.clone();
        let result = self
            .with_session_lease(&mut handle, false, async |current| {
                if !self.sessions.is_auto_titleable(current).await {
                    return Ok(());
                }
                self.sessions.rename(current, &title).await?;
                Ok(())
            })
            .await;
        if result.is_err() && self.leases.is_disposed() {
            return Ok(());
        }
        result
    }

    /// 调度一次非阻塞记忆抽取；按项目根去重并在 `memory_tasks` 中登记，dispose 时统一等待。
    pub(super) fn schedule_memory_extraction(&self, input: MemoryExtractionInput) {
        if !input.enabled || !input.trusted {
            return;
        }
        let project_root = resolve_project_path(Path::new(&input.session.meta().project_root))
            .to_string_lossy()
            .into_owned();
        let mut tasks = lock_unpoisoned(&self.memory_tasks);
        if self.leases.is_disposed() {
            return;
        }
        {
            let mut active = lock_unpoisoned(&self.memory_active);
            if !active.insert(project_root.clone()) {
                return;
            }
        }
        tasks.retain(|handle| !handle.is_finished());
        let service = self.clone();
        let handle = tokio::spawn(async move {
            let _guard = MemoryActiveGuard {
                active: Arc::clone(&service.memory_active),
                project_root: project_root.clone(),
            };
            if let Err(error) = service
                .extract_memory(
                    &input.session,
                    &input.llm,
                    &input.request,
                    &project_root,
                    input.window_messages,
                    input.explicit,
                )
                .await
                && let Some(on_warning) = &service.on_warning
            {
                on_warning(&format!("Memory extraction failed: {error}"));
            }
        });
        tasks.push(handle);
    }

    pub(super) async fn wait_memory_tasks(&self) {
        loop {
            let handles = {
                let mut tasks = lock_unpoisoned(&self.memory_tasks);
                std::mem::take(&mut *tasks)
            };
            if handles.is_empty() {
                return;
            }
            for handle in handles {
                let _ = handle.await;
            }
        }
    }

    pub(super) async fn extract_memory(
        &self,
        session: &Session,
        llm: &LlmClient,
        request: &ModelRequest,
        project_root: &str,
        window_messages: u64,
        explicit: bool,
    ) -> Result<(), String> {
        let store = FileMemoryStore::new(self.home_dir.clone());
        let events = session
            .events()
            .load()
            .await
            .map_err(|error| error.to_string())?;
        let current_last = events.last().map(|record| record.seq).unwrap_or(0);
        let last_seq = store.get_last_seq(project_root).await?;
        if last_seq == 0 && !explicit {
            store.set_last_seq(project_root, current_last).await?;
            return Ok(());
        }
        let window: Vec<&EventRecord> = events
            .iter()
            .filter(|record| record.seq > last_seq)
            .collect();
        let user_count = window
            .iter()
            .filter(|record| matches!(record.event, Event::UserInput { .. }))
            .count();
        if !explicit && (user_count as u64) < window_messages {
            return Ok(());
        }
        let recent_start = window.len().saturating_sub(40);
        let mut lines = Vec::new();
        for record in &window[recent_start..] {
            match &record.event {
                Event::UserInput { payload } => lines.push(format!("User: {}", payload.text)),
                Event::LlmResponse { payload } => {
                    lines.push(format!("Assistant: {}", truncate_utf16(&payload.text, 500)));
                }
                _ => {}
            }
        }
        let transcript = lines.join("\n");
        if transcript.is_empty() {
            return Ok(());
        }

        let mut memory_request = request.clone();
        memory_request.max_tokens = 1024;
        memory_request.reasoning_effort = Some(ReasoningEffort::Off);
        memory_request.tools = None;
        memory_request.messages = vec![
            CanonicalMessage::System {
                content: MEMORY_EXTRACTION_PROMPT.to_owned(),
            },
            CanonicalMessage::User {
                content: UserContent::Text(transcript),
            },
        ];
        let response = llm
            .complete(&memory_request, CompleteOptions::default())
            .await
            .map_err(|error| error.to_string())?;
        let stripped = MEMORY_FENCE_RE.replace_all(&response.text, "");
        let raw = stripped.trim();
        let parsed: JsonValue = if raw.is_empty() {
            json!([])
        } else {
            serde_json::from_str(raw).map_err(|error| error.to_string())?
        };
        let Some(items) = parsed.as_array() else {
            return Ok(());
        };
        let mut existing = store.list(project_root).await?;
        for item in items.iter().take(8) {
            let Some(object) = item.as_object() else {
                continue;
            };
            let Some(title_raw) = object.get("title").and_then(JsonValue::as_str) else {
                continue;
            };
            let Some(summary_raw) = object.get("summary").and_then(JsonValue::as_str) else {
                continue;
            };
            let Some(body_raw) = object.get("body").and_then(JsonValue::as_str) else {
                continue;
            };
            let title = truncate_utf16(title_raw, 120);
            let summary = truncate_utf16(summary_raw, 240);
            let body = truncate_utf16(body_raw, 8192);
            if title.is_empty() || summary.is_empty() || body.is_empty() {
                continue;
            }
            let memory_type = object
                .get("type")
                .and_then(JsonValue::as_str)
                .and_then(MemoryType::from_name)
                .unwrap_or(MemoryType::Project);
            if let Some(index) = existing.iter().position(|entry| entry.title == title) {
                let updated = store
                    .update(
                        project_root,
                        &existing[index].id,
                        MemoryUpdateInput {
                            memory_type: Some(memory_type),
                            title: None,
                            summary: Some(summary),
                            body: Some(body),
                            related: None,
                        },
                    )
                    .await?;
                existing[index] = updated;
            } else {
                let written = store
                    .write(
                        project_root,
                        MemoryWriteInput {
                            id: None,
                            memory_type,
                            title,
                            summary,
                            body,
                            related: None,
                        },
                    )
                    .await?;
                existing.push(written);
            }
        }
        store.set_last_seq(project_root, current_last).await?;
        Ok(())
    }
}
