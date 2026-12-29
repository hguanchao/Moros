use super::*;

impl SessionService {
    /// 设置或取消会话的计划模式。开启时记录当前事件流最后序号（`planSinceSeq`），
    /// 若该会话有进行中的 Spec 则拒绝；关闭时仅移除登记并返回成功。
    pub fn set_session_plan(
        &self,
        session: &Session,
        enabled: bool,
    ) -> Result<(), SessionServiceError> {
        let session_id = &session.meta().id;
        let mut overlays = lock_unpoisoned(&self.overlays);
        if enabled {
            if overlays.specs.contains_key(session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Leave the spec before entering plan mode".to_owned(),
                ));
            }
            overlays
                .plans
                .insert(session_id.clone(), session.events().last_seq());
        } else {
            overlays.plans.remove(session_id);
        }
        Ok(())
    }

    /// 会话当前是否处于计划模式。
    pub fn is_session_plan(&self, session: &Session) -> bool {
        lock_unpoisoned(&self.overlays)
            .plans
            .contains_key(&session.meta().id)
    }

    /// 进入计划模式时的事件流最后序号，用于只接受进入后的计划提交。
    pub fn plan_since_seq(&self, session: &Session) -> Option<u64> {
        lock_unpoisoned(&self.overlays)
            .plans
            .get(&session.meta().id)
            .copied()
    }

    /// 批准当前待批准计划：取进入计划模式后的最后一次 `plan` 工具提交，写成
    /// Markdown 落盘、追加 `plan.approved` 事件并退出计划模式；写盘与追加都成功
    /// 才清除状态，失败保留计划模式可重试。运行中或并发管理操作时拒绝或串行等待。
    pub async fn approve_plan(
        &self,
        session: &mut Session,
    ) -> Result<ApprovePlanResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if !lock_unpoisoned(&self.overlays)
            .plans
            .contains_key(&session_id)
        {
            return Err(SessionServiceError::PlanSpec(
                "No plan is in progress".to_owned(),
            ));
        }
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        let since_seq = lock_unpoisoned(&self.overlays)
            .plans
            .get(&session_id)
            .copied()
            .ok_or_else(|| SessionServiceError::PlanSpec("No plan is in progress".to_owned()))?;
        let result = self
            .with_session_lease(session, false, async |current| {
                let events = current.events().load().await?;
                let submission =
                    latest_plan_submission(events.as_slice(), since_seq).ok_or_else(|| {
                        SessionServiceError::PlanSpec(
                            "Nothing has been submitted for approval yet".to_owned(),
                        )
                    })?;
                let stem = plan_file_stem(&submission.text, submission.seq);
                write_plan_document(
                    Path::new(&current.meta().project_root),
                    &stem,
                    &submission.text,
                )
                .await
                .map_err(SessionServiceError::PlanSpec)?;
                let path = plan_relative_path(&stem);
                current
                    .append(
                        NewEvent::new(Event::PlanApproved {
                            payload: PlanApprovedPayload {
                                tool_call_id: submission.tool_call_id.clone(),
                                path: path.clone(),
                            },
                        })
                        .with_corr(submission.tool_call_id.clone()),
                    )
                    .await?;
                Ok(ApprovePlanResult {
                    prompt: plan_implementation_prompt(&path, &submission.text),
                    path,
                })
            })
            .await?;
        lock_unpoisoned(&self.overlays).plans.remove(&session_id);
        Ok(result)
    }

    /// 为会话启动一个新的 Spec：分配唯一 slug、创建规格目录并登记 `requirements` 阶段。
    /// 计划模式开启或已有进行中 Spec 时拒绝，不写事件流。
    pub async fn start_spec(
        &self,
        session: &Session,
        goal: &str,
    ) -> Result<StartSpecResult, SessionServiceError> {
        if goal.trim().is_empty() {
            return Err(SessionServiceError::PlanSpec(
                "Spec goal is required".to_owned(),
            ));
        }
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.plans.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Exit plan mode before starting a spec".to_owned(),
                ));
            }
            if overlays.specs.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "A spec is already in progress; leave it first".to_owned(),
                ));
            }
        }
        let project_root = Path::new(&session.meta().project_root);
        let slug = allocate_spec_slug(project_root, goal)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        ensure_spec_directory(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        lock_unpoisoned(&self.overlays).specs.insert(
            session_id,
            ActiveSpec {
                slug: slug.clone(),
                stage: SpecStage::Requirements,
            },
        );
        Ok(StartSpecResult { slug })
    }

    /// 恢复已有 Spec：从磁盘三份文档推断进度；`implementation` 阶段直接返回实现指令且
    /// 不建立叠加层状态，其余阶段登记为进行中状态并返回对应阶段指令。
    pub async fn resume_spec(
        &self,
        session: &Session,
        name: &str,
    ) -> Result<ResumeSpecResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        {
            let overlays = lock_unpoisoned(&self.overlays);
            if overlays.plans.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "Exit plan mode before resuming a spec".to_owned(),
                ));
            }
            if overlays.specs.contains_key(&session_id) {
                return Err(SessionServiceError::PlanSpec(
                    "A spec is already in progress; leave it first".to_owned(),
                ));
            }
        }
        let slug = assert_spec_slug(name).map_err(SessionServiceError::PlanSpec)?;
        let project_root = Path::new(&session.meta().project_root);
        if !spec_exists(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?
        {
            return Err(SessionServiceError::PlanSpec(format!(
                "Unknown spec: {slug}"
            )));
        }
        let stage = infer_spec_progress(project_root, &slug)
            .await
            .map_err(SessionServiceError::PlanSpec)?;
        let active_stage = match stage {
            SpecProgress::Requirements => SpecStage::Requirements,
            SpecProgress::Design => SpecStage::Design,
            SpecProgress::Tasks => SpecStage::Tasks,
            SpecProgress::Implementation => {
                return Ok(ResumeSpecResult {
                    slug: slug.clone(),
                    stage,
                    prompt: spec_implementation_prompt(&slug),
                });
            }
        };
        let prompt = spec_stage_prompt(&slug, active_stage);
        lock_unpoisoned(&self.overlays).specs.insert(
            session_id,
            ActiveSpec {
                slug: slug.clone(),
                stage: active_stage,
            },
        );
        Ok(ResumeSpecResult {
            slug,
            stage,
            prompt,
        })
    }

    /// 离开发起中的 Spec 叠加层状态，返回此前是否存在。
    pub fn leave_spec(&self, session: &Session) -> bool {
        lock_unpoisoned(&self.overlays)
            .specs
            .remove(&session.meta().id)
            .is_some()
    }

    /// 取会话当前进行中的 Spec 状态副本；未处于 Spec 工作流时为 `None`。
    pub fn get_active_spec(&self, session: &Session) -> Option<ActiveSpec> {
        lock_unpoisoned(&self.overlays)
            .specs
            .get(&session.meta().id)
            .cloned()
    }

    /// 批准当前 Spec 阶段：取事件流里该阶段最后一次 `spec` 工具提交，原子写入
    /// `<slug>/<stage>.md`；写盘成功后推进到下一阶段或关闭叠加层并返回实现指令。
    /// 写盘失败时阶段不动，可直接重试；与运行及管理写操作互斥。
    pub async fn approve_spec_stage(
        &self,
        session: &mut Session,
    ) -> Result<ApproveSpecStageResult, SessionServiceError> {
        let session_id = session.meta().id.clone();
        if !lock_unpoisoned(&self.overlays)
            .specs
            .contains_key(&session_id)
        {
            return Err(SessionServiceError::PlanSpec(
                "No spec is in progress".to_owned(),
            ));
        }
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        let active = lock_unpoisoned(&self.overlays)
            .specs
            .get(&session_id)
            .cloned()
            .ok_or_else(|| SessionServiceError::PlanSpec("No spec is in progress".to_owned()))?;
        let (result, next) = self
            .with_session_lease(session, false, async |current| {
                let events = current.events().load().await?;
                let content =
                    latest_spec_submission(events.as_slice(), active.stage).ok_or_else(|| {
                        SessionServiceError::PlanSpec(format!(
                            "Nothing has been submitted for the {} stage yet",
                            active.stage.as_str()
                        ))
                    })?;
                write_spec_document(
                    Path::new(&current.meta().project_root),
                    &active.slug,
                    active.stage,
                    &content,
                )
                .await
                .map_err(SessionServiceError::PlanSpec)?;
                let next = next_spec_stage(active.stage);
                let result = match next {
                    Some(stage) => ApproveSpecStageResult {
                        slug: active.slug.clone(),
                        next_stage: SpecProgress::from(stage),
                        prompt: spec_stage_prompt(&active.slug, stage),
                    },
                    None => ApproveSpecStageResult {
                        slug: active.slug.clone(),
                        next_stage: SpecProgress::Implementation,
                        prompt: spec_implementation_prompt(&active.slug),
                    },
                };
                Ok((result, next))
            })
            .await?;
        let mut overlays = lock_unpoisoned(&self.overlays);
        if overlays.specs.get(&session_id) == Some(&active) {
            match next {
                Some(stage) => {
                    overlays.specs.insert(
                        session_id,
                        ActiveSpec {
                            slug: active.slug,
                            stage,
                        },
                    );
                }
                None => {
                    overlays.specs.remove(&session_id);
                }
            }
        }
        Ok(result)
    }
}
