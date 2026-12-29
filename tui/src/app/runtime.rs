//! 运行时事件翻译：Core 事件、流式增量与回合收尾写入对话流。

use std::sync::Arc;
use std::time::Instant;

use moros_core::events::EventRecord;
use serde_json::Value;

use crate::app::copy::{
    ERROR, PLAN_READY, RUNNING_TOOL, SPEC_READY, THINKING, WAITING_FOR_MODEL, WAITING_FOR_SUBAGENT,
    WRITING_RESPONSE, WRITING_TOOL_CALL, cancel_phrase, format_duration, retry_status,
};
use crate::app::question::{QuestionItem, QuestionOption, QuestionPromptState, QuestionRequest};
use crate::app::state::App;
use crate::app::transcript::{
    SpecStage, SubagentRunView, SubagentStatus, TodoStatus, TranscriptLine, TranscriptPlan,
    TranscriptSpec, TranscriptSubagentGroup, TranscriptThinking, TurnOutcome, append_tool_line,
    attach_tool_result, collapse_tool_groups, describe_tool_line, sanitize_detail, sanitize_line,
};
use crate::render::copy::tool_running;
use crate::render::describe::display_tool_name;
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
}

pub fn apply_copy_outcome(app: &mut App, system_clipboard: bool, osc52_written: bool) {
    if system_clipboard {
        app.toast.copy_success(crate::app::copy::COPIED);
    } else if osc52_written {
        app.toast
            .copy_success(crate::app::copy::COPY_SENT_TO_TERMINAL);
    } else {
        app.toast.warning(crate::app::copy::COPY_FAILED);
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

pub fn is_core_runtime_event(event: &RuntimeEvent) -> bool {
    matches!(event, RuntimeEvent::Core(_))
}

fn spec_stage_slug(stage: SpecStage) -> &'static str {
    match stage {
        SpecStage::Requirements => "requirements",
        SpecStage::Design => "design",
        SpecStage::Tasks => "tasks",
    }
}

/// 原版 `turn.ts` 的 `closeText`：仅结束当前文本块的 streaming 状态，正文保留在原位置。
fn close_text(app: &mut App) {
    let Some(index) = app.active_text_index.take() else {
        return;
    };
    if let Some(turn) = app.turns.last_mut()
        && let Some(TranscriptLine::Markdown { streaming, .. }) = turn.response.get_mut(index)
    {
        *streaming = false;
    }
}

/// 原版 `turn.ts` 的 `closeThinking`：未成行 partial 落进正文并改写成 `Thought for <dur>`。
fn close_thinking(app: &mut App) {
    let Some(index) = app.active_thinking_index.take() else {
        return;
    };
    if let Some(turn) = app.turns.last_mut()
        && let Some(TranscriptLine::Thinking(block)) = turn.response.get_mut(index)
    {
        if !block.partial.is_empty() {
            let line = std::mem::take(&mut block.partial);
            block.body.push(line);
        }
        let duration_ms = block
            .started_at
            .map(|started| started.elapsed().as_millis() as u64)
            .unwrap_or(0);
        block.header = format!("Thought for {}", format_duration(duration_ms));
        block.running = false;
    }
}

fn append_assistant_text(app: &mut App, delta: &str) {
    if delta.is_empty() {
        return;
    }
    if app.turns.is_empty() {
        app.push_turn_fallback();
    }
    if let Some(index) = app.active_text_index
        && let Some(turn) = app.turns.last_mut()
        && let Some(TranscriptLine::Markdown { text, streaming }) = turn.response.get_mut(index)
        && *streaming
    {
        text.push_str(delta);
        return;
    }
    if let Some(turn) = app.turns.last_mut() {
        turn.response.push(TranscriptLine::Markdown {
            text: delta.to_owned(),
            streaming: true,
        });
        app.active_text_index = turn.response.len().checked_sub(1);
    }
}

/// 原版 `turn.ts` 的 `appendLine`：先 `closeText`，再入当前 turn 末尾。
fn append_line_active(app: &mut App, line: TranscriptLine) {
    close_text(app);
    if app.turns.is_empty() {
        app.push_turn_fallback();
    }
    if let Some(turn) = app.turns.last_mut() {
        turn.response.push(line);
    }
}

fn append_reasoning(app: &mut App, delta: &str) {
    if delta.is_empty() {
        app.status.set_turn(THINKING);
        return;
    }
    let has_running = app
        .active_thinking_index
        .and_then(|index| {
            app.turns
                .last()
                .and_then(|turn| turn.response.get(index))
                .and_then(|line| match line {
                    TranscriptLine::Thinking(block) if block.running => Some(()),
                    _ => None,
                })
        })
        .is_some();

    if !has_running {
        if delta.trim().is_empty() {
            app.status.set_turn(THINKING);
            return;
        }
        if app.turns.is_empty() {
            app.push_turn_fallback();
        }
        if let Some(turn) = app.turns.last_mut() {
            turn.response
                .push(TranscriptLine::Thinking(TranscriptThinking {
                    header: THINKING.to_owned(),
                    started_at: Some(Instant::now()),
                    body: Vec::new(),
                    partial: String::new(),
                    running: true,
                    expanded: false,
                }));
            app.active_thinking_index = turn.response.len().checked_sub(1);
        }
    }

    if let Some(index) = app.active_thinking_index
        && let Some(turn) = app.turns.last_mut()
        && let Some(TranscriptLine::Thinking(block)) = turn.response.get_mut(index)
    {
        block.partial.push_str(delta);
        while let Some(pos) = block.partial.find('\n') {
            let rest = block.partial.split_off(pos + 1);
            let mut line = std::mem::take(&mut block.partial);
            line.truncate(line.len().saturating_sub(1));
            let clean = sanitize_line(&line);
            if !clean.is_empty() {
                block.body.push(clean);
            }
            block.partial = rest;
        }
    }
    app.status.set_turn(THINKING);
}

fn first_line(text: &str, limit: usize) -> String {
    let raw = text.split('\n').next().unwrap_or("");
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned();
    let count = clean.chars().count();
    if count <= limit {
        clean
    } else {
        let truncated: String = clean.chars().take(limit.saturating_sub(1)).collect();
        format!("{truncated}…")
    }
}

fn short_reason(reason: &str) -> String {
    let head = reason.split('\n').next().unwrap_or("");
    let clean: String = head
        .chars()
        .map(|c| {
            if (c as u32) < 0x20 || c as u32 == 0x7f {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_owned();
    let count = clean.chars().count();
    if count <= 40 {
        clean
    } else {
        let truncated: String = clean.chars().take(39).collect();
        format!("{truncated}…")
    }
}

fn trim_ellipsis(text: &str) -> &str {
    text.trim_end_matches(['.', '…']).trim_end()
}

fn subagent_stats(content: &str) -> (Option<u64>, Option<u64>) {
    const NEEDLE: &str = "[subagent] steps: ";
    let Some(pos) = content.find(NEEDLE) else {
        return (None, None);
    };
    let rest = &content[pos + NEEDLE.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let after_digits = &rest[digits.len()..];
    let Some(tail) = after_digits.strip_prefix(" · tokens: ") else {
        return (None, None);
    };
    let tok_digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    (digits.parse::<u64>().ok(), tok_digits.parse::<u64>().ok())
}

fn handle_plan_start(app: &mut App, tool: &str, args: &Value) -> bool {
    if tool != "plan" || !app.plan_mode {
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
    append_line_active(app, TranscriptLine::Plan(plan.clone()));
    app.latest_plan = Some(plan.clone());
    app.pending_plan = Some(plan);
    app.status.set_turn(WAITING_FOR_MODEL);
    true
}

fn handle_spec_start(app: &mut App, tool: &str, args: &Value) -> bool {
    if tool != "spec" {
        return false;
    }
    let Some(active) = app.spec_active.as_ref() else {
        return false;
    };
    let active_stage = active.stage;

    let Some(stage_str) = args.get("stage").and_then(Value::as_str) else {
        return false;
    };
    if !matches!(stage_str, "requirements" | "design" | "tasks")
        || stage_str != spec_stage_slug(active_stage)
    {
        return false;
    }
    let stage = match stage_str {
        "design" => SpecStage::Design,
        "tasks" => SpecStage::Tasks,
        _ => SpecStage::Requirements,
    };
    let Some(content) = args.get("content").and_then(Value::as_str) else {
        return false;
    };
    if content.trim().is_empty() {
        return false;
    }
    let card = TranscriptSpec {
        stage,
        text: content.to_owned(),
    };
    append_line_active(app, TranscriptLine::Spec(card.clone()));
    app.pending_spec = Some(card.clone());
    app.latest_spec = Some(card);
    app.status.set_turn(WAITING_FOR_MODEL);
    true
}

fn handle_todo_start(app: &mut App, tool: &str, args: &Value) -> bool {
    if tool != "todo" || app.plan_mode {
        return false;
    }
    let Some(card_render) = crate::render::todo::todo_card_from_args(args) else {
        return false;
    };
    let clock = crate::app::bridge::Clock::now();
    if card_render.items.is_empty() {
        app.current_todo = None;
        app.status.set_turn(RUNNING_TOOL);
        return true;
    }
    if crate::render::todo::todo_card_finished(&card_render) {
        let mut card = crate::app::bridge::todo_from_render(&card_render, &clock);
        card.running = false;
        append_line_active(app, TranscriptLine::Todo(card));
        app.current_todo = None;
        app.status.set_turn(RUNNING_TOOL);
        return true;
    }

    let current_key = card_render
        .items
        .iter()
        .find(|item| item.status == crate::render::todo::TranscriptTodoStatus::InProgress)
        .map(|item| item.content.clone());
    let previous_key = app.current_todo.as_ref().and_then(|prev| {
        prev.items
            .iter()
            .find(|item| item.status == TodoStatus::InProgress)
            .map(|item| item.content.clone())
    });
    let prev_started = app
        .current_todo
        .as_ref()
        .and_then(|prev| prev.task_started_at);

    let mut card = crate::app::bridge::todo_from_render(&card_render, &clock);
    card.running = true;
    card.task_started_at = if current_key.is_some() && current_key == previous_key {
        prev_started.or(Some(Instant::now()))
    } else if current_key.is_some() {
        Some(Instant::now())
    } else {
        None
    };
    app.current_todo = Some(card);
    app.status.set_turn(RUNNING_TOOL);
    true
}

fn handle_subagent_start(app: &mut App, tool: &str, call_id: &str, args: &Value) -> bool {
    if tool != "task" || app.plan_mode {
        return false;
    }
    let task = args
        .get("task")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let member = SubagentRunView {
        call_id: call_id.to_owned(),
        task,
        status: SubagentStatus::Running,
        duration_ms: None,
        steps: None,
        total_tokens: None,
        failure: None,
        expanded: false,
    };
    if app.turns.is_empty() {
        app.push_turn_fallback();
    }
    let last_is_group = app
        .turns
        .last()
        .is_some_and(|turn| matches!(turn.response.last(), Some(TranscriptLine::SubagentGroup(_))));
    if last_is_group {
        if let Some(turn) = app.turns.last_mut()
            && let Some(TranscriptLine::SubagentGroup(group)) = turn.response.last_mut()
        {
            group.members.push(member.clone());
        }
    } else {
        close_text(app);
        if let Some(turn) = app.turns.last_mut() {
            turn.response
                .push(TranscriptLine::SubagentGroup(TranscriptSubagentGroup {
                    members: vec![member],
                    started_at: Instant::now(),
                    started_at_epoch: None,
                    duration_ms: None,
                    total_tokens: None,
                    expanded: false,
                }));
        }
    }
    app.status.set_turn(WAITING_FOR_SUBAGENT);
    true
}

fn handle_subagent_end(
    app: &mut App,
    call_id: &str,
    result: &str,
    is_error: bool,
    duration_ms: u64,
) -> bool {
    let (steps, total_tokens) = subagent_stats(result);
    let now_ms = crate::app::bridge::epoch_now_ms();
    let clock = crate::app::bridge::Clock::now();
    let Some(turn) = app.turns.last_mut() else {
        return false;
    };
    for line in &mut turn.response {
        if let TranscriptLine::SubagentGroup(group) = line
            && let Some(member) = group.members.iter_mut().find(|m| m.call_id == call_id)
        {
            member.status = if is_error {
                SubagentStatus::Failed
            } else {
                SubagentStatus::Done
            };
            member.duration_ms = Some(duration_ms);
            member.steps = steps;
            member.total_tokens = total_tokens;
            if is_error {
                member.failure = Some(result.to_owned());
            }
            if group
                .members
                .iter()
                .all(|m| m.status != SubagentStatus::Running)
            {
                let group_started_ms = group
                    .started_at_epoch
                    .unwrap_or_else(|| clock.to_epoch(group.started_at));
                group.duration_ms = Some((now_ms - group_started_ms).max(0.0) as u64);
                group.total_tokens = Some(
                    group
                        .members
                        .iter()
                        .map(|m| m.total_tokens.unwrap_or(0))
                        .sum(),
                );
            }
            return true;
        }
    }
    false
}

fn handle_tool_start(app: &mut App, tool: &str, call_id: &str, args: &Value) {
    close_thinking(app);
    if handle_plan_start(app, tool, args)
        || handle_spec_start(app, tool, args)
        || handle_todo_start(app, tool, args)
        || handle_subagent_start(app, tool, call_id, args)
    {
        return;
    }
    let workspace_root = app.project_root.to_string_lossy().to_string();
    let mut line = describe_tool_line(tool, args, call_id, Some(&workspace_root));
    line.started_at = Some(Instant::now());
    let name = line.name.clone();
    close_text(app);
    if app.turns.is_empty() {
        app.push_turn_fallback();
    }
    if let Some(turn) = app.turns.last_mut() {
        append_tool_line(&mut turn.response, line, false);
    }
    app.status.set_turn(tool_running(&name));
}

#[allow(clippy::too_many_arguments)]
fn handle_tool_end(
    app: &mut App,
    name: &str,
    call_id: &str,
    is_error: bool,
    duration_ms: u64,
    content: &str,
    details: &Value,
    summary: &str,
) {
    if name == "plan" || name == "spec" {
        let has_tool_line = app.turns.last().is_some_and(|turn| {
            turn.response.iter().any(|line| match line {
                TranscriptLine::Tool(tool) => tool.call_id == call_id,
                _ => false,
            })
        });
        if !has_tool_line {
            app.status.set_turn(WAITING_FOR_MODEL);
            return;
        }
    }

    if name == "task" && handle_subagent_end(app, call_id, content, is_error, duration_ms) {
        let has_running = app.turns.last().is_some_and(|turn| {
            turn.response.iter().any(|line| match line {
                TranscriptLine::SubagentGroup(group) => group
                    .members
                    .iter()
                    .any(|member| member.status == SubagentStatus::Running),
                _ => false,
            })
        });
        app.status.set_turn(if has_running {
            WAITING_FOR_SUBAGENT
        } else {
            WAITING_FOR_MODEL
        });
        return;
    }

    if let Some(turn) = app.turns.last_mut() {
        let clock = crate::app::bridge::Clock::now();
        let mut r_lines = crate::app::bridge::response_to_render(&turn.response, &clock);
        if is_error {
            let top_idx =
                crate::render::transcript::model::take_tool_for_failure(&mut r_lines, call_id);
            let mut attached = false;
            if let Some(idx) = top_idx
                && let Some(crate::render::transcript::types::TranscriptLine::Tool(tool)) =
                    r_lines.get_mut(idx)
            {
                crate::render::transcript::model::attach_tool_failure(
                    tool,
                    &sanitize_detail(content),
                    Some(duration_ms as f64),
                );
                attached = true;
            }
            if !attached {
                r_lines.push(crate::render::transcript::types::TranscriptLine::Tool(
                    crate::render::transcript::types::TranscriptTool {
                        name: display_tool_name(name),
                        detail: summary.to_owned(),
                        full_detail: None,
                        detail_kind: None,
                        link_target: None,
                        detail_expanded: false,
                        metric: None,
                        is_error: true,
                        duration_ms: Some(duration_ms as f64),
                        started_at: None,
                        call_id: Some(call_id.to_owned()),
                        group: None,
                        result: None,
                        result_expanded: false,
                    },
                ));
            }
        } else {
            crate::app::transcript::attach_tool_result_render(
                &mut r_lines,
                call_id,
                name,
                content,
                Some(duration_ms as f64),
                Some(details),
            );
        }
        turn.response = crate::app::bridge::response_from_render(&r_lines, &clock);
    }
    app.status.set_turn(WAITING_FOR_MODEL);
}

pub fn apply_runtime_event(app: &mut App, event: RuntimeEvent) {
    match event {
        RuntimeEvent::Text(delta) => {
            app.streamed_text = true;
            close_thinking(app);
            append_assistant_text(app, &delta);
            app.status.set_turn(WRITING_RESPONSE);
        }
        RuntimeEvent::Reasoning(delta) => append_reasoning(app, &delta),
        RuntimeEvent::Warning(message) => {
            append_line_active(
                app,
                TranscriptLine::Note {
                    text: message,
                    kind: crate::app::transcript::NoteKind::Warning,
                },
            );
        }
        RuntimeEvent::ServiceWarning(message) => {
            app.push_runtime_warning(&message);
        }
        RuntimeEvent::Retry => {
            app.streamed_text = false;
            close_text(app);
            close_thinking(app);
            let reason_raw = short_reason("Stream interrupted");
            let reason = trim_ellipsis(&reason_raw);
            app.status.set_turn_tone(
                retry_status(1, 3, reason),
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
            app.toast.notice(message);
        }
        RuntimeEvent::Core(record) => apply_core_event(app, record),
        RuntimeEvent::CompactionStart {
            messages,
            tokens_before,
        } => {
            close_text(app);
            app.append_line(TranscriptLine::Plain(format!(
                "Compacting context · {messages} messages · ~{tokens_before} tokens"
            )));
            app.status.set_turn(crate::app::copy::COMPACTING);
        }
        RuntimeEvent::CompactionEnd {
            tokens_before,
            tokens_after,
            degraded,
        } => {
            close_text(app);
            if degraded {
                app.append_line(TranscriptLine::Note {
                    text: format!(
                        "Context compacted by dropping older messages · ~{tokens_before} → ~{tokens_after} tokens (summary failed)"
                    ),
                    kind: crate::app::transcript::NoteKind::Warning,
                });
            } else {
                app.append_line(TranscriptLine::Plain(format!(
                    "Context compacted · ~{tokens_before} → ~{tokens_after} tokens"
                )));
            }
        }
        RuntimeEvent::CompactionSkipped(message) => {
            close_text(app);
            app.append_line(TranscriptLine::Plain(format!("  {message}")));
        }
        RuntimeEvent::CompactionFailed(message) => {
            close_text(app);
            app.append_line(TranscriptLine::Note {
                text: format!("Error: {message}"),
                kind: crate::app::transcript::NoteKind::Error,
            });
        }
        RuntimeEvent::ReviewProgress(line) => {
            if app.review_running {
                app.status.set_turn(line);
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
            app.status.clear();
            app.toast.error(crate::app::copy::REVIEW_FAILED);
            app.command_note(
                "/review",
                format!("Error: review failed · {error}"),
                crate::app::transcript::NoteKind::Error,
            );
        }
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
                if app.status.text == crate::app::copy::CHECKING_MCP {
                    app.status.clear();
                }
                crate::app::mcp::set_page_status(
                    app,
                    Some(crate::app::copy::MCP_HEALTH_CHECK_FAILED.to_owned()),
                    Some(crate::app::state::McpStatusTone::Error),
                );
                app.toast.error(crate::app::copy::MCP_HEALTH_CHECK_FAILED);
                app.command_note(
                    "/mcps",
                    crate::app::copy::failure("MCP health check", &error),
                    crate::app::transcript::NoteKind::Error,
                );
            }
        },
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
                if app.status.text == crate::app::copy::reconnecting(&name) {
                    app.status.clear();
                }
                crate::app::mcp::set_page_status(
                    app,
                    Some(crate::app::copy::MCP_RECONNECT_FAILED.to_owned()),
                    Some(crate::app::state::McpStatusTone::Error),
                );
                app.toast.error(crate::app::copy::MCP_RECONNECT_FAILED);
                app.command_note(
                    "/mcps",
                    crate::app::copy::failure("MCP reconnect", &error),
                    crate::app::transcript::NoteKind::Error,
                );
            }
        },

        RuntimeEvent::RunEnd { aborted, error } => {
            close_thinking(app);
            close_text(app);
            let completed_plan = if !aborted && error.is_none() {
                app.pending_plan.take()
            } else {
                app.pending_plan = None;
                None
            };
            let completed_spec = if !aborted && error.is_none() {
                app.pending_spec.take()
            } else {
                app.pending_spec = None;
                None
            };
            if let Some(todo) = app.current_todo.as_mut() {
                todo.running = false;
            }

            let existing_outcome = app
                .turns
                .last()
                .map(|turn| turn.outcome)
                .unwrap_or(TurnOutcome::Done);
            if aborted {
                if existing_outcome != TurnOutcome::Aborted {
                    append_line_active(
                        app,
                        TranscriptLine::Note {
                            text: cancel_phrase(Some("user")).to_owned(),
                            kind: crate::app::transcript::NoteKind::Info,
                        },
                    );
                }
                if let Some(turn) = app.turns.last_mut() {
                    turn.outcome = TurnOutcome::Aborted;
                }
            } else if let Some(err_msg) = &error {
                if existing_outcome != TurnOutcome::Error {
                    append_line_active(
                        app,
                        TranscriptLine::Note {
                            text: format!("Error: {err_msg}"),
                            kind: crate::app::transcript::NoteKind::Error,
                        },
                    );
                }
                if let Some(turn) = app.turns.last_mut() {
                    turn.outcome = TurnOutcome::Error;
                }
            } else if existing_outcome == TurnOutcome::Running
                && let Some(turn) = app.turns.last_mut()
            {
                turn.outcome = TurnOutcome::Done;
            }

            let failed = error.is_some() && !aborted;
            let frozen_now_ms = crate::app::bridge::epoch_now_ms();
            let clock = crate::app::bridge::Clock::now();
            if let Some(turn) = app.turns.last_mut() {
                for line in &mut turn.response {
                    if let TranscriptLine::SubagentGroup(group) = line {
                        let group_elapsed = (frozen_now_ms
                            - group
                                .started_at_epoch
                                .unwrap_or_else(|| clock.to_epoch(group.started_at)))
                        .max(0.0) as u64;
                        for member in &mut group.members {
                            if member.status == SubagentStatus::Running {
                                member.status = if aborted || failed {
                                    SubagentStatus::Failed
                                } else {
                                    SubagentStatus::Done
                                };
                                member.duration_ms = Some(group_elapsed);
                                if member.status == SubagentStatus::Failed {
                                    member.failure = Some(
                                        crate::render::copy::transcript::SUBAGENT_NO_RESULT
                                            .to_owned(),
                                    );
                                }
                            }
                        }
                        group.duration_ms = Some(group_elapsed);
                        group.total_tokens = Some(
                            group
                                .members
                                .iter()
                                .map(|m| m.total_tokens.unwrap_or(0))
                                .sum(),
                        );
                    }
                }
                collapse_tool_groups(&mut turn.response);
            }
            app.active_text_index = None;
            app.active_thinking_index = None;

            app.status.clear();
            if failed {
                app.toast.error(ERROR);
            }

            if aborted || failed {
                app.review_completed = false;
            } else {
                let draft_present = !app.input.text.trim().is_empty();
                app.review_completed = completed_plan.is_some() || completed_spec.is_some();
                if let Some(plan) = completed_plan {
                    if draft_present {
                        app.toast.notice(PLAN_READY);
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
                        app.toast.notice(SPEC_READY);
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

mod history;
pub use history::load_history;
use history::*;

#[cfg(test)]
#[path = "runtime_copy_tests.rs"]
mod copy_feedback_tests;

#[cfg(test)]
#[path = "runtime_plan_tests.rs"]
mod plan_review_tests;
