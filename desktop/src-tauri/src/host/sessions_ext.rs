//! 会话生命周期、控制选项、检查点、规格/计划、技能、信任与诊断命令的宿主实现。

use std::path::{Path, PathBuf};

use moros_core::config::model_discovery::TestModelRequest;
use moros_core::config::schema::{ProviderApi, ReasoningEffort};
use moros_core::harness::ApprovalMode;
use moros_core::services::session::ReviewSessionOptions;
use moros_core::session::{CreateSessionOptions, Session};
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

    async fn set_workspace_scope(&self, root: String, roots: Vec<String>) {
        self.switch_workspace(root, roots).await;
    }

    /// 当前会话的 UI 投影；不改变 Core 状态。
    pub async fn session_view(&self, session: &Session) -> Result<Value, RpcError> {
        let meta = session.meta();
        let model = self
            .service
            .get_selected_model(session)
            .await
            .map_err(error_text)?;
        let effort = self
            .service
            .get_selected_effort(session)
            .unwrap_or(ReasoningEffort::Off);
        let approval = self.service.get_selected_approval(session);
        let plan = self.service.is_session_plan(session);
        let plan_since = self.service.plan_since_seq(session);
        let spec = self
            .service
            .get_active_spec(session)
            .map(|spec| json!({ "slug": spec.slug, "stage": spec.stage.as_str() }));
        let metrics = self
            .service
            .get_session_metrics(session)
            .await
            .map_err(error_text)?;
        let live = self.chat.live_state(&meta.id);
        let queued = self.chat.queued_count(&meta.id);
        let mut object = Map::new();
        object.insert(
            "meta".into(),
            serde_json::to_value(meta).map_err(|e| RpcError::new(e.to_string()))?,
        );
        object.insert("readOnly".into(), json!(false));
        object.insert("running".into(), json!(self.chat.is_running(&meta.id)));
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
            if let Some(dir) = workspace_root {
                let _ = tokio::fs::remove_dir(dir).await;
            }
            return Err(error);
        }
        self.set_active_session(&id).await;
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
        self.set_workspace_scope(root.clone(), roots.clone()).await;
        self.remember_project(&root, &roots).await;
        self.set_active_session(&meta.id).await;
        if let Err(error) = self.service.acquire_session_lease(&session, false).await {
            // 另一个窗口持有时仍返回只读上下文，不改变会话内容。
            eprintln!("[moros] Could not acquire session lease: {error}");
        }
        self.push_context(&session).await;
        let view = self.session_view(&session).await?;
        let project = self.project_snapshot().await?;
        Ok(json!({ "project": project, "session": view }))
    }

    pub async fn sessions_rename(&self, id: &str, title: &str) -> Result<(), RpcError> {
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        self.service
            .rename_session(&mut session, title)
            .await
            .map_err(error_text)?;
        self.emit(PushMessage::SessionsChanged);
        Ok(())
    }

    pub async fn sessions_archive(&self, id: &str, archived: bool) -> Result<(), RpcError> {
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        self.service
            .archive_session(&mut session, archived)
            .await
            .map_err(error_text)?;
        if archived
            && self.workspace.lock().await.current_session.as_deref()
                == Some(session.meta().id.as_str())
        {
            self.workspace.lock().await.current_session = None;
        }
        self.emit(PushMessage::SessionsChanged);
        Ok(())
    }

    pub async fn sessions_delete(&self, ids: &[String]) -> Result<Value, RpcError> {
        let result = self.service.delete_sessions(ids, false).await;
        let active = self.workspace.lock().await.current_session.clone();
        if active
            .as_deref()
            .is_some_and(|id| result.deleted.iter().any(|item| item == id))
        {
            self.workspace.lock().await.current_session = None;
        }
        self.emit(PushMessage::SessionsChanged);
        Ok(json!({
            "deleted": result.deleted,
            "failed": result.failed.into_iter().map(|failure| json!({ "id": failure.id, "error": failure.error })).collect::<Vec<_>>(),
        }))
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
        self.emit(PushMessage::SessionsChanged);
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
        self.emit(PushMessage::SessionsChanged);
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
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        let result = self
            .service
            .fork_session(&mut session, upto_seq)
            .await
            .map_err(error_text)?;
        self.emit(PushMessage::SessionsChanged);
        self.session_view(&result.session).await
    }

    pub async fn sessions_export(&self, id: &str) -> Result<Option<Value>, RpcError> {
        let session = self.service.open_session(id).await.map_err(error_text)?;
        let result = self
            .service
            .export_session(&session, None, false)
            .await
            .map_err(error_text)?;
        serde_json::to_value(result)
            .map(Some)
            .map_err(|error| RpcError::new(error.to_string()))
    }

    pub async fn sessions_open_workspace(&self, id: &str) -> Result<(), RpcError> {
        let session = self.service.open_session(id).await.map_err(error_text)?;
        let meta = session.meta();
        let root = meta
            .workspace_root
            .clone()
            .unwrap_or_else(|| meta.project_root.clone());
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
        self.service
            .rollback_step(&mut session, false)
            .await
            .map_err(error_text)?;
        self.emit(PushMessage::SessionsChanged);
        Ok(())
    }

    pub async fn sessions_rollback_task(&self) -> Result<(), RpcError> {
        let mut session = self.current_session().await?;
        self.service
            .rollback_task(&mut session, false)
            .await
            .map_err(error_text)?;
        self.emit(PushMessage::SessionsChanged);
        Ok(())
    }

    pub async fn sessions_restore(&self, id: &str) -> Result<Value, RpcError> {
        let mut session = self.service.open_session(id).await.map_err(error_text)?;
        let checkpoint = self
            .service
            .latest_checkpoint(&session)
            .await
            .map_err(error_text)?
            .ok_or_else(|| RpcError::new("No checkpoint is available"))?;
        let restored = self
            .service
            .restore_checkpoint(&mut session, &checkpoint.id, false)
            .await
            .map_err(error_text)?;
        Ok(json!({ "restored": restored.restored, "removed": restored.removed }))
    }

    pub async fn sessions_compact(&self) -> Result<Value, RpcError> {
        let mut session = self.current_session().await?;
        let result = self
            .service
            .compact_session(&mut session, None)
            .await
            .map_err(error_text)?;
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

    pub async fn session_select_model(&self, provider: &str, model: &str) -> Result<(), RpcError> {
        let session = self.current_session().await?;
        self.service
            .select_model(&session, provider, model)
            .await
            .map_err(error_text)?;
        self.emit_session_view(&session).await;
        Ok(())
    }

    pub async fn session_select_effort(&self, effort: &str) -> Result<(), RpcError> {
        let effort = parse_effort(effort)?;
        let session = self.current_session().await?;
        self.service.select_effort(&session, effort);
        self.emit_session_view(&session).await;
        Ok(())
    }

    pub async fn session_select_approval(&self, mode: &str) -> Result<(), RpcError> {
        let mode = parse_approval(mode)?;
        let session = self.current_session().await?;
        self.service.set_session_approval(&session, mode);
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

    pub async fn skill_upsert(
        &self,
        draft: &Value,
        path: Option<&str>,
    ) -> Result<SkillSummary, RpcError> {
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
