//! 对话流视觉常量，逐行对应 `app/transcript/style.ts`。

pub use crate::term::theme::{
    ACCENT as SUBAGENT_HEAD_COLOR, ACCENT as SUBAGENT_RUNNING_COLOR, ERROR as ERROR_COLOR,
    ERROR as SUBAGENT_FAILED_COLOR, RESET, TEXT_PRIMARY as MESSAGE_TEXT_COLOR,
    TEXT_PRIMARY as THINKING_ACTIVE_COLOR, TEXT_SECONDARY as SUBAGENT_COUNT_COLOR,
    TEXT_SECONDARY as SUBAGENT_TEXT_COLOR, TEXT_SECONDARY as TOOL_GROUP_COLOR,
    TEXT_SUBTLE as THINKING_COLOR, TEXT_SUBTLE as TOOL_NAME_COLOR, WARNING as NOTICE_COLOR,
};
pub use crate::term::theme::{ACCENT, SURFACE};

pub const PROMPT_BG: &str = crate::term::theme::SURFACE;
pub const THINKING_BG: &str = crate::term::theme::SURFACE;
pub const UNDERLINE: &str = "\x1b[4m";

pub const PROMPT_PREFIX: &str = " › ";
pub const PROMPT_INDENT: &str = "   ";
pub const RESPONSE_INDENT: &str = "  ";
pub const THINKING_TAIL_LINES: usize = 5;
pub const TOOL_RESULT_PREVIEW_LINES: usize = 20;
pub const DETAIL_BAND_MAX_LINES: usize = 60;
pub const THINKING_MARKER: &str = "✻";
pub const EXPANDED_DIAMOND: &str = "◈";
pub const THINKING_PREFIX: &str = "  ✻ ";
pub const THINKING_EXPANDED_PREFIX: &str = "  ◈ ";
pub const THINKING_PADDING: usize = 1;
pub const TOOL_MARKER: &str = "›";
pub const TOOL_EXPANDED_MARKER: &str = "◆";
pub const TOOL_GROUP_EXPANDED_MARKER: &str = "◈";
pub const TOOL_GROUP_MEMBER_INDENT: &str = "    ";
pub const ERROR_MARKER: &str = "×";
pub const SUBAGENT_GROUP_LABEL: &str = "Subagents";
pub const SUBAGENT_ITEM_INDENT: &str = "    ";
pub const SUBAGENT_TASK_WIDTH: usize = 34;
pub const SUBAGENT_PENDING_MARKER: &str = "○";
pub const SUBAGENT_BOLD: &str = "\x1b[1m";
pub const PLAN_MARKER_COLOR: &str = ACCENT;
pub const PLAN_TITLE_COLOR: &str = MESSAGE_TEXT_COLOR;
pub const PLAN_HINT_COLOR: &str = THINKING_COLOR;
pub const PLAN_CARD_HINT: &str = " · double-click to view";
pub const PROMPT_MAX_LINES: usize = 3;
pub const GUTTER_WIDTH: usize = 2;
pub const DETAIL_RIGHT_PADDING: usize = 1;
pub const DETAIL_BAND_LEFT: usize = 2;
pub const MIN_DETAIL_CONTENT: usize = 4;
pub const TAB_STOP: usize = 4;
