use super::*;

impl ToolPipeline {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn approve_if_required(
        &self,
        tool: &Arc<dyn Tool>,
        args: &Map<String, Value>,
        access: AccessDecision,
        risk: RiskAssessment,
        command: Option<&str>,
        corr: &str,
        signal: Option<CancellationToken>,
        approval_mode: ApprovalMode,
    ) -> Result<ApprovalOutcome, String> {
        let id = Uuid::new_v4().to_string();
        if access != AccessDecision::Approve {
            return Ok(ApprovalOutcome {
                approved: access == AccessDecision::Allow,
                message: "Tool access denied".to_owned(),
                snapshot_id: id,
            });
        }
        if approval_mode == ApprovalMode::Yolo {
            return Ok(ApprovalOutcome {
                approved: true,
                message: String::new(),
                snapshot_id: id,
            });
        }
        if approval_mode == ApprovalMode::Auto && is_auto_approved(risk.level) {
            self.append(
                Some(corr),
                Event::ApprovalGranted {
                    payload: ApprovalGrantedPayload {
                        id: Some(id.clone()),
                        tool: tool.name().to_owned(),
                        automatic: Some(true),
                        session_approved: None,
                        reviewed: None,
                        risk: Some(risk.level),
                        decision_ms: 0,
                    },
                },
            )
            .await?;
            return Ok(ApprovalOutcome {
                approved: true,
                message: String::new(),
                snapshot_id: id,
            });
        }

        let mut review_note: Option<String> = None;
        if approval_mode == ApprovalMode::Auto
            && let Some(reviewer) = &self.options.review_command
        {
            let verdict = self
                .review(
                    reviewer,
                    tool.name(),
                    command,
                    args,
                    risk,
                    corr,
                    signal.clone(),
                )
                .await?;
            if verdict.decision == ReviewDecision::Allow {
                self.append(
                    Some(corr),
                    Event::ApprovalGranted {
                        payload: ApprovalGrantedPayload {
                            id: Some(id.clone()),
                            tool: tool.name().to_owned(),
                            automatic: Some(true),
                            session_approved: None,
                            reviewed: Some(true),
                            risk: Some(risk.level),
                            decision_ms: 0,
                        },
                    },
                )
                .await?;
                return Ok(ApprovalOutcome {
                    approved: true,
                    message: String::new(),
                    snapshot_id: id,
                });
            }
            review_note = Some(verdict.reason);
        }

        let scope_key = approval_scope(tool.name(), &Value::Object(args.clone())).key;
        if self.is_session_approved(&scope_key) {
            self.append(
                Some(corr),
                Event::ApprovalGranted {
                    payload: ApprovalGrantedPayload {
                        id: Some(id.clone()),
                        tool: tool.name().to_owned(),
                        automatic: Some(true),
                        session_approved: Some(true),
                        reviewed: None,
                        risk: Some(risk.level),
                        decision_ms: 0,
                    },
                },
            )
            .await?;
            return Ok(ApprovalOutcome {
                approved: true,
                message: String::new(),
                snapshot_id: id,
            });
        }

        let base_reason = format!(
            "Tool requires approval: {} ({} risk · {})",
            tool.name(),
            risk_label(risk.level),
            risk.rule
        );
        let reason = match &review_note {
            Some(note) => format!("{base_reason}; reviewer: {note}"),
            None => base_reason,
        };
        let request = ApprovalRequest {
            id: id.clone(),
            tool: tool.name().to_owned(),
            args: redact_arguments(&Value::Object(args.clone()), ""),
            reason,
            risk: risk.level,
        };
        self.append(
            Some(corr),
            Event::ApprovalRequested {
                payload: ApprovalRequestedPayload {
                    id: request.id.clone(),
                    tool: request.tool.clone(),
                    args: request.args.clone(),
                    reason: request.reason.clone(),
                    risk: Some(request.risk),
                },
            },
        )
        .await?;

        let started_at = self.now();
        let decision = request_approval_with_timeout(
            self.options.request_approval.as_ref(),
            &self.options.session_id,
            request,
            signal,
        )
        .await;
        let session_approved = decision == ApprovalDecision::AllowSession;
        if session_approved {
            self.mark_session_approved(scope_key);
        }
        let approved = session_approved || decision == ApprovalDecision::Allow;
        let decision_ms = self.now().saturating_sub(started_at);
        if approved {
            self.append(
                Some(corr),
                Event::ApprovalGranted {
                    payload: ApprovalGrantedPayload {
                        id: Some(id.clone()),
                        tool: tool.name().to_owned(),
                        automatic: None,
                        session_approved: session_approved.then_some(true),
                        reviewed: None,
                        risk: Some(risk.level),
                        decision_ms,
                    },
                },
            )
            .await?;
        } else {
            self.append(
                Some(corr),
                Event::ApprovalDenied {
                    payload: ApprovalDeniedPayload {
                        id: id.clone(),
                        tool: tool.name().to_owned(),
                        risk: Some(risk.level),
                        decision_ms,
                    },
                },
            )
            .await?;
        }
        Ok(ApprovalOutcome {
            approved,
            message: format!("Approval denied for {}", tool.name()),
            snapshot_id: id,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn review(
        &self,
        reviewer: &CommandReviewer,
        tool: &str,
        command: Option<&str>,
        args: &Map<String, Value>,
        risk: RiskAssessment,
        corr: &str,
        signal: Option<CancellationToken>,
    ) -> Result<ReviewVerdict, String> {
        let started_at = self.now();
        let request = ReviewRequest {
            tool: tool.to_owned(),
            command: command.unwrap_or_default().to_owned(),
            risk,
            args: Some(Value::Object(args.clone())),
        };
        let verdict = reviewer(request, signal).await;
        let latency_ms = self.now().saturating_sub(started_at);
        self.append(
            Some(corr),
            Event::ApprovalReviewed {
                payload: ApprovalReviewedPayload {
                    tool: tool.to_owned(),
                    risk: risk.level,
                    decision: verdict.decision,
                    reason: verdict.reason.clone(),
                    model: verdict.model.clone(),
                    latency_ms: Some(latency_ms),
                },
            },
        )
        .await?;
        Ok(verdict)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn failure(
        &self,
        tool_name: &str,
        kind: &str,
        message: String,
        corr: &str,
        event_type: FailureEvent,
        command: Option<String>,
        tool_call_id: &str,
    ) -> Result<PipelineResult, String> {
        if event_type == FailureEvent::LimitBlocked {
            let rule = if kind == "denylist" {
                LimitRule::Denylist
            } else {
                LimitRule::RateLimit
            };
            self.append(
                Some(corr),
                Event::LimitBlocked {
                    payload: LimitBlockedPayload {
                        rule: Some(rule),
                        kind: Some(kind.to_owned()),
                        message: Some(message.clone()),
                        command,
                    },
                },
            )
            .await?;
        }
        self.append(
            Some(corr),
            Event::ToolResult {
                payload: ToolResultPayload {
                    tool: tool_name.to_owned(),
                    result: message.clone(),
                    is_error: true,
                    tool_call_id: tool_call_id.to_owned(),
                    elapsed_ms: Some(0),
                    spill_path: None,
                    truncated: None,
                    images: None,
                },
            },
        )
        .await?;
        Ok(PipelineResult {
            content: message,
            is_error: true,
            ..PipelineResult::default()
        })
    }

    /// 回滚最近一次写入步骤（读取最后一条非 `Before` 快照记录）。
    pub async fn rollback_step(&self, dry_run: bool) -> Result<RollbackPlan, String> {
        let records = self
            .options
            .snapshots
            .read_records(&self.options.session_id)
            .await?;
        let Some(record) = records
            .iter()
            .rev()
            .find(|record| record.phase != SnapshotPhase::Before)
        else {
            return Ok(RollbackPlan::default());
        };
        let entries = record
            .files
            .iter()
            .map(|file| RollbackEntry {
                path: file.path.clone(),
                target: file.before.clone(),
                current: file.after.clone(),
            })
            .collect::<Vec<_>>();
        self.rollback(&entries, RollbackScope::Step, dry_run).await
    }

    /// 按快照记录 id 恢复检查点；不存在时报错。
    pub async fn restore_checkpoint(
        &self,
        id: &str,
        dry_run: bool,
    ) -> Result<CheckpointRestore, String> {
        let records = self
            .options
            .snapshots
            .read_records(&self.options.session_id)
            .await?;
        // 真实快照记录的 Before/After 共享同一 id；优先取非 Before 记录，
        // 否则会拿 Before 的 `after: None` 当期望当前状态，导致恢复必冲突。
        let Some(record) = records
            .iter()
            .rev()
            .find(|record| record.id == id && record.phase != SnapshotPhase::Before)
            .or_else(|| records.iter().rev().find(|record| record.id == id))
        else {
            return Err(format!("Checkpoint {id} does not exist"));
        };
        let entries = record
            .files
            .iter()
            .map(|file| RollbackEntry {
                path: file.path.clone(),
                target: file.before.clone(),
                current: file.after.clone(),
            })
            .collect::<Vec<_>>();
        let plan = self
            .rollback(&entries, RollbackScope::Checkpoint, dry_run)
            .await?;
        Ok(CheckpointRestore {
            restored: plan.restored,
            removed: plan.removed,
        })
    }

    /// 回滚整个任务：每条路径取首次出现的 `Before` 快照，回到任务开始前。
    ///
    /// 冲突预检的“期望当前状态”取该路径最后一条 `After`/`Rollback` 记录的 `after`
    /// （从未写入后记录时取初始 `before`）。原 TS 直接传 `current: null`，会让任何已存在的
    /// 被改文件都被判成冲突，导致任务级回滚实际不可用；这里独立修正为按最新落盘状态预检。
    pub async fn rollback_task(&self, dry_run: bool) -> Result<RollbackPlan, String> {
        let records = self
            .options
            .snapshots
            .read_records(&self.options.session_id)
            .await?;
        let mut entries: Vec<RollbackEntry> = Vec::new();
        let mut index_by_path: HashMap<String, usize> = HashMap::new();
        for record in &records {
            if record.phase == SnapshotPhase::Before {
                for file in &record.files {
                    if !index_by_path.contains_key(&file.path) {
                        index_by_path.insert(file.path.clone(), entries.len());
                        entries.push(RollbackEntry {
                            path: file.path.clone(),
                            target: file.before.clone(),
                            current: file.before.clone(),
                        });
                    }
                }
            } else {
                for file in &record.files {
                    if let Some(index) = index_by_path.get(&file.path) {
                        entries[*index].current = file.after.clone();
                    }
                }
            }
        }
        self.rollback(&entries, RollbackScope::Task, dry_run).await
    }

    pub(super) async fn rollback(
        &self,
        entries: &[RollbackEntry],
        scope: RollbackScope,
        dry_run: bool,
    ) -> Result<RollbackPlan, String> {
        let roots = self.effective_roots();
        let mut prepared = Vec::with_capacity(entries.len());
        let mut conflicts = Vec::new();
        for entry in entries {
            match self.prepare_rollback_entry(&roots, entry).await {
                Ok((item, conflict)) => {
                    if conflict {
                        conflicts.push(entry.path.clone());
                    }
                    prepared.push(item);
                }
                Err(error) => {
                    cleanup_rollback_temporaries(&prepared).await;
                    return Err(error);
                }
            }
        }
        if !conflicts.is_empty() {
            cleanup_rollback_temporaries(&prepared).await;
            return Err(format!("Rollback conflicts: {}", conflicts.join(", ")));
        }
        let plan = RollbackPlan {
            files: entries.iter().map(|entry| entry.path.clone()).collect(),
            restored: entries
                .iter()
                .filter(|entry| entry.target.is_some())
                .count(),
            removed: entries
                .iter()
                .filter(|entry| entry.target.is_none())
                .count(),
        };
        if dry_run {
            cleanup_rollback_temporaries(&prepared).await;
            return Ok(plan);
        }

        let rollback_snapshot_id = Uuid::new_v4().to_string();
        let mut inverse_files = Vec::with_capacity(prepared.len());
        let execute_result: Result<(), String> = async {
            for item in &prepared {
                if item.entry.target.is_none() {
                    match fs::remove_file(&item.path).await {
                        Ok(()) => {}
                        Err(error) if is_missing_path(&error) => {}
                        Err(error) => return Err(error.to_string()),
                    }
                } else if let Some(temporary) = &item.temporary {
                    fs::rename(temporary, &item.path)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                let op = if item.current.is_none() {
                    FileChangeOp::Create
                } else if item.entry.target.is_none() {
                    FileChangeOp::Delete
                } else {
                    FileChangeOp::Modify
                };
                inverse_files.push(SnapshotFile {
                    path: item.entry.path.clone(),
                    op,
                    before: item.current.clone(),
                    after: item.entry.target.clone(),
                });
                self.append(
                    None,
                    Event::FileChanged {
                        payload: FileChangedPayload {
                            path: item.entry.path.clone(),
                            op,
                            before: item.current.clone(),
                            after: item.entry.target.clone(),
                            snapshot_id: rollback_snapshot_id.clone(),
                        },
                    },
                )
                .await?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = execute_result {
            cleanup_rollback_temporaries(&prepared).await;
            return Err(error);
        }

        if !inverse_files.is_empty() {
            self.options
                .snapshots
                .append_record(
                    &self.options.session_id,
                    SnapshotRecord {
                        id: rollback_snapshot_id,
                        phase: SnapshotPhase::Rollback,
                        seq: self.options.events.last_seq(),
                        files: inverse_files,
                        ts: None,
                    },
                )
                .await?;
        }
        self.append(
            None,
            Event::RollbackDone {
                payload: RollbackDonePayload {
                    scope,
                    files: plan.files.clone(),
                },
            },
        )
        .await?;
        Ok(plan)
    }

    pub(super) async fn prepare_rollback_entry(
        &self,
        roots: &[PathBuf],
        entry: &RollbackEntry,
    ) -> Result<(PreparedRollback, bool), String> {
        let target = match &entry.target {
            Some(hash) => Some(self.options.snapshots.get(hash).await?),
            None => None,
        };
        let relative = unqualify_workspace_path(roots, &entry.path, PathPlatform::host())
            .map_err(|error| error.message)?;
        let absolute = resolve_sandbox_path(
            roots,
            &relative,
            &PathSandboxOptions {
                allow_missing_leaf: true,
                ..PathSandboxOptions::default()
            },
        )
        .await
        .map_err(|error| error.message)?;
        let path = PathBuf::from(absolute);
        let current = match fs::read(&path).await {
            Ok(bytes) => Some(self.options.snapshots.put(&bytes).await?),
            Err(error) if is_missing_path(&error) => None,
            Err(error) => return Err(error.to_string()),
        };
        let conflict = current != entry.current;
        let temporary = match &target {
            Some(bytes) => Some(stage_rollback_file(&path, bytes).await?),
            None => None,
        };
        Ok((
            PreparedRollback {
                entry: entry.clone(),
                path,
                temporary,
                current,
            },
            conflict,
        ))
    }
}
