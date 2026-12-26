//! 会话生命周期、控制选项、检查点、规格/计划、技能、信任与诊断命令的宿主实现。

use std::path::{Path, PathBuf};

use moros_core::config::model_discovery::TestModelRequest;
use moros_core::config::schema::{ApprovalPolicy, ProviderApi, ReasoningEffort};
use moros_core::events::{Event, ModelChangedPayload};
use moros_core::harness::ApprovalMode;
use moros_core::services::session::{
    ModelCatalog, ReviewSessionOptions, SelectedModel, SessionListPageOptions, SessionService,
    SessionServiceError,
};
use moros_core::session::{CreateSessionOptions, NewEvent, Session};
use moros_core::skills::{SkillDocument, SkillDraft, SkillSummary};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::RpcError;
use crate::events::PushMessage;
use crate::host::app::{AppHost, WorkspaceTarget};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionCreateInput {
    target: WorkspaceTarget,
    #[serde(default)]
    model: Option<ModelRef>,
    #[serde(default)]
    effort: Option<ReasoningEffort>,
    #[serde(default)]
    approval: Option<ApprovalMode>,
    #[serde(default)]
    plan: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelRef {
    provider: String,
    model: String,
}

fn error_text(error: moros_core::services::session::SessionServiceError) -> RpcError {
    RpcError::new(error.to_string())
}

fn parse_effort(value: &str) -> Result<ReasoningEffort, RpcError> {
    match value {
        "off" => Ok(ReasoningEffort::Off),
        "minimal" => Ok(ReasoningEffort::Minimal),
        "low" => Ok(ReasoningEffort::Low),
        "medium" => Ok(ReasoningEffort::Medium),
        "high" => Ok(ReasoningEffort::High),
        "xhigh" => Ok(ReasoningEffort::Xhigh),
        "max" => Ok(ReasoningEffort::Max),
        _ => Err(RpcError::invalid_request("Invalid reasoning effort")),
    }
}

fn parse_approval(value: &str) -> Result<ApprovalMode, RpcError> {
    match value {
        "ask" => Ok(ApprovalMode::Ask),
        "auto" => Ok(ApprovalMode::Auto),
        "yolo" => Ok(ApprovalMode::Yolo),
        _ => Err(RpcError::invalid_request("Invalid approval mode")),
    }
}

fn approval_mode(policy: ApprovalPolicy) -> ApprovalMode {
    match policy {
        ApprovalPolicy::Ask => ApprovalMode::Ask,
        ApprovalPolicy::Auto => ApprovalMode::Auto,
        ApprovalPolicy::Yolo => ApprovalMode::Yolo,
    }
}

fn model_label(catalog: &ModelCatalog, selected: &SelectedModel) -> String {
    catalog
        .providers
        .iter()
        .find(|provider| provider.name == selected.provider)
        .and_then(|provider| {
            provider
                .models
                .iter()
                .find(|model| model.id == selected.model)
        })
        .and_then(|model| model.name.clone())
        .unwrap_or_else(|| selected.model.clone())
}

fn skill_path(value: &str) -> PathBuf {
    PathBuf::from(value)
}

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

    async fn set_active_session(&self, id: &str) {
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

    fn mark_created(&self, id: &str) {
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

    async fn set_workspace_scope(&self, root: String, roots: Vec<String>) {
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
    async fn push_context(&self, session: &Session) {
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

    async fn finish_rename(&self, session: &Session) {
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

    async fn finish_archive(&self, session: &Session, archived: bool) {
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

    fn check_target_matches(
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

    async fn current_session(&self) -> Result<Session, RpcError> {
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

    async fn save_default_notice(&self, session_id: &str, error: impl std::fmt::Display) {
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

    async fn emit_session_view(&self, session: &Session) {
        if let Ok(view) = self.session_view(session).await {
            self.emit(PushMessage::SessionView { view });
        }
    }

    /// 载入事件流并返回当前末尾 seq，作为增量推送新事件的水位。
    async fn session_seq_watermark(&self, session: &Session) -> Option<u64> {
        session.events().load().await.ok()?;
        Some(session.events().last_seq())
    }

    /// 把水位之后新落盘的事件推给渲染层；用于压缩、回滚、恢复与模型切换等非运行期事件。
    async fn push_new_events_after(&self, session: &Session, watermark: Option<u64>) {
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

    fn ensure_no_pending_work(&self, session_id: &str, message: &str) -> Result<(), RpcError> {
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

    async fn trust_view_for_active(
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

fn approval_name(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Ask => "ask",
        ApprovalMode::Auto => "auto",
        ApprovalMode::Yolo => "yolo",
    }
}

fn parse_test_model_request(input: &Value) -> Result<TestModelRequest, RpcError> {
    let object = input
        .as_object()
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected object"))?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "api" | "baseUrl" | "modelId" | "apiKey" | "providerName" | "timeoutMs" | "httpProxy"
        ) {
            return Err(RpcError::invalid_request(format!(
                "Unrecognized key: \"{key}\""
            )));
        }
    }
    let api = match object.get("api").and_then(Value::as_str) {
        Some("anthropic-messages") => ProviderApi::AnthropicMessages,
        Some("chat-completions") => ProviderApi::ChatCompletions,
        Some("responses") => ProviderApi::Responses,
        Some("google-generative-ai") => ProviderApi::GoogleGenerativeAi,
        Some(_) => return Err(RpcError::invalid_request("Invalid option at api")),
        None => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at api",
            ));
        }
    };
    let base_url = object
        .get("baseUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at baseUrl"))?;
    if base_url.is_empty() {
        return Err(RpcError::invalid_request("Base URL must not be empty"));
    }
    if base_url.encode_utf16().count() > 4096 {
        return Err(RpcError::invalid_request(
            "Base URL must be at most 4096 characters",
        ));
    }
    let model_id = object
        .get("modelId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at modelId"))?;
    if model_id.is_empty() {
        return Err(RpcError::invalid_request("Model ID must not be empty"));
    }
    if model_id.encode_utf16().count() > 500 {
        return Err(RpcError::invalid_request(
            "Model ID must be at most 500 characters",
        ));
    }
    let api_key = match object.get("apiKey") {
        None => None,
        Some(Value::String(value)) if value.encode_utf16().count() <= 8192 => Some(value.clone()),
        Some(Value::String(_)) => {
            return Err(RpcError::invalid_request(
                "API key must be at most 8192 characters",
            ));
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at apiKey",
            ));
        }
    };
    let provider_name = match object.get("providerName") {
        None => None,
        Some(Value::String(value)) if value.is_empty() => {
            return Err(RpcError::invalid_request("Provider name must not be empty"));
        }
        Some(Value::String(value)) if value.encode_utf16().count() <= 100 => Some(value.clone()),
        Some(Value::String(_)) => {
            return Err(RpcError::invalid_request(
                "Provider name must be at most 100 characters",
            ));
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at providerName",
            ));
        }
    };
    let timeout_ms = match object.get("timeoutMs") {
        None => None,
        Some(Value::Number(value)) => {
            let Some(number) = value.as_u64() else {
                return Err(RpcError::invalid_request(
                    "Invalid input: expected integer at timeoutMs",
                ));
            };
            if !(1000..=300_000).contains(&number) {
                return Err(RpcError::invalid_request(
                    "Timeout must be between 1000 and 300000 milliseconds",
                ));
            }
            Some(number)
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected number at timeoutMs",
            ));
        }
    };
    let http_proxy = match object.get("httpProxy") {
        None => None,
        Some(Value::String(value)) if value.encode_utf16().count() <= 2048 => Some(value.clone()),
        Some(Value::String(_)) => {
            return Err(RpcError::invalid_request(
                "HTTP proxy must be at most 2048 characters",
            ));
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at httpProxy",
            ));
        }
    };
    Ok(TestModelRequest {
        api,
        base_url: base_url.to_owned(),
        model_id: model_id.to_owned(),
        api_key,
        provider_name,
        timeout_ms,
        http_proxy,
    })
}

