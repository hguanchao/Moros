//! 会话导出纯渲染：JSON 可回放快照、Markdown 人读记录与自包含 HTML。
//!
//! 对应原 `packages/core/src/session/session-export.ts`；本模块只做字符串渲染，
//! 不读事件流、不解析路径、不写文件，沙箱与原子落盘由后续 Core/`SessionManager` 编排。

use std::borrow::Cow;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use super::event_store::format_iso8601;
use super::session_title::is_js_whitespace;
use crate::events::{
    AbortReason, BackgroundTaskStatus, BreakpointReason, Event, EventRecord, FileChangeOp, Mode,
    QuestionOutcome, Rating, ReviewDecision, RollbackScope,
};

/// 导出渲染中单条文本的上限；完整内容仍在事件流中，导出只做展示裁剪。
const MAX_TEXT_CHARS: usize = 8_000;
const TRUNCATION_SUFFIX: &str = "\n… (truncated for export)";

/// 会话导出支持的三种格式；由目标文件扩展名决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionExportFormat {
    Json,
    Markdown,
    Html,
}

/// 一次导出的结果；路径为经沙箱校验后的绝对路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExportResult {
    pub path: String,
    pub format: SessionExportFormat,
    pub bytes: usize,
    /// 目标文件原本不存在。
    pub created: bool,
}

/// 导出文件头实际使用的会话元数据子集。
///
/// 与 `SessionManager` 的完整 `SessionMeta` 解耦，后续由会话管理层转换。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionExportMeta {
    pub id: String,
    pub title: String,
    pub project_root: String,
    pub mode: Mode,
    pub created_at: String,
}

/// 把会话事件流渲染成指定格式的导出内容，导出时间取当前 UTC 时间。
pub fn render_session_export(
    meta: &SessionExportMeta,
    events: &[EventRecord],
    format: SessionExportFormat,
) -> String {
    let exported_at = format_iso8601(SystemTime::now());
    render_session_export_at(meta, events, format, &exported_at)
}

/// 使用显式导出时间渲染会话导出内容，便于快照逐字比对。
pub fn render_session_export_at(
    meta: &SessionExportMeta,
    events: &[EventRecord],
    format: SessionExportFormat,
    exported_at: &str,
) -> String {
    match format {
        SessionExportFormat::Json => render_json(meta, events, exported_at),
        SessionExportFormat::Html => render_html(meta, events, exported_at),
        SessionExportFormat::Markdown => render_markdown(meta, events, exported_at),
    }
}

#[derive(Serialize)]
struct JsonExport<'a> {
    schema: &'static str,
    version: u32,
    #[serde(rename = "exportedAt")]
    exported_at: &'a str,
    session: JsonSession<'a>,
    #[serde(rename = "eventCount")]
    event_count: usize,
    #[serde(rename = "lastSeq")]
    last_seq: u64,
    replayable: bool,
    events: &'a [EventRecord],
}

#[derive(Serialize)]
struct JsonSession<'a> {
    id: &'a str,
    title: &'a str,
    #[serde(rename = "projectRoot")]
    project_root: &'a str,
    mode: &'static str,
    #[serde(rename = "createdAt")]
    created_at: &'a str,
}

fn render_json(meta: &SessionExportMeta, events: &[EventRecord], exported_at: &str) -> String {
    let snapshot = JsonExport {
        schema: "moros.session-export",
        version: 1,
        exported_at,
        session: JsonSession {
            id: &meta.id,
            title: &meta.title,
            project_root: &meta.project_root,
            mode: mode_word(meta.mode),
            created_at: &meta.created_at,
        },
        event_count: events.len(),
        last_seq: last_seq(events),
        replayable: true,
        events,
    };
    let mut content = serde_json::to_string_pretty(&snapshot)
        .expect("session export snapshot contains only serializable values");
    content.push('\n');
    content
}

fn last_seq(events: &[EventRecord]) -> u64 {
    events.last().map_or(0, |event| event.seq)
}

