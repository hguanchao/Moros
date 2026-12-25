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
    ("new", "Create and switch to a new session"),
    ("diff", "Preview a file change (/diff <seq>)"),
];

pub fn command_running(name: &str) -> String {
    format!("Running /{name}…")
}

pub fn plugin_commands_blocked(plan_mode: bool) -> &'static str {
    if plan_mode {
        "Plugins blocked in Plan mode"
    } else {
        "Plugins blocked during spec"
    }
}

pub fn command_description(name: &str) -> &str {
    COMMAND_COPY
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, description)| *description)
        .unwrap_or(name)
}

pub const WAITING_FOR_MODEL: &str = "Waiting for response…";
pub const WORKING: &str = "Waiting…";
pub const PAUSED: &str = "Paused";
pub const WAITING_FOR_SUBAGENT: &str = "Waiting for subagent…";
pub const THINKING: &str = "Thinking…";
pub const WRITING_RESPONSE: &str = "Responding…";
pub const WRITING_TOOL_CALL: &str = "Preparing tool call…";
pub const RUNNING_TOOL: &str = "Running…";
pub const COMPACTING: &str = "Compacting…";
pub const STOPPING: &str = "Cancelling…";
pub const ERROR: &str = "Error";
pub const RESTORING_CHECKPOINT: &str = "Restoring checkpoint…";
pub const EXPORTING: &str = "Exporting…";
pub const REVIEWING: &str = "Reviewing changes…";
pub const CHECKING_MCP: &str = "Checking MCP servers…";
pub const MCP_HEALTH_CHECK_COMPLETE: &str = "MCP health check complete";
pub const MCP_HEALTH_CHECK_FAILED: &str = "MCP health check failed";
pub const MCP_RECONNECT_FAILED: &str = "MCP reconnect failed";
pub const NO_MCP_SERVERS: &str = "No MCP servers configured.";
pub const MCP_CONFIG_NOTE: &str = "Configure [mcp_servers.<name>] in ~/.moros/config.toml. MCP tools require approval and are not restricted to the workspace.";
pub const READING_IMAGE: &str = "Reading image…";
pub const READING_CLIPBOARD: &str = "Reading clipboard…";
pub const READING_CLIPBOARD_IMAGE: &str = "Reading clipboard image…";
pub const DOWNLOADING_IMAGE: &str = "Downloading image…";
pub const COPIED: &str = "Copied!";
pub const COPY_SENT_TO_TERMINAL: &str = "Copy sent to terminal";
pub const COPY_FAILED: &str = "Copy failed";
pub const NOTHING_TO_VIEW: &str = "Nothing to view yet";

pub fn tool_output_title(name: &str) -> String {
    format!("{name} output")
}

pub fn tool_details_title(name: &str) -> String {
    format!("{name} details")
}
pub const PLAN_READY: &str = "Plan ready · double-click to review";
pub const SPEC_READY: &str = "Spec ready · double-click to review";
pub const PLAN_APPROVE_WHILE_TURN: &str = "Turn running · wait to approve";
pub const SPEC_APPROVE_WHILE_TURN: &str = "Turn running · wait to approve";
pub const CLEAR_ARMED: &str = "Esc again to clear";
pub const CLEARED: &str = "Input cleared · Ctrl+Z to undo";
pub const RESTORED: &str = "Input restored";
pub const REVISE_PLAN_PREFIX: &str = "Revise the plan: ";
pub const REVISE_SPEC_PREFIX: &str = "Revise the spec: ";
pub const SPEC_USAGE: &str = "/spec <goal> · /spec resume <name> · /spec leave";
pub const REVIEW_FAILED: &str = "Review failed";
pub const REVIEW_RUNNING_CANCEL: &str = "Review running · Ctrl+C to cancel";
pub const REVIEW_ALREADY_RUNNING: &str = "Review already running";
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
pub const IMAGE_STILL_READING: &str = "Still reading image · retry";
pub const IMAGE_URL_UNSUPPORTED: &str = "Can't load images from URLs";
pub const MAX_IMAGE_COUNT: usize = 4;

pub fn attached_without_vision(name: &str) -> String {
    format!("Attached {name} · model can't read images")
}

pub fn too_many_images(max: usize) -> String {
    format!("Up to {max} images per message")
}

