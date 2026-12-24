//! 运行时事件翻译：Core 事件、流式增量与回合收尾写入对话流。

use std::sync::Arc;
use std::time::Instant;

use moros_core::events::EventRecord;
use serde_json::Value;

use crate::app::copy::{
    ERROR, PLAN_READY, RUNNING_TOOL, SPEC_READY, THINKING, WAITING_FOR_MODEL, WAITING_FOR_SUBAGENT,
    WRITING_RESPONSE, cancel_phrase, format_duration, retry_status,
};
use crate::app::question::{QuestionItem, QuestionOption, QuestionPromptState, QuestionRequest};
use crate::app::state::App;
use crate::app::transcript::{
    SubagentRunView, SubagentStatus, TodoStatus, TranscriptLine, TranscriptPlan, TranscriptSpec,
    TranscriptSubagentGroup, TranscriptThinking, TranscriptTodo, TurnOutcome, append_tool_line,
    attach_tool_failure, attach_tool_result, describe_tool_call, freeze_subagent_groups,
    has_running_subagent, sanitize_detail, sanitize_line,
};

pub enum RuntimeEvent {
    Core(EventRecord),
    Text(String),
    Reasoning(String),
    Warning(String),
    /// Core 会话服务级诊断（如租约心跳失败）：进入顶部持久 notice 区并提示状态行。
    ServiceWarning(String),
    Retry,
    Approval(moros_core::harness::ApprovalRequest),
    Question(QuestionPromptState),
    Notice(String),
    RunEnd {
        aborted: bool,
        error: Option<String>,
    },
    CompactionStart {
        messages: usize,
        tokens_before: u64,
    },
    CompactionEnd {
        tokens_before: u64,
        tokens_after: u64,
        degraded: bool,
    },
    CompactionSkipped(String),
    CompactionFailed(String),
    ReviewProgress(String),
    ReviewDone {
        report: String,
        turns: u64,
        stop_reason: String,
        duration_ms: u64,
    },
    ReviewFailed(String),
    McpReconnectDone {
        name: String,
        result: Result<String, String>,
    },
    McpHealthCheckDone {
        result: Result<Vec<String>, String>,
    },
    /// 选区复制后台写入的结果；request_id 不是当前请求时忽略。
    CopyFinished {
        request_id: u64,
        system_clipboard: bool,
        text: String,
    },
}

/// 复制结果落到界面：系统剪贴板成功→Copied!；失败但 OSC 52 写入成功→Copy sent to terminal；
/// 两条都失败→清右侧提示并在主状态行报 `Copy failed` 警告。
pub fn apply_copy_outcome(app: &mut App, system_clipboard: bool, osc52_written: bool) {
    if system_clipboard {
        app.status.show_copy_notice(crate::app::copy::COPIED);
    } else if osc52_written {
        app.status
            .show_copy_notice(crate::app::copy::COPY_SENT_TO_TERMINAL);
    } else {
        app.status.clear_copy_notice();
        app.status.warning(crate::app::copy::COPY_FAILED);
    }
}

pub fn question_state_from_request(
    request: &moros_core::harness::QuestionRequest,
) -> QuestionPromptState {
    let mapped = QuestionRequest {
        id: request.id.clone(),
        tool_call_id: request.tool_call_id.clone(),
        questions: request
            .questions
            .iter()
            .map(|question| QuestionItem {
                header: question.header.clone(),
                question: question.question.clone(),
                options: question
                    .options
                    .iter()
                    .map(|option| QuestionOption {
                        label: option.label.clone(),
                        description: option.description.clone(),
                    })
                    .collect(),
                multi_select: question.multi_select,
            })
            .collect(),
    };
    QuestionPromptState::new(mapped)
}

pub fn close_text(app: &mut App) {
    if let Some(turn) = app.turns.last_mut()
        && let Some(TranscriptLine::Markdown { streaming, .. }) = turn.response.last_mut()
    {
        *streaming = false;
    }
}

pub fn close_thinking(app: &mut App) {
    let Some(turn) = app.turns.last_mut() else {
        return;
    };
    let mut finished_header = None;
    if let Some(TranscriptLine::Thinking(block)) = turn.response.last_mut()
        && block.running
    {
        if !block.partial.is_empty() {
            block.body.push(std::mem::take(&mut block.partial));
        }
        let duration = block
            .started_at
            .map(|start| start.elapsed().as_millis() as u64)
            .unwrap_or(0);
        block.running = false;
        block.started_at = None;
        finished_header = Some(format!("Thought for {}", format_duration(duration)));
    }
    if let (Some(header), Some(TranscriptLine::Thinking(block))) =
        (finished_header, turn.response.last_mut())
    {
        block.header = header;
    }
}

fn append_assistant_text(app: &mut App, delta: &str) {
    if delta.is_empty() {
        return;
    }
    close_thinking(app);
    let Some(turn) = app.turns.last_mut() else {
        return;
    };
    if let Some(TranscriptLine::Markdown { text, streaming }) = turn.response.last_mut()
        && *streaming
    {
        text.push_str(delta);
        return;
    }
    turn.response.push(TranscriptLine::Markdown {
        text: delta.to_owned(),
        streaming: true,
    });
}

