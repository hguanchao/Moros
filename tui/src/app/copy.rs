//! 界面文案：逐条对齐原 `packages/terminal/src/tui/app/copy`。

pub const COMMAND_COPY: &[(&str, &str)] = &[
    ("model", "Choose the model for this session"),
    ("effort", "Choose the reasoning effort for this session"),
    ("plan", "Plan in read-only mode, then approve to implement"),
    (
        "spec",
        "Author a spec · requirements, design, tasks · approve each stage before the next",
    ),
    ("session", "Switch to another session in this project"),
    ("review", "Review current changes in a read-only pass"),
    ("compact", "Compact the conversation into a summary now"),
    ("undo", "Revert file changes from the last turn"),
    ("export", "Export this session as JSON, Markdown, or HTML"),
    ("skills", "List the skills found on disk"),
    ("mcps", "List MCP server connections and their tools"),
    ("help", "Show the commands and keys"),
];

pub fn command_description(name: &str) -> &str {
    COMMAND_COPY
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, description)| *description)
        .unwrap_or(name)
}

pub const WAITING_FOR_MODEL: &str = "Waiting for model…";
pub const WAITING_FOR_SUBAGENT: &str = "Waiting for subagent…";
pub const THINKING: &str = "Thinking…";
pub const WRITING_RESPONSE: &str = "Writing response…";
pub const WRITING_TOOL_CALL: &str = "Writing tool call…";
pub const RUNNING_TOOL: &str = "Running tool…";
pub const COMPACTING: &str = "Compacting context…";
pub const STOPPING: &str = "Stopping…";
pub const ERROR: &str = "Error";
pub const RESTORING_CHECKPOINT: &str = "Restoring checkpoint…";
pub const EXPORTING: &str = "Exporting…";
pub const REVIEWING: &str = "Reviewing changes…";
pub const CHECKING_MCP: &str = "Checking MCP servers…";
pub const READING_IMAGE: &str = "Reading image…";
pub const READING_CLIPBOARD: &str = "Reading clipboard…";
pub const READING_CLIPBOARD_IMAGE: &str = "Reading clipboard image…";
pub const DOWNLOADING_IMAGE: &str = "Downloading image…";
pub const COPYING: &str = "Copying…";
pub const COPIED: &str = "Copied!";
pub const NOTHING_TO_VIEW: &str = "Nothing to view yet";
pub const PLAN_READY: &str = "Plan ready · double-click the plan card to review";
pub const SPEC_READY: &str = "Spec document ready · double-click the spec card to review";
pub const CLEAR_ARMED: &str = "Esc again to clear";
pub const CLEARED: &str = "Input cleared · Ctrl+Z to undo";
pub const RESTORED: &str = "Input restored";
pub const REVISE_PLAN_PREFIX: &str = "Revise the plan: ";
pub const REVISE_SPEC_PREFIX: &str = "Revise the spec: ";
pub const SPEC_USAGE: &str = "Usage: /spec <goal> · /spec resume <name> · /spec leave";
pub const REVIEW_FAILED: &str = "Review failed";
pub const REVIEW_RUNNING_CANCEL: &str = "A review is running · press Ctrl+C to cancel it";
pub const REVIEW_ALREADY_RUNNING: &str = "A review is already running";
pub const CANCELLING_REVIEW: &str = "Cancelling review…";

pub fn review_result(label: &str, steps: u64, duration_ms: u64, stop_reason: &str) -> String {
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
pub const IMAGE_STILL_READING: &str = "Still reading an image; try again in a moment";
pub const IMAGE_URL_UNSUPPORTED: &str = "This build can't load images from URLs";
pub const MAX_IMAGE_COUNT: usize = 4;

pub fn too_many_images(max: usize) -> String {
    format!("Up to {max} images per message")
}

pub fn image_too_large(name: &str, bytes: &str, limit: &str) -> String {
    format!("Image {name} is {bytes}; the limit is {limit}")
}

pub fn images_too_large(total: &str, limit: &str) -> String {
    format!("Attached images total {total}; the limit is {limit}")
}

pub fn image_error(reason: &str) -> String {
    format!("Image: {reason}")
}

pub fn paste_chip_lines(lines: usize) -> String {
    format!("{lines} {}", if lines == 1 { "line" } else { "lines" })
}

pub fn paste_chip_bytes(bytes: usize) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1000 {
        format!("{} KB", bytes / 1000)
    } else {
        format!("{bytes} bytes")
    }
}

pub fn paste_marker(id: u32, label: &str) -> String {
    format!("[Pasted #{id}: {label}]")
}

pub const APPROVAL_PROCEED: &str = "Yes, proceed";
pub const APPROVAL_DENY: &str = "No, deny";
pub const QUESTION_TITLE: &str = "Question";
pub const PERMISSION_REQUIRED: &str = "Permission required";
pub const NO_ARGUMENTS: &str = "(no arguments)";
pub const NO_MATCHING_COMMANDS: &str = "No matching commands.";
pub const NO_OTHER_SESSIONS: &str = "No other sessions in this project.";
pub const NO_MATCHING_FILES: &str = "No matching files.";
pub const NO_MATCHING_SKILLS: &str = "No matching skills.";
pub const NO_CONTENT: &str = "(no content)";
pub const CURRENT: &str = "current";
pub const OTHER: &str = "Other";
pub const OTHER_PLACEHOLDER: &str = "type your own answer";
pub const NO_OUTPUT: &str = "(no output)";
pub const EARLIER_CONVERSATION: &str = "(earlier conversation)";
pub const TERMINAL_TOO_SMALL: &str = "▸ Terminal too small · widen the window";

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
        "Expand or collapse thinking, tool groups, or a pasted marker",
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

pub fn cancel_phrase(cause: Option<&str>) -> &'static str {
    match cause {
        Some("user") => "Turn stopped by you",
        Some("session") => "Turn stopped because the session closed",
        _ => "Turn stopped",
    }
}

pub fn retry_status(attempt: u64, max: u64, reason: &str) -> String {
    let head = format!("Retrying {attempt}/{max}");
    if reason.is_empty() {
        format!("{head}…")
    } else {
        format!("{head} · {reason}")
    }
}

pub fn format_duration(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let seconds = ms / 1000;
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    }
}

pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens < 1000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{:.1}k", tokens as f64 / 1000.0)
    } else {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    }
}

pub fn count_segments(running: usize, done: usize, failed: usize, pending: usize) -> String {
    let mut parts = Vec::new();
    if running > 0 {
        parts.push(format!("{running} running"));
    }
    if done > 0 {
        parts.push(format!("{done} done"));
    }
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if pending > 0 {
        parts.push(format!("{pending} pending"));
    }
    parts.join(" · ")
}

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

pub const THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "max"];

pub const NO_MODELS: &str = "No models configured · add one to providers.json";
pub const QUEUE_MAX_VISIBLE: usize = 3;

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

pub fn wait_for_turn(command: &str) -> String {
    format!("{command}: wait for the running turn to finish")
}

pub fn spec_in_progress(slug: &str, stage: &str) -> String {
    format!("Spec \"{slug}\" · {stage} stage")
}

pub fn review_blocks(action: &str) -> String {
    format!("{action}: a review is running, try again when it ends")
}

pub fn model_switched(target: &str) -> String {
    format!("Model switched to {target} · applies from the next turn")
}

pub fn effort_set(level: &str) -> String {
    format!("Effort set to {level} · applies from the next turn")
}

pub fn switched_session(id: &str) -> String {
    format!("Switched to session {id}")
}
