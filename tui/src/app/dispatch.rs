//! 字节块级输入状态机：逐行对应原版 `app/input/{dispatch,transcript,approval,question,trust,pages,scroll,selection-scroll,menus}.ts`
//! 与 `app/runtime/{ctrl-c,question,pages,view}.ts`。
//!
//! 生产路径把 crossterm 事件还原成终端原始字节序列块（同批事件合并为一个块，模拟终端一次 `read` 到达的字节），
//! 再走与原版一致的转义尾巴缓冲、Kitty 解码、括号粘贴状态机与 `eventText`/`keys` 剥离优先级。
//! 多键合并块（如审批卡弹出瞬间用户正在打字 `"ly"`）因此不会被误当成单键 `y` 确认。

use std::cell::RefCell;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use moros_core::events::QuestionOutcome;
use moros_core::harness::ApprovalDecision;
use regex::Regex;

use crate::app::copy::{CANCELLING_REVIEW, CLEAR_ARMED, CLEARED, RESTORED, STOPPING};
use crate::app::input::{
    Action, complete_command_menu, complete_menu_selection, expand_paste_at_click,
    open_latest_viewer, refresh_menu_after_input, submit_input,
};
use crate::app::menus::Menu;
use crate::app::state::{
    App, ClickState, DragScrollState, HighlightedLink, PageState, Selection, StatusTone, TextPoint,
    TrustAnswer,
};
use crate::app::transcript::{TranscriptToggle, toggle_last_expandable, toggle_transcript_at};
use crate::app::view_bridge::{self, MenuMouseGeom, TextPointBridge};
use crate::kit::input::{input_row_spans, move_input_row};
use crate::render::approval::{
    APPROVAL_PANEL_BASE_HEIGHT, approval_panel_height, approval_preview_scroll_limit,
};
use crate::render::pages::{TrustPageInput, TrustSelection, trust_scroll_limit};
use crate::term::keys::{
    MOUSE_BUTTON_MASK, MOUSE_MOTION_BIT, MOUSE_WHEEL_BIT, MenuKey, MouseInput, PASTE_END,
    PASTE_START, QueuedEditKey, ScrollKey, decode_kitty_keys, drag_motion, history_key, menu_key,
    mouse_events, pasting_after, queued_edit_key, scroll_key, shift_tab_key, strip_focus_events,
    strip_mouse_events, strip_paste_content,
};

mod basic;
mod overlays;
mod transcript;
pub use basic::*;
use overlays::*;
#[cfg(test)]
pub(crate) use overlays::{handle_menu_key_event, handle_page_key_event};
use transcript::*;

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