fn append_reasoning(app: &mut App, delta: &str) {
    if delta.trim().is_empty() {
        if app.active_turn_mut().is_some() {
            app.status.set(THINKING, None);
        }
        return;
    }
    let Some(turn) = app.turns.last_mut() else {
        return;
    };
    let need_new = !matches!(
        turn.response.last(),
        Some(TranscriptLine::Thinking(block)) if block.running
    );
    if need_new {
        turn.response
            .push(TranscriptLine::Thinking(TranscriptThinking {
                header: THINKING.to_owned(),
                started_at: Some(Instant::now()),
                body: Vec::new(),
                partial: String::new(),
                running: true,
                expanded: false,
            }));
    }
    if let Some(TranscriptLine::Thinking(block)) = turn.response.last_mut() {
        block.partial.push_str(delta);
        let mut parts: Vec<String> = block.partial.split('\n').map(str::to_owned).collect();
        block.partial = parts.pop().unwrap_or_default();
        block.body.append(&mut parts);
    }
    app.status.set(THINKING, None);
}

fn handle_plan_start(app: &mut App, args: &Value) -> bool {
    if !app.plan_mode {
        return false;
    }
    let Some(text) = args.get("plan").and_then(Value::as_str) else {
        return false;
    };
    if text.trim().is_empty() {
        return false;
    }
    let plan = TranscriptPlan {
        text: text.to_owned(),
    };
    app.append_line(TranscriptLine::Plan(plan.clone()));
    app.latest_plan = Some(plan.clone());
    app.pending_plan = Some(plan);
    true
}

fn handle_spec_start(app: &mut App, args: &Value) -> bool {
    let Some(active) = app.spec_active.clone() else {
        return false;
    };
    let stage = args.get("stage").and_then(Value::as_str).unwrap_or("");
    let text = args.get("content").and_then(Value::as_str).unwrap_or("");
    if stage != active.stage.slug() || text.trim().is_empty() {
        return false;
    }
    let spec = TranscriptSpec {
        stage: active.stage,
        text: text.to_owned(),
    };
    app.append_line(TranscriptLine::Spec(spec.clone()));
    app.latest_spec = Some(spec.clone());
    app.pending_spec = Some(spec);
    true
}

fn handle_todo_start(app: &mut App, args: &Value) -> bool {
    if app.plan_mode {
        return false;
    }
    let Some(mut card) = TranscriptTodo::from_args(args) else {
        return false;
    };
    if card.items.is_empty() {
        app.current_todo = None;
        return true;
    }
    if card.is_finished() {
        card.running = false;
        app.append_line(TranscriptLine::Todo(card));
        app.current_todo = None;
        return true;
    }
    card.running = true;
    let current = card
        .items
        .iter()
        .find(|item| item.status == TodoStatus::InProgress)
        .map(|item| item.content.clone());
    if let Some(current) = current {
        let inherited =
            app.current_todo
                .as_ref()
                .filter(|previous| {
                    previous.items.iter().any(|item| {
                        item.status == TodoStatus::InProgress && item.content == current
                    })
                })
                .and_then(|previous| previous.task_started_at);
        card.task_started_at = Some(inherited.unwrap_or_else(Instant::now));
    }
    app.current_todo = Some(card);
    true
}

fn handle_subagent_start(app: &mut App, call_id: &str, args: &Value) -> bool {
    if app.plan_mode {
        return false;
    }
    let task = args
        .get("task")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let Some(turn) = app.turns.last_mut() else {
        return false;
    };
    if let Some(TranscriptLine::SubagentGroup(group)) = turn.response.last_mut() {
        group.members.push(SubagentRunView {
            call_id: call_id.to_owned(),
            task,
            status: SubagentStatus::Running,
            duration_ms: None,
            steps: None,
            total_tokens: None,
            failure: None,
            expanded: false,
        });
        return true;
    }
    turn.response
        .push(TranscriptLine::SubagentGroup(TranscriptSubagentGroup {
            members: vec![SubagentRunView {
                call_id: call_id.to_owned(),
                task,
                status: SubagentStatus::Running,
                duration_ms: None,
                steps: None,
                total_tokens: None,
                failure: None,
                expanded: false,
            }],
            started_at: Instant::now(),
            duration_ms: None,
            total_tokens: None,
            expanded: false,
        }));
    true
}

