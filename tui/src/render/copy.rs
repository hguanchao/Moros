//! 界面文案，逐条对应原版 `app/copy/*.ts`（已与磁盘 9 个文案文件逐字核对）。

use crate::render::format::{format_bytes, format_duration};

// ── errors.ts ────────────────────────────────────────────────────────────────
pub const NO_MODELS: &str = "No models configured · add one to providers.json";

pub fn failure(action: &str, error: &str) -> String {
    format!("Error: {action} failed · {error}")
}

pub fn unknown_command(name: &str) -> String {
    format!("Unknown command: {name}")
}

pub fn unknown_model(target: &str) -> String {
    format!("Error: unknown model: {target} · run /model to choose from the list")
}

pub fn unknown_effort(target: &str, levels: &[&str]) -> String {
    format!(
        "Error: unknown effort: {target} · available: {}",
        levels.join(", ")
    )
}

// ── panels.ts ────────────────────────────────────────────────────────────────
pub const PANEL_PERMISSION_REQUIRED: &str = "Permission required";
pub const PANEL_DETAILS: &str = "Details";
pub const PANEL_NO_ARGUMENTS: &str = "(no arguments)";
pub const PANEL_NO_MATCHING_COMMANDS: &str = "No matching commands.";
pub const PANEL_NO_OTHER_SESSIONS: &str = "No other sessions in this project.";
pub const PANEL_NO_MATCHING_FILES: &str = "No matching files.";
pub const PANEL_NO_MATCHING_SKILLS: &str = "No matching skills.";
pub const PANEL_NO_SESSIONS: &str = "No sessions in this project yet.";
pub const PANEL_CURRENT: &str = "current";
pub const PANEL_NO_CONTENT: &str = "(no content)";

pub const VIEWER_TITLE_THINKING: &str = "Thinking";
pub const VIEWER_TITLE_PROMPT: &str = "Prompt";

pub fn tool_output_title(name: &str) -> String {
    format!("{name} output")
}

pub fn tool_details_title(name: &str) -> String {
    format!("{name} details")
}

pub fn image_error(reason: &str) -> String {
    format!("Image: {reason}")
}

pub fn fork_of(source: &str) -> String {
    format!("↳ Fork of {source}")
}

pub const UNTITLED_SESSION: &str = "Untitled session";

pub fn effort_description(level: &str) -> &'static str {
    match level {
        "off" => "No reasoning; fastest responses",
        "low" => "Quick tasks where you review each result",
        "medium" => "Everyday work with a clear scope",
        "high" => "Work where correctness and edge cases matter",
        "minimal" => "Minimal reasoning; fastest responses that still think",
        "max" => "Hard problems that need sustained reasoning",
        _ => "",
    }
}

pub const APPROVAL_PROCEED: &str = "Yes, proceed";
pub const APPROVAL_DENY: &str = "No, deny";
pub const APPROVAL_PROCEED_SHORT: &str = "Yes";
pub const APPROVAL_ALWAYS_SHORT: &str = "Always";
pub const APPROVAL_DENY_SHORT: &str = "No";

pub const QUESTION_TITLE: &str = "Question";
pub const QUESTION_OTHER: &str = "Other";
pub const QUESTION_OTHER_PLACEHOLDER: &str = "type your own answer";
pub const QUESTION_HINT_EDIT: &str = "Enter done";
pub const QUESTION_HINT_MOVE: &str = "↑↓ move";
pub const QUESTION_HINT_TOGGLE: &str = "Space toggle";
pub const QUESTION_HINT_NEXT: &str = "Tab next";
pub const QUESTION_HINT_SUBMIT: &str = "Tab submit";
pub const QUESTION_HINT_SKIP: &str = "s skip";
pub const QUESTION_HINT_DECLINE: &str = "Esc decline";
pub const QUESTION_HINT_SELECT_FIRST: &str = "Select an option first";

pub fn always_allow_scope(scope: &str) -> String {
    format!("Yes, always allow \"{scope}\" for this session")
}