fn truncate_detail(text: &str) -> String {
    if text.chars().count() <= 4000 {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(4000).collect::<String>())
    }
}

fn event_value(event: &moros_core::events::EventRecord) -> Value {
    serde_json::to_value(&event.event).unwrap_or(Value::Null)
}

fn elapsed_ms(start: Option<&str>, end: &str) -> Option<u64> {
    let start = start?;
    let parse = |value: &str| -> Option<i64> {
        // 仅支持事件流实际使用的 ISO-8601 UTC 格式 `YYYY-MM-DDTHH:MM:SS.mmmZ`。
        if value.len() < 20 || !value.ends_with('Z') {
            return None;
        }
        let year: i64 = value[0..4].parse().ok()?;
        let month: i64 = value[5..7].parse().ok()?;
        let day: i64 = value[8..10].parse().ok()?;
        let hour: i64 = value[11..13].parse().ok()?;
        let minute: i64 = value[14..16].parse().ok()?;
        let second: i64 = value[17..19].parse().ok()?;
        let millis: i64 = value[20..value.len() - 1].parse().unwrap_or(0);
        let z = if month <= 2 { year - 1 } else { year };
        let era = if z >= 0 { z } else { z - 399 } / 400;
        let yoe = z - era * 400;
        let mp = if month > 2 { month - 3 } else { month + 9 };
        let doy = (153 * mp + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
    };
    let start = parse(start)?;
    let end = parse(end)?;
    if end < start {
        None
    } else {
        Some((end - start) as u64)
    }
}

/// 把会话事件投影为回合 → 步骤轨迹（对齐 TS `buildTrace`）。
pub fn build_trace(events: &[moros_core::events::EventRecord]) -> Value {
    let mut turns: Vec<Value> = Vec::new();
    let mut current: Option<usize> = None;
    let mut sequence = 0u64;
    let mut last_llm: Option<(usize, usize)> = None;
    let mut llm_steps: std::collections::HashMap<String, (usize, usize)> = Default::default();
    let mut tool_steps: std::collections::HashMap<String, (usize, usize)> = Default::default();
    let mut background_steps: std::collections::HashMap<String, (usize, usize)> =
        Default::default();

    let ensure_turn = |turns: &mut Vec<Value>, current: &mut Option<usize>| -> usize {
        if let Some(index) = *current {
            return index;
        }
        let index = turns.len();
        turns.push(json!({
            "id": format!("turn-{}", index + 1),
            "index": index + 1,
            "prompt": "Session",
            "steps": [],
        }));
        *current = Some(index);
        index
    };
    let add_step =
        |turns: &mut Vec<Value>, current: &mut Option<usize>, step: Value| -> (usize, usize) {
            let turn = ensure_turn(turns, current);
            let steps = turns[turn]["steps"].as_array_mut().expect("steps array");
            let index = steps.len();
            steps.push(step);
            (turn, index)
        };
    let next_id = |sequence: &mut u64, prefix: &str| -> String {
        *sequence += 1;
        format!("{prefix}-{sequence}")
    };

    for record in events {
        let event = event_value(record);
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            continue;
        };
        let payload = event.get("payload").cloned().unwrap_or(Value::Null);
        match kind {
            "user.input" => {
                let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
                let prompt = if text.trim().is_empty() {
                    "[image]"
                } else {
                    text
                };
                let index = turns.len();
                turns.push(json!({
                    "id": format!("turn-{}", index + 1),
                    "index": index + 1,
                    "prompt": prompt,
                    "startedAt": record.ts,
                    "anchorSeq": record.seq,
                    "steps": [],
                }));
                current = Some(index);
                last_llm = None;
                tool_steps.clear();
            }
            "llm.request" => {
                let corr = event.get("corr").and_then(Value::as_str).unwrap_or("");
                let id = if corr.is_empty() {
                    format!("llm-{}", next_id(&mut sequence, "request"))
                } else {
                    format!("llm-{corr}")
                };
                let model = payload.get("model").and_then(Value::as_str).unwrap_or("");
                let endpoint = payload
                    .get("endpoint")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let message_count = payload
                    .get("messageCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let step = json!({
                    "id": id,
                    "kind": "llm",
                    "title": format!("Model {model}"),
                    "status": "running",
                    "startedAt": record.ts,
                    "args": format!("{endpoint} · {message_count} messages"),
                });
                let pos = add_step(&mut turns, &mut current, step);
                let key = if corr.is_empty() { id } else { corr.to_owned() };
                llm_steps.insert(key, pos);
                last_llm = Some(pos);
            }
            "llm.response" => {
                let corr = event.get("corr").and_then(Value::as_str).unwrap_or("");
                let pos = if !corr.is_empty() {
                    llm_steps.get(corr).copied()
                } else {
                    last_llm
                }
                .unwrap_or_else(|| {
                    add_step(
                        &mut turns,
                        &mut current,
                        json!({ "id": next_id(&mut sequence, "llm"), "kind": "llm", "title": "Model response", "status": "running" }),
                    )
                });
                let stop_reason = payload
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let usage = payload.get("usage").cloned().unwrap_or(json!({}));
                let input_tokens = usage
                    .get("inputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let output_tokens = usage
                    .get("outputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let text =
                    truncate_detail(payload.get("text").and_then(Value::as_str).unwrap_or(""));
                let parts: Vec<String> = [
                    format!("stop={stop_reason}"),
                    format!("{input_tokens} in / {output_tokens} out"),
                    text,
                ]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
                let step = &mut turns[pos.0]["steps"][pos.1];
                step["status"] = json!(if stop_reason == "error" {
                    "error"
                } else {
                    "ok"
                });
                let started = step
                    .get("startedAt")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(duration) = elapsed_ms(started.as_deref(), &record.ts) {
                    step["durationMs"] = json!(duration);
                }
                step["result"] = json!(parts.join("\n"));
            }
            "tool.call" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let args = payload.get("args").cloned().unwrap_or(Value::Null);
                let args_text = args
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| serde_json::to_string_pretty(&args).unwrap_or_default());
                let step = json!({
                    "id": format!("tool-{call_id}"),
                    "kind": "tool",
                    "title": tool,
                    "tool": tool,
                    "status": "running",
                    "startedAt": record.ts,
                    "args": truncate_detail(&args_text),
                    "argsObject": args,
                });
                let pos = add_step(&mut turns, &mut current, step);
                tool_steps.insert(call_id.to_owned(), pos);
            }
            "tool.result" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let pos = tool_steps.get(call_id).copied().unwrap_or_else(|| {
                    add_step(
                        &mut turns,
                        &mut current,
                        json!({ "id": format!("tool-{call_id}"), "kind": "tool", "title": tool, "status": "running" }),
                    )
                });
                let is_error = payload
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let result =
                    truncate_detail(payload.get("result").and_then(Value::as_str).unwrap_or(""));
                let spill = payload.get("spillPath").and_then(Value::as_str);
                let truncated = payload
                    .get("truncated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut parts = vec![result];
                if let Some(spill) = spill {
                    parts.push(format!("spill: {spill}"));
                }
                if truncated {
                    parts.push("result truncated".to_owned());
                }
                let step = &mut turns[pos.0]["steps"][pos.1];
                step["status"] = json!(if is_error { "error" } else { "ok" });
                if let Some(duration) = payload.get("elapsedMs").and_then(Value::as_u64) {
                    step["durationMs"] = json!(duration);
                }
                step["result"] = json!(parts.join("\n"));
            }
            "approval.requested" => {
                let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let mut step = json!({
                    "id": format!("approval-{id}"),
                    "kind": "approval",
                    "title": format!("Approval · {tool}"),
                    "status": "pending",
                    "startedAt": record.ts,
                    "tool": tool,
                    "args": truncate_detail(payload.get("reason").and_then(Value::as_str).unwrap_or("")),
                });
                if let Some(risk) = payload.get("risk").and_then(Value::as_str) {
                    step["risk"] = json!(risk);
                }
                add_step(&mut turns, &mut current, step);
            }
            "approval.granted" | "approval.denied" => {
                let id_opt = payload.get("id").and_then(Value::as_str);
                if kind == "approval.granted" && id_opt.is_none() {
                    let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                    let mut step = json!({
                        "id": format!("approval-{}", next_id(&mut sequence, "approval")),
                        "kind": "approval",
                        "title": format!("Approval · {tool}"),
                        "status": "ok",
                    });
                    if let Some(duration) = payload.get("decisionMs").and_then(Value::as_u64) {
                        step["durationMs"] = json!(duration);
                    }
                    step["result"] = json!(granted_result(&payload));
                    add_step(&mut turns, &mut current, step);
                } else {
                    let id = id_opt.unwrap_or("");
                    let turn = ensure_turn(&mut turns, &mut current);
                    let existing = turns[turn]["steps"]
                        .as_array()
                        .and_then(|steps| {
                            steps.iter().position(|step| {
                                step.get("kind").and_then(Value::as_str) == Some("approval")
                                    && step.get("id").and_then(Value::as_str)
                                        == Some(&format!("approval-{id}"))
                            })
                        })
                        .map(|index| (turn, index));
                    let pos = existing.unwrap_or_else(|| {
                        let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                        add_step(
                            &mut turns,
                            &mut current,
                            json!({
                                "id": format!("approval-{id}"),
                                "kind": "approval",
                                "title": format!("Approval · {tool}"),
                                "status": if kind == "approval.granted" { "ok" } else { "blocked" },
                            }),
                        )
                    });
                    let step = &mut turns[pos.0]["steps"][pos.1];
                    if kind == "approval.granted" {
                        step["status"] = json!("ok");
                        step["result"] = json!(granted_result(&payload));
                    } else {
                        step["status"] = json!("blocked");
                        step["result"] = json!("Denied");
                    }
                    if let Some(duration) = payload.get("decisionMs").and_then(Value::as_u64) {
                        step["durationMs"] = json!(duration);
                    }
                }
            }
            "approval.reviewed" => {
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let decision = payload
                    .get("decision")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let risk = payload.get("risk").and_then(Value::as_str).unwrap_or("");
                let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("review-{}", record.seq),
                    "kind": "approval",
                    "title": format!("Model review · {tool}"),
                    "status": if decision == "allow" { "ok" } else { "blocked" },
                    "startedAt": record.ts,
                    "risk": risk,
                    "result": format!("{decision}: {reason}"),
                });
                add_step(&mut turns, &mut current, step);
            }
            "background-task.started" | "background-task.finished" => {
                let task_id = payload.get("taskId").and_then(Value::as_str).unwrap_or("");
                let existing = background_steps.get(task_id).copied();
                if kind == "background-task.started" {
                    let pos = existing.unwrap_or_else(|| {
                        add_step(
                            &mut turns,
                            &mut current,
                            json!({
                                "id": format!("background-{task_id}"),
                                "kind": "system",
                                "title": format!("Background task · {task_id}"),
                                "status": "running",
                                "startedAt": record.ts,
                            }),
                        )
                    });
                    background_steps.insert(task_id.to_owned(), pos);
                } else {
                    let pos = existing.unwrap_or_else(|| {
                        add_step(
                            &mut turns,
                            &mut current,
                            json!({
                                "id": format!("background-{task_id}"),
                                "kind": "system",
                                "title": format!("Background task · {task_id}"),
                                "status": "running",
                                "startedAt": record.ts,
                            }),
                        )
                    });
                    let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
                    let exit_code = payload
                        .get("exitCode")
                        .and_then(Value::as_i64)
                        .unwrap_or(-1);
                    let step = &mut turns[pos.0]["steps"][pos.1];
                    step["status"] = json!(if status == "stopped" {
                        "blocked"
                    } else if status == "exited" && exit_code == 0 {
                        "ok"
                    } else {
                        "error"
                    });
                    step["result"] = json!(format!("{status} · exit {exit_code}"));
                    let started = step
                        .get("startedAt")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    if let Some(duration) = elapsed_ms(started.as_deref(), &record.ts) {
                        step["durationMs"] = json!(duration);
                    }
                    background_steps.remove(task_id);
                }
            }
            "subagent.started" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let task =
                    truncate_detail(payload.get("task").and_then(Value::as_str).unwrap_or(""));
                if let Some(pos) = tool_steps.get(call_id).copied() {
                    let step = &mut turns[pos.0]["steps"][pos.1];
                    step["kind"] = json!("subagent");
                    step["title"] = json!("Subagent task");
                    step["args"] = json!(task);
                } else {
                    let pos = add_step(
                        &mut turns,
                        &mut current,
                        json!({
                            "id": format!("subagent-{call_id}"),
                            "kind": "subagent",
                            "title": "Subagent task",
                            "status": "running",
                            "startedAt": record.ts,
                            "args": task,
                        }),
                    );
                    tool_steps.insert(call_id.to_owned(), pos);
                }
            }
            "subagent.finished" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let pos = tool_steps.get(call_id).copied().unwrap_or_else(|| {
                    add_step(
                        &mut turns,
                        &mut current,
                        json!({ "id": format!("subagent-{call_id}"), "kind": "subagent", "title": "Subagent task", "status": "running" }),
                    )
                });
                let ok = payload.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let paused = payload
                    .get("paused")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let steps = payload.get("steps").and_then(Value::as_u64).unwrap_or(0);
                let tokens = payload
                    .get("totalTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let preview =
                    truncate_detail(payload.get("preview").and_then(Value::as_str).unwrap_or(""));
                let step = &mut turns[pos.0]["steps"][pos.1];
                step["status"] = json!(if ok {
                    if paused { "blocked" } else { "ok" }
                } else {
                    "error"
                });
                if let Some(duration) = payload.get("durationMs").and_then(Value::as_u64) {
                    step["durationMs"] = json!(duration);
                }
                step["result"] = json!(format!("{steps} steps · {tokens} tokens\n{preview}"));
            }
            "plan.approved" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let path = payload.get("path").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("plan-{call_id}"),
                    "kind": "approval",
                    "title": "Plan approved",
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": path,
                });
                add_step(&mut turns, &mut current, step);
            }
            "file.changed" => {
                let path = payload
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .replace('\\', "/");
                let op = payload.get("op").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("file-{}", record.seq),
                    "kind": "file",
                    "title": format!("{op} · {path}"),
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": path,
                });
                add_step(&mut turns, &mut current, step);
            }
            "rollback.done" => {
                let scope = payload.get("scope").and_then(Value::as_str).unwrap_or("");
                let files = payload
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|file| file.replace('\\', "/"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let step = json!({
                    "id": format!("rollback-{}", record.seq),
                    "kind": "file",
                    "title": format!("Rollback {scope}"),
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": files,
                });
                add_step(&mut turns, &mut current, step);
            }
            "compaction.done" => {
                let summary_chars = payload
                    .get("summaryChars")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let from_seq = payload.get("fromSeq").and_then(Value::as_u64).unwrap_or(0);
                let to_seq = payload.get("toSeq").and_then(Value::as_u64).unwrap_or(0);
                let step = json!({
                    "id": format!("compact-{}", record.seq),
                    "kind": "compaction",
                    "title": "Context compacted",
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": format!("{summary_chars} chars · events {from_seq}–{to_seq}"),
                });
                add_step(&mut turns, &mut current, step);
            }
            "breakpoint.paused" | "breakpoint.resumed" => {
                let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("breakpoint-{}", record.seq),
                    "kind": "system",
                    "title": if kind == "breakpoint.paused" { "Paused" } else { "Resumed" },
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": reason,
                });
                add_step(&mut turns, &mut current, step);
            }
            "limit.blocked" => {
                let message = payload
                    .get("message")
                    .and_then(Value::as_str)
                    .or_else(|| payload.get("command").and_then(Value::as_str))
                    .or_else(|| payload.get("kind").and_then(Value::as_str))
                    .unwrap_or("");
                let step = json!({
                    "id": format!("limit-{}", record.seq),
                    "kind": "error",
                    "title": "Blocked by policy",
                    "status": "blocked",
                    "startedAt": record.ts,
                    "result": message,
                });
                add_step(&mut turns, &mut current, step);
            }
            "error" => {
                let kind = payload.get("kind").and_then(Value::as_str).unwrap_or("");
                let message = payload.get("message").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("error-{}", record.seq),
                    "kind": "error",
                    "title": format!("Error · {kind}"),
                    "status": "error",
                    "startedAt": record.ts,
                    "result": message,
                });
                add_step(&mut turns, &mut current, step);
            }
            _ => {}
        }
    }

    let filtered: Vec<Value> = turns
        .into_iter()
        .filter(|turn| {
            let prompt = turn
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("Session");
            let has_steps = turn
                .get("steps")
                .and_then(Value::as_array)
                .is_some_and(|steps| !steps.is_empty());
            has_steps || prompt != "Session"
        })
        .map(|mut turn| {
            if let Some(steps) = turn.get_mut("steps").and_then(Value::as_array_mut) {
                for step in steps {
                    if let Some(obj) = step.as_object_mut()
                        && let Some(started) = obj.remove("startedAt")
                    {
                        obj.insert("ts".into(), started);
                    }
                }
            }
            turn
        })
        .collect();
    Value::Array(filtered)
}