fn handle_subagent_end(app: &mut App, call_id: &str, payload: &Value) {
    let is_error = payload
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let duration = payload
        .get("elapsedMs")
        .and_then(Value::as_u64)
        .or_else(|| {
            payload
                .get("details")
                .and_then(|details| details.get("durationMs"))
                .and_then(Value::as_u64)
        });
    for turn in app.turns.iter_mut().rev() {
        for line in turn.response.iter_mut().rev() {
            if let TranscriptLine::SubagentGroup(group) = line
                && let Some(member) = group
                    .members
                    .iter_mut()
                    .find(|member| member.call_id == call_id)
            {
                member.status = if is_error {
                    SubagentStatus::Failed
                } else {
                    SubagentStatus::Done
                };
                member.duration_ms = duration;
                if let Some(details) = payload.get("details") {
                    member.steps = details.get("steps").and_then(Value::as_u64);
                    member.total_tokens = details.get("totalTokens").and_then(Value::as_u64);
                }
                if is_error {
                    member.failure = payload
                        .get("result")
                        .and_then(Value::as_str)
                        .map(sanitize_line);
                }
                if group
                    .members
                    .iter()
                    .all(|member| member.status != SubagentStatus::Running)
                {
                    group.duration_ms = Some(group.started_at.elapsed().as_millis() as u64);
                    group.total_tokens = Some(
                        group
                            .members
                            .iter()
                            .map(|member| member.total_tokens.unwrap_or(0))
                            .sum(),
                    );
                }
                return;
            }
        }
    }
}

pub fn is_core_runtime_event(event: &RuntimeEvent) -> bool {
    matches!(event, RuntimeEvent::Core(_))
}