pub fn risk_label(risk: &str) -> Option<&'static str> {
    match risk {
        "medium" => Some("MEDIUM RISK"),
        "high" => Some("HIGH RISK"),
        _ => None,
    }
}

// ── status.ts ────────────────────────────────────────────────────────────────
pub mod status {
    pub const WAITING_FOR_MODEL: &str = "Waiting for model…";
    pub const WAITING_FOR_SUBAGENT: &str = "Waiting for subagent…";
    pub const THINKING: &str = "Thinking…";
    pub const WRITING_RESPONSE: &str = "Writing response…";
    pub const WRITING_TOOL_CALL: &str = "Writing tool call…";
    pub const RUNNING_TOOL: &str = "Running tool…";
    pub const COMPACTING: &str = "Compacting context…";
    pub const STOPPING: &str = "Stopping…";
    pub const ERROR: &str = "Error";
    pub const CONFIGURATION_INVALID: &str = "Configuration unavailable";
    pub const SESSION_STORAGE_UNAVAILABLE: &str =
        "Session storage unavailable · this session won't be saved";
    pub const AGENT_NOT_CONNECTED: &str = "Agent runtime isn't available";
    pub const PLUGIN_COMMANDS_IN_PLAN: &str = "Plugin commands don't run in Plan mode";
    pub const PLUGIN_COMMANDS_IN_SPEC: &str =
        "Plugin commands don't run while a spec is in progress";
    pub const SKILLS_SKIPPED: &str = "Workspace skills skipped · this workspace isn't trusted";
    pub const RESTORING_CHECKPOINT: &str = "Restoring checkpoint…";
    pub const READING_CHECKPOINTS: &str = "Reading checkpoints…";
    pub const EXPORTING: &str = "Exporting…";
    pub const REVIEWING: &str = "Reviewing changes…";
    pub const CANCELLING_REVIEW: &str = "Cancelling review…";
    pub const CHECKING_MCP: &str = "Checking MCP servers…";
    pub const MCP_HEALTH_CHECK_COMPLETE: &str = "MCP health check complete";
    pub const MCP_HEALTH_CHECK_FAILED: &str = "MCP health check failed";
    pub const MCP_RECONNECT_FAILED: &str = "MCP reconnect failed";
    pub const READING_IMAGE: &str = "Reading image…";
    pub const READING_CLIPBOARD: &str = "Reading clipboard…";
    pub const READING_CLIPBOARD_IMAGE: &str = "Reading clipboard image…";
    pub const DOWNLOADING_IMAGE: &str = "Downloading image…";
    pub const RECORDING_DECISION: &str = "Recording the decision…";
    pub const EXPORT_FAILED: &str = "Export failed";
    pub const REVIEW_FAILED: &str = "Review failed";
    pub const COPY_FAILED: &str = "Copy failed";
    pub const COPY_SENT_TO_TERMINAL: &str = "Copy sent to terminal";
    pub const COPIED: &str = "Copied!";
    pub const NOTHING_TO_VIEW: &str = "Nothing to view yet";
    pub const PLAN_READY: &str = "Plan ready · double-click the plan card to review";
    pub const SPEC_READY: &str = "Spec document ready · double-click the spec card to review";
    pub const REVIEW_ALREADY_RUNNING: &str = "A review is already running";
    pub const REVIEW_RUNNING_CANCEL: &str = "A review is running · press Ctrl+C to cancel it";
    pub const IMAGES_UNSUPPORTED: &str = "Image input isn't available · no image source configured";
    pub const PLAN_UNAVAILABLE: &str = "Plan mode isn't available in this session";
    pub const SPEC_UNAVAILABLE: &str = "Specs aren't available in this session";
    pub const EXPORT_UNAVAILABLE: &str = "Session export isn't available in this session";
    pub const REVIEW_UNAVAILABLE: &str = "Code review isn't available in this session";
    pub const CHECKPOINTS_UNAVAILABLE: &str = "Checkpoints aren't available in this workspace";
    pub const APPROVE_WHILE_TURN: &str =
        "Wait for the running turn to finish, then approve the plan";
    pub const SPEC_APPROVE_WHILE_TURN: &str =
        "Wait for the running turn to finish, then approve the spec";
    pub const CLEAR_ARMED: &str = "Esc again to clear";
    pub const CLEARED: &str = "Input cleared · Ctrl+Z to undo";
    pub const RESTORED: &str = "Input restored";
}