pub fn image_too_large(name: &str, bytes: &str, limit: &str) -> String {
    format!("Image {name}: {bytes} (max {limit})")
}

pub fn images_too_large(total: &str, limit: &str) -> String {
    format!("Images total {total} (max {limit})")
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
pub const APPROVAL_PROCEED_SHORT: &str = "Yes";
pub const APPROVAL_ALWAYS_SHORT: &str = "Always";
pub const APPROVAL_DENY: &str = "No, deny";
pub const APPROVAL_DENY_SHORT: &str = "No";

/// 「本会话放行」完整动作文案：范围来自 broker 的 approvalScope，构造时已清洗。
pub fn always_allow_scope(scope: &str) -> String {
    format!("Yes, always allow \"{scope}\" for this session")
}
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
    if tokens >= 1_000_000 {
        return format!("{}M", trim_decimal(tokens as f64 / 1_000_000.0));
    }
    if tokens >= 1_000 {
        let thousands = js_round((tokens as f64 / 1_000.0) * 10.0) / 10.0;
        if thousands >= 1_000.0 {
            return format!("{}M", trim_decimal(thousands / 1_000.0));
        }
        return format!("{}K", trim_decimal(thousands));
    }
    if tokens >= 100 {
        return format!("{}K", (tokens / 100) as f64 / 10.0);
    }
    tokens.to_string()
}

fn trim_decimal(value: f64) -> String {
    let rounded = js_round(value * 10.0) / 10.0;
    if rounded == rounded.trunc() {
        format!("{}", rounded as u64)
    } else {
        format!("{rounded:.1}")
    }
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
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

pub const THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub const NO_MODELS: &str = "No models configured · add one to providers.json";
pub const NO_MODEL_CONFIGURED: &str = "no model configured";
pub const NO_PROVIDER_CONFIGURED: &str =
    "No provider configured · add one to ~/.moros/providers.json";
pub const CONFIGURATION_INVALID: &str = "Configuration unavailable";
pub const CONFIGURATION_FALLBACK_REASON: &str = "check config.toml and providers.json";

pub fn configuration_unavailable(reason: &str) -> String {
    format!("Configuration unavailable · {reason}")
}

pub fn skipped_invalid_config(path: &str, reason: &str) -> String {
    format!("Skipped invalid config entry at {path}: {reason}")
}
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

pub fn mcp_connecting_status(ready: usize, total: usize) -> String {
    format!("Connecting MCP · {ready}/{total} ready…")
}

pub fn reconnecting(name: &str) -> String {
    format!("Reconnecting {name}…")
}

pub fn failure(action: &str, error: &str) -> String {
    format!("Error: {action} failed · {error}")
}

pub fn wait_for_turn(command: &str) -> String {
    format!("{command}: turn still running")
}

pub fn spec_in_progress(slug: &str, stage: &str) -> String {
    format!("Spec \"{slug}\" · {stage} stage")
}

pub fn review_blocks(action: &str) -> String {
    format!("{action}: review still running")
}

pub fn model_switched(target: &str) -> String {
    format!("Model → {target}")
}

pub fn effort_set(level: &str) -> String {
    format!("Effort → {level}")
}

pub fn switched_session(id: &str) -> String {
    format!("Switched to session {id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_notices_drop_redundant_explanations() {
        assert_eq!(model_switched("local/beta"), "Model → local/beta");
        assert_eq!(effort_set("low"), "Effort → low");
        assert_eq!(wait_for_turn("/compact"), "/compact: turn still running");
        assert_eq!(review_blocks("/export"), "/export: review still running");
        assert_eq!(
            attached_without_vision("pic.png"),
            "Attached pic.png · model can't read images"
        );
        assert!(!PLAN_READY.contains("plan card"));
        assert!(!SPEC_READY.contains("spec card"));
    }

    #[test]
    fn format_compact_tokens_matches_terminal_contract() {
        let cases = [
            (0, "0"),
            (99, "99"),
            (100, "0.1K"),
            (999, "0.9K"),
            (1_000, "1K"),
            (1_500, "1.5K"),
            (999_950, "1M"),
            (1_000_000, "1M"),
            (1_150_000, "1.2M"),
            (1_250_000, "1.3M"),
        ];
        for (tokens, expected) in cases {
            assert_eq!(format_compact_tokens(tokens), expected, "tokens={tokens}");
        }
    }
}