pub fn apply_runtime_event(app: &mut App, event: RuntimeEvent) {
    match event {
        RuntimeEvent::Text(delta) => {
            app.streamed_text = true;
            append_assistant_text(app, &delta);
            app.status.set(WRITING_RESPONSE, None);
        }
        RuntimeEvent::Reasoning(delta) => append_reasoning(app, &delta),
        RuntimeEvent::Warning(message) => {
            app.push_note(
                format!("Warning: {}", sanitize_line(&message)),
                crate::app::transcript::NoteKind::Warning,
            );
        }
        RuntimeEvent::ServiceWarning(message) => {
            app.push_runtime_warning(&message);
        }
        RuntimeEvent::Retry => {
            close_text(app);
            close_thinking(app);
            app.status.set(
                retry_status(1, 3, "Stream interrupted"),
                Some(crate::app::state::StatusTone::Warning),
            );
        }
        RuntimeEvent::Approval(request) => {
            let first = app.approval.is_none();
            let label = request.tool.clone();
            app.approval = Some(crate::app::state::ApprovalPrompt::new(request));
            if first {
                crate::app::notify::notify(app, &crate::app::notify::approval_required(&label));
            }
        }
        RuntimeEvent::Question(state) => {
            let first = app.question.is_none();
            let header = state
                .request
                .questions
                .first()
                .map(|question| question.header.clone())
                .unwrap_or_default();
            app.question = Some(state);
            if first {
                crate::app::notify::notify(app, &crate::app::notify::question_from_agent(&header));
            }
        }
        RuntimeEvent::Notice(message) => {
            app.status.notice(message);
        }
        RuntimeEvent::Core(record) => apply_core_event(app, record),
        RuntimeEvent::CompactionStart {
            messages,
            tokens_before,
        } => {
            app.append_line(TranscriptLine::Markdown {
                text: format!("Compacting context · {messages} messages · ~{tokens_before} tokens"),
                streaming: false,
            });
            app.status.set(crate::app::copy::COMPACTING, None);
        }
        RuntimeEvent::CompactionEnd {
            tokens_before,
            tokens_after,
            degraded,
        } => {
            if degraded {
                app.append_line(TranscriptLine::Note {
                    text: format!(
                        "Context compacted by dropping older messages · ~{tokens_before} → ~{tokens_after} tokens (summary failed)"
                    ),
                    kind: crate::app::transcript::NoteKind::Warning,
                });
            } else {
                app.append_line(TranscriptLine::Markdown {
                    text: format!("Context compacted · ~{tokens_before} → ~{tokens_after} tokens"),
                    streaming: false,
                });
            }
        }
        RuntimeEvent::CompactionSkipped(message) => {
            app.append_line(TranscriptLine::Markdown {
                text: format!("  {message}"),
                streaming: false,
            });
        }
        RuntimeEvent::CompactionFailed(message) => {
            app.append_line(TranscriptLine::Note {
                text: format!("Error: {message}"),
                kind: crate::app::transcript::NoteKind::Error,
            });
        }
        RuntimeEvent::ReviewProgress(line) => {
            if app.review_running {
                app.status.set(line, None);
            }
        }
        RuntimeEvent::ReviewDone {
            report,
            turns,
            stop_reason,
            duration_ms,
        } => {
            app.review_running = false;
            app.review_cancel = None;
            app.status.clear();
            let summary =
                crate::app::copy::review_result("Working tree", turns, duration_ms, &stop_reason);
            app.append_command_turn(
                "/review",
                vec![
                    TranscriptLine::Note {
                        text: summary,
                        kind: crate::app::transcript::NoteKind::Info,
                    },
                    TranscriptLine::Note {
                        text: String::new(),
                        kind: crate::app::transcript::NoteKind::Info,
                    },
                    TranscriptLine::Markdown {
                        text: report,
                        streaming: false,
                    },
                ],
            );
        }
        RuntimeEvent::ReviewFailed(error) => {
            app.review_running = false;
            app.review_cancel = None;
            app.status.error(crate::app::copy::REVIEW_FAILED);
            app.command_note(
                "/review",
                format!("Error: review failed · {error}"),
                crate::app::transcript::NoteKind::Error,
            );
        }
        RuntimeEvent::CopyFinished {
            request_id,
            system_clipboard,
            text,
        } => {
            if app.active_copy_request != Some(request_id) {
                return;
            }
            app.active_copy_request = None;
            let osc52_written = !system_clipboard && crate::write_osc52(&text);
            apply_copy_outcome(app, system_clipboard, osc52_written);
        }
        RuntimeEvent::McpReconnectDone { name, result } => match result {
            Ok(message) => {
                let tone = if message.starts_with("Could not") {
                    crate::app::state::McpStatusTone::Warning
                } else {
                    crate::app::state::McpStatusTone::Notice
                };
                crate::app::mcp::set_page_status(app, Some(message.clone()), Some(tone));
                if app.status.text == crate::app::copy::reconnecting(&name) {
                    app.status.clear();
                }
                app.append_command_turn("/mcps", vec![TranscriptLine::Plain(message)]);
            }
            Err(error) => {
                crate::app::mcp::set_page_status(
                    app,
                    Some(crate::app::copy::MCP_RECONNECT_FAILED.to_owned()),
                    Some(crate::app::state::McpStatusTone::Error),
                );
                app.status.error(crate::app::copy::MCP_RECONNECT_FAILED);
                app.command_note(
                    "/mcps",
                    crate::app::copy::failure("MCP reconnect", &error),
                    crate::app::transcript::NoteKind::Error,
                );
            }
        },
        RuntimeEvent::McpHealthCheckDone { result } => match result {
            Ok(results) => {
                crate::app::mcp::set_page_status(
                    app,
                    Some(crate::app::copy::MCP_HEALTH_CHECK_COMPLETE.to_owned()),
                    Some(crate::app::state::McpStatusTone::Notice),
                );
                if app.status.text == crate::app::copy::CHECKING_MCP {
                    app.status.clear();
                }
                let lines = if results.is_empty() {
                    vec![TranscriptLine::Plain(
                        crate::app::copy::NO_MCP_SERVERS.to_owned(),
                    )]
                } else {
                    results.into_iter().map(TranscriptLine::Plain).collect()
                };
                app.append_command_turn("/mcps", lines);
            }
            Err(error) => {
                crate::app::mcp::set_page_status(
                    app,
                    Some(crate::app::copy::MCP_HEALTH_CHECK_FAILED.to_owned()),
                    Some(crate::app::state::McpStatusTone::Error),
                );
                app.status.error(crate::app::copy::MCP_HEALTH_CHECK_FAILED);
                app.command_note(
                    "/mcps",
                    crate::app::copy::failure("MCP health check", &error),
                    crate::app::transcript::NoteKind::Error,
                );
            }
        },
        RuntimeEvent::RunEnd { aborted, error } => {
            close_text(app);
            close_thinking(app);
            let completed_plan = app.pending_plan.take();
            let completed_spec = app.pending_spec.take();
            let failed = error.is_some();
            if let Some(turn) = app.turns.last_mut() {
                if let Some(TranscriptLine::Thinking(block)) = turn.response.last_mut()
                    && block.running
                {
                    if !block.partial.is_empty() {
                        block.body.push(std::mem::take(&mut block.partial));
                    }
                    block.running = false;
                }
                freeze_subagent_groups(&mut turn.response, !aborted && error.is_none());
                if let Some(todo) = app.current_todo.as_mut() {
                    todo.running = false;
                }
                if aborted {
                    turn.outcome = TurnOutcome::Aborted;
                    turn.response.push(TranscriptLine::Note {
                        text: cancel_phrase(Some("user")).to_owned(),
                        kind: crate::app::transcript::NoteKind::Info,
                    });
                } else if error.is_some() {
                    turn.outcome = TurnOutcome::Error;
                } else {
                    turn.outcome = TurnOutcome::Done;
                }
                crate::app::transcript::collapse_tool_groups(&mut turn.response);
            }
            if aborted {
                app.status.clear();
            } else if let Some(error) = error {
                let already_reported = app
                    .turns
                    .last()
                    .is_some_and(|turn| turn.outcome == TurnOutcome::Error);
                if !already_reported {
                    app.push_note(
                        format!("Error: {error}"),
                        crate::app::transcript::NoteKind::Error,
                    );
                }
                if let Some(turn) = app.turns.last_mut() {
                    turn.outcome = TurnOutcome::Error;
                }
                app.status
                    .set(ERROR, Some(crate::app::state::StatusTone::Error));
            } else {
                app.status.clear();
            }
            if aborted || failed {
                app.review_completed = false;
            } else {
                let draft_present = !app.input.text.is_empty();
                app.review_completed = completed_plan.is_some() || completed_spec.is_some();
                if let Some(plan) = completed_plan {
                    if draft_present {
                        app.status.notice(PLAN_READY);
                    } else {
                        app.menu = None;
                        app.selection = None;
                        app.page = Some(crate::app::state::PageState::Plan(
                            crate::app::state::PlanReview { plan },
                        ));
                        app.page_scroll = 0;
                    }
                }
                if let Some(spec) = completed_spec {
                    if draft_present {
                        app.status.notice(SPEC_READY);
                    } else {
                        app.menu = None;
                        app.selection = None;
                        app.page = Some(crate::app::state::PageState::Spec(
                            crate::app::state::SpecReview { spec },
                        ));
                        app.page_scroll = 0;
                    }
                }
            }
        }
    }
}