fn render_markdown(meta: &SessionExportMeta, events: &[EventRecord], exported_at: &str) -> String {
    let mut lines = header_lines(meta, events.len(), last_seq(events), exported_at);
    if events.is_empty() {
        lines.push("_No events yet._".to_owned());
    }
    for event in events {
        let text = event_text(event);
        if text.is_empty() {
            continue;
        }
        lines.push(format!("## {}", event_label(event)));
        lines.push(String::new());
        lines.push(text);
        lines.push(String::new());
    }
    let joined = lines.join("\n");
    let trimmed = joined.trim_end_matches(is_js_whitespace);
    let mut content = String::with_capacity(trimmed.len() + 1);
    content.push_str(trimmed);
    content.push('\n');
    content
}

fn header_lines(
    meta: &SessionExportMeta,
    count: usize,
    last_seq: u64,
    exported_at: &str,
) -> Vec<String> {
    vec![
        format!("# Moros Harness session {}", meta.id),
        String::new(),
        format!("- Title: {}", meta.title),
        format!("- Project: `{}`", meta.project_root),
        format!("- Mode: {}", mode_word(meta.mode)),
        format!("- Exported: {exported_at}"),
        format!("- Events: {count} (last seq {last_seq})"),
        String::new(),
        "> Exported from append-only stream.jsonl; replayable with Core.replay().".to_owned(),
        String::new(),
    ]
}

const HTML_START: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Moros Harness session "#;