pub fn cancel_phrase(cause: Option<&str>) -> &'static str {
    match cause {
        Some("user") => "Turn stopped by you",
        Some("session") => "Turn stopped because the session closed",
        _ => "Turn stopped",
    }
}

pub fn retry_status(attempt: u64, max_attempts: u64, reason: &str) -> String {
    let head = format!("Retrying {attempt}/{max_attempts}");
    if reason.is_empty() {
        format!("{head}…")
    } else {
        format!("{head} · {reason}")
    }
}

pub fn wait_for_turn(command: &str) -> String {
    format!("{command}: wait for the running turn to finish")
}

pub fn review_blocks(action: &str) -> String {
    format!("{action}: a review is running, try again when it ends")
}

pub fn queued_overflow(queued: usize, shown: usize) -> String {
    format!("{queued} messages queued · showing the first {shown}")
}

pub fn reconnecting(name: &str) -> String {
    format!("Reconnecting {name}…")
}

pub fn command_running(name: &str) -> String {
    format!("Running /{name}…")
}

pub fn tool_running(name: &str) -> String {
    format!("Running {name}…")
}

pub fn command_finished(name: &str) -> String {
    format!("/{name} finished")
}

pub fn command_failed(name: &str) -> String {
    format!("/{name} failed")
}

pub const REVISE_PLAN_PREFIX: &str = "Revise the plan: ";
pub const REVISE_SPEC_PREFIX: &str = "Revise the spec: ";
pub const SPEC_USAGE: &str = "Usage: /spec <goal> · /spec resume <name> · /spec leave";

pub fn spec_in_progress(slug: &str, stage: &str) -> String {
    format!("Spec \"{slug}\" · {stage} stage")
}

pub fn mcp_connecting_status(ready: usize, total: usize) -> String {
    format!("Connecting to MCP servers ({ready}/{total} ready)…")
}

pub fn pending_confirm(action: &str, key: &str) -> String {
    format!("{key}: press again to {action}")
}

pub fn model_switched(target: &str) -> String {
    format!("Model switched to {target} · applies from the next turn")
}

pub fn effort_set(level: &str, from_next_turn: bool) -> String {
    format!(
        "Effort set to {level}{}",
        if from_next_turn {
            " · applies from the next turn"
        } else {
            ""
        }
    )
}

pub fn switched_session(id: &str) -> String {
    format!("Switched to session {id}")
}

pub fn forked_session(origin: &str, copied: usize) -> String {
    format!(
        "Forked from {origin} · {copied} {} copied",
        if copied == 1 { "entry" } else { "entries" }
    )
}

pub const FORK_WORKSPACE_NOTE: &str =
    "Workspace unchanged · checkpoints start fresh within the fork";

pub fn review_result(label: &str, steps: usize, duration_ms: f64, stop_reason: &str) -> String {
    let step_text = format!("{steps} {}", if steps == 1 { "step" } else { "steps" });
    let suffix = if stop_reason == "done" {
        String::new()
    } else {
        format!(" · {stop_reason}")
    };
    format!(
        "{label} · {step_text} · {}{suffix}",
        format_duration(duration_ms)
    )
}

pub fn undo_result(kind: &str, label: &str, restored: usize, removed: usize) -> String {
    let verb = if kind == "safety" {
        "Restored"
    } else {
        "Undid"
    };
    let removed_text = if removed > 0 {
        format!(" · {removed} removed")
    } else {
        String::new()
    };
    format!("{verb} {label} · {restored} restored{removed_text}")
}