fn apply_core_event(app: &mut App, record: EventRecord) {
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
                append_assistant_text(app, text);
            }
            if let Some(usage) = payload.get("usage").and_then(Value::as_object) {
                let tokens = usage
                    .get("inputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .saturating_add(
                        usage
                            .get("outputTokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    );
                if tokens > 0
                    && let Some(turn) = app.turns.last_mut()
                {
                    turn.tokens_used = turn.tokens_used.saturating_add(tokens);
                    app.tokens_used = turn.tokens_used;
                }
            }
        }
        "tool.call" => {
            let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            let call_id = payload
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let args = payload.get("args").cloned().unwrap_or(Value::Null);
            close_thinking(app);
            if handle_plan_start(app, &args) {
                app.status.set(WAITING_FOR_MODEL, None);
                return;
            }
            if handle_spec_start(app, &args) {
                app.status.set(WAITING_FOR_MODEL, None);
                return;
            }
            if handle_todo_start(app, &args) {
                app.status.set(RUNNING_TOOL, None);
                return;
            }
            if tool == "task" && handle_subagent_start(app, &call_id, &args) {
                app.status.set(WAITING_FOR_SUBAGENT, None);
                return;
            }
            close_text(app);
            let mut line = describe_tool_call(tool, &args);
            line.call_id = call_id;
            line.started_at = Some(Instant::now());
            let name = line.name.clone();
            if let Some(turn) = app.turns.last_mut() {
                append_tool_line(&mut turn.response, line, false);
            }
            app.status.set(format!("Running {name}…"), None);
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
            let elapsed = payload.get("elapsedMs").and_then(Value::as_u64);
            if tool == "task" {
                handle_subagent_end(app, call_id, payload);
                app.status.set(
                    if app
                        .turns
                        .last()
                        .is_some_and(|turn| has_running_subagent(&turn.response))
                    {
                        WAITING_FOR_SUBAGENT
                    } else {
                        WAITING_FOR_MODEL
                    },
                    None,
                );
                return;
            }
            if tool == "plan" || tool == "spec" {
                let has_tool_line = app.turns.last().is_some_and(|turn| {
                    turn.response.iter().any(|line| match line {
                        TranscriptLine::Tool(item) => item.call_id == call_id,
                        _ => false,
                    })
                });
                if !has_tool_line {
                    app.status.set(WAITING_FOR_MODEL, None);
                    return;
                }
            }
            if let Some(turn) = app.turns.last_mut() {
                if is_error {
                    attach_tool_failure(
                        &mut turn.response,
                        call_id,
                        tool,
                        &sanitize_detail(result),
                        elapsed,
                    );
                } else {
                    let details = payload.get("details");
                    attach_tool_result(&mut turn.response, call_id, tool, result, elapsed, details);
                }
            }
            app.status.set(WAITING_FOR_MODEL, None);
        }
        "compaction.start" => {
            let count = payload
                .get("messageCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            app.append_line(TranscriptLine::Markdown {
                text: format!("Compacting context · {count} messages"),
                streaming: false,
            });
            app.status.set(crate::app::copy::COMPACTING, None);
        }
        "compaction.done" => {
            let from = payload.get("fromSeq").and_then(Value::as_u64).unwrap_or(0);
            let to = payload.get("toSeq").and_then(Value::as_u64).unwrap_or(0);
            let chars = payload
                .get("summaryChars")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            app.append_line(TranscriptLine::Markdown {
                text: format!("Context compacted · events {from}–{to} ({chars} chars)"),
                streaming: false,
            });
        }
        "run.aborted" => {
            if let Some(turn) = app.turns.last_mut() {
                turn.outcome = TurnOutcome::Aborted;
            }
        }
        "approval.requested" => {
            let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Approval requested: {tool}"));
        }
        "approval.granted" => {
            let message = if payload
                .get("sessionApproved")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "Approval granted for this session"
            } else if payload
                .get("reviewed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "Approval granted by model review"
            } else {
                "Approval granted"
            };
            app.status.notice(message);
        }
        "approval.denied" => {
            let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Approval denied: {tool}"));
        }
        "approval.reviewed" => {
            let decision = payload
                .get("decision")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Review {decision}: {tool}"));
        }
        "question.asked" => {
            let headers: Vec<&str> = payload
                .get("questions")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("header").and_then(Value::as_str))
                        .collect()
                })
                .unwrap_or_default();
            app.status
                .notice(format!("Question: {}", headers.join(", ")));
        }
        "question.answered" => {
            let outcome = payload.get("outcome").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Question {outcome}"));
        }
        "plan.approved" => {
            let path = payload.get("path").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Plan approved: {path}"));
        }
        "limit.blocked" => {
            let message = payload
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| payload.get("kind").and_then(Value::as_str))
                .unwrap_or("Request blocked by policy");
            app.status.notice(message);
        }
        "file.changed" => {
            let op = payload.get("op").and_then(Value::as_str).unwrap_or("");
            let verb = match op {
                "create" => "created",
                "delete" => "deleted",
                _ => "modified",
            };
            let path = payload.get("path").and_then(Value::as_str).unwrap_or("");
            let seq = payload.get("seq").and_then(Value::as_u64).unwrap_or(0);
            app.status
                .notice(format!("File {verb}: {path} (use /diff {seq})"));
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
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            let files = if files.is_empty() {
                "no files"
            } else {
                files.as_str()
            };
            app.status
                .notice(format!("Rollback {scope} complete: {files}"));
        }
        "breakpoint.paused" => {
            let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Paused: {reason}"));
        }
        "breakpoint.resumed" => {
            let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Resumed: {reason}"));
        }
        "mode.switched" => {
            let from = payload.get("from").and_then(Value::as_str).unwrap_or("");
            let to = payload.get("to").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Mode: {from} → {to}"));
        }
        "model.changed" => {
            let from = payload.get("from").and_then(Value::as_str).unwrap_or("");
            let to = payload.get("to").and_then(Value::as_str).unwrap_or("");
            let suffix = if payload
                .get("appliesNextTurn")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                " (next turn)"
            } else {
                ""
            };
            app.status.notice(format!("Model: {from} → {to}{suffix}"));
        }
        "session.renamed" => {
            let title = payload.get("title").and_then(Value::as_str).unwrap_or("");
            app.status.notice(format!("Session renamed: {title}"));
        }
        "session.archived" => {
            let archived = payload
                .get("archived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            app.status.notice(if archived {
                "Session archived"
            } else {
                "Session unarchived"
            });
        }
        "background-task.started" => {
            let task_id = payload.get("taskId").and_then(Value::as_str).unwrap_or("");
            app.status
                .notice(format!("Background task started: {task_id}"));
        }
        "background-task.finished" => {
            let task_id = payload.get("taskId").and_then(Value::as_str).unwrap_or("");
            let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
            let exit = payload.get("exitCode").and_then(Value::as_i64).unwrap_or(0);
            app.status
                .notice(format!("Background task {task_id}: {status} (exit {exit})"));
        }
        "error" => {
            let message = payload
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Error");
            close_thinking(app);
            app.append_line(TranscriptLine::Note {
                text: format!("Error: {message}"),
                kind: crate::app::transcript::NoteKind::Error,
            });
            if let Some(turn) = app.turns.last_mut() {
                turn.outcome = TurnOutcome::Error;
            }
            app.status
                .set(ERROR, Some(crate::app::state::StatusTone::Error));
        }
        "subagent.finished" => {
            let call_id = payload
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            if call_id.is_empty() {
                return;
            }
            let ok = payload.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let synthetic = serde_json::json!({
                "isError": !ok,
                "elapsedMs": payload.get("durationMs"),
                "details": {
                    "steps": payload.get("steps"),
                    "totalTokens": payload.get("totalTokens"),
                }
            });
            handle_subagent_end(app, call_id, &synthetic);
        }
        "session.created" | "user.input" | "subagent.started" => {}
        _ => {}
    }
}