const HTML_AFTER_TITLE: &str = r#"</title>
<style>
:root { color-scheme: light dark; }
body { margin: 0 auto; padding: 2rem; max-width: 60rem; font: 15px/1.6 -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }
header { border-bottom: 1px solid #8886; padding-bottom: 1rem; margin-bottom: 1.5rem; }
h1 { font-size: 1.3rem; margin: 0 0 .5rem; }
dl { display: grid; grid-template-columns: max-content 1fr; gap: .25rem 1rem; margin: 0; }
dt { opacity: .7; }
dd { margin: 0; word-break: break-all; }
.event { border: 1px solid #8885; border-radius: .5rem; padding: .75rem 1rem; margin: 0 0 1rem; }
.event .meta { font-size: .8rem; opacity: .65; }
.event h2 { font-size: 1rem; margin: .25rem 0 .5rem; }
pre { margin: 0; white-space: pre-wrap; word-break: break-word; font: 13px/1.5 ui-monospace, Consolas, monospace; }
.event.error pre, .event.limit\.blocked pre { color: #c55; }
footer { margin-top: 2rem; font-size: .85rem; opacity: .65; }
</style>
</head>
<body>
<header>
<h1>Moros Harness session "#;

const HTML_AFTER_H1: &str = r#"</h1>
<dl>
<dt>Title</dt><dd>"#;

const HTML_AFTER_TITLE_DD: &str = r#"</dd>
<dt>Project</dt><dd>"#;

const HTML_AFTER_PROJECT_DD: &str = r#"</dd>
<dt>Mode</dt><dd>"#;

const HTML_AFTER_MODE_DD: &str = r#"</dd>
<dt>Exported</dt><dd>"#;

const HTML_AFTER_EXPORTED_DD: &str = r#"</dd>
<dt>Events</dt><dd>"#;

const HTML_AFTER_EVENTS_DD: &str = r#"</dd>
</dl>
</header>
<main>
"#;

const HTML_AFTER_MAIN: &str = r#"
</main>
<footer>Exported from append-only stream.jsonl; replayable with Core.replay().</footer>
</body>
</html>
"#;

fn render_html(meta: &SessionExportMeta, events: &[EventRecord], exported_at: &str) -> String {
    let cards = events
        .iter()
        .map(render_html_card)
        .collect::<Vec<_>>()
        .join("\n");
    let main = if cards.is_empty() {
        "<p>No events yet.</p>"
    } else {
        cards.as_str()
    };
    let mut content = String::new();
    content.push_str(HTML_START);
    content.push_str(&escape_html(&meta.id));
    content.push_str(HTML_AFTER_TITLE);
    content.push_str(&escape_html(&meta.id));
    content.push_str(HTML_AFTER_H1);
    content.push_str(&escape_html(&meta.title));
    content.push_str(HTML_AFTER_TITLE_DD);
    content.push_str(&escape_html(&meta.project_root));
    content.push_str(HTML_AFTER_PROJECT_DD);
    content.push_str(&escape_html(mode_word(meta.mode)));
    content.push_str(HTML_AFTER_MODE_DD);
    content.push_str(&escape_html(exported_at));
    content.push_str(HTML_AFTER_EXPORTED_DD);
    content.push_str(&events.len().to_string());
    content.push_str(" (last seq ");
    content.push_str(&last_seq(events).to_string());
    content.push(')');
    content.push_str(HTML_AFTER_EVENTS_DD);
    content.push_str(main);
    content.push_str(HTML_AFTER_MAIN);
    content
}

fn render_html_card(event: &EventRecord) -> String {
    let text = event_text(event);
    if text.is_empty() {
        return String::new();
    }
    let event_type = event_type(&event.event);
    let mut card = String::new();
    card.push_str("<section class=\"event ");
    card.push_str(&escape_html(event_type));
    card.push_str("\">\n<div class=\"meta\">#");
    card.push_str(&event.seq.to_string());
    card.push_str(" · ");
    card.push_str(&escape_html(event_type));
    card.push_str(" · ");
    card.push_str(&escape_html(&event.ts));
    card.push_str("</div>\n<h2>");
    card.push_str(&escape_html(&event_label(event)));
    card.push_str("</h2>\n<pre>");
    card.push_str(&escape_html(&text));
    card.push_str("</pre>\n</section>");
    card
}

pub(crate) fn event_type(event: &Event) -> &'static str {
    match event {
        Event::SessionCreated { .. } => "session.created",
        Event::ModeSwitched { .. } => "mode.switched",
        Event::MessageFeedback { .. } => "message.feedback",
        Event::ModelChanged { .. } => "model.changed",
        Event::SessionRenamed { .. } => "session.renamed",
        Event::SessionArchived { .. } => "session.archived",
        Event::UserInput { .. } => "user.input",
        Event::LlmRequest { .. } => "llm.request",
        Event::LlmResponse { .. } => "llm.response",
        Event::ToolCall { .. } => "tool.call",
        Event::ToolResult { .. } => "tool.result",
        Event::ApprovalRequested { .. } => "approval.requested",
        Event::ApprovalGranted { .. } => "approval.granted",
        Event::ApprovalDenied { .. } => "approval.denied",
        Event::ApprovalReviewed { .. } => "approval.reviewed",
        Event::QuestionAsked { .. } => "question.asked",
        Event::QuestionAnswered { .. } => "question.answered",
        Event::PlanApproved { .. } => "plan.approved",
        Event::FileChanged { .. } => "file.changed",
        Event::RollbackDone { .. } => "rollback.done",
        Event::BreakpointPaused { .. } => "breakpoint.paused",
        Event::BreakpointResumed { .. } => "breakpoint.resumed",
        Event::RunAborted { .. } => "run.aborted",
        Event::CompactionStart { .. } => "compaction.start",
        Event::CompactionDone { .. } => "compaction.done",
        Event::SubagentStarted { .. } => "subagent.started",
        Event::SubagentFinished { .. } => "subagent.finished",
        Event::SubagentEvent { .. } => "subagent.event",
        Event::BackgroundTaskStarted { .. } => "background-task.started",
        Event::BackgroundTaskFinished { .. } => "background-task.finished",
        Event::LimitBlocked { .. } => "limit.blocked",
        Event::Error { .. } => "error",
    }
}

/// 事件在导出文件里的标题；内部请求类事件不单独成节。
fn event_label(event: &EventRecord) -> Cow<'_, str> {
    match &event.event {
        Event::SessionCreated { .. } => Cow::Borrowed("Session created"),
        Event::ModeSwitched { .. } => Cow::Borrowed("Mode switched"),
        Event::MessageFeedback { .. } => Cow::Borrowed("Message feedback"),
        Event::ModelChanged { .. } => Cow::Borrowed("Model changed"),
        Event::SessionRenamed { .. } => Cow::Borrowed("Session renamed"),
        Event::SessionArchived { payload } => Cow::Borrowed(if payload.archived {
            "Session archived"
        } else {
            "Session unarchived"
        }),
        Event::UserInput { .. } => Cow::Borrowed("User"),
        Event::LlmRequest { .. } => Cow::Borrowed(""),
        Event::LlmResponse { .. } => Cow::Borrowed("Assistant"),
        Event::ToolCall { payload } => Cow::Owned(format!("Tool call: {}", payload.tool)),
        Event::ToolResult { payload } => Cow::Owned(format!(
            "Tool result: {}{}",
            payload.tool,
            if payload.is_error { " (error)" } else { "" }
        )),
        Event::ApprovalRequested { payload } => {
            Cow::Owned(format!("Approval requested: {}", payload.tool))
        }
        Event::ApprovalGranted { payload } => {
            Cow::Owned(format!("Approval granted: {}", payload.tool))
        }
        Event::ApprovalDenied { payload } => {
            Cow::Owned(format!("Approval denied: {}", payload.tool))
        }
        Event::ApprovalReviewed { payload } => Cow::Owned(format!(
            "Review {}: {}",
            review_decision_word(payload.decision),
            payload.tool
        )),
        Event::QuestionAsked { payload } => {
            let headers = payload
                .questions
                .iter()
                .map(|question| question.header.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Cow::Owned(format!("Question asked: {headers}"))
        }
        Event::QuestionAnswered { payload } => Cow::Owned(format!(
            "Question answered: {}",
            question_outcome_word(payload.outcome)
        )),
        Event::PlanApproved { payload } => Cow::Owned(format!("Plan approved: {}", payload.path)),
        Event::FileChanged { payload } => Cow::Owned(format!(
            "File change: {} {}",
            file_change_op_word(payload.op),
            payload.path
        )),
        Event::RollbackDone { payload } => {
            Cow::Owned(format!("Rollback: {}", rollback_scope_word(payload.scope)))
        }
        Event::BreakpointPaused { .. } => Cow::Borrowed("Paused"),
        Event::BreakpointResumed { .. } => Cow::Borrowed("Resumed"),
        Event::RunAborted { .. } => Cow::Borrowed("Run aborted"),
        Event::CompactionStart { .. } => Cow::Borrowed("Context compaction started"),
        Event::CompactionDone { .. } => Cow::Borrowed("Context compacted"),
        Event::SubagentStarted { .. } => Cow::Borrowed("Subagent started"),
        Event::SubagentFinished { .. } => Cow::Borrowed("Subagent finished"),
        Event::SubagentEvent { .. } => Cow::Borrowed("Subagent event"),
        Event::BackgroundTaskStarted { .. } => Cow::Borrowed("Background task started"),
        Event::BackgroundTaskFinished { .. } => Cow::Borrowed("Background task finished"),
        Event::LimitBlocked { .. } => Cow::Borrowed("Request blocked"),
        Event::Error { payload } => Cow::Owned(format!("Error: {}", payload.kind)),
    }
}

/// 事件的可读正文；结构化参数用 JSON，长文本裁剪并标注。
fn event_text(event: &EventRecord) -> String {
    match &event.event {
        Event::LlmRequest { .. } => String::new(),
        Event::UserInput { payload } => {
            if !payload.text.is_empty() {
                return payload.text.clone();
            }
            let images = payload.images.as_ref().map_or(0, Vec::len);
            if images > 0 {
                format!("{images} image(s) attached")
            } else {
                "(empty message)".to_owned()
            }
        }
        Event::LlmResponse { payload } => {
            let calls = tool_call_names(&payload.tool_calls);
            let mut parts = Vec::new();
            if !payload.text.is_empty() {
                parts.push(payload.text.clone());
            }
            if !calls.is_empty() {
                parts.push(format!(
                    "{} tool call(s): {}",
                    calls.len(),
                    calls.join(", ")
                ));
            }
            parts.join("\n")
        }
        Event::ToolCall { payload } => clip_owned(pretty_json(&payload.args)),
        Event::ToolResult { payload } => clip(&payload.result),
        Event::ApprovalRequested { payload } => {
            format!(
                "{}\n{}",
                payload.reason,
                clip_owned(pretty_json(&payload.args))
            )
        }
        Event::ApprovalGranted { payload } => {
            if payload.session_approved == Some(true) {
                "Allowed for this session".to_owned()
            } else {
                "Allowed".to_owned()
            }
        }
        Event::ApprovalDenied { .. } => "Denied".to_owned(),
        Event::ApprovalReviewed { payload } => {
            let mut text = format!(
                "{}: {}",
                review_decision_word(payload.decision),
                payload.reason
            );
            if let Some(model) = payload.model.as_deref().filter(|value| !value.is_empty()) {
                text.push_str(" (");
                text.push_str(model);
                text.push(')');
            }
            text
        }
        Event::QuestionAsked { payload } => payload
            .questions
            .iter()
            .map(|question| format!("{}: {}", question.header, question.question))
            .collect::<Vec<_>>()
            .join("\n"),
        Event::QuestionAnswered { payload } => {
            let lines = payload
                .answers
                .iter()
                .map(|answer| {
                    let mut values = answer
                        .selected
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>();
                    if let Some(custom) = answer.custom.as_deref().filter(|value| !value.is_empty())
                    {
                        values.push(custom);
                    }
                    format!("{}: {}", answer.question, values.join(", "))
                })
                .collect::<Vec<_>>()
                .join("\n");
            if lines.is_empty() {
                question_outcome_word(payload.outcome).to_owned()
            } else {
                lines
            }
        }
        Event::PlanApproved { payload } => payload.path.clone(),
        Event::FileChanged { payload } => {
            format!("{} {}", file_change_op_word(payload.op), payload.path)
        }
        Event::RollbackDone { payload } => {
            let files = payload.files.join("\n");
            if files.is_empty() {
                "No files changed.".to_owned()
            } else {
                files
            }
        }
        Event::BreakpointPaused { payload } => breakpoint_reason_word(payload.reason).to_owned(),
        Event::BreakpointResumed { payload } => breakpoint_reason_word(payload.reason).to_owned(),
        Event::RunAborted { payload } => payload
            .reason
            .map_or("stopped", abort_reason_word)
            .to_owned(),
        Event::CompactionStart { payload } => format!("{} messages", payload.message_count),
        Event::CompactionDone { payload } => format!(
            "events {}–{}; {} chars",
            payload.from_seq, payload.to_seq, payload.summary_chars
        ),
        Event::SessionCreated { payload } => {
            format!("{} ({})", payload.title, mode_word(payload.mode))
        }
        Event::ModeSwitched { payload } => {
            format!("{} → {}", mode_word(payload.from), mode_word(payload.to))
        }
        Event::MessageFeedback { payload } => {
            format!(
                "seq {}: {}",
                payload.target_seq,
                rating_word(payload.rating)
            )
        }
        Event::ModelChanged { payload } => format!(
            "{} → {}{}",
            payload.from,
            payload.to,
            if payload.applies_next_turn {
                " (next turn)"
            } else {
                ""
            }
        ),
        Event::SessionRenamed { payload } => payload.title.clone(),
        Event::SessionArchived { payload } => {
            if payload.archived {
                "archived".to_owned()
            } else {
                "unarchived".to_owned()
            }
        }
        Event::BackgroundTaskStarted { payload } => payload.task_id.clone(),
        Event::BackgroundTaskFinished { payload } => format!(
            "{} · {} · exit {}",
            payload.task_id,
            background_task_status_word(payload.status),
            payload.exit_code
        ),
        Event::SubagentStarted { payload } => clip(&payload.task),
        Event::SubagentFinished { payload } => format!(
            "{} · {} steps · {}ms\n{}",
            if payload.ok { "ok" } else { "failed" },
            payload.steps,
            payload.duration_ms,
            payload.preview
        ),
        Event::SubagentEvent { payload } => format!(
            "{} · {}",
            payload.tool_call_id,
            payload
                .event
                .get("type")
                .and_then(|value| value.as_str())
                .unwrap_or("event")
        ),
        Event::Error { payload } => payload.message.clone(),
        Event::LimitBlocked { payload } => payload
            .message
            .as_deref()
            .or(payload.kind.as_deref())
            .or(payload.command.as_deref())
            .unwrap_or("Blocked by policy.")
            .to_owned(),
    }
}

fn tool_call_names(values: &[JsonValue]) -> Vec<&str> {
    values
        .iter()
        .filter_map(|value| value.as_object()?.get("name")?.as_str())
        .collect()
}

fn pretty_json(value: &JsonValue) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_owned())
}

