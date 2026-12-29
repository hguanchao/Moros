use super::*;

pub(super) fn apply_core_event(app: &mut App, record: EventRecord) {
    let Ok(value) = serde_json::to_value(&record.event) else {
        return;
    };
    let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
    let payload = value.get("payload").unwrap_or(&Value::Null);
    match kind {
        "llm.request" => {
            app.streamed_text = false;
        }
        "llm.response" => {
            let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
            if !app.streamed_text && !text.is_empty() {
                app.streamed_text = true;
                close_thinking(app);
                append_assistant_text(app, text);
                app.status.set_turn(WRITING_RESPONSE);
            }
            if let Some(usage) = payload.get("usage").and_then(Value::as_object) {
                let in_tok = usage
                    .get("inputTokens")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .max(0.0) as u64;
                let out_tok = usage
                    .get("outputTokens")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .max(0.0) as u64;
                let tokens = in_tok.saturating_add(out_tok);
                if let Some(turn) = app.turns.last_mut() {
                    turn.tokens_used = turn.tokens_used.saturating_add(tokens);
                    app.tokens_used = turn.tokens_used;
                    app.status.status_tokens = turn.tokens_used;
                }
            }
        }
        "tool.call" => {
            app.status.set_turn(WRITING_TOOL_CALL);
            let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            let call_id = payload
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let empty = Value::Object(serde_json::Map::new());
            let args = payload
                .get("args")
                .filter(|v| v.is_object())
                .unwrap_or(&empty);
            handle_tool_start(app, tool, &call_id, args);
        }
        "tool.result" => {
            let name = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            let call_id = payload
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let result = payload.get("result").and_then(Value::as_str).unwrap_or("");
            let is_error = payload
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let duration_ms = payload
                .get("elapsedMs")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let images_len = payload
                .get("images")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let with_images = if images_len > 0 {
                format!("{result} [{images_len} image(s)]")
            } else {
                result.to_owned()
            };
            let summary = first_line(&with_images, 160);
            let (steps, total_tokens) = subagent_stats(result);
            let mut details = serde_json::json!({
                "tool": name,
                "durationMs": duration_ms,
                "isError": is_error,
                "resultChars": result.encode_utf16().count(),
            });
            if let Some(obj) = details.as_object_mut() {
                if let Some(spill) = payload.get("spillPath").and_then(Value::as_str) {
                    obj.insert("spillPath".to_owned(), Value::String(spill.to_owned()));
                }
                if let Some(truncated) = payload.get("truncated").and_then(Value::as_bool) {
                    obj.insert("truncated".to_owned(), Value::Bool(truncated));
                }
                if let Some(steps) = steps {
                    obj.insert("steps".to_owned(), Value::from(steps));
                }
                if let Some(total_tokens) = total_tokens {
                    obj.insert("totalTokens".to_owned(), Value::from(total_tokens));
                }
            }
            handle_tool_end(
                app,
                name,
                call_id,
                is_error,
                duration_ms,
                result,
                &details,
                &summary,
            );
        }
        "compaction.start" => {
            let count = payload
                .get("messageCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            app.toast.notice(format!("Compacting · {count} messages"));
        }
        "compaction.done" => {
            app.toast.notice("Context compacted");
        }
        "approval.denied" => {
            let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            app.toast.notice(format!("Approval denied: {tool}"));
        }
        "approval.reviewed" => {
            let decision = payload
                .get("decision")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            app.toast.notice(format!("Review {decision}: {tool}"));
        }
        "question.answered" => {
            let outcome = payload.get("outcome").and_then(Value::as_str).unwrap_or("");
            app.toast.notice(format!("Question {outcome}"));
        }
        "plan.approved" => {
            app.toast.notice("Plan approved");
        }
        "limit.blocked" => {
            let message = payload
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| payload.get("kind").and_then(Value::as_str))
                .unwrap_or("Request blocked by policy");
            app.toast.notice(message);
        }
        "rollback.done" => {
            let files = payload
                .get("files")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            let files = if files.is_empty() {
                "no files"
            } else {
                files.as_str()
            };
            app.toast.notice(format!("Rolled back · {files}"));
        }
        "breakpoint.paused" => {
            let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
            app.toast.notice(format!("Paused: {reason}"));
        }
        "breakpoint.resumed" => {
            let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
            app.toast.notice(format!("Resumed: {reason}"));
        }
        "mode.switched" => {
            let to = payload.get("to").and_then(Value::as_str).unwrap_or("");
            app.toast.notice(format!("Mode → {to}"));
        }
        "model.changed" => {
            let to = payload.get("to").and_then(Value::as_str).unwrap_or("");
            app.toast.notice(format!("Model → {to}"));
        }
        "session.renamed" => {
            let title = payload.get("title").and_then(Value::as_str).unwrap_or("");
            if !title.is_empty() {
                app.meta.title = title.to_owned();
            }
        }
        "session.archived" => {
            let archived = payload
                .get("archived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            app.toast.notice(if archived {
                "Session archived"
            } else {
                "Session unarchived"
            });
        }
        "background-task.started" => {
            let task_id = payload.get("taskId").and_then(Value::as_str).unwrap_or("");
            if !task_id.is_empty() {
                app.background_tasks.insert(task_id.to_owned());
            }
            app.toast.notice(format!("Task started: {task_id}"));
        }
        "background-task.finished" => {
            let task_id = payload.get("taskId").and_then(Value::as_str).unwrap_or("");
            app.background_tasks.remove(task_id);
            let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
            let exit = payload.get("exitCode").and_then(Value::as_i64).unwrap_or(0);
            app.toast
                .notice(format!("Task {task_id}: {status} · exit {exit}"));
        }
        "error" => {
            let message = payload
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Error");
            close_thinking(app);
            append_line_active(
                app,
                TranscriptLine::Note {
                    text: format!("Error: {message}"),
                    kind: crate::app::transcript::NoteKind::Error,
                },
            );
            if let Some(turn) = app.turns.last_mut() {
                turn.outcome = TurnOutcome::Error;
            }
            app.toast.error(ERROR);
        }
        _ => {}
    }
}