// ── pages.ts ─────────────────────────────────────────────────────────────────
pub mod page {
    pub const HELP_TITLE: &str = "Moros Harness · help";
    pub const SKILLS_TITLE: &str = "Moros Harness · skills";
    pub const MCPS_TITLE: &str = "Moros Harness · MCP servers";
    pub const TRUST_TITLE: &str = "Moros Harness · workspace trust";
    pub const PLAN_TITLE: &str = "Moros Harness · plan";
    pub const SPEC_TITLE: &str = "Moros Harness · spec";
    pub const VIEWER_TITLE_PREFIX: &str = "Moros Harness · ";
    pub const COMMANDS_SECTION: &str = "Commands";
    pub const KEYS_SECTION: &str = "Keys";
    pub const SERVERS_SECTION: &str = "Servers";
    pub const SKILLS_SECTION: &str = "Skills";
    pub const USER_SKILLS_SECTION: &str = "User skills";
    pub const PROJECT_SKILLS_SECTION: &str = "Project skills";
    pub const HELP_FOOTNOTE: &str =
        "Run moros --help outside the interface for command-line options.";
    pub const NO_SKILLS: &str = "No skills yet.";
    pub const SKILLS_EFFECT_NOTE: &str = "Changes take effect on the next turn.";
    pub const NO_MCP_SERVERS: &str = "No MCP servers configured.";
    pub const MCP_CONFIG_NOTE: &str = "Configure [mcp_servers.<name>] in ~/.moros/config.toml. MCP tools require approval and are not restricted to the workspace.";
    pub const TRUST_INTRO: &str =
        "This workspace ships files that change how Moros Harness behaves.";
    pub const TRUST_NOTE: &str =
        "Trusting applies these files to the prompt; commands still require approval.";
    pub const TRUST_SKIP_NOTE: &str =
        "Not trusting keeps the default: nothing from this workspace is loaded.";
    pub const TRUST_FILES_SECTION: &str = "Files Moros Harness may read";
    pub const TRUST_SKILLS_SECTION: &str = "Skill folders Moros Harness may load";
}

pub fn scanning_directory(directory: &str) -> String {
    format!("Scanning {directory}")
}

pub const TRUST_FULL: [&str; 3] = [
    "[y] Trust this workspace",
    "[s] Trust for this session",
    "[n] Do not trust",
];
pub const TRUST_SHORT: [&str; 3] = ["[y] Trust", "[s] Session", "[n] Skip"];
pub const TRUST_MINIMAL: [&str; 3] = ["[y]", "[s]", "[n]"];

pub const KEY_HINTS: &[(&str, &str)] = &[
    ("Enter", "Send the prompt · queue it while a turn runs"),
    ("Shift+Enter", "Insert a newline without sending"),
    ("Tab", "Complete the selected item into the prompt"),
    (
        "Approval badge",
        "ASK / AUTO / YOLO shows the active approval mode for this session",
    ),
    (
        "Shift+Tab",
        "Cycle the approval mode (ask → auto → yolo) for this session",
    ),
    ("Esc", "Close a menu or this page, or deny an approval"),
    ("Esc", "Interrupt the turn · send the first queued message"),
    ("Esc twice", "Clear the input"),
    (
        "Ctrl+Z",
        "Undo the last input change · brings back a cleared draft",
    ),
    (
        "Ctrl+C twice",
        "Exit the interface · a draft is cleared first",
    ),
    ("Ctrl+P", "Pause or resume the running session"),
    ("Ctrl+R", "Roll back the previous step"),
    ("Ctrl+L", "Open the session list"),
    ("Ctrl+N", "Create and switch to a new session"),
    ("Ctrl+D twice", "Delete the current session"),
    (
        "Up / Down",
        "Prompt cursor or history, menu navigation, or page scrolling",
    ),
    (
        "Left / Right",
        "Move the prompt cursor or approval selection",
    ),
    ("Home / End", "Move to the start or end of the input line"),
    (
        "Alt+Up",
        "Take the last queued message back into the prompt",
    ),
    ("Alt+Down", "Discard the last queued message"),
    (
        "Alt+O / Alt+Shift+O",
        "Highlight the next or previous visible link",
    ),
    (
        "Alt+Enter",
        "Open the highlighted link · Esc clears the highlight",
    ),
    ("PgUp / PgDn", "Scroll the conversation or this page"),
    (
        "Ctrl+E",
        "Expand or collapse the latest thinking or tool group",
    ),
    (
        "Ctrl+G",
        "View the selected tool full-screen, or the latest long block",
    ),
    (
        "Ctrl+V",
        "Paste the clipboard: text inserts like a paste, an image becomes an [image: name] marker",
    ),
    (
        "Wheel / drag",
        "Scroll the conversation · drag the scrollbar or select text to copy",
    ),
    (
        "Double-click",
        "Select a word or URL · Esc clears the persistent selection first",
    ),
    (
        "Triple-click",
        "Select a paragraph, table cell, or whole table on a border",
    ),
    (
        "y / a / n",
        "Answer an approval: proceed once, always allow, or deny",
    ),
    (
        "d",
        "Expand or hide approval details · arrow keys scroll them",
    ),
    (
        "@",
        "Complete a workspace file path; an image becomes an inline marker",
    ),
];