/// 从历史事件重建对话流（与实时路径共用同一套行模型）。
pub fn load_history(app: &mut App, events: &[EventRecord]) {
    app.turns.clear();
    let mut aborts: Vec<(usize, String)> = Vec::new();
    let mut turn_index: Option<usize> = None;
    for record in events {
        let Ok(value) = serde_json::to_value(&record.event) else {
            continue;
        };
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = value.get("payload").unwrap_or(&Value::Null);
        match kind {
            "user.input" => {
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                app.turns.push(crate::app::transcript::TranscriptTurn {
                    prompt: text,
                    response: Vec::new(),
                    started_at: Instant::now(),
                    tokens_used: 0,
                    outcome: TurnOutcome::Done,
                });
                turn_index = Some(app.turns.len() - 1);
            }
            "llm.response" => {
                if turn_index.is_none() {
                    app.turns.push(crate::app::transcript::TranscriptTurn {
                        prompt: String::new(),
                        response: Vec::new(),
                        started_at: Instant::now(),
                        tokens_used: 0,
                        outcome: TurnOutcome::Done,
                    });
                    turn_index = Some(app.turns.len() - 1);
                }
                let Some(index) = turn_index else {
                    continue;
                };
                let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
                if !text.trim().is_empty() {
                    app.turns[index].response.push(TranscriptLine::Markdown {
                        text: text.to_owned(),
                        streaming: false,
                    });
                }
                let reasoning = payload
                    .get("reasoning")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !reasoning.trim().is_empty() {
                    app.turns[index]
                        .response
                        .push(TranscriptLine::Thinking(TranscriptThinking {
                            header: "Thought".to_owned(),
                            started_at: None,
                            body: reasoning.lines().map(str::to_owned).collect(),
                            partial: String::new(),
                            running: false,
                            expanded: false,
                        }));
                }
                if let Some(calls) = payload.get("toolCalls").and_then(Value::as_array) {
                    for call in calls {
                        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
                        let id = call.get("id").and_then(Value::as_str).unwrap_or("");
                        let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                        if name == "plan"
                            && app.plan_mode
                            && let Some(text) = args.get("plan").and_then(Value::as_str)
                        {
                            let plan = TranscriptPlan {
                                text: text.to_owned(),
                            };
                            app.turns[index]
                                .response
                                .push(TranscriptLine::Plan(plan.clone()));
                            app.latest_plan = Some(plan);
                            continue;
                        }
                        let mut line = describe_tool_call(name, &args);
                        line.call_id = id.to_owned();
                        append_tool_line(&mut app.turns[index].response, line, false);
                    }
                }
            }
            "tool.result" => {
                let Some(index) = turn_index else {
                    continue;
                };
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
                let elapsed = payload.get("elapsedMs").and_then(Value::as_u64);
                if is_error {
                    attach_tool_failure(
                        &mut app.turns[index].response,
                        call_id,
                        tool,
                        &sanitize_detail(result),
                        elapsed,
                    );
                } else {
                    attach_tool_result(
                        &mut app.turns[index].response,
                        call_id,
                        tool,
                        result,
                        elapsed,
                        payload.get("details"),
                    );
                }
            }
            "run.aborted" => {
                if let Some(index) = turn_index {
                    let reason = payload
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("user")
                        .to_owned();
                    aborts.push((index, reason));
                }
            }
            _ => {}
        }
    }
    for (index, reason) in aborts {
        if let Some(turn) = app.turns.get_mut(index) {
            turn.response.push(TranscriptLine::Note {
                text: cancel_phrase(Some(&reason)).to_owned(),
                kind: crate::app::transcript::NoteKind::Info,
            });
        }
    }
    for turn in &mut app.turns {
        crate::app::transcript::collapse_tool_groups(&mut turn.response);
    }
    let _ = Arc::new(());
}

