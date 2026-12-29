use super::*;

impl AppHost {
    pub async fn active_root(&self) -> String {
        self.workspace
            .lock()
            .await
            .project_root
            .clone()
            .unwrap_or_else(|| self.task_root.clone())
    }

    pub async fn active_roots(&self) -> Vec<PathBuf> {
        let state = self.workspace.lock().await.clone();
        let roots = if state.roots.is_empty() {
            vec![state.project_root.unwrap_or_else(|| self.task_root.clone())]
        } else {
            state.roots
        };
        roots.into_iter().map(PathBuf::from).collect()
    }

    pub async fn active_session(&self) -> Result<String, RpcError> {
        self.workspace
            .lock()
            .await
            .current_session
            .clone()
            .ok_or_else(|| RpcError::new("No session is active"))
    }

    pub(super) async fn set_active_session(&self, id: &str) {
        self.workspace.lock().await.current_session = Some(id.to_owned());
    }

    pub(crate) fn set_read_only(&self, id: &str, read_only: bool) {
        let mut set = self
            .read_only_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if read_only {
            set.insert(id.to_owned());
        } else {
            set.remove(id);
        }
    }

    pub(crate) fn is_read_only(&self, id: &str) -> bool {
        self.read_only_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(id)
    }

    pub(super) fn mark_created(&self, id: &str) {
        self.created_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.to_owned());
    }

    pub(crate) fn unmark_created(&self, id: &str) {
        self.created_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
    }

    /// 本窗口持有租约则跳过；租约被其他窗口占用时标记只读并返回 false；
    /// 其他租约错误向上返回。成功获取时清除只读标记。
    pub(crate) async fn acquire_lease_for_view(&self, session: &Session) -> Result<bool, RpcError> {
        let id = session.meta().id.clone();
        if self.service.has_session_lease(&id) {
            self.set_read_only(&id, false);
            return Ok(true);
        }
        match self.service.acquire_session_lease(session, false).await {
            Ok(()) => {
                self.set_read_only(&id, false);
                Ok(true)
            }
            Err(SessionServiceError::SessionLease(error)) if error.is_busy() => {
                self.set_read_only(&id, true);
                eprintln!(
                    "[moros] Session {id} is open in another window; this window is read-only."
                );
                Ok(false)
            }
            Err(error) => Err(error_text(error)),
        }
    }

    pub(crate) async fn release_if_idle(&self, id: &str) {
        if self.chat.is_running(id) || self.chat.queued_count(id) > 0 {
            return;
        }
        if self.service.has_session_lease(id) {
            self.service.release_session_lease(id).await;
        }
    }

    /// 清理本窗口新建后从未产生活动的空会话，并回收其在任务根下的空目录。
    pub(crate) async fn discard_if_empty(&self, id: &str) {
        let created = self
            .created_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(id);
        if !created || self.chat.is_running(id) || self.chat.queued_count(id) > 0 {
            return;
        }
        let workspace_root = self
            .service
            .open_session(id)
            .await
            .ok()
            .and_then(|session| session.meta().workspace_root.clone());
        match self.service.discard_empty_session(id).await {
            Ok(true) => {
                self.unmark_created(id);
                self.set_read_only(id, false);
                if let Some(directory) = workspace_root {
                    let path = Path::new(&directory);
                    let parent_matches = path
                        .parent()
                        .is_some_and(|parent| same_root_text_for_path(parent, &self.task_root));
                    if parent_matches {
                        let _ = tokio::fs::remove_dir(path).await;
                    }
                }
            }
            Ok(false) => {}
            Err(error) => {
                eprintln!("[moros] Could not clean up an empty session {id}: {error}");
            }
        }
    }

    pub(crate) async fn push_settings_snapshot(&self) {
        if let Ok(settings) = self.settings().await {
            self.emit(PushMessage::Settings {
                settings: serde_json::to_value(&settings).unwrap_or(Value::Null),
            });
        }
    }

    pub(crate) async fn refresh_current_view(&self) {
        if let Ok(id) = self.active_session().await
            && let Ok(session) = self.service.open_session(&id).await
        {
            self.emit_session_view(&session).await;
        }
    }

    pub(super) async fn set_workspace_scope(&self, root: String, roots: Vec<String>) {
        self.switch_workspace(root, roots).await;
    }

    /// 当前会话的 UI 投影；不改变 Core 状态。
    pub async fn session_view(&self, session: &Session) -> Result<Value, RpcError> {
        let meta = session.meta();
        let live = self.chat.live_state(&meta.id);
        let queued = self.chat.queued_count(&meta.id);
        build_session_view(
            &self.service,
            session,
            self.chat.is_running(&meta.id),
            self.is_read_only(&meta.id),
            live,
            queued,
        )
        .await
    }
    pub(super) async fn push_context(&self, session: &Session) {
        if let Ok(project) = self.project_snapshot().await {
            self.emit(PushMessage::Project { project });
        }
        if let Ok(view) = self.session_view(session).await {
            self.emit(PushMessage::SessionView { view });
        }
        self.emit(PushMessage::SessionsChanged);
    }

    pub async fn sessions_create(&self, input: &Value) -> Result<Value, RpcError> {
        let parsed: SessionCreateInput = serde_json::from_value(input.clone())
            .map_err(|error| RpcError::invalid_request(format!("Invalid input: {error}")))?;
        let workspace_target = parsed.target;
        let (root, roots) = self.resolve_workspace(&workspace_target).await?;
        let project_root = PathBuf::from(&root);
        let workspace_root = if matches!(workspace_target, WorkspaceTarget::Tasks) {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let dir = project_root.join(format!(
                "{stamp}-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..4]
            ));
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|error| RpcError::new(error.to_string()))?;
            Some(dir)
        } else {
            None
        };
        let previous = self.workspace.lock().await.current_session.clone();
        self.set_workspace_scope(root.clone(), roots.clone()).await;
        self.remember_project(&root, &roots).await;
        let options = CreateSessionOptions {
            workspace_root: workspace_root.clone(),
            roots: if workspace_root.is_some() {
                None
            } else {
                Some(roots.iter().map(PathBuf::from).collect())
            },
            ..Default::default()
        };
        let session = self
            .service
            .create_session(&project_root, options)
            .await
            .map_err(error_text)?;
        let id = session.meta().id.clone();
        self.mark_created(&id);
        let applied = async {
            self.service
                .acquire_session_lease(&session, false)
                .await
                .map_err(error_text)?;
            if let Some(model) = &parsed.model {
                self.service
                    .select_model(&session, &model.provider, &model.model)
                    .await
                    .map_err(error_text)?;
            }
            if let Some(effort) = parsed.effort {
                self.service.select_effort(&session, effort);
            }
            if let Some(approval) = parsed.approval {
                self.service.set_session_approval(&session, approval);
            }
            if let Some(plan) = parsed.plan {
                self.service
                    .set_session_plan(&session, plan)
                    .map_err(error_text)?;
            }
            Ok::<(), RpcError>(())
        }
        .await;
        if let Err(error) = applied {
            let _ = self.service.delete_session(&id).await;
            self.service.release_session_lease(&id).await;
            self.unmark_created(&id);
            if let Some(dir) = workspace_root {
                let _ = tokio::fs::remove_dir(dir).await;
            }
            return Err(error);
        }
        self.set_active_session(&id).await;
        self.set_read_only(&id, false);
        if let Some(previous) = previous.filter(|previous| previous != &id) {
            self.discard_if_empty(&previous).await;
            self.release_if_idle(&previous).await;
        }
        self.push_context(&session).await;
        let view = self.session_view(&session).await?;
        let project = self.project_snapshot().await?;
        Ok(json!({ "project": project, "session": view }))
    }

    pub async fn sessions_activate(&self, id: &str) -> Result<Value, RpcError> {
        let session = self.service.open_session(id).await.map_err(error_text)?;
        let meta = session.meta();
        let root = self
            .assert_project_directory(&meta.project_root)
            .await
            .unwrap_or(meta.project_root.clone());
        let roots = meta
            .roots
            .clone()
            .or_else(|| meta.workspace_root.clone().map(|root| vec![root]))
            .unwrap_or_else(|| vec![root.clone()]);
        let previous = self.workspace.lock().await.current_session.clone();
        self.set_workspace_scope(root.clone(), roots.clone()).await;
        self.remember_project(&root, &roots).await;
        self.set_active_session(&meta.id).await;
        // 另一个窗口持有时仍返回只读上下文，不改变会话内容。
        self.acquire_lease_for_view(&session).await?;
        if let Some(previous) = previous.filter(|previous| previous != &meta.id) {
            self.discard_if_empty(&previous).await;
            self.release_if_idle(&previous).await;
        }
        self.push_context(&session).await;
        let view = self.session_view(&session).await?;
        let project = self.project_snapshot().await?;
        Ok(json!({ "project": project, "session": view }))
    }

    pub(super) async fn finish_rename(&self, session: &Session) {
        let meta = session.meta().clone();
        let current = self.active_session().await.ok().as_deref() == Some(meta.id.as_str());
        self.emit(PushMessage::SessionUpdated { meta });
        self.emit(PushMessage::SessionsChanged);
        if current {
            self.emit_session_view(session).await;
        }
    }

    pub async fn sessions_rename(&self, id: &str, title: &str) -> Result<(), RpcError> {
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        self.service
            .rename_session(&mut session, title)
            .await
            .map_err(error_text)?;
        self.finish_rename(&session).await;
        Ok(())
    }

    pub(super) async fn finish_archive(&self, session: &Session, archived: bool) {
        let meta = session.meta().clone();
        let id = meta.id.clone();
        let is_current =
            self.workspace.lock().await.current_session.as_deref() == Some(id.as_str());
        self.emit(PushMessage::SessionUpdated { meta });
        self.emit(PushMessage::SessionsChanged);
        if archived && is_current {
            self.release_if_idle(&id).await;
            self.workspace.lock().await.current_session = None;
            self.set_read_only(&id, false);
            self.emit(PushMessage::SessionCleared { session_id: id });
        } else if is_current {
            self.emit_session_view(session).await;
        }
    }

    pub async fn sessions_archive(&self, id: &str, archived: bool) -> Result<(), RpcError> {
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        self.service
            .archive_session(&mut session, archived)
            .await
            .map_err(error_text)?;
        self.finish_archive(&session, archived).await;
        Ok(())
    }

    pub async fn sessions_delete(&self, ids: &[String]) -> Result<Value, RpcError> {
        let mut allowed = Vec::new();
        let mut rejected = Vec::new();
        for id in ids {
            if self.chat.is_running(id) || self.chat.queued_count(id) > 0 {
                rejected.push(json!({
                    "id": id,
                    "error": "Session is running or has queued messages",
                }));
            } else {
                allowed.push(id.clone());
            }
        }
        let result = self.service.delete_sessions(&allowed, false).await;
        if !result.deleted.is_empty() {
            let mut store = self.lock_store();
            if let Err(error) = store.unpin_sessions(&result.deleted) {
                eprintln!("[moros] Deleted sessions, but could not clear pins: {error}");
            }
        }
        let pinned = self.lock_store().pinned_session_ids().to_vec();
        let deleted_set: std::collections::HashSet<&str> =
            result.deleted.iter().map(String::as_str).collect();
        let active = self.workspace.lock().await.current_session.clone();
        let cleared_id = active.filter(|id| deleted_set.contains(id.as_str()));
        if cleared_id.is_some() {
            self.workspace.lock().await.current_session = None;
        }
        for id in &result.deleted {
            self.chat.forget_session(id);
            self.unmark_created(id);
            self.set_read_only(id, false);
        }
        self.emit(PushMessage::SessionsChanged);
        if !result.deleted.is_empty() {
            self.emit(PushMessage::SessionPins { ids: pinned });
        }
        if let Some(cleared_id) = cleared_id {
            let root = self.active_root().await;
            let page = self
                .service
                .list_sessions_page(
                    Path::new(&root),
                    SessionListPageOptions {
                        limit: Some(1),
                        include_archived: false,
                        ..Default::default()
                    },
                )
                .await;
            if let Some(latest) = page.items.first()
                && let Ok(context) = self.sessions_activate(&latest.id).await
            {
                if let Some(view) = context.get("session").cloned() {
                    self.emit(PushMessage::SessionActivated { view });
                } else {
                    self.emit(PushMessage::SessionCleared {
                        session_id: cleared_id,
                    });
                }
            } else {
                self.emit(PushMessage::SessionCleared {
                    session_id: cleared_id,
                });
            }
        }
        let mut failed: Vec<Value> = rejected;
        failed.extend(
            result
                .failed
                .into_iter()
                .map(|failure| json!({ "id": failure.id, "error": failure.error })),
        );
        Ok(json!({ "deleted": result.deleted, "failed": failed }))
    }

    pub(super) fn check_target_matches(
        &self,
        session: &Session,
        target: &WorkspaceTarget,
    ) -> Result<(), RpcError> {
        let expected = match target {
            WorkspaceTarget::Tasks => self.task_root.clone(),
            WorkspaceTarget::Project { root, .. } => root.clone(),
        };
        if moros_core::session::normalize_project_root(Path::new(&session.meta().project_root))
            != moros_core::session::normalize_project_root(Path::new(&expected))
        {
            return Err(RpcError::new(
                "Session does not belong to the target workspace",
            ));
        }
        Ok(())
    }

    pub async fn sessions_rename_in_target(
        &self,
        id: &str,
        title: &str,
        target: &WorkspaceTarget,
    ) -> Result<(), RpcError> {
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        self.check_target_matches(&session, target)?;
        self.service
            .rename_session(&mut session, title)
            .await
            .map_err(error_text)?;
        self.finish_rename(&session).await;
        Ok(())
    }

    pub async fn sessions_archive_in_target(
        &self,
        id: &str,
        archived: bool,
        target: &WorkspaceTarget,
    ) -> Result<(), RpcError> {
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        self.check_target_matches(&session, target)?;
        self.service
            .archive_session(&mut session, archived)
            .await
            .map_err(error_text)?;
        self.finish_archive(&session, archived).await;
        Ok(())
    }

    pub async fn sessions_delete_in_target(
        &self,
        ids: &[String],
        target: &WorkspaceTarget,
    ) -> Result<Value, RpcError> {
        for id in ids {
            let session = self.service.open_session(id).await.map_err(error_text)?;
            self.check_target_matches(&session, target)?;
        }
        self.sessions_delete(ids).await
    }

    pub async fn sessions_fork(&self, id: &str, upto_seq: Option<u64>) -> Result<Value, RpcError> {
        if self.chat.is_running(id) || self.chat.queued_count(id) > 0 {
            return Err(RpcError::new("Session is running or has queued messages"));
        }
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        let result = self
            .service
            .fork_session(&mut session, upto_seq)
            .await
            .map_err(error_text)?;
        let forked_id = result.session.meta().id.clone();
        self.mark_created(&forked_id);
        let context = self.sessions_activate(&forked_id).await?;
        let view = context
            .get("session")
            .cloned()
            .ok_or_else(|| RpcError::new("Forked session view is unavailable"))?;
        self.emit(PushMessage::SessionActivated { view: view.clone() });
        Ok(view)
    }

    /// 默认导出文件名按项目根生成，供保存对话框定位。
    pub async fn session_export_default_path(&self, id: &str) -> Result<String, RpcError> {
        let session = self.service.open_session(id).await.map_err(error_text)?;
        let meta = session.meta();
        Ok(Path::new(&meta.project_root)
            .join(format!("moros-{}.md", meta.id))
            .to_string_lossy()
            .into_owned())
    }

    pub async fn sessions_export(&self, id: &str, target: &str) -> Result<Value, RpcError> {
        let session = self.service.open_session(id).await.map_err(error_text)?;
        let result = self
            .service
            .export_session(&session, Some(target), true)
            .await
            .map_err(error_text)?;
        serde_json::to_value(result).map_err(|error| RpcError::new(error.to_string()))
    }

    pub async fn sessions_open_workspace(&self, id: &str) -> Result<(), RpcError> {
        let session = self.service.open_session(id).await.map_err(error_text)?;
        let meta = session.meta();
        if let Some(root) = meta.workspace_root.as_deref() {
            return self.open_task_workspace_folder(root).await;
        }
        let root = meta.project_root.clone();
        self.open_project_folder(&root).await
    }

    pub(super) async fn current_session(&self) -> Result<Session, RpcError> {
        let id = self.active_session().await?;
        self.service.open_session(&id).await.map_err(error_text)
    }

    pub async fn sessions_checkpoint(&self) -> Result<Option<Value>, RpcError> {
        let session = self.current_session().await?;
        let checkpoint = self
            .service
            .latest_checkpoint(&session)
            .await
            .map_err(error_text)?;
        let Some(checkpoint) = checkpoint else {
            return Ok(None);
        };
        let files: Vec<Value> = checkpoint
            .files
            .iter()
            .map(|file| {
                json!({
                    "path": file.path,
                    "op": format!("{:?}", file.op).to_ascii_lowercase(),
                })
            })
            .collect();
        let mut value = json!({
            "id": checkpoint.id,
            "seq": checkpoint.seq,
            "files": files,
        });
        if let Some(ts) = checkpoint.ts {
            value["ts"] = json!(ts);
        }
        Ok(Some(value))
    }

    pub async fn sessions_rollback(&self) -> Result<(), RpcError> {
        let mut session = self.current_session().await?;
        self.ensure_no_pending_work(
            &session.meta().id,
            "A turn is running; wait for it to finish",
        )?;
        let watermark = self.session_seq_watermark(&session).await;
        self.service
            .rollback_step(&mut session, false)
            .await
            .map_err(error_text)?;
        self.push_new_events_after(&session, watermark).await;
        self.emit_session_view(&session).await;
        self.emit(PushMessage::SessionsChanged);
        Ok(())
    }

    pub async fn sessions_rollback_task(&self) -> Result<(), RpcError> {
        let mut session = self.current_session().await?;
        self.ensure_no_pending_work(
            &session.meta().id,
            "A turn is running; wait for it to finish",
        )?;
        let watermark = self.session_seq_watermark(&session).await;
        self.service
            .rollback_task(&mut session, false)
            .await
            .map_err(error_text)?;
        self.push_new_events_after(&session, watermark).await;
        self.emit_session_view(&session).await;
        self.emit(PushMessage::SessionsChanged);
        Ok(())
    }

    /// `checkpoint_id` 是检查点 ID（不是会话 ID）；与旧宿主一致恢复当前会话到该检查点。
    pub async fn sessions_restore(&self, checkpoint_id: &str) -> Result<Value, RpcError> {
        let mut session = self.current_session().await?;
        self.ensure_no_pending_work(
            &session.meta().id,
            "A turn is running; wait for it to finish",
        )?;
        let watermark = self.session_seq_watermark(&session).await;
        let restored = self
            .service
            .restore_checkpoint(&mut session, checkpoint_id, false)
            .await
            .map_err(error_text)?;
        self.push_new_events_after(&session, watermark).await;
        self.emit_session_view(&session).await;
        Ok(json!({ "restored": restored.restored, "removed": restored.removed }))
    }

    pub async fn sessions_compact(&self) -> Result<Value, RpcError> {
        let mut session = self.current_session().await?;
        self.ensure_no_pending_work(&session.meta().id, "A turn is already running")?;
        let watermark = self.session_seq_watermark(&session).await;
        let result = self
            .service
            .compact_session(&mut session, None)
            .await
            .map_err(error_text)?;
        self.push_new_events_after(&session, watermark).await;
        self.emit_session_view(&session).await;
        Ok(json!({
            "compacted": result.compacted,
            "covered": result.covered,
            "tokensBefore": result.tokens_before,
            "tokensAfter": result.tokens_after,
            "degraded": result.degraded,
        }))
    }

    pub async fn sessions_review(&self, prompt: &str) -> Result<Value, RpcError> {
        let root = self.active_root().await;
        let result = self
            .service
            .review_session(Path::new(&root), prompt, ReviewSessionOptions::default())
            .await
            .map_err(error_text)?;
        Ok(json!({
            "report": result.report,
            "turns": result.turns,
            "stopReason": result.stop_reason,
        }))
    }

    pub(super) async fn save_default_notice(
        &self,
        session_id: &str,
        error: impl std::fmt::Display,
    ) {
        let prefix = if self.prefers_chinese().await {
            "无法保存默认模型设置："
        } else {
            "Could not save the default model settings: "
        };
        self.emit(PushMessage::InlineNotice {
            session_id: session_id.to_owned(),
            tone: "warn".into(),
            text: format!("{prefix}{error}"),
        });
    }

    pub async fn session_select_model(&self, provider: &str, model: &str) -> Result<(), RpcError> {
        let session = self.current_session().await?;
        let session_id = session.meta().id.clone();
        let root = self.active_root().await;
        let catalog = self
            .service
            .list_models(Some(Path::new(&root)))
            .await
            .map_err(error_text)?;
        let known = catalog.providers.iter().any(|entry| {
            entry.name == provider && entry.models.iter().any(|item| item.id == model)
        });
        if !known {
            return Err(RpcError::new(format!("Unknown model: {provider}/{model}")));
        }
        let previous = self
            .service
            .get_selected_model(&session)
            .await
            .ok()
            .flatten();
        self.service
            .select_model(&session, provider, model)
            .await
            .map_err(error_text)?;
        let saved = match self.service.set_default_model(provider, model).await {
            Ok(()) => true,
            Err(error) => {
                self.save_default_notice(&session_id, error).await;
                false
            }
        };
        if saved {
            self.push_settings_snapshot().await;
        }
        let next = SelectedModel {
            provider: provider.to_owned(),
            model: model.to_owned(),
        };
        let changed = previous
            .as_ref()
            .is_none_or(|previous| previous.provider != provider || previous.model != model);
        if changed {
            let applies_next_turn =
                self.chat.is_running(&session_id) || self.chat.queued_count(&session_id) > 0;
            let payload = ModelChangedPayload {
                from: previous
                    .as_ref()
                    .map(|previous| model_label(&catalog, previous))
                    .unwrap_or_else(|| "默认模型".to_owned()),
                to: model_label(&catalog, &next),
                from_model: previous
                    .as_ref()
                    .map(|previous| format!("{}/{}", previous.provider, previous.model))
                    .unwrap_or_default(),
                to_model: format!("{provider}/{model}"),
                applies_next_turn,
            };
            let record = session
                .append(NewEvent::new(Event::ModelChanged { payload }))
                .await
                .map_err(|error| RpcError::new(error.to_string()))?;
            self.emit(PushMessage::Event {
                session_id: session_id.clone(),
                event: record,
            });
        }
        self.emit_session_view(&session).await;
        Ok(())
    }

    pub async fn session_select_effort(&self, effort: &str) -> Result<(), RpcError> {
        let effort = parse_effort(effort)?;
        let session = self.current_session().await?;
        let session_id = session.meta().id.clone();
        self.service.select_effort(&session, effort);
        let saved = match self.service.set_default_effort(effort).await {
            Ok(()) => true,
            Err(error) => {
                self.save_default_notice(&session_id, error).await;
                false
            }
        };
        if saved {
            self.push_settings_snapshot().await;
        }
        self.emit_session_view(&session).await;
        Ok(())
    }

    pub async fn session_select_approval(&self, mode: &str) -> Result<(), RpcError> {
        let mode = parse_approval(mode)?;
        let session = self.current_session().await?;
        self.service.set_session_approval(&session, mode);
        if mode == ApprovalMode::Yolo {
            self.approvals.allow_session(&session.meta().id);
        }
        self.emit_session_view(&session).await;
        Ok(())
    }

    pub async fn session_set_plan(&self, enabled: bool) -> Result<bool, RpcError> {
        let session = self.current_session().await?;
        self.service
            .set_session_plan(&session, enabled)
            .map_err(error_text)?;
        self.emit_session_view(&session).await;
        Ok(enabled)
    }

    pub async fn session_plan_approve(&self) -> Result<Value, RpcError> {
        let mut session = self.current_session().await?;
        let result = self
            .service
            .approve_plan(&mut session)
            .await
            .map_err(error_text)?;
        self.emit_session_view(&session).await;
        Ok(json!({ "path": result.path, "prompt": result.prompt }))
    }

    pub async fn session_spec_start(&self, goal: &str) -> Result<Value, RpcError> {
        let session = self.current_session().await?;
        let result = self
            .service
            .start_spec(&session, goal)
            .await
            .map_err(error_text)?;
        self.emit_session_view(&session).await;
        Ok(json!({ "slug": result.slug }))
    }

    pub async fn session_spec_resume(&self, name: &str) -> Result<Value, RpcError> {
        let session = self.current_session().await?;
        let result = self
            .service
            .resume_spec(&session, name)
            .await
            .map_err(error_text)?;
        self.emit_session_view(&session).await;
        Ok(json!({
            "slug": result.slug,
            "stage": result.stage.as_str(),
            "prompt": result.prompt,
        }))
    }

    pub async fn session_spec_leave(&self) -> Result<(), RpcError> {
        let session = self.current_session().await?;
        self.service.leave_spec(&session);
        self.emit_session_view(&session).await;
        Ok(())
    }

    pub async fn session_spec_approve(&self) -> Result<Value, RpcError> {
        let mut session = self.current_session().await?;
        let result = self
            .service
            .approve_spec_stage(&mut session)
            .await
            .map_err(error_text)?;
        self.emit_session_view(&session).await;
        Ok(json!({
            "slug": result.slug,
            "nextStage": result.next_stage.as_str(),
            "prompt": result.prompt,
        }))
    }

    pub(super) async fn emit_session_view(&self, session: &Session) {
        if let Ok(view) = self.session_view(session).await {
            self.emit(PushMessage::SessionView { view });
        }
    }

    /// 载入事件流并返回当前末尾 seq，作为增量推送新事件的水位。
    pub(super) async fn session_seq_watermark(&self, session: &Session) -> Option<u64> {
        session.events().load().await.ok()?;
        Some(session.events().last_seq())
    }

    /// 把水位之后新落盘的事件推给渲染层；用于压缩、回滚、恢复与模型切换等非运行期事件。
    pub(super) async fn push_new_events_after(&self, session: &Session, watermark: Option<u64>) {
        let Some(after_seq) = watermark else {
            return;
        };
        let Ok(events) = session.events().load().await else {
            return;
        };
        let session_id = session.meta().id.clone();
        for record in events.iter().filter(|record| record.seq > after_seq) {
            self.emit(PushMessage::Event {
                session_id: session_id.clone(),
                event: record.clone(),
            });
        }
    }

    pub(super) fn ensure_no_pending_work(
        &self,
        session_id: &str,
        message: &str,
    ) -> Result<(), RpcError> {
        if self.chat.is_running(session_id) || self.chat.queued_count(session_id) > 0 {
            return Err(RpcError::new(message));
        }
        Ok(())
    }

    /// 工作区里只要有运行/排队任务就拒绝修改 MCP 或技能，避免运行中能力面变化。
    pub(crate) async fn assert_workspace_idle(&self) -> Result<(), RpcError> {
        let root = self.active_root().await;
        for session_id in self.chat.busy_session_ids() {
            let Ok(session) = self.service.open_session(&session_id).await else {
                continue;
            };
            if same_root_text_for_path(Path::new(&session.meta().project_root), &root) {
                return Err(RpcError::new(
                    "A turn is running; wait for it to finish before changing MCP servers or skills",
                ));
            }
        }
        Ok(())
    }

    pub async fn skill_upsert(
        &self,
        draft: &Value,
        path: Option<&str>,
    ) -> Result<SkillSummary, RpcError> {
        self.assert_workspace_idle().await?;
        let object = draft
            .as_object()
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected object"))?;
        for key in object.keys() {
            if !matches!(key.as_str(), "name" | "description" | "body") {
                return Err(RpcError::invalid_request(format!(
                    "Unrecognized key: \"{key}\""
                )));
            }
        }
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at name"))?;
        let description = object
            .get("description")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                RpcError::invalid_request("Invalid input: expected string at description")
            })?;
        let body = object
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at body"))?;
        let skill_draft = SkillDraft {
            description: description.to_owned(),
            body: body.to_owned(),
        };
        let result = match path {
            Some(path) => self
                .service
                .update_skill(&skill_path(path), &skill_draft)
                .await
                .map_err(error_text)?,
            None => self
                .service
                .create_skill(name, &skill_draft)
                .await
                .map_err(error_text)?,
        };
        self.emit(PushMessage::SessionsChanged);
        Ok(result)
    }

    pub async fn skill_remove(&self, path: &str) -> Result<(), RpcError> {
        self.assert_workspace_idle().await?;
        self.service
            .delete_skill(&skill_path(path))
            .await
            .map_err(error_text)?;
        self.emit(PushMessage::SessionsChanged);
        Ok(())
    }

    pub async fn skill_detail(&self, path: &str) -> Result<SkillDocument, RpcError> {
        self.service
            .get_skill_document(&skill_path(path))
            .await
            .map_err(error_text)
    }

    pub async fn skill_import(&self, source_dir: &str) -> Result<SkillSummary, RpcError> {
        self.assert_workspace_idle().await?;
        self.service
            .import_skill(Path::new(source_dir))
            .await
            .map_err(error_text)
    }

    pub(super) async fn trust_view_for_active(
        &self,
    ) -> Result<crate::host::app::WorkspaceTrustView, RpcError> {
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        let status = self
            .service
            .get_workspace_trust(Path::new(&root), Some(&roots))
            .await
            .map_err(error_text)?;
        Ok(crate::host::app::WorkspaceTrustView {
            required: status.required,
            decision: status.decision,
            files: status
                .files
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            skill_directories: status
                .skill_directories
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        })
    }

    pub async fn trust_accept(
        &self,
        remember: bool,
    ) -> Result<crate::host::app::WorkspaceTrustView, RpcError> {
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service
            .accept_workspace_trust(Path::new(&root), remember, Some(&roots))
            .await
            .map_err(error_text)?;
        self.service
            .prepare_mcp(Path::new(&root), Some(&roots))
            .await;
        let trust = self.trust_view_for_active().await?;
        self.emit(PushMessage::Trust {
            trust: trust.clone(),
        });
        self.refresh_current_view().await;
        Ok(trust)
    }

    pub async fn trust_deny(&self) -> Result<crate::host::app::WorkspaceTrustView, RpcError> {
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        self.service
            .deny_workspace_trust(Path::new(&root), Some(&roots))
            .await
            .map_err(error_text)?;
        let trust = self.trust_view_for_active().await?;
        self.emit(PushMessage::Trust {
            trust: trust.clone(),
        });
        Ok(trust)
    }

    pub async fn doctor(&self) -> Result<Value, RpcError> {
        let root = self.active_root().await;
        let report = self.service.doctor(Some(Path::new(&root))).await;
        serde_json::to_value(report).map_err(|error| RpcError::new(error.to_string()))
    }

    pub async fn audit_query(&self, grep: Option<&str>) -> Result<Value, RpcError> {
        let root = self.active_root().await;
        let records = self
            .service
            .read_audit(Path::new(&root), grep)
            .await
            .map_err(error_text)?;
        serde_json::to_value(records).map_err(|error| RpcError::new(error.to_string()))
    }

    pub async fn diff_get(&self, seq: u64) -> Result<Value, RpcError> {
        let session = self.current_session().await?;
        let diff = self
            .service
            .diff_change(&session, seq)
            .await
            .map_err(error_text)?;
        serde_json::to_value(diff).map_err(|error| RpcError::new(error.to_string()))
    }

    pub async fn trace_get(&self, session_id: Option<&str>) -> Result<Value, RpcError> {
        let id = match session_id {
            Some(id) => id.to_owned(),
            None => self.active_session().await?,
        };
        let session = self.service.open_session(&id).await.map_err(error_text)?;
        let events = self
            .service
            .read_events(&session, moros_core::session::EventReadOptions::default())
            .await
            .map_err(error_text)?;
        Ok(build_trace(&events))
    }

    pub async fn settings_test_model(&self, input: &Value) -> Result<Value, RpcError> {
        let request = parse_test_model_request(input)?;
        let result = self.service.test_model(&request).await;
        serde_json::to_value(result).map_err(|error| RpcError::new(error.to_string()))
    }
}