pub(super) fn ensure_history_turn(
    app_turns: &mut Vec<crate::app::transcript::TranscriptTurn>,
    current: &mut Option<usize>,
) -> usize {
    if let Some(index) = *current {
        return index;
    }
    app_turns.push(crate::app::transcript::TranscriptTurn {
        prompt: crate::app::copy::EARLIER_CONVERSATION.to_owned(),
        response: Vec::new(),
        started_at: Instant::now(),
        tokens_used: 0,
        outcome: TurnOutcome::Done,
    });
    let index = app_turns.len() - 1;
    *current = Some(index);
    index
}

pub fn load_history(app: &mut App, events: &[EventRecord]) {
    let mut turns: Vec<crate::app::transcript::TranscriptTurn> = Vec::new();
    let mut current: Option<usize> = None;
    let mut last_todo: Option<crate::render::todo::TranscriptTodo> = None;
    let mut last_plan: Option<TranscriptPlan> = None;
    let mut aborts: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    let mut user_turn: i64 = -1;
    let workspace_root = app.project_root.to_string_lossy().to_string();
    const SUMMARY_PREFIX: &str =
        "(Summary of the earlier conversation, kept so the work can continue)";

    for record in events {
        let Ok(value) = serde_json::to_value(&record.event) else {
            continue;
        };
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = value.get("payload").unwrap_or(&Value::Null);
        match kind {
            "user.input" => {
                user_turn += 1;
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if text.starts_with(SUMMARY_PREFIX) {
                    continue;
                }
                let mut parts = vec![text.clone()];
                if let Some(images) = payload.get("images").and_then(Value::as_array) {
                    for image in images {
                        let id = image
                            .get("attachmentId")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let media_type =
                            image.get("mediaType").and_then(Value::as_str).unwrap_or("");
                        let ext = match media_type {
                            "image/jpeg" => "jpg",
                            "image/webp" => "webp",
                            "image/gif" => "gif",
                            _ => "png",
                        };
                        let prefix: String = id.chars().take(8).collect();
                        let marker =
                            crate::app::paste::image_marker(&format!("image-{prefix}.{ext}"));
                        if !parts.iter().any(|part| part.contains(&marker)) {
                            parts.push(marker);
                        }
                    }
                }
                let prompt = parts
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                turns.push(crate::app::transcript::TranscriptTurn {
                    prompt: if prompt.is_empty() {
                        "[image]".to_owned()
                    } else {
                        prompt
                    },
                    response: Vec::new(),
                    started_at: Instant::now(),
                    tokens_used: 0,
                    outcome: TurnOutcome::Done,
                });
                current = Some(turns.len() - 1);
            }
            "llm.response" => {
                let index = ensure_history_turn(&mut turns, &mut current);
                let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
                if !text.trim().is_empty() {
                    turns[index].response.push(TranscriptLine::Markdown {
                        text: text.to_owned(),
                        streaming: false,
                    });
                }
                if let Some(calls) = payload.get("toolCalls").and_then(Value::as_array) {
                    for call in calls {
                        let Some(id) = call.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let Some(name) = call.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        let empty_args = Value::Object(serde_json::Map::new());
                        let args = call
                            .get("arguments")
                            .filter(|v| v.is_object())
                            .unwrap_or(&empty_args);
                        match name {
                            "todo" => {
                                if let Some(card) = crate::render::todo::todo_card_from_args(args) {
                                    let finished = crate::render::todo::todo_card_finished(&card);
                                    let mut app_card = crate::app::bridge::todo_from_render(
                                        &card,
                                        &crate::app::bridge::Clock::now(),
                                    );
                                    if finished {
                                        app_card.running = false;
                                        turns[index].response.push(TranscriptLine::Todo(app_card));
                                    }
                                    last_todo = Some(card);
                                    continue;
                                }
                            }
                            "plan" => {
                                if let Some(plan_text) = args.get("plan").and_then(Value::as_str)
                                    && !plan_text.trim().is_empty()
                                {
                                    let plan = TranscriptPlan {
                                        text: plan_text.to_owned(),
                                    };
                                    turns[index]
                                        .response
                                        .push(TranscriptLine::Plan(plan.clone()));
                                    last_plan = Some(plan);
                                    continue;
                                }
                            }
                            "spec" => {
                                let stage_str =
                                    args.get("stage").and_then(Value::as_str).unwrap_or("");
                                let stage = match stage_str {
                                    "requirements" => Some(SpecStage::Requirements),
                                    "design" => Some(SpecStage::Design),
                                    "tasks" => Some(SpecStage::Tasks),
                                    _ => None,
                                };
                                if let Some(stage) = stage
                                    && let Some(content) =
                                        args.get("content").and_then(Value::as_str)
                                    && !content.trim().is_empty()
                                {
                                    turns[index].response.push(TranscriptLine::Spec(
                                        TranscriptSpec {
                                            stage,
                                            text: content.to_owned(),
                                        },
                                    ));
                                    continue;
                                }
                            }
                            "task" => {
                                let task_arg = args
                                    .get("task")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("(no task)")
                                    .to_owned();
                                let member = SubagentRunView {
                                    call_id: id.to_owned(),
                                    task: task_arg,
                                    status: SubagentStatus::Done,
                                    duration_ms: None,
                                    steps: None,
                                    total_tokens: None,
                                    failure: None,
                                    expanded: false,
                                };
                                let mut appended = false;
                                if let Some(TranscriptLine::SubagentGroup(group)) =
                                    turns[index].response.last_mut()
                                {
                                    group.members.push(member.clone());
                                    appended = true;
                                }
                                if !appended {
                                    turns[index].response.push(TranscriptLine::SubagentGroup(
                                        TranscriptSubagentGroup {
                                            members: vec![member],
                                            started_at: Instant::now(),
                                            started_at_epoch: Some(0.0),
                                            duration_ms: None,
                                            total_tokens: None,
                                            expanded: false,
                                        },
                                    ));
                                }
                                continue;
                            }
                            _ => {}
                        }
                        let line = describe_tool_line(name, args, id, Some(&workspace_root));
                        append_tool_line(&mut turns[index].response, line, false);
                    }
                }
            }
            "tool.result" => {
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let result = payload.get("result").and_then(Value::as_str).unwrap_or("");
                let is_error = payload
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                if tool == "task" {
                    let mut attached = false;
                    'outer: for turn in &mut turns {
                        for line in &mut turn.response {
                            if let TranscriptLine::SubagentGroup(group) = line
                                && let Some(member) =
                                    group.members.iter_mut().find(|m| m.call_id == call_id)
                            {
                                member.status = if is_error {
                                    SubagentStatus::Failed
                                } else {
                                    SubagentStatus::Done
                                };
                                if is_error {
                                    member.failure = Some(result.to_owned());
                                }
                                attached = true;
                                break 'outer;
                            }
                        }
                    }
                    if attached {
                        continue;
                    }
                }

                if !is_error {
                    let Some(index) = current else {
                        continue;
                    };
                    attach_tool_result(
                        &mut turns[index].response,
                        call_id,
                        tool,
                        result,
                        None,
                        None,
                    );
                } else {
                    let index = ensure_history_turn(&mut turns, &mut current);
                    let clock = crate::app::bridge::Clock::now();
                    let mut r_lines =
                        crate::app::bridge::response_to_render(&turns[index].response, &clock);
                    let top_idx = crate::render::transcript::model::take_tool_for_failure(
                        &mut r_lines,
                        call_id,
                    );
                    let mut attached = false;
                    if let Some(idx) = top_idx
                        && let Some(crate::render::transcript::types::TranscriptLine::Tool(
                            tool_ref,
                        )) = r_lines.get_mut(idx)
                    {
                        crate::render::transcript::model::attach_tool_failure(
                            tool_ref,
                            &sanitize_detail(result),
                            None,
                        );
                        attached = true;
                    }
                    if !attached {
                        r_lines.push(crate::render::transcript::types::TranscriptLine::Tool(
                            crate::render::transcript::types::TranscriptTool {
                                name: display_tool_name(tool),
                                detail: first_line(result, 200),
                                full_detail: None,
                                detail_kind: None,
                                link_target: None,
                                detail_expanded: false,
                                metric: None,
                                is_error: true,
                                duration_ms: None,
                                started_at: None,
                                call_id: Some(call_id.to_owned()),
                                group: None,
                                result: None,
                                result_expanded: false,
                            },
                        ));
                    }
                    turns[index].response =
                        crate::app::bridge::response_from_render(&r_lines, &clock);
                }
            }
            "run.aborted" => {
                let reason = payload
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("user")
                    .to_owned();
                aborts.insert(user_turn, reason);
            }
            _ => {}
        }
    }

    for (index, turn) in turns.iter_mut().enumerate() {
        if let Some(reason) = aborts.get(&(index as i64)) {
            let cause = if reason == "user" {
                Some("user")
            } else if reason == "session" {
                Some("session")
            } else {
                None
            };
            turn.response.push(TranscriptLine::Note {
                text: cancel_phrase(cause).to_owned(),
                kind: crate::app::transcript::NoteKind::Info,
            });
        }
    }
    for turn in &mut turns {
        collapse_tool_groups(&mut turn.response);
    }

    app.current_todo = last_todo.and_then(|card| {
        if card.items.is_empty() || crate::render::todo::todo_card_finished(&card) {
            return None;
        }
        let mut app_card =
            crate::app::bridge::todo_from_render(&card, &crate::app::bridge::Clock::now());
        app_card.running = false;
        Some(app_card)
    });
    app.latest_plan = last_plan;
    app.turns = turns;
    app.has_input = !app.turns.is_empty();
    app.active_text_index = None;
    app.active_thinking_index = None;
    let _ = Arc::new(());
}