#[cfg(test)]
mod copy_feedback_tests {
    use super::*;
    use std::path::PathBuf;

    use crate::app::copy;
    use crate::app::state::{App, StatusTone};

    fn test_app() -> App {
        App::new(
            "s".to_owned(),
            PathBuf::from("."),
            moros_core::session::SessionMeta {
                id: "s".to_owned(),
                title: String::new(),
                project_root: ".".to_owned(),
                workspace_root: None,
                roots: None,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
                mode: moros_core::events::Mode::Creator,
                archived: false,
                forked_from: None,
            },
            PathBuf::from("."),
        )
    }

    #[test]
    fn copy_outcome_reports_confirmed_unconfirmed_and_failure() {
        let mut app = test_app();
        app.status.set("Thinking…", None);
        apply_copy_outcome(&mut app, true, false);
        assert_eq!(app.status.copy_notice.as_deref(), Some(copy::COPIED));
        assert_eq!(app.status.text, "Thinking…");
        assert!(app.status.copy_notice_until.is_some());

        apply_copy_outcome(&mut app, false, true);
        assert_eq!(
            app.status.copy_notice.as_deref(),
            Some(copy::COPY_SENT_TO_TERMINAL)
        );
        assert_eq!(app.status.text, "Thinking…");

        apply_copy_outcome(&mut app, false, false);
        assert!(app.status.copy_notice.is_none());
        assert_eq!(app.status.text, copy::COPY_FAILED);
        assert_eq!(app.status.tone, Some(StatusTone::Warning));
        assert!(app.status.notice_until.is_some());
    }

    #[test]
    fn stale_copy_completion_is_ignored_until_current_request_arrives() {
        let mut app = test_app();
        app.status.set("Thinking…", None);
        app.copy_request_seq = 2;
        app.active_copy_request = Some(2);
        app.status.show_copy_notice(copy::COPYING);

        apply_runtime_event(
            &mut app,
            RuntimeEvent::CopyFinished {
                request_id: 1,
                system_clipboard: true,
                text: "old".to_owned(),
            },
        );
        assert_eq!(app.status.copy_notice.as_deref(), Some(copy::COPYING));
        assert_eq!(app.active_copy_request, Some(2));

        apply_runtime_event(
            &mut app,
            RuntimeEvent::CopyFinished {
                request_id: 2,
                system_clipboard: true,
                text: "new".to_owned(),
            },
        );
        assert_eq!(app.status.copy_notice.as_deref(), Some(copy::COPIED));
        assert_eq!(app.active_copy_request, None);
        assert_eq!(app.status.text, "Thinking…");
    }
}