fn granted_result(payload: &Value) -> &'static str {
    if payload.get("reviewed").and_then(Value::as_bool) == Some(true) {
        "Granted by model review"
    } else if payload.get("sessionApproved").and_then(Value::as_bool) == Some(true) {
        "Granted for this session"
    } else {
        "Granted"
    }
}

/// 共享会话视图投影：宿主动作与运行结束后的后台推送共用同一口径。
pub(crate) async fn build_session_view(
    service: &SessionService,
    session: &Session,
    running: bool,
    read_only: bool,
    live: Value,
    queued: usize,
) -> Result<Value, RpcError> {
    let meta = session.meta();
    let summary = service
        .get_config_summary(Some(Path::new(&meta.project_root)))
        .await
        .ok();
    let model = service
        .get_selected_model(session)
        .await
        .map_err(error_text)?;
    let effort = service
        .get_selected_effort(session)
        .or_else(|| summary.as_ref().map(|summary| summary.reasoning_effort))
        .unwrap_or(ReasoningEffort::Off);
    let approval = service.get_selected_approval(session).or_else(|| {
        summary
            .as_ref()
            .map(|summary| approval_mode(summary.approval))
    });
    let plan = service.is_session_plan(session);
    let plan_since = service.plan_since_seq(session);
    let spec = service
        .get_active_spec(session)
        .map(|spec| json!({ "slug": spec.slug, "stage": spec.stage.as_str() }));
    let metrics = service
        .get_session_metrics(session)
        .await
        .map_err(error_text)?;
    let mut object = Map::new();
    object.insert(
        "meta".into(),
        serde_json::to_value(meta).map_err(|e| RpcError::new(e.to_string()))?,
    );
    object.insert("readOnly".into(), json!(read_only));
    object.insert("running".into(), json!(running));
    if let Some(model) = model {
        object.insert(
            "model".into(),
            json!({ "provider": model.provider, "model": model.model }),
        );
    }
    object.insert("effort".into(), json!(effort.as_str()));
    object.insert(
        "approval".into(),
        json!(approval_name(approval.unwrap_or(ApprovalMode::Ask))),
    );
    object.insert("plan".into(), json!(plan));
    if let Some(seq) = plan_since {
        object.insert("planSinceSeq".into(), json!(seq));
    }
    object.insert("spec".into(), spec.unwrap_or(Value::Null));
    object.insert(
        "metrics".into(),
        serde_json::to_value(metrics).map_err(|e| RpcError::new(e.to_string()))?,
    );
    object.insert("live".into(), live);
    object.insert("queued".into(), json!(queued));
    Ok(Value::Object(object))
}
fn same_root_text_for_path(path: &Path, root: &str) -> bool {
    moros_core::session::normalize_project_root(path)
        == moros_core::session::normalize_project_root(Path::new(root))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_model_request_is_strictly_validated() {
        assert!(parse_test_model_request(&json!(null)).is_err());
        assert!(parse_test_model_request(&json!({
            "api": "chat-completions", "baseUrl": "https://x.test/v1", "modelId": "m", "extra": 1
        }))
        .is_err());
        assert!(parse_test_model_request(&json!({
            "api": "chat-completions", "baseUrl": "https://x.test/v1", "modelId": "m", "timeoutMs": 999
        }))
        .is_err());
        let parsed = parse_test_model_request(&json!({
            "api": "chat-completions", "baseUrl": "https://x.test/v1", "modelId": "m", "timeoutMs": 5000
        }))
        .unwrap();
        assert_eq!(parsed.model_id, "m");
        assert_eq!(parsed.timeout_ms, Some(5000));
        assert!(matches!(parsed.api, ProviderApi::ChatCompletions));
    }

    #[test]
    fn trace_groups_user_input_and_tool_steps() {
        use moros_core::events::{Event, EventRecord, UserInputPayload};
        let make = |seq: u64, event: Event| EventRecord {
            seq,
            ts: "2026-01-01T00:00:00.000Z".to_owned(),
            event,
            corr: None,
        };
        let events = vec![
            make(
                1,
                Event::UserInput {
                    payload: UserInputPayload {
                        text: "hello".into(),
                        images: None,
                        replaces_input_seq: None,
                    },
                },
            ),
            make(
                2,
                Event::Error {
                    payload: moros_core::events::ErrorPayload {
                        kind: "run".into(),
                        message: "boom".into(),
                        recoverable: false,
                        status: None,
                        error_type: None,
                    },
                },
            ),
        ];
        let trace = build_trace(&events);
        let turns = trace.as_array().unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["prompt"], "hello");
        assert_eq!(turns[0]["steps"].as_array().unwrap().len(), 1);
        assert_eq!(turns[0]["steps"][0]["kind"], "error");
    }
}