pub mod actions {
    pub const SELECT: &str = "select";
    pub const RECONNECT: &str = "reconnect";
    pub const HEALTH_CHECK: &str = "health check";
    pub const CLOSE: &str = "close";
    pub const SCROLL: &str = "scroll";
    pub const PAGE: &str = "page";
    pub const APPROVE: &str = "approve & implement";
    pub const REVISE: &str = "request changes";
    pub const LEAVE: &str = "leave plan";
    pub const APPROVE_SHORT: &str = "approve";
    pub const REVISE_SHORT: &str = "revise";
    pub const LEAVE_SHORT: &str = "leave";
    pub const CONTINUE_APPROVE: &str = "approve & continue";
    pub const CONTINUE_APPROVE_SHORT: &str = "approve";
    pub const LEAVE_SPEC: &str = "leave spec";
    pub const BACK: &str = "back";
}

// ── transcript.ts ────────────────────────────────────────────────────────────
pub mod transcript {
    pub const NO_OUTPUT: &str = "(no output)";
    pub const EARLIER_CONVERSATION: &str = "(earlier conversation)";
    pub const UNKNOWN_FAILURE: &str = "failed without a reason";
    pub const SUBAGENT_NO_RESULT: &str = "the subagent stopped without reporting a result";
    pub const PLAN_HINT: &str = " · double-click to view";
    pub const TERMINAL_TOO_SMALL: &str = "▸ Terminal too small · widen the window";
    pub const WARNING_PREFIX: &str = "Warning: ";
}

pub fn subagent_label(index: usize) -> String {
    format!("Subagent {index}")
}

pub fn spec_stage_label(stage: &str) -> &'static str {
    match stage {
        "requirements" => "Requirements",
        "design" => "Design",
        _ => "Tasks",
    }
}

pub fn task_label(index: usize) -> String {
    format!("Task {index}")
}

pub fn hidden_lines(hidden: usize, viewer_key: Option<&str>) -> String {
    let suffix = viewer_key
        .map(|key| format!(" · {key}"))
        .unwrap_or_default();
    format!("… ({hidden} more lines{suffix})")
}

pub fn more_items(hidden: usize) -> String {
    format!("… {hidden} more")
}

pub fn queue_more(hidden: usize) -> String {
    format!("+{hidden} more")
}

