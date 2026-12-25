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
                close_thinking(app);
                append_assistant_text(app, text);
                app.status.set_turn(WRITING_RESPONSE);
            }
            if payload.get("usage").and_then(Value::as_object).is_some() {
                let usage = payload.get("usage").unwrap();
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

fn ensure_history_turn(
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
#[cfg(test)]
mod copy_feedback_tests {
    use super::*;
    use std::path::PathBuf;

    use crate::app::copy;
    use crate::app::state::App;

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
        app.status.set_turn("Thinking…");
        apply_copy_outcome(&mut app, true, false);
        assert_eq!(app.toast.active_text(), Some(copy::COPIED));
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Success)
        );
        assert_eq!(app.status.text, "Thinking…");
        assert!(app.toast.transient_until().is_some());

        apply_copy_outcome(&mut app, false, true);
        assert_eq!(app.toast.active_text(), Some(copy::COPY_SENT_TO_TERMINAL));
        assert_eq!(app.status.text, "Thinking…");

        apply_copy_outcome(&mut app, false, false);
        assert_eq!(app.toast.active_text(), Some(copy::COPY_FAILED));
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Warning)
        );
        assert_eq!(app.status.text, "Thinking…");
        assert!(app.toast.transient_until().is_some());
    }

    #[test]
    fn load_history_shows_transcript_with_empty_input() {
        let events: Vec<EventRecord> = serde_json::from_value(serde_json::json!([
            { "seq": 1, "ts": "t", "type": "user.input", "payload": { "text": "hi" } },
            { "seq": 2, "ts": "t", "type": "llm.response", "payload": {
                "text": "hello back", "toolCalls": [],
                "usage": { "inputTokens": 1, "outputTokens": 1 }, "stopReason": "stop"
            } }
        ]))
        .unwrap();
        let mut app = test_app();
        load_history(&mut app, &events);
        assert!(
            app.has_input,
            "restored history must stay visible when input is empty"
        );
        assert!(app.input.text.is_empty());
        let frame = crate::app::view_bridge::build_screen_frame(&mut app, 80, 24);
        let plain: Vec<String> = frame
            .lines
            .iter()
            .map(|line| crate::term::text::strip_ansi(line))
            .collect();
        assert!(
            plain.iter().any(|line| line.contains("hi"))
                && plain.iter().any(|line| line.contains("hello back")),
            "history should render before any typing: {plain:?}"
        );

        let mut empty = test_app();
        load_history(&mut empty, &[]);
        assert!(!empty.has_input, "brand-new session keeps startup screen");
    }

    #[test]
    fn approval_granted_does_not_emit_toast() {
        for payload in [
            serde_json::json!({ "tool": "web_fetch", "decisionMs": 0 }),
            serde_json::json!({ "tool": "web_fetch", "decisionMs": 1, "sessionApproved": true }),
            serde_json::json!({ "tool": "web_fetch", "decisionMs": 2, "reviewed": true }),
        ] {
            let record: EventRecord = serde_json::from_value(serde_json::json!({
                "seq": 1,
                "ts": "t",
                "type": "approval.granted",
                "payload": payload
            }))
            .unwrap();
            let mut app = test_app();
            apply_runtime_event(&mut app, RuntimeEvent::Core(record));
            assert!(
                app.toast.active().is_none(),
                "approval.granted must not show toast for payload {payload}"
            );
        }
    }

    #[test]
    fn session_renamed_updates_title_without_toast() {
        let record: EventRecord = serde_json::from_value(serde_json::json!({
            "seq": 1,
            "ts": "t",
            "type": "session.renamed",
            "payload": { "title": "你能做什么" }
        }))
        .unwrap();
        let mut app = test_app();
        apply_runtime_event(&mut app, RuntimeEvent::Core(record));
        assert_eq!(app.meta.title, "你能做什么");
        assert!(
            app.toast.active().is_none(),
            "automatic session rename must not occupy the status line"
        );
    }

    #[test]
    fn redundant_panel_and_file_notices_do_not_emit_toast() {
        for (ty, payload) in [
            (
                "approval.requested",
                serde_json::json!({
                    "id": "approval-1",
                    "tool": "bash",
                    "args": { "command": "ls" },
                    "reason": "run command"
                }),
            ),
            (
                "question.asked",
                serde_json::json!({
                    "id": "question-1",
                    "toolCallId": "call-1",
                    "questions": [{
                        "header": "Pick one",
                        "question": "Which one?",
                        "options": [{ "label": "A" }],
                        "multiSelect": false
                    }]
                }),
            ),
            (
                "file.changed",
                serde_json::json!({
                    "path": "src/main.rs",
                    "op": "modify",
                    "snapshotId": "snapshot-1"
                }),
            ),
        ] {
            let record: EventRecord = serde_json::from_value(serde_json::json!({
                "seq": 7,
                "ts": "t",
                "type": ty,
                "payload": payload
            }))
            .unwrap();
            let mut app = test_app();
            apply_runtime_event(&mut app, RuntimeEvent::Core(record));
            assert!(
                app.toast.active().is_none(),
                "{ty} must not occupy the status line"
            );
        }
    }

    #[test]
    fn background_task_events_track_active_watchers_and_emit_toast() {
        let mut app = test_app();
        let event = |seq: u64, ty: &str, payload: serde_json::Value| -> EventRecord {
            serde_json::from_value(serde_json::json!({
                "seq": seq,
                "ts": "t",
                "type": ty,
                "payload": payload
            }))
            .unwrap()
        };
        apply_runtime_event(
            &mut app,
            RuntimeEvent::Core(event(
                1,
                "background-task.started",
                serde_json::json!({ "taskId": "task-a" }),
            )),
        );
        apply_runtime_event(
            &mut app,
            RuntimeEvent::Core(event(
                2,
                "background-task.started",
                serde_json::json!({ "taskId": "task-b" }),
            )),
        );
        assert_eq!(app.background_tasks.len(), 2);
        assert!(
            app.toast
                .active_text()
                .is_some_and(|text| text.contains("Task started"))
        );

        apply_runtime_event(
            &mut app,
            RuntimeEvent::Core(event(
                3,
                "background-task.finished",
                serde_json::json!({ "taskId": "task-a", "status": "exited", "exitCode": 0 }),
            )),
        );
        assert_eq!(app.background_tasks.len(), 1);
        assert!(app.background_tasks.contains("task-b"));
        assert!(
            app.toast
                .active_text()
                .is_some_and(|text| text.contains("Task task-a"))
        );

        apply_runtime_event(
            &mut app,
            RuntimeEvent::Core(event(
                4,
                "background-task.finished",
                serde_json::json!({ "taskId": "task-b", "status": "stopped", "exitCode": 143 }),
            )),
        );
        assert!(app.background_tasks.is_empty());
    }
}

#[cfg(test)]
mod plan_review_tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::app::copy;
    use crate::app::menus::{Menu, MenuListState};
    use crate::app::state::{App, PageState, Selection, TextPoint};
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
            persistent: false,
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
        assert!(app.toast.active().is_none());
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
        assert!(app.toast.active().is_none());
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
            assert_eq!(app.toast.active_text(), Some(expected));
            assert_eq!(
                app.toast.active_tone(),
                Some(crate::kit::toast::ToastTone::Info)
            );
            let until = app
                .toast
                .transient_until()
                .expect("ready toast has timeout");
            assert!(until > before);
            assert!(until <= before + Duration::from_millis(3200));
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
        assert!(aborted.status.text.is_empty());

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
        assert!(failed.status.text.is_empty());
        assert_eq!(failed.toast.active_text(), Some(ERROR));
        assert_eq!(
            failed.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Error)
        );
    }

    #[test]
    fn new_turn_resets_review_gate() {
        let mut app = test_app();
        app.review_completed = true;
        app.start_turn("next".to_owned());
        assert!(!app.review_completed);
    }
}
