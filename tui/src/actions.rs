use super::*;

pub(super) async fn process_action(
    service: &Service,
    session: &mut Session,
    app: &mut App,
    shared: &Arc<Shared>,
    tx: &mpsc::Sender<RuntimeEvent>,
    action: Action,
) -> Result<bool, String> {
    let mut resubscribe = false;
    match action {
        Action::None => {}
        Action::Quit => {}
        Action::PluginCommand { name, args } => {
            app.start_turn_without_history(format!("/{name}"));
            app.status
                .set(crate::app::copy::command_running(&name), None);
            match run_plugin_command(service, session, app, &name, &args).await {
                Ok(PluginOutcome::Lines(lines)) => {
                    if let Some(turn) = app.active_turn_mut() {
                        for line in lines {
                            turn.response.push(TranscriptLine::Plain(line));
                        }
                        turn.outcome = crate::app::transcript::TurnOutcome::Done;
                    }
                    app.status.clear();
                    crate::app::notify::notify(app, &crate::app::notify::command_finished(&name));
                }
                Ok(PluginOutcome::Switched) => {
                    resubscribe = true;
                    crate::app::notify::notify(app, &crate::app::notify::command_finished(&name));
                }
                Err(error) => {
                    if let Some(turn) = app.active_turn_mut() {
                        turn.response.push(TranscriptLine::Note {
                            text: format!("Error: {error}"),
                            kind: crate::app::transcript::NoteKind::Error,
                        });
                        turn.outcome = crate::app::transcript::TurnOutcome::Error;
                    }
                    app.status.clear();
                    app.toast.error(crate::app::copy::ERROR);
                    crate::app::notify::notify(app, &crate::app::notify::command_failed(&name));
                }
            }
        }
        Action::Submit { prompt, images, .. } => {
            app.input.record_history(&prompt);
            app.pending_prompt = Some(prompt);
            app.pending_turn_images = images
                .into_iter()
                .map(|item| (*item.image).clone())
                .collect();
        }
        Action::DrainQueue => {
            let _ = app.start_next_queued();
        }
        Action::ReadClipboard => {
            if let Some(action) = attach_clipboard(app, service).await {
                run_menu_action(service, session, app, action).await;
            }
        }
        Action::AttachImage { source, at } => attach_image(app, service, &source, at).await,
        Action::ResolveApproval(decision) => resolve_approval(shared, decision),
        Action::ResolveQuestion(outcome) => {
            let state = app.pending_question.take();
            resolve_question(shared, state.as_ref(), outcome);
        }
        Action::RefreshModels => refresh_models(service, app, session).await,
        Action::OpenEffortMenu => open_effort_menu(app).await,
        Action::RefreshSessions => refresh_sessions(service, app).await,
        Action::RefreshFiles => {
            app.workspace_files = crate::app::menus::collect_workspace_files(&app.project_root);
        }
        Action::SelectModel { provider, model } => {
            match service.select_model(session, &provider, &model).await {
                Ok(()) => {
                    let catalog = service
                        .list_models(Some(app.project_root.as_path()))
                        .await
                        .ok();
                    let choice = SelectedModel {
                        provider: provider.clone(),
                        model: model.clone(),
                    };
                    apply_model_choice(app, catalog.as_ref(), Some(&choice));
                    app.toast
                        .notice(crate::app::copy::model_switched(&app.model_label));
                    if let Err(error) = service.set_default_model(&provider, &model).await {
                        app.toast
                            .error(format!("Could not save the model default: {error}"));
                    }
                }
                Err(error) => {
                    app.command_note(
                        "/model",
                        format!("Error: model switch failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    );
                    app.toast.error("Error: model switch failed");
                }
            }
        }
        Action::ModelCommand(target) => {
            let target = target.trim().to_owned();
            if target.is_empty() {
                refresh_models(service, app, session).await;
                return Ok(false);
            }
            let catalog = service.list_models(Some(app.project_root.as_path())).await;
            match catalog {
                Ok(catalog) => {
                    let mut found: Option<(String, String)> = None;
                    let mut count = 0usize;
                    for provider in &catalog.providers {
                        for model in &provider.models {
                            count += 1;
                            if format!("{}/{}", provider.name, model.id) == target {
                                found = Some((provider.name.clone(), model.id.clone()));
                            }
                        }
                    }
                    if let Some((provider, model)) = found {
                        match service.select_model(session, &provider, &model).await {
                            Ok(()) => {
                                let choice = SelectedModel {
                                    provider: provider.clone(),
                                    model: model.clone(),
                                };
                                apply_model_choice(app, Some(&catalog), Some(&choice));
                                app.toast
                                    .notice(crate::app::copy::model_switched(&app.model_label));
                                if let Err(error) =
                                    service.set_default_model(&provider, &model).await
                                {
                                    app.toast.error(format!(
                                        "Could not save the model default: {error}"
                                    ));
                                }
                            }
                            Err(error) => {
                                app.command_note(
                                    "/model",
                                    format!("Error: model switch failed · {error}"),
                                    crate::app::transcript::NoteKind::Error,
                                );
                                app.toast.error("Error: model switch failed");
                            }
                        }
                    } else {
                        let message = if count == 0 {
                            crate::app::copy::NO_MODELS.to_owned()
                        } else {
                            crate::app::copy::unknown_model(&target)
                        };
                        app.command_note(
                            "/model",
                            message,
                            crate::app::transcript::NoteKind::Error,
                        );
                    }
                }
                Err(error) => app.command_note(
                    "/model",
                    format!("Error: model switch failed · {error}"),
                    crate::app::transcript::NoteKind::Error,
                ),
            }
        }
        Action::SelectEffort(level) => {
            let effort = parse_effort(&level);
            service.select_effort(session, effort);
            app.effort = level.clone();
            app.info.effort = level.clone();
            app.toast.notice(crate::app::copy::effort_set(&level));
            if let Err(error) = service.set_default_effort(effort).await {
                app.toast.error(format!(
                    "Could not save the reasoning effort default: {error}"
                ));
            }
        }
        Action::EffortCommand(target) => {
            let target = target.trim().to_owned();
            if target.is_empty() {
                open_effort_menu(app).await;
            } else if crate::app::copy::THINKING_LEVELS.contains(&target.as_str()) {
                let effort = parse_effort(&target);
                service.select_effort(session, effort);
                app.effort = target.clone();
                app.info.effort = target.clone();
                app.toast.notice(crate::app::copy::effort_set(&target));
                if let Err(error) = service.set_default_effort(effort).await {
                    app.toast.error(format!(
                        "Could not save the reasoning effort default: {error}"
                    ));
                }
            } else {
                let message =
                    crate::app::copy::unknown_effort(&target, crate::app::copy::THINKING_LEVELS);
                app.command_note("/effort", message, crate::app::transcript::NoteKind::Error);
            }
        }
        Action::SetApproval(mode) => {
            service.set_session_approval(session, mode);
            app.approval_mode = mode;
            app.info.approval = Some(mode);
        }
        Action::Pause => {
            if app.paused {
                let _ = service.resume_session(&app.session_id);
                app.paused = false;
                app.status.clear();
            } else {
                let _ = service.pause_session(&app.session_id);
                app.paused = true;
                if app.running {
                    app.status
                        .set_turn_tone(crate::app::copy::PAUSED, Some(StatusTone::Notice));
                } else {
                    app.status
                        .set(crate::app::copy::PAUSED, Some(StatusTone::Notice));
                }
            }
        }
        Action::Abort | Action::AbortAndSend => {
            resolve_approval(shared, ApprovalDecision::Deny);
            let _ = service.abort_session(&app.session_id, None);
        }
        Action::Rollback => match service.rollback_step(session, false).await {
            Ok(plan) => {
                let summary = format!(
                    "Undid previous step · {} restored{}",
                    plan.restored,
                    if plan.removed > 0 {
                        format!(" · {} removed", plan.removed)
                    } else {
                        String::new()
                    }
                );
                app.push_note(summary, crate::app::transcript::NoteKind::Info);
                app.toast.notice("Rolled back the previous step");
            }
            Err(error) => app.toast.error(format!("Error: {error}")),
        },
        Action::Compact => {
            app.pending_compact = true;
        }
        Action::Review(args) => {
            if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/review"));
            } else if app.review_running {
                app.toast.notice(crate::app::copy::REVIEW_ALREADY_RUNNING);
            } else {
                app.review_running = true;
                app.review_started_at = Some(std::time::Instant::now());
                app.status.set_turn(crate::app::copy::REVIEWING);
                let token = CancellationToken::new();
                app.review_cancel = Some(token.clone());
                let root = app.project_root.clone();
                let service = service.clone();
                let tx_review = tx.clone();
                let progress_tx = tx.clone();
                tokio::spawn(async move {
                    let started = std::time::Instant::now();
                    let mut options = ReviewSessionOptions {
                        signal: Some(token),
                        ..Default::default()
                    };
                    options.on_text = Some(Arc::new(move |delta: &str| {
                        if let Some(line) = delta.trim().lines().rev().find(|line| !line.is_empty())
                        {
                            let _ = progress_tx.send(RuntimeEvent::ReviewProgress(line.to_owned()));
                        }
                    }));
                    match service.review_session(&root, &args, options).await {
                        Ok(result) => {
                            let stop_reason = match result.stop_reason {
                                ReviewStopReason::Done => "done",
                                ReviewStopReason::Steps => "steps",
                                ReviewStopReason::Aborted => "aborted",
                            };
                            let _ = tx_review.send(RuntimeEvent::ReviewDone {
                                report: result.report,
                                turns: result.turns,
                                stop_reason: stop_reason.to_owned(),
                                duration_ms: started.elapsed().as_millis() as u64,
                            });
                        }
                        Err(error) => {
                            let _ = tx_review.send(RuntimeEvent::ReviewFailed(error.to_string()));
                        }
                    }
                });
            }
        }
        Action::CancelReview => {
            if let Some(token) = app.review_cancel.take() {
                token.cancel();
                app.status.set_turn_tone(
                    crate::app::copy::CANCELLING_REVIEW,
                    Some(StatusTone::Notice),
                );
            }
        }
        Action::UndoCheckpoint => match service.rollback_step(session, false).await {
            Ok(plan) => {
                app.push_note(
                    format!(
                        "Restored checkpoint · {} restored{}",
                        plan.restored,
                        if plan.removed > 0 {
                            format!(" · {} removed", plan.removed)
                        } else {
                            String::new()
                        }
                    ),
                    crate::app::transcript::NoteKind::Info,
                );
                app.toast.notice("Restored checkpoint");
            }
            Err(error) => app.toast.error(format!("Error: {error}")),
        },
        Action::Export(target) => {
            if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/export"));
            } else if app.review_running {
                app.toast.notice(crate::app::copy::review_blocks("/export"));
            } else {
                app.status.set("Exporting…", None);
                let target = if target.is_empty() {
                    None
                } else {
                    Some(target.as_str())
                };
                match service.export_session(session, target, true).await {
                    Ok(result) => {
                        app.command_note(
                            "/export",
                            format!("Exported to {}", result.path),
                            crate::app::transcript::NoteKind::Info,
                        );
                        app.status.clear();
                    }
                    Err(error) => {
                        app.command_note(
                            "/export",
                            format!("Error: export failed · {error}"),
                            crate::app::transcript::NoteKind::Error,
                        );
                        app.toast.error("Export failed");
                    }
                }
            }
        }
        Action::PlanCommand(task) => {
            let task = task.trim().to_owned();
            if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/plan"));
            } else {
                let enabled = !task.is_empty() || !app.plan_mode;
                let switched = if app.plan_mode != enabled {
                    match service.set_session_plan(session, enabled) {
                        Ok(()) => {
                            app.plan_mode = enabled;
                            app.info.plan_mode = enabled;
                            true
                        }
                        Err(error) => {
                            app.toast.error(crate::app::copy::failure(
                                "plan mode switch",
                                &error.to_string(),
                            ));
                            false
                        }
                    }
                } else {
                    true
                };
                if switched {
                    if task.is_empty() {
                        app.status.clear();
                    } else {
                        app.pending_prompt = Some(task);
                    }
                }
            }
        }
        Action::SpecCommand(arg) => {
            let arg = arg.trim().to_owned();
            if arg.is_empty() {
                match app.spec_active.as_ref() {
                    Some(active) => app.toast.notice(crate::app::copy::spec_in_progress(
                        &active.slug,
                        active.stage.slug(),
                    )),
                    None => app.toast.notice(crate::app::copy::SPEC_USAGE),
                }
            } else if app.running {
                app.toast.notice(crate::app::copy::wait_for_turn("/spec"));
            } else if arg == "leave" || arg == "off" {
                leave_spec_quietly(service, session, app);
            } else if let Some(rest) = arg.strip_prefix("resume") {
                let slug = rest.trim();
                if slug.is_empty() {
                    app.toast.notice(crate::app::copy::SPEC_USAGE);
                } else {
                    match service.resume_spec(session, slug).await {
                        Ok(result) => {
                            let stage = match result.stage {
                                moros_core::specs::SpecProgress::Requirements => {
                                    SpecStage::Requirements
                                }
                                moros_core::specs::SpecProgress::Design => SpecStage::Design,
                                moros_core::specs::SpecProgress::Tasks => SpecStage::Tasks,
                                _ => SpecStage::Tasks,
                            };
                            app.spec_active = Some(SpecActive {
                                slug: result.slug,
                                stage,
                            });
                            app.info.spec = app.spec_active.clone();
                            app.pending_prompt = Some(result.prompt);
                        }
                        Err(error) => app
                            .toast
                            .error(crate::app::copy::failure("spec", &error.to_string())),
                    }
                }
            } else {
                match service.start_spec(session, &arg).await {
                    Ok(result) => {
                        app.spec_active = Some(SpecActive {
                            slug: result.slug,
                            stage: SpecStage::Requirements,
                        });
                        app.info.spec = app.spec_active.clone();
                        app.pending_prompt = Some(arg);
                    }
                    Err(error) => app
                        .toast
                        .error(crate::app::copy::failure("spec", &error.to_string())),
                }
            }
        }
        Action::PlanToggle(enabled) => {
            if app.plan_mode != enabled {
                match service.set_session_plan(session, enabled) {
                    Ok(()) => {
                        app.plan_mode = enabled;
                        app.info.plan_mode = enabled;
                    }
                    Err(error) => app.toast.error(crate::app::copy::failure(
                        "plan mode switch",
                        &error.to_string(),
                    )),
                }
            }
            if app.plan_mode == enabled {
                app.status.clear();
            }
        }
        Action::PlanApprove => match service.approve_plan(session).await {
            Ok(result) => {
                app.plan_mode = false;
                app.info.plan_mode = false;
                let _ = result.path;
                app.queue_approval_prompt(result.prompt);
            }
            Err(error) => {
                app.toast.error(crate::app::copy::failure(
                    "plan mode switch",
                    &error.to_string(),
                ));
                let _ = app.start_next_queued();
            }
        },
        Action::PlanRevise(prefix) => {
            app.page = None;
            if !app.plan_mode {
                match service.set_session_plan(session, true) {
                    Ok(()) => {
                        app.plan_mode = true;
                        app.info.plan_mode = true;
                    }
                    Err(error) => app.toast.error(crate::app::copy::failure(
                        "plan mode switch",
                        &error.to_string(),
                    )),
                }
            }
            if app.plan_mode {
                app.prefill_input_if_empty(prefix);
                app.status.clear();
            }
        }
        Action::SpecStart(goal) => match service.start_spec(session, &goal).await {
            Ok(result) => {
                app.spec_active = Some(SpecActive {
                    slug: result.slug.clone(),
                    stage: SpecStage::Requirements,
                });
                app.info.spec = app.spec_active.clone();
                app.page = None;
                app.pending_prompt = Some(goal);
            }
            Err(error) => app
                .toast
                .error(crate::app::copy::failure("spec", &error.to_string())),
        },
        Action::SpecResume(slug) => match service.resume_spec(session, &slug).await {
            Ok(result) => {
                let stage = match result.stage {
                    moros_core::specs::SpecProgress::Requirements => SpecStage::Requirements,
                    moros_core::specs::SpecProgress::Design => SpecStage::Design,
                    moros_core::specs::SpecProgress::Tasks => SpecStage::Tasks,
                    _ => SpecStage::Tasks,
                };
                app.spec_active = Some(SpecActive {
                    slug: result.slug,
                    stage,
                });
                app.info.spec = app.spec_active.clone();
                app.pending_prompt = Some(result.prompt);
            }
            Err(error) => app
                .toast
                .error(crate::app::copy::failure("spec", &error.to_string())),
        },
        Action::SpecLeave => leave_spec_quietly(service, session, app),
        Action::SpecApprove => match service.approve_spec_stage(session).await {
            Ok(ApproveSpecStageResult {
                slug,
                next_stage,
                prompt,
            }) => {
                let stage = match next_stage {
                    moros_core::specs::SpecProgress::Design => Some(SpecStage::Design),
                    moros_core::specs::SpecProgress::Tasks => Some(SpecStage::Tasks),
                    moros_core::specs::SpecProgress::Requirements => Some(SpecStage::Requirements),
                    moros_core::specs::SpecProgress::Implementation => None,
                };
                if let Some(stage) = stage {
                    app.spec_active = Some(SpecActive { slug, stage });
                    app.info.spec = app.spec_active.clone();
                } else {
                    app.spec_active = None;
                    app.info.spec = None;
                }
                app.queue_approval_prompt(prompt);
            }
            Err(error) => {
                app.toast.error(crate::app::copy::failure(
                    "spec approval",
                    &error.to_string(),
                ));
                let _ = app.start_next_queued();
            }
        },
        Action::SpecRevise(prefix) => {
            app.page = None;
            app.prefill_input_if_empty(prefix);
            app.status.clear();
        }
        Action::ResolveTrust(answer) => {
            use crate::app::state::TrustAnswer;
            if app.trust.as_ref().is_some_and(|trust| trust.pending) {
                return Ok(false);
            }
            match answer {
                TrustAnswer::Skip => {
                    let files_empty = app
                        .trust
                        .as_ref()
                        .is_none_or(|trust| trust.files.is_empty());
                    app.trust = None;
                    if files_empty {
                        app.toast.warning("Skills skipped · workspace not trusted");
                    } else {
                        let _ = service.deny_workspace_trust(&app.project_root, None).await;
                        app.exit_requested = true;
                    }
                }
                TrustAnswer::Trust | TrustAnswer::Session => {
                    if let Some(trust) = app.trust.as_mut() {
                        trust.pending = true;
                    }
                    let remember = answer == TrustAnswer::Trust;
                    match service
                        .accept_workspace_trust(&app.project_root, remember, None)
                        .await
                    {
                        Ok(()) => {
                            app.trust = None;
                            refresh_skills_for_tui(service, app).await;
                            app.toast.notice(if remember {
                                "Workspace trusted"
                            } else {
                                "Workspace trusted for this session"
                            });
                        }
                        Err(error) => {
                            app.trust = None;
                            app.toast
                                .error(format!("Could not record trust decision: {error}"));
                        }
                    }
                }
            }
        }
        Action::SkillsPage => {
            let (user, project) = match service.list_skills(Some(&app.project_root), None).await {
                Ok(skills) => {
                    let mut user = Vec::new();
                    let mut project = Vec::new();
                    let mut menu_skills = Vec::new();
                    for skill in &skills {
                        let scope = match skill.scope {
                            moros_core::skills::SkillScope::User => "user",
                            _ => "project",
                        };
                        let line = format!("{}  {}", skill.name, skill.description);
                        if scope == "user" {
                            user.push(line);
                        } else {
                            project.push(line);
                        }
                        menu_skills.push(SkillItem {
                            name: skill.name.clone(),
                            description: skill.description.clone(),
                            scope: scope.to_owned(),
                        });
                    }
                    app.skills = menu_skills;
                    (user, project)
                }
                Err(error) => {
                    app.toast.error(format!("Error: {error}"));
                    (Vec::new(), Vec::new())
                }
            };
            app.page = Some(PageState::Skills { user, project });
            app.page_scroll = 0;
        }
        Action::McpsPage => {
            let statuses = service.mcp_status(&app.project_root, None);
            crate::app::mcp::open_page(app, statuses);
        }
        Action::McpHealthCheck => {
            app.status.set(crate::app::copy::CHECKING_MCP, None);
            crate::app::mcp::set_page_status(
                app,
                Some(crate::app::copy::CHECKING_MCP.to_owned()),
                None,
            );
            let service = Arc::clone(service);
            let project_root = app.project_root.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                let result = service.health_check_mcp(&project_root, None).await;
                let _ = tx.send(RuntimeEvent::McpHealthCheckDone { result: Ok(result) });
            });
        }
        Action::McpReconnect(name) => {
            if !name.is_empty() {
                let message = crate::app::copy::reconnecting(&name);
                app.status.set(message.clone(), None);
                crate::app::mcp::set_page_status(app, Some(message), None);
                let service = Arc::clone(service);
                let project_root = app.project_root.clone();
                let tx = tx.clone();
                tokio::spawn(async move {
                    let result = service
                        .reconnect_mcp(&project_root, &name, None)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = tx.send(RuntimeEvent::McpReconnectDone { name, result });
                });
            }
        }
        Action::NewSession => {
            if app.review_running {
                app.toast
                    .notice(crate::app::copy::review_blocks("/session new"));
                return Ok(false);
            }
            if app.running {
                app.toast
                    .notice(crate::app::copy::wait_for_turn("/session new"));
                return Ok(false);
            }
            match create_and_switch_session(service, session, app).await {
                Ok(()) => {
                    app.toast.notice("New session");
                    resubscribe = true;
                }
                Err(error) => app.toast.error(format!("Error: {error}")),
            }
        }
        Action::DeleteSession => {
            if app.review_running {
                app.toast
                    .notice(crate::app::copy::review_blocks("/session delete"));
                return Ok(false);
            }
            if app.running {
                app.toast
                    .notice(crate::app::copy::wait_for_turn("/session delete"));
                return Ok(false);
            }
            let old_id = app.session_id.clone();
            match service.delete_session(&old_id).await {
                Ok(()) => {
                    service.release_session_lease(&old_id).await;
                    app.created_session_ids.remove(&old_id);
                    let metas = service
                        .list_sessions(Some(app.project_root.as_path()))
                        .await;
                    let mut note = "Session deleted".to_owned();
                    let mut target_created = false;
                    let target = match metas.last() {
                        Some(next_meta) => match service.open_session(&next_meta.id).await {
                            Ok(target) => Ok(target),
                            Err(_error) => {
                                note = "Session deleted · new session started".to_owned();
                                target_created = true;
                                create_tui_session(service, &app.project_root).await
                            }
                        },
                        None => {
                            target_created = true;
                            create_tui_session(service, &app.project_root).await
                        }
                    };
                    match target {
                        Ok(new_session) => {
                            if let Err(error) =
                                service.acquire_session_lease(&new_session, false).await
                            {
                                app.toast.error(format!("Error: {error}"));
                            } else {
                                let new_id = new_session.meta().id.clone();
                                if target_created {
                                    app.created_session_ids.insert(new_id.clone());
                                }
                                *session = new_session;
                                app.session_id = new_id;
                                app.meta = session.meta().clone();
                                app.project_root = PathBuf::from(&session.meta().project_root);
                                app.turns.clear();
                                app.has_input = false;
                                app.current_todo = None;
                                app.latest_plan = None;
                                app.latest_spec = None;
                                app.pending_plan = None;
                                app.pending_spec = None;
                                app.review_completed = false;
                                app.spec_active = None;
                                app.info.spec = None;
                                app.queued.clear();
                                app.background_tasks.clear();
                                app.send_queued_after_abort = false;
                                app.page = None;
                                app.page_scroll = 0;
                                app.scroll_top = 0;
                                app.follow = true;
                                reset_conversation_attachments(app);
                                app.toast.notice(note);
                                load_current_history(service, app, session).await;
                                refresh_metrics(service, session, app).await;
                                resubscribe = true;
                            }
                        }
                        Err(error) => app.toast.error(format!("Error: {error}")),
                    }
                }
                Err(error) => app.toast.error(format!("Error: {error}")),
            }
        }
        Action::SwitchSession(target) => {
            if app.review_running {
                app.toast
                    .notice(crate::app::copy::review_blocks("/session"));
            } else if app.running {
                app.toast
                    .notice(crate::app::copy::wait_for_turn("/session"));
            } else {
                match service.open_session(&target).await {
                    Ok(new_session) => {
                        if let Err(error) = service.acquire_session_lease(&new_session, false).await
                        {
                            app.toast.error(format!("Error: {error}"));
                        } else {
                            let old_id = app.session_id.clone();
                            service.release_session_lease(&old_id).await;
                            discard_session_if_empty(service, app, &old_id).await;
                            *session = new_session;
                            app.session_id = session.meta().id.clone();
                            app.meta = session.meta().clone();
                            app.project_root = PathBuf::from(&session.meta().project_root);
                            app.page = None;
                            app.page_scroll = 0;
                            app.scroll_top = 0;
                            app.follow = true;
                            app.current_todo = None;
                            app.latest_plan = None;
                            app.latest_spec = None;
                            app.pending_plan = None;
                            app.pending_spec = None;
                            app.review_completed = false;
                            app.spec_active = None;
                            app.info.spec = None;
                            app.queued.clear();
                            app.background_tasks.clear();
                            app.send_queued_after_abort = false;
                            reset_conversation_attachments(app);
                            app.status.clear();
                            load_current_history(service, app, session).await;
                            refresh_metrics(service, session, app).await;
                            app.command_note(
                                "/session",
                                crate::app::copy::switched_session(&app.session_id),
                                crate::app::transcript::NoteKind::Info,
                            );
                            resubscribe = true;
                        }
                    }
                    Err(error) => app.command_note(
                        "/session",
                        format!("Error: session switch failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    ),
                }
            }
        }
        Action::ForkSession(source_id) => {
            if app.review_running {
                app.toast
                    .notice(crate::app::copy::review_blocks("/session fork"));
            } else if app.running {
                app.toast
                    .notice(crate::app::copy::wait_for_turn("/session fork"));
            } else {
                match service.open_session(&source_id).await {
                    Ok(mut source) => match service.fork_session(&mut source, None).await {
                        Ok(result) => {
                            let copied = result.copied;
                            let forked = result.session;
                            if let Err(error) = service.acquire_session_lease(&forked, false).await
                            {
                                app.command_note(
                                    "/session",
                                    format!("Error: session fork failed · {error}"),
                                    crate::app::transcript::NoteKind::Error,
                                );
                            } else {
                                let old_id = app.session_id.clone();
                                service.release_session_lease(&old_id).await;
                                app.created_session_ids.insert(forked.meta().id.clone());
                                app.session_id = forked.meta().id.clone();
                                app.meta = forked.meta().clone();
                                app.project_root = PathBuf::from(&forked.meta().project_root);
                                *session = forked;
                                app.page = None;
                                app.page_scroll = 0;
                                app.scroll_top = 0;
                                app.follow = true;
                                app.current_todo = None;
                                app.latest_plan = None;
                                app.latest_spec = None;
                                app.pending_plan = None;
                                app.pending_spec = None;
                                app.review_completed = false;
                                app.spec_active = None;
                                app.info.spec = None;
                                app.queued.clear();
                                app.background_tasks.clear();
                                app.send_queued_after_abort = false;
                                reset_conversation_attachments(app);
                                app.status.clear();
                                load_current_history(service, app, session).await;
                                refresh_metrics(service, session, app).await;
                                app.command_note(
                                    "/session",
                                    format!(
                                        "Forked from {source_id} · {copied} {} copied",
                                        if copied == 1 { "entry" } else { "entries" }
                                    ),
                                    crate::app::transcript::NoteKind::Info,
                                );
                                app.append_line(TranscriptLine::Note {
                                    text: "Workspace unchanged · checkpoints start fresh within the fork".to_owned(),
                                    kind: crate::app::transcript::NoteKind::Info,
                                });
                                resubscribe = true;
                            }
                        }
                        Err(error) => app.command_note(
                            "/session",
                            format!("Error: session fork failed · {error}"),
                            crate::app::transcript::NoteKind::Error,
                        ),
                    },
                    Err(error) => app.command_note(
                        "/session",
                        format!("Error: session fork failed · {error}"),
                        crate::app::transcript::NoteKind::Error,
                    ),
                }
            }
        }
        Action::OpenLink(target) => match crate::app::link::open_link(&target) {
            Ok(()) => {}
            Err(error) => app.toast.error(format!("Couldn't open link: {error}")),
        },
        Action::OpenLatestPlan => {
            if let Some(plan) = app.latest_plan.clone() {
                app.page = Some(PageState::Plan(PlanReview { plan }));
                app.page_scroll = 0;
            }
        }
        Action::OpenLatestSpec => {
            if let Some(spec) = app.latest_spec.clone() {
                app.page = Some(PageState::Spec(SpecReview { spec }));
                app.page_scroll = 0;
            }
        }
    }
    let _ = tx;
    Ok(resubscribe)
}