#[cfg(test)]
mod plan_review_tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::app::copy;
    use crate::app::menus::{Menu, MenuListState};
    use crate::app::state::{App, PageState, Selection, StatusTone, TextPoint};
    use crate::app::transcript::{SpecStage, TranscriptPlan, TranscriptSpec};

    fn test_app() -> App {
        App::new(
            "s".to_owned(),
            PathBuf::from("."),
            moros_core::session::SessionMeta {
                id: "s".to_owned(),
                title: String::new(),
                project_root: ".".to_owned(),
                workspace_root: None,
                roots: None,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
                mode: moros_core::events::Mode::Creator,
                archived: false,
                forked_from: None,
            },
            PathBuf::from("."),
        )
    }

    fn sample_plan(text: &str) -> TranscriptPlan {
        TranscriptPlan {
            text: text.to_owned(),
        }
    }

    fn sample_spec(stage: SpecStage, text: &str) -> TranscriptSpec {
        TranscriptSpec {
            stage,
            text: text.to_owned(),
        }
    }

    #[test]
    fn empty_draft_opens_plan_and_clears_menus_selection_and_scroll_without_notice() {
        let mut app = test_app();
        app.pending_plan = Some(sample_plan("plan body"));
        app.menu = Some(Menu::Effort {
            state: MenuListState::default(),
            items: vec!["medium".to_owned()],
            current: "medium".to_owned(),
        });
        app.selection = Some(Selection {
            anchor: TextPoint { line: 1, col: 1 },
            focus: TextPoint { line: 1, col: 2 },
            dragging: false,
        });
        app.page_scroll = 12;

        apply_runtime_event(
            &mut app,
            RuntimeEvent::RunEnd {
                aborted: false,
                error: None,
            },
        );

        assert!(matches!(
            app.page,
            Some(PageState::Plan(ref review)) if review.plan.text == "plan body"
        ));
        assert_eq!(app.page_scroll, 0);
        assert!(app.menu.is_none());
        assert!(app.selection.is_none());
        assert!(app.status.notice_until.is_none());
        assert!(app.status.text.is_empty());
        assert!(app.review_completed);
        assert!(app.pending_plan.is_none());
    }

    #[test]
    fn empty_draft_opens_spec_page_without_ready_notice() {
        let mut app = test_app();
        app.pending_spec = Some(sample_spec(SpecStage::Design, "design body"));

        apply_runtime_event(
            &mut app,
            RuntimeEvent::RunEnd {
                aborted: false,
                error: None,
            },
        );

        assert!(matches!(
            app.page,
            Some(PageState::Spec(ref review))
                if review.spec.stage == SpecStage::Design && review.spec.text == "design body"
        ));
        assert!(app.status.notice_until.is_none());
        assert!(app.review_completed);
    }

    #[test]
    fn draft_defers_plan_and_spec_auto_open_with_ready_notice() {
        for (spec, expected) in [(None, copy::PLAN_READY), (Some(()), copy::SPEC_READY)] {
            let mut app = test_app();
            app.input.text = "keep this draft".to_owned();
            app.input.cursor = 4;
            if spec.is_some() {
                app.pending_spec = Some(sample_spec(SpecStage::Tasks, "tasks body"));
            } else {
                app.pending_plan = Some(sample_plan("plan body"));
            }
            let before = Instant::now();

            apply_runtime_event(
                &mut app,
                RuntimeEvent::RunEnd {
                    aborted: false,
                    error: None,
                },
            );

            assert!(app.page.is_none());
            assert_eq!(app.input.text, "keep this draft");
            assert_eq!(app.input.cursor, 4);
            assert_eq!(app.status.text, expected);
            assert_eq!(app.status.tone, Some(StatusTone::Notice));
            let until = app.status.notice_until.expect("ready notice has timeout");
            assert!(until > before);
            assert!(until <= before + Duration::from_millis(1600));
            assert!(app.review_completed);
            assert!(app.pending_plan.is_none());
            assert!(app.pending_spec.is_none());
        }
    }

    #[test]
    fn aborted_or_failed_run_discards_pending_review_and_clears_gate() {
        let mut aborted = test_app();
        aborted.pending_plan = Some(sample_plan("plan"));
        aborted.pending_spec = Some(sample_spec(SpecStage::Requirements, "spec"));
        aborted.review_completed = true;
        apply_runtime_event(
            &mut aborted,
            RuntimeEvent::RunEnd {
                aborted: true,
                error: None,
            },
        );
        assert!(aborted.page.is_none());
        assert!(aborted.pending_plan.is_none());
        assert!(aborted.pending_spec.is_none());
        assert!(!aborted.review_completed);

        let mut failed = test_app();
        failed.pending_spec = Some(sample_spec(SpecStage::Requirements, "spec"));
        failed.review_completed = true;
        apply_runtime_event(
            &mut failed,
            RuntimeEvent::RunEnd {
                aborted: false,
                error: Some("provider failed".to_owned()),
            },
        );
        assert!(failed.page.is_none());
        assert!(failed.pending_spec.is_none());
        assert!(!failed.review_completed);
        assert_eq!(failed.status.tone, Some(StatusTone::Error));
    }

    #[test]
    fn new_turn_resets_review_gate() {
        let mut app = test_app();
        app.review_completed = true;
        app.start_turn("next".to_owned());
        assert!(!app.review_completed);
    }
}