fn clip_owned(text: String) -> String {
    if text.len() <= MAX_TEXT_CHARS || text.encode_utf16().count() <= MAX_TEXT_CHARS {
        return text;
    }
    let prefix = text.encode_utf16().take(MAX_TEXT_CHARS).collect::<Vec<_>>();
    let mut clipped = String::from_utf16_lossy(&prefix);
    clipped.push_str(TRUNCATION_SUFFIX);
    clipped
}

fn clip(text: &str) -> String {
    clip_owned(text.to_owned())
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::Standard => "standard",
        Mode::Creator => "creator",
    }
}

fn review_decision_word(decision: ReviewDecision) -> &'static str {
    match decision {
        ReviewDecision::Allow => "allow",
        ReviewDecision::Deny => "deny",
        ReviewDecision::Error => "error",
    }
}

fn question_outcome_word(outcome: QuestionOutcome) -> &'static str {
    match outcome {
        QuestionOutcome::Answered => "answered",
        QuestionOutcome::Declined => "declined",
        QuestionOutcome::Timeout => "timeout",
        QuestionOutcome::NoUi => "no_ui",
    }
}

fn file_change_op_word(op: FileChangeOp) -> &'static str {
    match op {
        FileChangeOp::Create => "create",
        FileChangeOp::Modify => "modify",
        FileChangeOp::Delete => "delete",
    }
}