pub fn tool_group_summary(read: usize, list: usize, search: usize, command: usize) -> String {
    let mut parts = Vec::new();
    if read > 0 {
        parts.push(format!(
            "Read {read} {}",
            if read == 1 { "file" } else { "files" }
        ));
    }
    if list > 0 {
        parts.push(format!(
            "Listed {list} {}",
            if list == 1 { "folder" } else { "folders" }
        ));
    }
    if search > 0 {
        parts.push(format!(
            "Searched {search} {}",
            if search == 1 { "pattern" } else { "patterns" }
        ));
    }
    if command > 0 {
        parts.push(format!(
            "Ran {command} {}",
            if command == 1 { "command" } else { "commands" }
        ));
    }
    parts.join(", ")
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Counts {
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub pending: usize,
}

pub fn count_segments(counts: Counts) -> String {
    let mut parts = Vec::new();
    if counts.running > 0 {
        parts.push(format!("{} running", counts.running));
    }
    if counts.done > 0 {
        parts.push(format!("{} done", counts.done));
    }
    if counts.failed > 0 {
        parts.push(format!("{} failed", counts.failed));
    }
    if counts.pending > 0 {
        parts.push(format!("{} pending", counts.pending));
    }
    parts.join(" · ")
}

pub fn background_job(id: &str) -> String {
    format!("background job {id}")
}

pub fn subagent_metric(steps: Option<u64>, duration_ms: Option<f64>) -> String {
    let mut parts = Vec::new();
    if let Some(steps) = steps {
        parts.push(format!(
            "{steps} {}",
            if steps == 1 { "step" } else { "steps" }
        ));
    }
    if let Some(duration) = duration_ms {
        parts.push(format_duration(duration));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(" · "))
    }
}

// ── commands.ts ──────────────────────────────────────────────────────────────
pub fn command_description(name: &str, enabled: bool) -> String {
    let pair = match name {
        "model" => ("Choose the model for this session", NO_MODELS),
        "effort" => ("Choose the reasoning effort for this session", NO_MODELS),
        "compact" => ("Compact the conversation into a summary now", NO_MODELS),
        "plan" => (
            "Plan in read-only mode, then approve to implement",
            status::PLAN_UNAVAILABLE,
        ),
        "spec" => (
            "Author a spec · requirements, design, tasks · approve each stage before the next",
            status::SPEC_UNAVAILABLE,
        ),
        "session" => (
            "Switch to another session in this project",
            status::SESSION_STORAGE_UNAVAILABLE,
        ),
        "export" => (
            "Export this session as JSON, Markdown, or HTML",
            status::EXPORT_UNAVAILABLE,
        ),
        "review" => (
            "Review current changes in a read-only pass",
            status::REVIEW_UNAVAILABLE,
        ),
        "help" => (
            "Show the commands and keys",
            "Not available in this session",
        ),
        "undo" => (
            "Revert file changes from the last turn",
            status::CHECKPOINTS_UNAVAILABLE,
        ),
        "skills" => (
            "List the skills found on disk",
            "Not available in this session",
        ),
        "mcps" => (
            "List MCP server connections and their tools",
            "MCP isn't connected in this session",
        ),
        _ => return name.to_owned(),
    };
    if enabled {
        pair.0.to_owned()
    } else {
        pair.1.to_owned()
    }
}

// ── attachments.ts ───────────────────────────────────────────────────────────
pub fn too_many_images(max: usize) -> String {
    format!("Up to {max} images per message")
}

pub fn image_too_large(name: &str, bytes: &str, limit: &str) -> String {
    format!("Image {name} is {bytes}; the limit is {limit}")
}

pub fn images_too_large(total: &str, limit: &str) -> String {
    format!("Attached images total {total}; the limit is {limit}")
}

pub fn attached_without_vision(name: &str) -> String {
    format!("Attached {name} · this model can't read images, so it gets a placeholder")
}

pub const IMAGE_STILL_READING: &str = "Still reading an image; try again in a moment";
pub const IMAGE_URL_UNSUPPORTED: &str = "This build can't load images from URLs";

pub fn paste_chip_lines(lines: usize) -> String {
    format!("{lines} {}", if lines == 1 { "line" } else { "lines" })
}

pub fn paste_chip_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1000 {
        format!("{} KB", bytes / 1000)
    } else {
        format!("{bytes} bytes")
    }
}

pub fn paste_marker(id: u64, label: &str) -> String {
    format!("[Pasted #{id}: {label}]")
}

pub fn human_bytes(bytes: u64) -> String {
    format_bytes(bytes as f64)
}