fn rollback_scope_word(scope: RollbackScope) -> &'static str {
    match scope {
        RollbackScope::Step => "step",
        RollbackScope::Task => "task",
        RollbackScope::Checkpoint => "checkpoint",
    }
}

fn breakpoint_reason_word(reason: BreakpointReason) -> &'static str {
    match reason {
        BreakpointReason::User => "user",
        BreakpointReason::CircuitBreak => "circuit-break",
        BreakpointReason::TurnLimit => "turn-limit",
    }
}

fn abort_reason_word(reason: AbortReason) -> &'static str {
    match reason {
        AbortReason::User => "user",
        AbortReason::Session => "session",
        AbortReason::External => "external",
    }
}

fn rating_word(rating: Rating) -> &'static str {
    match rating {
        Rating::Up => "up",
        Rating::Down => "down",
        Rating::None => "none",
    }
}

fn background_task_status_word(status: BackgroundTaskStatus) -> &'static str {
    match status {
        BackgroundTaskStatus::Exited => "exited",
        BackgroundTaskStatus::Stopped => "stopped",
        BackgroundTaskStatus::Timeout => "timeout",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(seq: u64, type_name: &str, payload: JsonValue) -> EventRecord {
        serde_json::from_value(json!({
            "seq": seq,
            "ts": "2026-12-20T00:00:00.000Z",
            "type": type_name,
            "payload": payload,
        }))
        .expect("valid event record")
    }

    fn meta() -> SessionExportMeta {
        SessionExportMeta {
            id: "sid-1".to_owned(),
            title: "Title".to_owned(),
            project_root: "E:\\Project".to_owned(),
            mode: Mode::Creator,
            created_at: "2026-12-20T01:00:00.000Z".to_owned(),
        }
    }

    #[test]
    fn json_snapshot_empty_and_non_empty() {
        let empty = render_session_export_at(
            &meta(),
            &[],
            SessionExportFormat::Json,
            "2026-12-20T12:00:00.000Z",
        );
        let value: JsonValue = serde_json::from_str(&empty).unwrap();
        assert_eq!(value["schema"], "moros.session-export");
        assert_eq!(value["version"], 1);
        assert_eq!(value["exportedAt"], "2026-12-20T12:00:00.000Z");
        assert_eq!(value["session"]["mode"], "creator");
        assert_eq!(value["eventCount"], 0);
        assert_eq!(value["lastSeq"], 0);
        assert_eq!(value["replayable"], true);
        assert_eq!(value["events"], json!([]));
        assert!(empty.ends_with("}\n"));

        let events = [
            record(3, "session.renamed", json!({ "title": "Renamed" })),
            record(7, "session.archived", json!({ "archived": true })),
        ];
        let content = render_session_export_at(
            &meta(),
            &events,
            SessionExportFormat::Json,
            "2026-12-20T12:00:00.000Z",
        );
        let value: JsonValue = serde_json::from_str(&content).unwrap();
        assert_eq!(value["eventCount"], 2);
        assert_eq!(value["lastSeq"], 7);
        let keys = value
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            [
                "schema",
                "version",
                "exportedAt",
                "session",
                "eventCount",
                "lastSeq",
                "replayable",
                "events"
            ]
        );
    }

    #[test]
    fn markdown_empty_and_skip_empty_text() {
        let content = render_session_export_at(
            &meta(),
            &[],
            SessionExportFormat::Markdown,
            "2026-12-20T12:00:00.000Z",
        );
        assert!(content.contains("- Mode: creator\n"));
        assert!(content.contains("- Events: 0 (last seq 0)\n"));
        assert!(content.ends_with("\n\n_No events yet._\n"));

        let events = [
            record(
                1,
                "llm.request",
                json!({ "endpoint": "e", "model": "m", "messageCount": 0 }),
            ),
            record(
                2,
                "approval.denied",
                json!({ "id": "a", "tool": "bash", "decisionMs": 1 }),
            ),
        ];
        let content = render_session_export_at(
            &meta(),
            &events,
            SessionExportFormat::Markdown,
            "2026-12-20T12:00:00.000Z",
        );
        assert!(!content.contains("## \n"));
        assert!(content.contains("## Approval denied: bash\n\nDenied\n"));
        assert!(content.ends_with("Denied\n"));
    }

    #[test]
    fn html_empty_and_single_empty_event_match_truthiness() {
        let meta = meta();
        let empty = render_session_export_at(
            &meta,
            &[],
            SessionExportFormat::Html,
            "2026-12-20T12:00:00.000Z",
        );
        assert!(empty.contains("<main>\n<p>No events yet.</p>\n</main>"));
        assert!(empty.contains("<title>Moros Harness session sid-1</title>"));
        assert!(empty.contains("<dt>Mode</dt><dd>creator</dd>"));
        assert!(empty.ends_with("</html>\n"));

        let request = [record(
            1,
            "llm.request",
            json!({ "endpoint": "e", "model": "m", "messageCount": 0 }),
        )];
        let single = render_session_export_at(
            &meta,
            &request,
            SessionExportFormat::Html,
            "2026-12-20T12:00:00.000Z",
        );
        assert!(single.contains("<main>\n<p>No events yet.</p>\n</main>"));

        let two = [
            record(
                1,
                "llm.request",
                json!({ "endpoint": "e", "model": "m", "messageCount": 0 }),
            ),
            record(
                2,
                "llm.request",
                json!({ "endpoint": "e", "model": "m", "messageCount": 0 }),
            ),
        ];
        let joined = render_session_export_at(
            &meta,
            &two,
            SessionExportFormat::Html,
            "2026-12-20T12:00:00.000Z",
        );
        // 两条空正文卡片 join 成 "\n"（truthy），不回退 No events yet。
        assert!(joined.contains("<main>\n\n\n</main>"));
    }

    #[test]
    fn escapes_html_special_characters_once() {
        assert_eq!(
            escape_html("a&b<c>d\"e'f &amp;"),
            "a&amp;b&lt;c&gt;d&quot;e&#39;f &amp;amp;"
        );
    }

    #[test]
    fn clip_uses_utf16_units_and_replaces_split_surrogate() {
        let ascii_limit = "a".repeat(MAX_TEXT_CHARS);
        assert_eq!(clip(&ascii_limit), ascii_limit);
        let ascii_over = format!("{}b", "a".repeat(MAX_TEXT_CHARS));
        let clipped = clip(&ascii_over);
        assert_eq!(clipped, format!("{ascii_limit}{TRUNCATION_SUFFIX}"));

        // "a" + 4000 个 emoji = 8001 UTF-16 单元；第 8000 个单元落在最后一个 emoji 的代理对之间。
        let emoji = format!("a{}", "😀".repeat(4000));
        let clipped = clip(&emoji);
        let prefix = format!("a{}", "😀".repeat(3999));
        assert_eq!(clipped, format!("{prefix}\u{fffd}{TRUNCATION_SUFFIX}"));

        // 4000 个 emoji 恰好 8000 个 UTF-16 单元，不截断。
        let exact = "😀".repeat(4000);
        assert_eq!(clip(&exact), exact);
    }

    #[test]
    fn event_text_edge_branches() {
        let empty_with_images = record(
            1,
            "user.input",
            json!({
                "text": "",
                "images": [
                    { "attachmentId": "a", "mediaType": "image/png", "width": 1, "height": 1, "bytes": 1 }
                ]
            }),
        );
        assert_eq!(event_text(&empty_with_images), "1 image(s) attached");

        let response_call_only = record(
            1,
            "llm.response",
            json!({
                "text": "",
                "toolCalls": [{ "name": "x" }, { "name": "y" }],
                "usage": { "inputTokens": 0, "outputTokens": 0 },
                "stopReason": "tool_calls"
            }),
        );
        assert_eq!(event_text(&response_call_only), "2 tool call(s): x, y");

        let no_calls = record(
            1,
            "llm.response",
            json!({
                "text": "hello",
                "toolCalls": [],
                "usage": { "inputTokens": 0, "outputTokens": 0 },
                "stopReason": "stop"
            }),
        );
        assert_eq!(event_text(&no_calls), "hello");

        let reviewed_empty_model = record(
            1,
            "approval.reviewed",
            json!({
                "tool": "bash",
                "risk": "low",
                "decision": "deny",
                "reason": "no",
                "model": ""
            }),
        );
        assert_eq!(event_text(&reviewed_empty_model), "deny: no");

        let reviewed_no_model = record(
            1,
            "approval.reviewed",
            json!({
                "tool": "bash",
                "risk": "low",
                "decision": "error",
                "reason": "boom"
            }),
        );
        assert_eq!(event_text(&reviewed_no_model), "error: boom");

        let answered_timeout = record(
            1,
            "question.answered",
            json!({
                "id": "q",
                "outcome": "timeout",
                "answers": [],
                "durationMs": 1
            }),
        );
        assert_eq!(event_text(&answered_timeout), "timeout");

        let rollback_empty_string = record(
            1,
            "rollback.done",
            json!({ "scope": "checkpoint", "files": [""] }),
        );
        assert_eq!(event_text(&rollback_empty_string), "No files changed.");

        let aborted_user = record(1, "run.aborted", json!({ "reason": "user" }));
        assert_eq!(event_text(&aborted_user), "user");

        let limit_message_empty = record(
            1,
            "limit.blocked",
            json!({ "message": "", "kind": "rate-limit", "command": "ls" }),
        );
        assert_eq!(event_text(&limit_message_empty), "");
        let limit_command = record(1, "limit.blocked", json!({ "command": "ls" }));
        assert_eq!(event_text(&limit_command), "ls");
    }

    #[test]
    fn labels_cover_branches_and_borrowed_static_labels() {
        let archived = record(1, "session.archived", json!({ "archived": true }));
        assert_eq!(event_label(&archived), "Session archived");
        assert!(matches!(event_label(&archived), Cow::Borrowed(_)));

        let request = record(
            1,
            "llm.request",
            json!({ "endpoint": "e", "model": "m", "messageCount": 0 }),
        );
        assert_eq!(event_label(&request), "");

        let tool_error = record(
            1,
            "tool.result",
            json!({ "tool": "read", "result": "x", "isError": true, "toolCallId": "t" }),
        );
        assert_eq!(event_label(&tool_error), "Tool result: read (error)");
        assert!(matches!(event_label(&tool_error), Cow::Owned(_)));
    }

    #[test]
    fn json_current_timestamp_and_public_format_result() {
        let result = SessionExportResult {
            path: "/tmp/out.md".to_owned(),
            format: SessionExportFormat::Markdown,
            bytes: 10,
            created: true,
        };
        assert_eq!(result.format, SessionExportFormat::Markdown);
        assert!(result.created);
        let content = render_session_export(&meta(), &[], SessionExportFormat::Json);
        let value: JsonValue = serde_json::from_str(&content).unwrap();
        let exported_at = value["exportedAt"].as_str().unwrap();
        assert!(exported_at.ends_with('Z'));
        assert_eq!(exported_at.len(), 24);
    }
}
