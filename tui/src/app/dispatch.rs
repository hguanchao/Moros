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

const EXIT_CONFIRM_WINDOW: Duration = Duration::from_millis(2000);
const CLEAR_CONFIRM_WINDOW: Duration = Duration::from_millis(800);
const INPUT_TAIL_TIMEOUT: Duration = Duration::from_millis(50);
const PASTE_STALL_TIMEOUT: Duration = Duration::from_millis(10_000);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
const WHEEL_STEP: isize = 3;
const SCROLL_BUTTON_THRESHOLD: usize = 5;
const EDGE_ROWS: isize = 2;
const DRAG_TICK_INTERVAL: Duration = Duration::from_millis(50);
const CUSTOM_TEXT_LIMIT: usize = 500;

struct InputMachine {
    input_tail: String,
    input_tail_since: Option<Instant>,
    pasting: bool,
    pasting_since: Option<Instant>,
    last_drag_tick: Instant,
}

impl Default for InputMachine {
    fn default() -> Self {
        Self {
            input_tail: String::new(),
            input_tail_since: None,
            pasting: false,
            pasting_since: None,
            last_drag_tick: Instant::now(),
        }
    }
}

thread_local! {
    static MACHINE: RefCell<InputMachine> = RefCell::new(InputMachine::default());
}

fn non_empty(action: Action) -> Vec<Action> {
    if matches!(action, Action::None) {
        Vec::new()
    } else {
        vec![action]
    }
}

fn push_action(out: &mut Vec<Action>, action: Action) {
    if !matches!(action, Action::None) {
        out.push(action);
    }
}

// ---------------------------------------------------------------------------
// 顶层字节块入口与定时器（input/dispatch.ts）
// ---------------------------------------------------------------------------

pub fn handle_crossterm_event(app: &mut App, event: Event) -> Vec<Action> {
    handle_crossterm_events(app, std::slice::from_ref(&event))
}

/// 同批到达的 crossterm 事件合并为一个原始字节块后分发（对齐终端一次 read 的字节流语义）。
pub fn handle_crossterm_events(app: &mut App, events: &[Event]) -> Vec<Action> {
    let mut chunk = String::new();
    for event in events {
        if let Some(part) = event_to_chunk(event) {
            chunk.push_str(&part);
        }
    }
    if chunk.is_empty() {
        return Vec::new();
    }
    handle_raw_chunk(app, &chunk)
}

pub fn handle_raw_chunk(app: &mut App, chunk: &str) -> Vec<Action> {
    let combined = MACHINE.with(|m| {
        let mut machine = m.borrow_mut();
        let mut combined = std::mem::take(&mut machine.input_tail);
        combined.push_str(chunk);
        machine.input_tail_since = None;
        combined
    });

    if let Some(cut) = incomplete_escape_start(&combined) {
        let tail = combined[cut..].to_owned();
        let complete = combined[..cut].to_owned();
        MACHINE.with(|m| {
            let mut machine = m.borrow_mut();
            machine.input_tail = tail;
            machine.input_tail_since = Some(Instant::now());
        });
        return if complete.is_empty() {
            Vec::new()
        } else {
            handle_text(app, &complete)
        };
    }
    handle_text(app, &combined)
}

/// 定时器 tick：退出确认 2s 到期、Esc 二次确认 800ms 解除、转义尾巴 50ms 兜底、粘贴 10s stall 复位、拖选边缘 50ms 自动滚动。
/// 返回 `Some(actions)` 表示需要重绘（`actions` 可能为空），`None` 表示状态未变。
pub fn tick(app: &mut App) -> Option<Vec<Action>> {
    let now = Instant::now();
    let (tail_to_flush, paste_reset) = MACHINE.with(|m| {
        let mut machine = m.borrow_mut();
        let mut tail_flush = None;
        if !machine.input_tail.is_empty()
            && machine
                .input_tail_since
                .is_some_and(|since| now.duration_since(since) >= INPUT_TAIL_TIMEOUT)
        {
            tail_flush = Some(std::mem::take(&mut machine.input_tail));
            machine.input_tail_since = None;
        }
        let mut reset = false;
        if machine.pasting
            && machine
                .pasting_since
                .is_some_and(|since| now.duration_since(since) >= PASTE_STALL_TIMEOUT)
        {
            machine.pasting = false;
            machine.pasting_since = None;
            reset = true;
        }
        (tail_flush, reset)
    });

    let mut changed = paste_reset;
    let mut actions = Vec::new();
    if let Some(tail) = tail_to_flush {
        actions.extend(handle_text(app, &tail));
        changed = true;
    }

    if app.exit_armed_until.is_some_and(|until| now >= until) {
        app.exit_armed_until = None;
        app.status.clear();
        changed = true;
    }
    if app.delete_armed_until.is_some_and(|until| now >= until) {
        app.delete_armed_until = None;
        changed = true;
    }

    if app.input.esc_clear_armed
        && app
            .input
            .esc_clear_since
            .is_some_and(|since| now.duration_since(since) >= CLEAR_CONFIRM_WINDOW)
    {
        app.input.esc_clear_armed = false;
        app.input.esc_clear_since = None;
        app.toast.clear_transient_if(CLEAR_ARMED);
        changed = true;
    }

    let should_drag_tick = MACHINE.with(|m| {
        let mut machine = m.borrow_mut();
        if app.drag_scroll.is_some()
            && now.duration_since(machine.last_drag_tick) >= DRAG_TICK_INTERVAL
        {
            machine.last_drag_tick = now;
            true
        } else {
            false
        }
    });
    if should_drag_tick && tick_drag_scroll(app) {
        changed = true;
    }
    if app.banner.tick() {
        changed = true;
    }
    if let Some(pending) = app.pending_link_open.take() {
        if now.duration_since(pending.at) >= DOUBLE_CLICK_WINDOW {
            actions.push(Action::OpenLink(pending.target));
            changed = true;
        } else {
            app.pending_link_open = Some(pending);
        }
    }

    if changed { Some(actions) } else { None }
}

fn incomplete_escape_start(text: &str) -> Option<usize> {
    let start = text.rfind('\x1b')?;
    let rest = &text[start..];
    if rest == "\x1b" {
        return None;
    }
    if let Some(csi) = rest.strip_prefix("\x1b[") {
        let complete = csi
            .bytes()
            .all(|b| (0x30..=0x3f).contains(&b) || (0x20..=0x2f).contains(&b));
        return complete.then_some(start);
    }
    if rest == "\x1bO" {
        return Some(start);
    }
    if rest.starts_with("\x1b]") {
        return if rest.ends_with("\x07") || rest.ends_with("\x1b\\") {
            None
        } else {
            Some(start)
        };
    }
    None
}

fn interactive_text(text: &str, pasting: bool) -> String {
    if !pasting {
        return strip_paste_content(text);
    }
    match text.find(PASTE_END) {
        Some(end) => strip_paste_content(&text[end + PASTE_END.len()..]),
        None => String::new(),
    }
}

fn focus_of(text: &str) -> Option<bool> {
    const FOCUS_IN: &str = "\x1b[I";
    const FOCUS_OUT: &str = "\x1b[O";
    let last_in = text.rfind(FOCUS_IN).map(|i| i as isize).unwrap_or(-1);
    let last_out = text.rfind(FOCUS_OUT).map(|i| i as isize).unwrap_or(-1);
    if last_in < 0 && last_out < 0 {
        None
    } else {
        Some(last_in > last_out)
    }
}

fn handle_text(app: &mut App, text: &str) -> Vec<Action> {
    let pasting_before = MACHINE.with(|m| {
        let mut machine = m.borrow_mut();
        let prev = machine.pasting;
        let decoded = decode_kitty_keys(text, prev);
        machine.pasting = pasting_after(&decoded, prev);
        machine.pasting_since = if machine.pasting {
            Some(Instant::now())
        } else {
            None
        };
        prev
    });

    let decoded = decode_kitty_keys(text, pasting_before);
    let event_text = interactive_text(&decoded, pasting_before);
    let mouse_list: Vec<MouseInput> = if app.layout_overflow {
        Vec::new()
    } else {
        mouse_events(&event_text)
    };

    if let Some(focus) = focus_of(&event_text) {
        app.window_focused = focus;
        app.focused = focus;
        if !focus {
            app.dragging_scrollbar = false;
            app.drag_scroll = None;
        }
    }

    if app.trust.is_some() {
        if decoded.contains('\x03') && !pasting_before && !decoded.contains(PASTE_START) {
            app.exit_requested = true;
            return vec![Action::Quit];
        }
        return non_empty(handle_trust_chunk(app, &event_text));
    }

    if decoded.contains('\x03') && !pasting_before && !decoded.contains(PASTE_START) {
        return non_empty(on_ctrl_c(app));
    }

    if !pasting_before && !decoded.contains(PASTE_START) {
        if decoded.contains("\x10") {
            return vec![Action::Pause];
        }
        if decoded.contains("\x12") {
            return vec![Action::Rollback];
        }
        if decoded.contains("\x0e") {
            return vec![Action::NewSession];
        }
        if decoded.contains("\x0c") {
            if app.page.is_some() {
                app.toast.notice("Close the current page first");
                return Vec::new();
            }
            app.menu = Some(Menu::Session {
                state: Default::default(),
                items: Vec::new(),
            });
            return vec![Action::RefreshSessions];
        }
        if decoded.contains("\x04") {
            let now = Instant::now();
            if app.delete_armed_until.is_some_and(|until| now < until) {
                app.delete_armed_until = None;
                return vec![Action::DeleteSession];
            }
            app.delete_armed_until = Some(now + EXIT_CONFIRM_WINDOW);
            app.toast
                .notice("Ctrl+D: press again to delete the current session");
            return Vec::new();
        }
    }

    if shift_tab_key(&decoded) {
        let next = app.cycle_approval();
        return vec![Action::SetApproval(next)];
    }

    if app.page.is_some() {
        return non_empty(handle_page_chunk(app, &event_text, &mouse_list));
    }
    if app.approval.is_some() {
        return non_empty(handle_approval_chunk(app, &event_text, &mouse_list));
    }
    if app.question.is_some() {
        return non_empty(handle_question_chunk(app, &event_text));
    }

    if is_modal_menu(app) {
        let (consumed, actions) = handle_modal_menu_chunk(app, &event_text, &mouse_list);
        if consumed {
            return actions;
        }
    }

    handle_transcript_chunk(app, &decoded, &event_text, &mouse_list, pasting_before)
}

// ---------------------------------------------------------------------------
// 通用尺寸与菜单移动辅助
// ---------------------------------------------------------------------------

fn screen_width(app: &App) -> usize {
    let w = app.layout.borrow().width;
    if w == 0 { 80 } else { w }
}

fn screen_rows(app: &App) -> usize {
    let h = app.layout.borrow().height;
    if h == 0 { 24 } else { h }
}

fn main_height_of(app: &App) -> usize {
    let main = app.layout.borrow().main_height;
    if main > 0 {
        main
    } else {
        app.page_height.max(1)
    }
}

fn max_scroll_of(app: &App) -> usize {
    app.transcript_max_scroll
}

fn is_modal_menu(app: &App) -> bool {
    matches!(
        app.menu,
        Some(Menu::Model { .. } | Menu::Effort { .. } | Menu::Session { .. })
    )
}

fn menu_move_with_limit(app: &mut App, delta: isize, wrap: bool, limit: usize) {
    let limit = limit.max(1);
    if let Some(menu) = app.menu.as_mut() {
        let len = menu.len();
        if len == 0 {
            return;
        }
        let state = menu.state_mut();
        let next = state.selected as isize + delta;
        state.selected = if wrap {
            next.rem_euclid(len as isize) as usize
        } else {
            next.clamp(0, len as isize - 1) as usize
        };
        state.scroll = crate::kit::menu::keep_visible(state.scroll, state.selected, len, limit);
    }
}

fn menu_move_keyboard(app: &mut App, delta: isize) {
    let limit = view_bridge::menu_visible_limit(
        screen_width(app),
        screen_rows(app),
        &app.input.text,
        app.input.cursor,
    );
    menu_move_with_limit(app, delta, true, limit);
}

// ---------------------------------------------------------------------------
// scroll.ts
// ---------------------------------------------------------------------------

fn track_click(app: &mut App, ev: &MouseInput) -> u8 {
    let now = Instant::now();
    let count = match app.last_click {
        Some(prev)
            if now.duration_since(prev.at) <= DOUBLE_CLICK_WINDOW
                && prev.row == ev.row as u16
                && (prev.col as i32 - ev.column).abs() <= 1 =>
        {
            (prev.count + 1).min(3)
        }
        _ => 1,
    };
    app.last_click = Some(ClickState {
        at: now,
        row: ev.row as u16,
        col: ev.column as u16,
        count,
    });
    count
}

fn apply_wheel_scroll(app: &mut App, steps: isize) {
    if steps == 0 {
        return;
    }
    app.highlighted_link = None;
    let limit = max_scroll_of(app);
    app.scroll_top =
        (app.scroll_top as isize + steps * WHEEL_STEP).clamp(0, limit as isize) as usize;
    app.follow = app.scroll_top >= limit;
}

fn apply_drag_scroll(app: &mut App, row1: usize, main_height: usize) {
    app.highlighted_link = None;
    let limit = max_scroll_of(app);
    app.scroll_top = view_bridge::scrollbar_scroll_top_for_row(row1, main_height, limit);
    app.follow = app.scroll_top >= limit;
}

/// PgUp/PgDn 步长对齐 Grok Build `scrollback/state/nav.rs::page_scroll_rows`：
/// 扣除当前吸顶头占用行与 2 行重叠，至少滚动 1 行。
fn page_scroll_rows(main_height: usize, sticky_header_rows: usize) -> usize {
    main_height
        .saturating_sub(sticky_header_rows)
        .saturating_sub(2)
        .max(1)
}

fn handle_scroll_key(app: &mut App, keys: &str, main_height: usize) -> bool {
    match scroll_key(keys) {
        Some(ScrollKey::PageUp) => {
            let step = page_scroll_rows(
                main_height,
                view_bridge::sticky_header_rows_for_scroll(app.scroll_top),
            );
            app.highlighted_link = None;
            app.scroll_top = app.scroll_top.saturating_sub(step);
            app.follow = app.scroll_top >= max_scroll_of(app);
            true
        }
        Some(ScrollKey::PageDown) => {
            let step = page_scroll_rows(
                main_height,
                view_bridge::sticky_header_rows_for_scroll(app.scroll_top),
            );
            app.highlighted_link = None;
            let limit = max_scroll_of(app);
            app.scroll_top = (app.scroll_top + step).min(limit);
            app.follow = app.scroll_top >= limit;
            true
        }
        None => false,
    }
}

/// Alt+O（下一个）/ Alt+Shift+O（上一个）轮跳当前可见链接；返回本块累计方向。
fn link_nav_step(keys: &str) -> Option<isize> {
    let bytes = keys.as_bytes();
    let mut step = 0isize;
    let mut index = 0usize;
    while index + 1 < bytes.len() {
        if bytes[index] == 0x1b && matches!(bytes[index + 1], b'o' | b'O') {
            step += if bytes[index + 1] == b'o' { 1 } else { -1 };
            index += 2;
        } else {
            index += 1;
        }
    }
    (step != 0).then_some(step)
}

fn cycle_visible_link(app: &mut App, forward: bool) {
    let count = view_bridge::last_visible_link_count();
    if count == 0 {
        app.highlighted_link = None;
        return;
    }
    let next = match app.highlighted_link.as_ref().map(|link| link.index) {
        Some(index) if index < count => {
            if forward {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            }
        }
        _ => {
            if forward {
                0
            } else {
                count - 1
            }
        }
    };
    if let Some(target) = view_bridge::last_visible_link_target(next) {
        app.highlighted_link = Some(HighlightedLink {
            index: next,
            target,
        });
        app.selection = None;
        app.drag_scroll = None;
    } else {
        app.highlighted_link = None;
    }
}

fn handle_toggle_key(app: &mut App, keys: &str) -> bool {
    if keys == "\x05" {
        if toggle_last_expandable(&mut app.turns) {
            app.follow = false;
        }
        true
    } else {
        false
    }
}

// ---------------------------------------------------------------------------
// selection-scroll.ts
// ---------------------------------------------------------------------------

fn drag_scroll_speed(distance: isize) -> usize {
    if distance <= 1 {
        1
    } else if distance <= 3 {
        2
    } else if distance <= 6 {
        3
    } else {
        5
    }
}

fn edge_of(row1: usize, main_height: usize) -> Option<(isize, isize)> {
    let row = row1 as isize;
    if row <= EDGE_ROWS {
        Some((-1, EDGE_ROWS - row + 1))
    } else if row > main_height as isize - EDGE_ROWS {
        Some((1, row - (main_height as isize - EDGE_ROWS)))
    } else {
        None
    }
}

fn selection_focus_at(app: &App, row1: usize, col1: usize) -> Option<TextPoint> {
    view_bridge::selection_point_on_last_view(main_height_of(app), app.scroll_top, row1, col1).map(
        |p| TextPoint {
            line: p.line,
            col: p.cell,
        },
    )
}

fn update_drag_scroll(app: &mut App, row1: usize, col1: usize, main_height: usize) {
    let Some((direction, distance)) = edge_of(row1, main_height) else {
        app.drag_scroll = None;
        return;
    };
    if app.selection.is_none() {
        app.drag_scroll = None;
        return;
    }
    let speed = drag_scroll_speed(distance);
    if let Some(current) = app.drag_scroll.as_mut()
        && current.direction == direction
        && current.speed == speed
    {
        current.row = row1;
        current.column = col1;
        return;
    }
    app.drag_scroll = Some(DragScrollState {
        direction,
        speed,
        row: row1,
        column: col1,
    });
    tick_drag_scroll(app);
}

fn tick_drag_scroll(app: &mut App) -> bool {
    let Some(scroll) = app.drag_scroll else {
        app.drag_scroll = None;
        return false;
    };
    let Some(selection) = app.selection.as_ref() else {
        app.drag_scroll = None;
        return false;
    };
    let limit = max_scroll_of(app);
    let next = (app.scroll_top as isize + scroll.direction * scroll.speed as isize)
        .clamp(0, limit as isize) as usize;
    if next == app.scroll_top {
        app.drag_scroll = None;
        return false;
    }
    app.scroll_top = next;
    app.highlighted_link = None;
    app.follow = next >= limit;
    let main_height = main_height_of(app);
    let row1 = scroll.row.clamp(1, main_height.max(1));
    if let Some(point) = selection_focus_at(app, row1, scroll.column) {
        app.selection = Some(Selection {
            anchor: selection.anchor,
            focus: point,
            dragging: true,
            persistent: false,
        });
    }
    true
}

// ---------------------------------------------------------------------------
// runtime/view.ts
// ---------------------------------------------------------------------------

fn apply_toggle_target(app: &mut App, target: crate::app::transcript::TranscriptHitTarget) -> bool {
    match toggle_transcript_at(&mut app.turns, target) {
        TranscriptToggle::Ignored => false,
        TranscriptToggle::Handled => {
            app.last_click = None;
            app.follow = false;
            true
        }
        TranscriptToggle::OpenPlan(plan) => {
            if app.approval.is_none() {
                app.latest_plan = Some(plan.clone());
                app.menu = None;
                app.page = Some(PageState::Plan(crate::app::state::PlanReview { plan }));
                app.page_scroll = 0;
                app.last_click = None;
            }
            true
        }
        TranscriptToggle::OpenSpec(spec) => {
            if app.approval.is_none() {
                app.menu = None;
                let current = app
                    .spec_active
                    .as_ref()
                    .is_some_and(|active| active.stage == spec.stage);
                if current {
                    app.page = Some(PageState::Spec(crate::app::state::SpecReview { spec }));
                } else {
                    app.page = Some(PageState::Viewer(crate::app::state::Viewer {
                        title: format!("Spec · {}", spec.stage.title()),
                        text: spec.text,
                    }));
                }
                app.page_scroll = 0;
                app.last_click = None;
            }
            true
        }
    }
}

fn toggle_transcript_at_mouse(
    app: &mut App,
    row1: usize,
    col1: usize,
    main_height: usize,
    width: usize,
) -> bool {
    let hit = view_bridge::toggle_target_on_last_view(
        &app.turns,
        main_height,
        app.scroll_top,
        row1,
        col1,
        width,
    );
    match hit {
        Some(hit) => apply_toggle_target(app, hit.target),
        None => false,
    }
}

// ---------------------------------------------------------------------------
// runtime/ctrl-c.ts 与 input/draft.ts
// ---------------------------------------------------------------------------

fn on_ctrl_c(app: &mut App) -> Action {
    let now = Instant::now();
    let armed = app.exit_armed_until.is_some_and(|until| now < until);
    if app.running {
        if armed {
            app.exit_requested = true;
            return Action::Quit;
        }
        app.exit_armed_until = Some(now + EXIT_CONFIRM_WINDOW);
        app.status.set_turn(STOPPING);
        return Action::Abort;
    }
    if app.review_running {
        if armed {
            app.exit_requested = true;
            return Action::Quit;
        }
        app.exit_armed_until = Some(now + EXIT_CONFIRM_WINDOW);
        app.status
            .set_turn_tone(CANCELLING_REVIEW, Some(StatusTone::Notice));
        return Action::CancelReview;
    }
    if app.page.is_some() {
        if armed {
            app.exit_requested = true;
            return Action::Quit;
        }
        close_page_dismiss_only(app);
        app.exit_armed_until = Some(now + EXIT_CONFIRM_WINDOW);
        return Action::None;
    }
    if !app.input.text.is_empty() || !app.pending_images.is_empty() {
        app.exit_armed_until = None;
        clear_draft(app);
        return Action::None;
    }
    if armed {
        app.exit_requested = true;
        return Action::Quit;
    }
    app.exit_armed_until = Some(now + EXIT_CONFIRM_WINDOW);
    app.toast.notice("Ctrl+C: press again to exit");
    Action::None
}

fn abort_turn_action(app: &mut App) -> Action {
    if app.running {
        app.status.set_turn(STOPPING);
        if !app.queued.is_empty() {
            app.send_queued_after_abort = true;
            Action::AbortAndSend
        } else {
            Action::Abort
        }
    } else if app.review_running {
        app.status
            .set_turn_tone(CANCELLING_REVIEW, Some(StatusTone::Notice));
        Action::CancelReview
    } else {
        Action::None
    }
}

fn close_page_dismiss_only(app: &mut App) {
    app.page = None;
    app.page_scroll = 0;
}

fn close_page_and_resume_queue(app: &mut App) {
    close_page_dismiss_only(app);
    if !app.running {
        let _ = app.start_next_queued();
    }
}

fn clear_draft(app: &mut App) -> bool {
    if app.input.text.is_empty() && app.pending_images.is_empty() {
        return false;
    }
    app.set_input("", 0);
    app.clear_attachments();
    app.input.history_index = None;
    app.input.esc_clear_armed = false;
    app.input.esc_clear_since = None;
    let _ = refresh_menu_after_input(app);
    if !app.banner.show_undo_tip() {
        app.toast.notice_with_timeout(
            CLEARED,
            Duration::from_millis(crate::app::state::UNDO_HINT_MS),
        );
    }
    true
}

// ---------------------------------------------------------------------------
// input/trust.ts
// ---------------------------------------------------------------------------

fn handle_trust_chunk(app: &mut App, text: &str) -> Action {
    let Some(trust) = app.trust.as_ref() else {
        return Action::None;
    };
    if trust.pending {
        return Action::None;
    }
    let width = screen_width(app);
    let main_height = main_height_of(app);
    let limit = {
        let trust_input = TrustPageInput {
            root: app.project_root.display().to_string(),
            files: trust.files.clone(),
            skill_directories: trust.skills.clone(),
            selection: match trust.selection {
                TrustAnswer::Trust => TrustSelection::Trust,
                TrustAnswer::Session => TrustSelection::Session,
                TrustAnswer::Skip => TrustSelection::Skip,
            },
            pending: trust.pending,
        };
        trust_scroll_limit(&trust_input, width.max(1), main_height.max(1))
    };

    match menu_key(text) {
        Some(MenuKey::Up) => {
            if let Some(t) = app.trust.as_mut() {
                t.scroll = t.scroll.saturating_sub(1).min(limit);
            }
            return Action::None;
        }
        Some(MenuKey::Down) => {
            if let Some(t) = app.trust.as_mut() {
                t.scroll = (t.scroll + 1).min(limit);
            }
            return Action::None;
        }
        _ => {}
    }
    match scroll_key(text) {
        Some(ScrollKey::PageUp) => {
            let step = main_height.saturating_sub(4).max(1);
            if let Some(t) = app.trust.as_mut() {
                t.scroll = t.scroll.saturating_sub(step).min(limit);
            }
            return Action::None;
        }
        Some(ScrollKey::PageDown) => {
            let step = main_height.saturating_sub(4).max(1);
            if let Some(t) = app.trust.as_mut() {
                t.scroll = (t.scroll + step).min(limit);
            }
            return Action::None;
        }
        None => {}
    }

    if text == "\r" || text == "\n" {
        let answer = app
            .trust
            .as_ref()
            .map(|t| t.selection)
            .unwrap_or(TrustAnswer::Skip);
        return Action::ResolveTrust(answer);
    }
    if text == "\x1b" {
        return Action::ResolveTrust(TrustAnswer::Skip);
    }
    if text.eq_ignore_ascii_case("s") {
        return Action::ResolveTrust(TrustAnswer::Session);
    }
    if text == "\x1b[D" || text == "\x1bOD" {
        if let Some(t) = app.trust.as_mut() {
            t.selection = t.selection.moved(-1);
        }
        return Action::None;
    }
    if text == "\x1b[C" || text == "\x1bOC" {
        if let Some(t) = app.trust.as_mut() {
            t.selection = t.selection.moved(1);
        }
        return Action::None;
    }
    if text.eq_ignore_ascii_case("y") {
        return Action::ResolveTrust(TrustAnswer::Trust);
    }
    if text.eq_ignore_ascii_case("n") {
        return Action::ResolveTrust(TrustAnswer::Skip);
    }
    Action::None
}

// ---------------------------------------------------------------------------
// input/approval.ts
// ---------------------------------------------------------------------------

fn scroll_approval_preview(app: &mut App, delta: isize) {
    let limit = {
        let Some(prompt) = app.approval.as_ref() else {
            return;
        };
        let width = screen_width(app).max(1);
        let rows = screen_rows(app).max(1);
        let data = view_bridge::approval_prompt_data(prompt);
        approval_preview_scroll_limit(&data, true, width, rows)
    };
    if let Some(prompt) = app.approval.as_mut() {
        prompt.scroll = (prompt.scroll as isize + delta).clamp(0, limit as isize) as usize;
    }
}

fn resolve_approval_action(app: &mut App, decision: ApprovalDecision) -> Action {
    app.approval = None;
    app.pending_approval_resolution = Some(decision);
    Action::ResolveApproval(decision)
}

fn handle_approval_chunk(app: &mut App, text: &str, mouse: &[MouseInput]) -> Action {
    let Some(prompt_ref) = app.approval.as_ref() else {
        return Action::None;
    };
    let panel_width = screen_width(app).max(1);
    let rows = screen_rows(app);
    let main_height = main_height_of(app);
    let geom = view_bridge::last_approval_geom();
    let (panel_top, _panel_height, action_row1) = match geom {
        Some(g) => (g.panel_top, g.panel_height, g.action_row1),
        None => {
            let ph = {
                let data = view_bridge::approval_prompt_data(prompt_ref);
                approval_panel_height(&data, prompt_ref.expanded, panel_width, rows)
            };
            let pt = main_height.min(rows);
            (pt, ph, (pt + ph.saturating_sub(1)).min(rows))
        }
    };
    let detail_capacity = view_bridge::approval_detail_capacity(app, panel_width, rows);
    let mut wheel_steps: isize = 0;
    let mut preview_steps: isize = 0;
    let mut drag_row: Option<usize> = None;

    for event in mouse {
        let motion = drag_motion(event.button);
        let row1 = event.row.max(1) as usize;
        let col1 = event.column.max(1) as usize;
        let action = if row1 == action_row1 {
            app.approval
                .as_ref()
                .and_then(|p| view_bridge::approval_action_at_column(panel_width, p, col1 - 1))
        } else {
            None
        };
        if event.press && (event.button & MOUSE_WHEEL_BIT) != 0 {
            let direction = event.button & MOUSE_BUTTON_MASK;
            let expanded = app.approval.as_ref().is_some_and(|p| p.expanded);
            let over_detail =
                expanded && detail_capacity > 0 && (row1 as isize) > (panel_top as isize);
            match direction {
                0 if over_detail => preview_steps -= 1,
                0 => wheel_steps -= 1,
                1 if over_detail => preview_steps += 1,
                1 => wheel_steps += 1,
                _ => {}
            }
            continue;
        }
        if motion {
            if let (Some(answer), Some(p)) = (action, app.approval.as_mut()) {
                p.selection = view_bridge::approval_selection_index_for_answer(p, answer);
            }
            if app.dragging_scrollbar {
                drag_row = Some(row1);
            }
            continue;
        }
        if !event.press {
            app.dragging_scrollbar = false;
            continue;
        }
        if (event.button & MOUSE_BUTTON_MASK) != 0 {
            continue;
        }
        if let Some(answer) = action {
            return resolve_approval_action(app, view_bridge::answer_to_decision(answer));
        }
        if col1 == panel_width && row1 <= main_height && !app.turns.is_empty() {
            app.dragging_scrollbar = true;
            drag_row = Some(row1);
            continue;
        }
        app.dragging_scrollbar = false;
        if row1 > main_height {
            continue;
        }
        if track_click(app, event) >= 2
            && toggle_transcript_at_mouse(app, row1, col1, main_height, panel_width)
        {
            return Action::None;
        }
    }

    if preview_steps != 0 {
        scroll_approval_preview(app, preview_steps * WHEEL_STEP);
        return Action::None;
    }
    if wheel_steps != 0 {
        apply_wheel_scroll(app, wheel_steps);
        return Action::None;
    }
    if let Some(drag_row) = drag_row {
        apply_drag_scroll(app, drag_row, main_height);
        return Action::None;
    }

    if text == "d" || text == "D" {
        let expanded = app.approval.as_ref().is_some_and(|p| p.expanded);
        if expanded {
            if let Some(p) = app.approval.as_mut() {
                p.expanded = false;
                p.scroll = 0;
            }
            return Action::None;
        }
        let can_expand = app.approval.as_ref().is_some_and(|p| {
            let data = view_bridge::approval_prompt_data(p);
            approval_panel_height(&data, true, panel_width, rows) > APPROVAL_PANEL_BASE_HEIGHT
        });
        if can_expand && let Some(p) = app.approval.as_mut() {
            p.expanded = true;
            p.scroll = 0;
        }
        return Action::None;
    }

    if detail_capacity > 0 && app.approval.as_ref().is_some_and(|p| p.expanded) {
        let page = detail_capacity.max(1);
        let delta: isize = match menu_key(text) {
            Some(MenuKey::Up) => -1,
            Some(MenuKey::Down) => 1,
            _ => match scroll_key(text) {
                Some(ScrollKey::PageUp) => -page,
                Some(ScrollKey::PageDown) => page,
                None => 0,
            },
        };
        if delta != 0 {
            scroll_approval_preview(app, delta);
            return Action::None;
        }
    }

    if handle_scroll_key(app, text, main_height) || handle_toggle_key(app, text) {
        return Action::None;
    }

    let Some(prompt) = app.approval.as_ref() else {
        return Action::None;
    };
    let can_always = prompt.can_always();
    let lower = text.to_ascii_lowercase();
    match text {
        "\x1b[D" | "\x1bOD" => {
            if let Some(p) = app.approval.as_mut() {
                p.selection = p.selection.saturating_sub(1);
            }
            Action::None
        }
        "\x1b[C" | "\x1bOC" => {
            if let Some(p) = app.approval.as_mut() {
                p.selection = (p.selection + 1).min(p.action_count() - 1);
            }
            Action::None
        }
        "\r" | "\n" => {
            let decision =
                prompt.decision_for_selection(prompt.selection.min(prompt.action_count() - 1));
            resolve_approval_action(app, decision)
        }
        "\x1b" => resolve_approval_action(app, ApprovalDecision::Deny),
        _ if lower == "y" => resolve_approval_action(app, ApprovalDecision::Allow),
        _ if can_always && lower == "a" => {
            resolve_approval_action(app, ApprovalDecision::AllowSession)
        }
        _ if lower == "n" => resolve_approval_action(app, ApprovalDecision::Deny),
        _ => Action::None,
    }
}

// ---------------------------------------------------------------------------
// input/question.ts + runtime/question.ts
// ---------------------------------------------------------------------------

fn question_key(text: &str) -> Option<&'static str> {
    match text {
        "\x1b[A" | "\x1bOA" => Some("up"),
        "\x1b[B" | "\x1bOB" => Some("down"),
        "\x1b[D" | "\x1bOD" => Some("left"),
        "\x1b[C" | "\x1bOC" => Some("right"),
        "\r" | "\n" => Some("enter"),
        "\x1b" => Some("escape"),
        "\t" => Some("tab"),
        "\x7f" | "\u{8}" => Some("backspace"),
        " " => Some("space"),
        _ => None,
    }
}

fn q_move_selection(app: &mut App, delta: isize) {
    if let Some(p) = app.question.as_mut()
        && !p.editing
        && let Some(item) = p.request.questions.get(p.index)
    {
        let count = item.options.len() + 1;
        p.selection = (p.selection as isize + delta).clamp(0, count as isize - 1) as usize;
    }
}

fn q_toggle_option_at(app: &mut App, option_index: usize) {
    if let Some(p) = app.question.as_mut() {
        let q_index = p.index;
        let Some(item) = p.request.questions.get(q_index) else {
            return;
        };
        let options_len = item.options.len();
        let multi = item.multi_select;
        let label = item.options.get(option_index).map(|o| o.label.clone());
        if option_index >= options_len {
            p.selection = options_len;
            p.editing = true;
            return;
        }
        let Some(label) = label else { return };
        p.selection = option_index;
        if let Some(draft) = p.drafts.get_mut(q_index) {
            if multi {
                if let Some(at) = draft.selected.iter().position(|l| l == &label) {
                    draft.selected.remove(at);
                } else {
                    draft.selected.push(label);
                }
            } else {
                let only = draft.selected.len() == 1 && draft.selected[0] == label;
                draft.selected = if only { Vec::new() } else { vec![label] };
            }
        }
    }
}

fn q_next_question(app: &mut App) -> Action {
    let mut finish = false;
    if let Some(p) = app.question.as_mut() {
        p.editing = false;
        if p.index < p.request.questions.len().saturating_sub(1) {
            p.index += 1;
            p.selection = 0;
            return Action::None;
        }
        finish = true;
    }
    if finish {
        let has_answers = app
            .question
            .as_ref()
            .map(|p| {
                !crate::app::question::build_question_answers(&p.request, &p.drafts).is_empty()
            })
            .unwrap_or(false);
        if has_answers {
            return finish_question(app, QuestionOutcome::Answered);
        }
    }
    Action::None
}

fn finish_question(app: &mut App, outcome: QuestionOutcome) -> Action {
    app.pending_question = app.question.take();
    app.pending_question_resolution = Some(outcome);
    Action::ResolveQuestion(outcome)
}

fn handle_question_chunk(app: &mut App, text: &str) -> Action {
    if app.question.is_none() {
        return Action::None;
    }
    let editing = app.question.as_ref().is_some_and(|p| p.editing);
    let key = question_key(text);

    if editing {
        let Some(p) = app.question.as_mut() else {
            return Action::None;
        };
        match key {
            Some("enter") | Some("escape") => {
                p.editing = false;
                return Action::None;
            }
            Some("backspace") => {
                if let Some(draft) = p.draft_mut()
                    && let Some(last) = crate::term::text::graphemes(&draft.custom).last()
                {
                    let new_len = draft.custom.len() - last.len();
                    draft.custom.truncate(new_len);
                }
                return Action::None;
            }
            Some(_) => return Action::None,
            None => {}
        }
        if text.contains('\x1b') {
            return Action::None;
        }
        let typed: String = text
            .chars()
            .filter(|c| !(*c >= '\u{0}' && *c <= '\u{1f}') && *c != '\u{7f}')
            .collect();
        if let Some(draft) = p.draft_mut() {
            let room = CUSTOM_TEXT_LIMIT.saturating_sub(draft.custom.chars().count());
            if room > 0 && !typed.is_empty() {
                let slice: String = typed.chars().take(room).collect();
                draft.custom.push_str(&slice);
            }
        }
        return Action::None;
    }

    match key {
        Some("up") => {
            q_move_selection(app, -1);
            return Action::None;
        }
        Some("down") => {
            q_move_selection(app, 1);
            return Action::None;
        }
        Some("left") => {
            if let Some(p) = app.question.as_mut()
                && p.index > 0
            {
                p.index -= 1;
                p.selection = 0;
                p.editing = false;
            }
            return Action::None;
        }
        Some("right") | Some("tab") => return q_next_question(app),
        Some("enter") | Some("space") => {
            let sel = app.question.as_ref().map(|p| p.selection).unwrap_or(0);
            q_toggle_option_at(app, sel);
            return Action::None;
        }
        Some("escape") => return finish_question(app, QuestionOutcome::Declined),
        Some("backspace") => return Action::None,
        _ => {}
    }

    if text == "s" || text == "S" {
        if let Some(p) = app.question.as_mut()
            && p.index < p.request.questions.len().saturating_sub(1)
        {
            if let Some(draft) = p.drafts.get_mut(p.index) {
                draft.selected.clear();
                draft.custom.clear();
            }
            p.index += 1;
            p.selection = 0;
            p.editing = false;
        }
        return Action::None;
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() == 1 && ('1'..='9').contains(&chars[0]) {
        let index = (chars[0] as usize) - ('1' as usize);
        let options_len = app
            .question
            .as_ref()
            .and_then(|p| p.request.questions.get(p.index))
            .map(|item| item.options.len())
            .unwrap_or(0);
        if index < options_len {
            q_toggle_option_at(app, index);
        }
    }
    Action::None
}

// ---------------------------------------------------------------------------
// 菜单鼠标与模态菜单（input/menus.ts）
// ---------------------------------------------------------------------------

fn menu_geom_for(app: &App) -> MenuMouseGeom {
    if let Some(g) = view_bridge::last_menu_geom() {
        return g;
    }
    let layout = app.layout.borrow();
    let rows = if layout.height == 0 {
        24
    } else {
        layout.height
    };
    let panel_top1 = layout
        .menu_rows
        .first()
        .map(|(r, _)| (*r as usize).saturating_add(1))
        .unwrap_or_else(|| rows.saturating_sub(6).max(1));
    let menu_h = layout
        .menu_rows
        .last()
        .map(|(r, _)| (*r as usize + 2).saturating_sub(panel_top1 - 1))
        .unwrap_or(3)
        .max(1);
    let item_count = app.menu.as_ref().map(Menu::len).unwrap_or(0);
    drop(layout);
    let limit =
        view_bridge::menu_visible_limit(screen_width(app), rows, &app.input.text, app.input.cursor);
    let (scroll, cursor) = app
        .menu
        .as_ref()
        .map(|m| (m.state().scroll, m.state().selected))
        .unwrap_or((0, 0));
    MenuMouseGeom {
        panel_top1,
        height: menu_h,
        item_count,
        limit,
        scroll,
        cursor,
    }
}

fn hit_item_for_geom(geom: &MenuMouseGeom, row1: usize) -> Option<usize> {
    view_bridge::menu_index_at_row(
        row1,
        geom.panel_top1,
        geom.item_count,
        geom.scroll,
        geom.cursor,
        geom.limit,
    )
}

fn handle_menu_mouse_chunk<F>(
    mouse: &[MouseInput],
    geom: MenuMouseGeom,
    app: &mut App,
    mut complete: F,
) -> (bool, Vec<Action>)
where
    F: FnMut(&mut App) -> Action,
{
    let mut handled = false;
    let mut complete_now = false;
    for event in mouse {
        let wheel = (event.button & MOUSE_WHEEL_BIT) != 0;
        let motion = (event.button & MOUSE_MOTION_BIT) != 0 && !wheel;
        let row1 = event.row.max(1) as usize;

        if wheel {
            if !event.press || !geom.contains(row1) {
                continue;
            }
            let button = event.button & MOUSE_BUTTON_MASK;
            if button > 1 {
                continue;
            }
            menu_move_with_limit(app, if button == 0 { -1 } else { 1 }, false, geom.limit);
            let hit = hit_item_for_geom(&geom, row1);
            if let Some(m) = app.menu.as_mut() {
                m.state_mut().hover = hit;
            }
            handled = true;
            continue;
        }

        if motion {
            if (event.button & MOUSE_BUTTON_MASK) != 3 {
                continue;
            }
            let hit = if geom.contains(row1) {
                hit_item_for_geom(&geom, row1)
            } else {
                None
            };
            if !geom.contains(row1) {
                if let Some(m) = app.menu.as_mut()
                    && m.state().hover.is_some()
                {
                    m.state_mut().hover = None;
                }
                continue;
            }
            if let Some(m) = app.menu.as_mut() {
                m.state_mut().hover = hit;
            }
            handled = true;
            continue;
        }

        if !event.press {
            let pressed = app.menu.as_ref().and_then(|m| m.state().pressed);
            let Some(pressed) = pressed else {
                continue;
            };
            if let Some(m) = app.menu.as_mut() {
                m.state_mut().pressed = None;
                m.state_mut().hover = None;
            }
            if geom.contains(row1) && hit_item_for_geom(&geom, row1) == Some(pressed) {
                complete_now = true;
            }
            handled = true;
            continue;
        }

        if (event.button & MOUSE_BUTTON_MASK) != 0 {
            continue;
        }
        if !geom.contains(row1) {
            if let Some(m) = app.menu.as_mut() {
                let st = m.state_mut();
                st.pressed = None;
                st.hover = None;
            }
            continue;
        }
        let index = hit_item_for_geom(&geom, row1);
        if let Some(m) = app.menu.as_mut() {
            m.state_mut().hover = index;
        }
        match index {
            Some(index) => {
                let cursor = app.menu.as_ref().map(|m| m.state().selected).unwrap_or(0);
                if index != cursor {
                    menu_move_with_limit(app, index as isize - cursor as isize, false, geom.limit);
                }
                if let Some(m) = app.menu.as_mut() {
                    m.state_mut().pressed = Some(index);
                }
            }
            None => {
                if let Some(m) = app.menu.as_mut() {
                    m.state_mut().pressed = None;
                }
            }
        }
        handled = true;
    }

    let mut actions = Vec::new();
    if complete_now {
        let act = complete(app);
        push_action(&mut actions, act);
    }
    (handled, actions)
}

fn handle_modal_menu_chunk(app: &mut App, text: &str, mouse: &[MouseInput]) -> (bool, Vec<Action>) {
    if !is_modal_menu(app) {
        return (false, Vec::new());
    }
    let geom = menu_geom_for(app);
    let (mouse_handled, actions) = handle_menu_mouse_chunk(mouse, geom, app, |app| {
        let action = complete_menu_selection(app, false);
        app.focused = true;
        action
    });
    if mouse_handled {
        return (true, actions);
    }

    let is_session = matches!(app.menu, Some(Menu::Session { .. }));
    if is_session && text == "f" {
        let selected = app.menu.as_ref().map(|m| m.state().selected).unwrap_or(0);
        let id = match app.menu.as_ref() {
            Some(Menu::Session { items, .. }) => items.get(selected).map(|i| i.id.clone()),
            _ => None,
        };
        if let Some(id) = id {
            app.menu = None;
            app.set_input("", 0);
            return (true, vec![Action::ForkSession(id)]);
        }
        return (true, Vec::new());
    }

    match menu_key(text) {
        key @ (Some(MenuKey::Up) | Some(MenuKey::Down)) => {
            menu_move_keyboard(app, if key == Some(MenuKey::Up) { -1 } else { 1 });
            (true, Vec::new())
        }
        Some(MenuKey::Enter) => (true, non_empty(complete_menu_selection(app, true))),
        Some(MenuKey::Tab) => {
            let action = complete_menu_selection(app, false);
            app.focused = true;
            (true, non_empty(action))
        }
        Some(MenuKey::Escape) => {
            app.menu = None;
            app.set_input("", 0);
            (true, Vec::new())
        }
        None => (false, Vec::new()),
    }
}

// ---------------------------------------------------------------------------
// input/pages.ts
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) fn handle_page_key_event(app: &mut App, key: KeyEvent) -> Action {
    let chunk = key_event_to_text(&key);
    handle_page_chunk(app, &chunk, &[])
}

fn handle_page_chunk(app: &mut App, text: &str, mouse: &[MouseInput]) -> Action {
    use crate::app::copy::{
        PLAN_APPROVE_WHILE_TURN, REVISE_PLAN_PREFIX, REVISE_SPEC_PREFIX, SPEC_APPROVE_WHILE_TURN,
        wait_for_turn,
    };
    let Some(page) = app.page.as_ref() else {
        return Action::None;
    };
    let page_kind = page.kind();

    if page_kind == crate::app::state::PageKind::Plan {
        match text {
            "a" => {
                close_page_dismiss_only(app);
                if app.running {
                    app.toast.notice(PLAN_APPROVE_WHILE_TURN);
                    return Action::None;
                }
                return Action::PlanApprove;
            }
            "r" => {
                close_page_dismiss_only(app);
                if app.running {
                    app.toast.notice(wait_for_turn("Plan mode"));
                    return Action::None;
                }
                return Action::PlanRevise(REVISE_PLAN_PREFIX.to_owned());
            }
            "q" => {
                if app.running {
                    close_page_dismiss_only(app);
                    app.toast.notice(wait_for_turn("Plan mode"));
                    return Action::None;
                }
                close_page_and_resume_queue(app);
                return Action::PlanToggle(false);
            }
            _ => {}
        }
    }
    if page_kind == crate::app::state::PageKind::Spec {
        match text {
            "a" => {
                close_page_dismiss_only(app);
                if app.running {
                    app.toast.notice(SPEC_APPROVE_WHILE_TURN);
                    return Action::None;
                }
                return Action::SpecApprove;
            }
            "r" => {
                close_page_dismiss_only(app);
                if app.running {
                    app.toast.notice(wait_for_turn("Spec mode"));
                    return Action::None;
                }
                return Action::SpecRevise(REVISE_SPEC_PREFIX.to_owned());
            }
            "q" => {
                if app.running {
                    close_page_dismiss_only(app);
                    app.toast.notice(wait_for_turn("Spec mode"));
                    return Action::None;
                }
                close_page_and_resume_queue(app);
                return Action::SpecLeave;
            }
            _ => {}
        }
    }

    if page_kind == crate::app::state::PageKind::Mcps {
        if let k @ (Some(MenuKey::Up) | Some(MenuKey::Down)) = menu_key(text) {
            let delta: isize = if k == Some(MenuKey::Up) { -1 } else { 1 };
            let len = match app.page.as_ref() {
                Some(PageState::Mcps { servers, .. }) => servers.len(),
                _ => 0,
            };
            if len > 0 {
                app.mcp_cursor =
                    (app.mcp_cursor as isize + delta).clamp(0, len as isize - 1) as usize;
                if let Some(selected_line) =
                    view_bridge::mcps_selected_line(app, screen_width(app).max(1))
                {
                    let action_height = view_bridge::page_action_height(app);
                    let rows = main_height_of(app).saturating_sub(action_height).max(1);
                    if selected_line < app.page_scroll {
                        app.page_scroll = selected_line;
                    } else if selected_line >= app.page_scroll + rows {
                        app.page_scroll = selected_line + 1 - rows;
                    }
                }
            }
            return Action::None;
        }
        if text == "r" {
            let name = crate::app::mcp::selected_server_name(app);
            return match name {
                Some(n) if !n.is_empty() => Action::McpReconnect(n),
                _ => Action::None,
            };
        }
        if text == "h" {
            return Action::McpHealthCheck;
        }
        if menu_key(text) == Some(MenuKey::Escape) {
            close_page_dismiss_only(app);
            return Action::None;
        }
    }

    let action_height = view_bridge::page_action_height(app);
    let rows = main_height_of(app).saturating_sub(action_height).max(1);
    let width = screen_width(app).saturating_sub(1).max(1);
    let total = view_bridge::page_total_lines(app, width);

    let mut steps: isize = 0;
    for event in mouse {
        if event.press && (event.button & MOUSE_WHEEL_BIT) != 0 {
            match event.button & MOUSE_BUTTON_MASK {
                0 => steps -= 1,
                1 => steps += 1,
                _ => {}
            }
        }
    }
    let mk = menu_key(text);
    if mk == Some(MenuKey::Up) {
        steps -= 1;
    }
    if mk == Some(MenuKey::Down) {
        steps += 1;
    }
    match scroll_key(text) {
        Some(ScrollKey::PageUp) => steps -= rows as isize,
        Some(ScrollKey::PageDown) => steps += rows as isize,
        None => {}
    }
    if mk == Some(MenuKey::Escape) {
        if matches!(
            page_kind,
            crate::app::state::PageKind::Plan | crate::app::state::PageKind::Spec
        ) {
            close_page_and_resume_queue(app);
        } else {
            close_page_dismiss_only(app);
        }
        return Action::None;
    }
    if steps != 0 {
        let limit = total.saturating_sub(rows) as isize;
        app.page_scroll = (app.page_scroll as isize + steps).clamp(0, limit.max(0)) as usize;
    }
    Action::None
}

// ---------------------------------------------------------------------------
// 菜单键盘薄入口（供 input::handle_menu_key 与测试直接调用）
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) fn handle_menu_key_event(app: &mut App, key: KeyEvent) -> Action {
    let text = key_event_to_text(&key);
    if text.is_empty() {
        return Action::None;
    }
    if is_modal_menu(app) {
        let (_, actions) = handle_modal_menu_chunk(app, &text, &[]);
        return first_action(actions);
    }
    let mut ignored = Vec::new();
    if let Some(consumed) = inline_menu_keys_only(app, &text, &mut ignored) {
        return first_action(push_one(ignored, consumed));
    }
    Action::None
}

#[cfg(test)]
fn push_one(mut v: Vec<Action>, a: Action) -> Vec<Action> {
    v.push(a);
    v
}

#[cfg(test)]
fn first_action(actions: Vec<Action>) -> Action {
    actions
        .into_iter()
        .find(|a| !matches!(a, Action::None))
        .unwrap_or(Action::None)
}

// ---------------------------------------------------------------------------
// input/transcript.ts
// ---------------------------------------------------------------------------

fn handle_transcript_chunk(
    app: &mut App,
    text: &str,
    keys: &str,
    mouse: &[MouseInput],
    pasting: bool,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let width = screen_width(app);
    let main_height = main_height_of(app);
    let without_mouse = strip_mouse_events(&strip_focus_events(text));

    // Esc 优先清除持久语义选区，不触发清空输入或中断回合。
    if without_mouse == "\x1b"
        && app
            .selection
            .as_ref()
            .is_some_and(|selection| selection.persistent)
    {
        app.selection = None;
        app.drag_scroll = None;
        return actions;
    }
    if !without_mouse.is_empty() && app.selection.is_some() {
        app.selection = None;
        app.drag_scroll = None;
        app.banner
            .clear_tip(crate::app::banner::TipKind::WordSelect);
    }

    let completion_open = matches!(
        app.menu,
        Some(Menu::Command { .. } | Menu::File { .. } | Menu::Skill { .. })
    );
    let inline_menu_geom = if completion_open {
        Some(menu_geom_for(app))
    } else {
        None
    };
    let (menu_panel_top1, inline_menu_bottom1) = inline_menu_geom
        .as_ref()
        .map(|g| (g.panel_top1, g.panel_top1 + g.height))
        .unwrap_or((0, 0));

    let button_shown = !app.menu.is_some()
        && max_scroll_of(app).saturating_sub(app.scroll_top) >= SCROLL_BUTTON_THRESHOLD
        && view_bridge::last_button_placement().is_some();
    let bottom_button = if app.menu.is_some() {
        None
    } else {
        view_bridge::last_button_placement()
    };

    let mut wheel_steps: isize = 0;
    let mut drag_row: Option<usize> = None;

    for event in mouse {
        let row1 = event.row.max(1) as usize;
        let col1 = event.column.max(1) as usize;
        let motion =
            (event.button & MOUSE_MOTION_BIT) != 0 && (event.button & MOUSE_WHEEL_BIT) == 0;
        let left = (event.button & MOUSE_BUTTON_MASK) == 0 && (event.button & MOUSE_WHEEL_BIT) == 0;
        let hover = motion && (event.button & MOUSE_BUTTON_MASK) == 3;
        let over_inline_menu =
            completion_open && row1 >= menu_panel_top1 && row1 < inline_menu_bottom1;

        if hover {
            if app
                .selection
                .as_ref()
                .is_some_and(|selection| selection.dragging)
            {
                app.selection = None;
                app.drag_scroll = None;
            }
            app.button_hovered = button_shown
                && bottom_button
                    .as_ref()
                    .is_some_and(|b| crate::term::screen::overlay_hit(b, row1, col1));
            continue;
        }

        if event.press {
            app.pending_link_press = None;
            if (event.button & MOUSE_WHEEL_BIT) == 0 {
                app.highlighted_link = None;
            }
        }

        if event.press && (event.button & MOUSE_WHEEL_BIT) != 0 {
            let direction = event.button & MOUSE_BUTTON_MASK;
            if direction == 0 && !over_inline_menu {
                wheel_steps -= 1;
            } else if direction == 1 && !over_inline_menu {
                wheel_steps += 1;
            }
        } else if event.press && left && !motion {
            if button_shown
                && bottom_button
                    .as_ref()
                    .is_some_and(|b| crate::term::screen::overlay_hit(b, row1, col1))
            {
                app.scroll_top = max_scroll_of(app);
                app.follow = true;
                app.dragging_scrollbar = false;
                app.selection = None;
                app.last_click = None;
                return actions;
            }

            let clicks = track_click(app, event);
            let double_click = clicks >= 2;
            if double_click {
                app.pending_link_press = None;
                app.pending_link_open = None;
            }

            if over_inline_menu {
                app.last_click = None;
                continue;
            }

            if double_click && toggle_transcript_at_mouse(app, row1, col1, main_height, width) {
                return actions;
            }

            if double_click
                && app.current_todo.is_some()
                && view_bridge::todo_panel_height(app, width, screen_rows(app)) > 0
                && view_bridge::last_todo_panel_header_row1() == Some(row1)
                && col1 < width.saturating_sub(1)
            {
                if let Some(todo) = app.current_todo.as_mut() {
                    todo.collapsed = !todo.collapsed;
                }
                app.last_click = None;
                return actions;
            }

            if col1 < width.saturating_sub(1) {
                if let Some(target) = view_bridge::link_at_last_view(row1, col1) {
                    if !double_click {
                        app.pending_link_press = Some(target);
                    }
                } else if let Some(call_id) = view_bridge::tool_call_id_at_tool_header(
                    &app.turns,
                    main_height,
                    app.scroll_top,
                    row1,
                ) {
                    app.viewer_tool = Some(call_id);
                }
            }

            app.drag_scroll = None;
            if col1 < width.saturating_sub(1) {
                app.selection = selection_focus_at(app, row1, col1).map(|p| Selection {
                    anchor: p,
                    focus: p,
                    dragging: true,
                    persistent: false,
                });
            } else {
                app.selection = None;
            }

            let (input_top0, input_line_total) = {
                let l = app.layout.borrow();
                (l.input_top.map(|v| v as usize), l.input_lines)
            };
            let inside_input = input_top0.is_some_and(|top0| {
                let input_top1 = top0 + 1;
                row1 >= input_top1.saturating_sub(1) && row1 <= input_top1 + input_line_total
            });

            if double_click
                && inside_input
                && expand_paste_at_click(app, row1.saturating_sub(1), col1.saturating_sub(1))
            {
                app.last_click = None;
                return actions;
            }

            app.focused = inside_input;
            if !inside_input && col1 == width && row1 <= main_height && !app.turns.is_empty() {
                app.dragging_scrollbar = true;
                drag_row = Some(row1);
            } else {
                app.dragging_scrollbar = false;
            }
        } else if event.press && left && motion {
            if app.dragging_scrollbar {
                drag_row = Some(row1);
            } else if let Some(anchor) = app.selection.as_ref().map(|s| s.anchor) {
                update_drag_scroll(app, row1, col1, main_height);
                if let Some(point) = selection_focus_at(app, row1, col1) {
                    app.selection = Some(Selection {
                        anchor,
                        focus: point,
                        dragging: true,
                        persistent: false,
                    });
                }
            }
        } else if !event.press {
            app.dragging_scrollbar = false;
            app.drag_scroll = None;
            let pressed_link = app.pending_link_press.take();
            let mut dragged = false;
            if let Some(selection) = app.selection.take() {
                let region = view_bridge::selection_region_of(
                    TextPointBridge {
                        line: selection.anchor.line,
                        cell: selection.anchor.col,
                    },
                    TextPointBridge {
                        line: selection.focus.line,
                        cell: selection.focus.col,
                    },
                );
                let spanned = crate::render::transcript::selection::selection_spans(&region);
                if selection.dragging && spanned {
                    dragged = true;
                    let text = view_bridge::selection_text_on_last_view(&region);
                    if !text.trim().is_empty() {
                        app.pending_copy_text = Some(text);
                    }
                }
            }
            if !dragged && let Some(target) = pressed_link {
                if let Some(previous) = app.pending_link_open.take() {
                    actions.push(Action::OpenLink(previous.target));
                }
                app.pending_link_open = Some(crate::app::state::PendingLinkOpen {
                    at: Instant::now(),
                    target,
                });
            }
            if !dragged && col1 < width.saturating_sub(1) {
                let clicks = app
                    .last_click
                    .filter(|click| {
                        click.row == row1 as u16 && (click.col as i32 - col1 as i32).abs() <= 1
                    })
                    .map(|click| click.count)
                    .unwrap_or(1);
                if clicks >= 2
                    && let Some((region, text)) = view_bridge::semantic_selection_on_last_view(
                        main_height,
                        app.scroll_top,
                        row1,
                        col1,
                        clicks,
                    )
                {
                    app.selection = Some(Selection {
                        anchor: TextPoint {
                            line: region.anchor.line,
                            col: region.anchor.cell,
                        },
                        focus: TextPoint {
                            line: region.focus.line,
                            col: region.focus.cell,
                        },
                        dragging: false,
                        persistent: true,
                    });
                    if !text.trim().is_empty() {
                        app.pending_copy_text = Some(text);
                    }
                    if clicks == 2 {
                        app.banner.show_word_select_tip();
                    }
                    app.focused = false;
                    app.highlighted_link = None;
                    app.drag_scroll = None;
                    app.dragging_scrollbar = false;
                }
            }
        }
    }

    if wheel_steps != 0 && app.selection.is_some() {
        app.selection = None;
        app.drag_scroll = None;
    }
    apply_wheel_scroll(app, wheel_steps);
    if let Some(drag_row) = drag_row {
        apply_drag_scroll(app, drag_row, main_height);
    }

    if completion_open {
        if let Some(geom) = inline_menu_geom {
            let is_command = matches!(app.menu, Some(Menu::Command { .. }));
            let (mouse_handled, menu_actions) = handle_menu_mouse_chunk(mouse, geom, app, |app| {
                if is_command {
                    complete_command_menu(app, false)
                } else {
                    complete_menu_selection(app, true)
                }
            });
            for a in menu_actions {
                actions.push(a);
            }
            if mouse_handled {
                return actions;
            }
        }
        if let Some(consumed) = inline_menu_keys_only(app, keys, &mut actions) {
            push_action(&mut actions, consumed);
            return actions;
        }
    }

    let modal_open = is_modal_menu(app);
    let command_open = matches!(app.menu, Some(Menu::Command { .. }));
    let file_open = matches!(app.menu, Some(Menu::File { .. }));

    if !pasting && !command_open && !file_open && !modal_open {
        if let Some(step) = link_nav_step(&without_mouse) {
            if view_bridge::last_visible_link_count() == 0 {
                app.highlighted_link = None;
            } else {
                for _ in 0..step.unsigned_abs() {
                    cycle_visible_link(app, step > 0);
                }
            }
            return actions;
        }
        if without_mouse == "\x1b\r" && app.highlighted_link.is_some() {
            if let Some(link) = app.highlighted_link.take() {
                actions.push(Action::OpenLink(link.target));
            }
            return actions;
        }
        if without_mouse == "\x1b" && app.highlighted_link.is_some() {
            app.highlighted_link = None;
            return actions;
        }
        if app.highlighted_link.is_some() && !without_mouse.is_empty() {
            app.highlighted_link = None;
        }
    }

    if without_mouse == "\x07" && !pasting && !command_open && !file_open && !modal_open {
        open_latest_viewer(app);
        return actions;
    }

    if without_mouse == "\x1a" && !pasting && app.undo_input() {
        app.banner.clear_tip(crate::app::banner::TipKind::Undo);
        app.toast.notice(RESTORED);
        push_action(&mut actions, refresh_menu_after_input(app));
        return actions;
    }

    if !app.focused && (without_mouse == "\r" || without_mouse == "\n") {
        app.focused = true;
        return actions;
    }

    if without_mouse == "\x16" && !pasting {
        app.focused = true;
        app.status.set("Reading clipboard…", None);
        actions.push(Action::ReadClipboard);
        return actions;
    }

    if !command_open
        && !pasting
        && let Some((_kind, value)) = crate::app::paste::pasted_image(text, &app.project_root)
    {
        app.focused = true;
        actions.push(Action::AttachImage {
            source: value,
            at: app.input.cursor,
        });
        return actions;
    }

    if !command_open && handle_toggle_key(app, keys) {
        return actions;
    }
    if handle_scroll_key(app, keys, main_height) {
        return actions;
    }

    if !command_open {
        if without_mouse == "\x1b" && (app.running || app.review_running) {
            let action = abort_turn_action(app);
            if !matches!(action, Action::None) {
                actions.push(action);
            }
            return actions;
        }

        if without_mouse == "\x1b"
            && !app.running
            && (!app.input.text.is_empty() || !app.pending_images.is_empty())
        {
            if app.input.esc_clear_armed {
                clear_draft(app);
            } else {
                app.input.esc_clear_armed = true;
                app.input.esc_clear_since = Some(Instant::now());
                app.toast
                    .notice_with_timeout(CLEAR_ARMED, CLEAR_CONFIRM_WINDOW);
            }
            return actions;
        }

        let queue_edit = queued_edit_key(&without_mouse);
        if matches!(queue_edit, Some(QueuedEditKey::Recall))
            && let Some(recalled) = app.queued.pop()
        {
            for image in recalled.images {
                if !app
                    .pending_images
                    .iter()
                    .any(|item| item.token == image.token)
                {
                    app.pending_images.push(image);
                }
            }
            app.focused = true;
            let combined = if app.input.text.is_empty() {
                recalled.text
            } else {
                format!("{}\n{}", recalled.text, app.input.text)
            };
            app.set_input(combined, usize::MAX);
            app.banner.clear_tip(crate::app::banner::TipKind::SendNow);
            push_action(&mut actions, refresh_menu_after_input(app));
            return actions;
        }
        if matches!(queue_edit, Some(QueuedEditKey::Discard)) && app.queued.pop().is_some() {
            if app.queued.is_empty() {
                app.banner.clear_tip(crate::app::banner::TipKind::SendNow);
            }
            return actions;
        }
    }

    if let Some(step) = history_key(&without_mouse)
        && !command_open
    {
        let char_count = app.input.char_count();
        let rows = input_row_spans(&app.input.text, width);
        let at_edge = app.input.cursor == 0 || app.input.cursor == char_count;
        let browsing_history = app.input.history_index.is_some();
        if rows.len() > 1 && !(browsing_history && at_edge) {
            let delta: isize = if step < 0 { -1 } else { 1 };
            let moved = move_input_row(&app.input.text, app.input.cursor, delta, width);
            if let Some(moved) = moved {
                app.focused = true;
                app.set_input(app.input.text.clone(), moved);
            }
            return actions;
        }
        if browsing_history && !at_edge {
            return actions;
        }
        if recall_history(app, if step < 0 { -1 } else { 1 }) {
            app.focused = true;
            push_action(&mut actions, refresh_menu_after_input(app));
            return actions;
        }
    }

    if !without_mouse.is_empty() && without_mouse != "\x1b" {
        app.focused = true;
    }

    let previous = app.input.text.clone();
    let edit = edit_input(app, &previous, app.input.cursor, &without_mouse, pasting);
    if edit.text != previous {
        app.input.history_index = None;
        app.toast.clear_transient_if(CLEARED);
        app.banner.clear_on_input_edit();
        app.command_menu_dismissed = false;
        app.file_menu_dismissed = false;
        app.skill_menu_dismissed = false;
    }
    if edit.text.trim_end() != previous.trim_end() && is_modal_menu(app) {
        app.menu = None;
    }
    app.set_input(edit.text, edit.cursor);
    push_action(&mut actions, refresh_menu_after_input(app));
    if !app.input.text.is_empty() && !app.input.text.starts_with('/') {
        app.has_input = true;
    }

    if edit.submit {
        actions.push(submit_input(app));
    }
    actions
}

fn inline_menu_keys_only(app: &mut App, keys: &str, _actions: &mut Vec<Action>) -> Option<Action> {
    match app.menu {
        Some(Menu::Command { .. }) => match menu_key(keys) {
            k @ (Some(MenuKey::Up) | Some(MenuKey::Down)) => {
                menu_move_keyboard(app, if k == Some(MenuKey::Up) { -1 } else { 1 });
                Some(Action::None)
            }
            Some(MenuKey::Tab) => Some(complete_command_menu(app, true)),
            Some(MenuKey::Escape) => {
                app.menu = None;
                app.command_menu_dismissed = true;
                Some(Action::None)
            }
            _ => None,
        },
        Some(Menu::File { .. }) | Some(Menu::Skill { .. }) => {
            let is_file = matches!(app.menu, Some(Menu::File { .. }));
            match menu_key(keys) {
                k @ (Some(MenuKey::Up) | Some(MenuKey::Down)) => {
                    menu_move_keyboard(app, if k == Some(MenuKey::Up) { -1 } else { 1 });
                    Some(Action::None)
                }
                Some(MenuKey::Tab) | Some(MenuKey::Enter) => {
                    let count = app.menu.as_ref().map(Menu::len).unwrap_or(0);
                    let is_tab = menu_key(keys) == Some(MenuKey::Tab);
                    if count > 0 {
                        Some(complete_menu_selection(app, true))
                    } else if is_tab {
                        Some(Action::None)
                    } else {
                        None
                    }
                }
                Some(MenuKey::Escape) => {
                    if is_file {
                        app.file_menu_dismissed = true;
                    } else {
                        app.skill_menu_dismissed = true;
                    }
                    app.menu = None;
                    Some(Action::None)
                }
                None => None,
            }
        }
        _ => None,
    }
}

fn recall_history(app: &mut App, delta: i32) -> bool {
    let len = app.input.history.len();
    if len == 0 {
        return false;
    }
    if delta < 0 {
        let idx = match app.input.history_index {
            None => {
                app.input.history_draft = app.input.text.clone();
                app.input.history_index = Some(len);
                len
            }
            Some(i) => i.min(len),
        };
        let next = if idx > 0 { idx - 1 } else { 0 };
        app.input.history_index = Some(next);
        app.input.text = app.input.history[next].clone();
        app.input.cursor = app.input.text.chars().count();
        app.input.esc_clear_armed = false;
        app.input.esc_clear_since = None;
        true
    } else {
        let Some(i) = app.input.history_index else {
            return false;
        };
        let next = i + 1;
        if next >= len {
            app.input.history_index = None;
            app.input.text = app.input.history_draft.clone();
        } else {
            app.input.history_index = Some(next);
            app.input.text = app.input.history[next].clone();
        }
        app.input.cursor = app.input.text.chars().count();
        app.input.esc_clear_armed = false;
        app.input.esc_clear_since = None;
        true
    }
}

// ---------------------------------------------------------------------------
// input/keys.ts editInput
// ---------------------------------------------------------------------------

struct EditResult {
    text: String,
    cursor: usize,
    submit: bool,
}

static ESCAPE_SEQ_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\x1b(?:\[[0-9;?]*[A-Za-z~]|O[A-Za-z])").unwrap());

fn byte_index_of_char(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

fn slice_chars(s: &str, start: usize, end: usize) -> String {
    s.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

fn edit_input(
    app: &mut App,
    current: &str,
    current_cursor: usize,
    chunk: &str,
    pasting: bool,
) -> EditResult {
    fn insert_at(text: &mut String, cursor: &mut usize, value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        let b = byte_index_of_char(text, *cursor);
        text.insert_str(b, value);
        *cursor += value.chars().count();
        true
    }

    fn insert_paste(app: &mut App, text: &mut String, cursor: &mut usize, value: &str) {
        let cleaned = crate::app::paste::sanitize_paste_text(value);
        let before = slice_chars(text, 0, *cursor);
        let (insert, remove_before) = app.paste_store.insertion(&cleaned, &before);
        if remove_before > 0 {
            let start = cursor.saturating_sub(remove_before);
            let b0 = byte_index_of_char(text, start);
            let b1 = byte_index_of_char(text, *cursor);
            text.replace_range(b0..b1, "");
            *cursor = start;
        }
        insert_at(text, cursor, &insert);
    }

    fn apply_key(text: &mut String, cursor: &mut usize, seq: &str) {
        match seq {
            "\x1b[D" | "\x1bOD" => *cursor = cursor.saturating_sub(1),
            "\x1b[C" | "\x1bOC" => *cursor = (*cursor + 1).min(text.chars().count()),
            "\x1b[H" | "\x1bOH" | "\x1b[1~" | "\x1b[7~" => {
                let b = byte_index_of_char(text, *cursor);
                *cursor = text[..b]
                    .rfind('\n')
                    .map(|i| text[..i].chars().count() + 1)
                    .unwrap_or(0);
            }
            "\x1b[F" | "\x1bOF" | "\x1b[4~" | "\x1b[8~" => {
                let b = byte_index_of_char(text, *cursor);
                *cursor = text[b..]
                    .find('\n')
                    .map(|off| text[..b + off].chars().count())
                    .unwrap_or_else(|| text.chars().count());
            }
            "\x1b[3~" => {
                let total = text.chars().count();
                if *cursor < total {
                    let b0 = byte_index_of_char(text, *cursor);
                    let b1 = byte_index_of_char(text, *cursor + 1);
                    text.replace_range(b0..b1, "");
                }
            }
            "\x1b[13;2u" | "\x1b[27;2;13~" => {
                insert_at(text, cursor, "\n");
            }
            _ => {}
        }
    }

    fn normal(text: &mut String, cursor: &mut usize, value: &str, submit: &mut bool) {
        let chars: Vec<(usize, char)> = value.char_indices().collect();
        let mut i = 0usize;
        while i < chars.len() {
            let (byte_off, ch) = chars[i];
            if ch == '\x1b' {
                let rest = &value[byte_off..];
                if rest.starts_with("\x1b\r") || rest.starts_with("\x1b\n") {
                    i += if i + 1 < chars.len() { 2 } else { 1 };
                    continue;
                }
                if let Some(m) = ESCAPE_SEQ_RE.find(rest) {
                    apply_key(text, cursor, m.as_str());
                    let m_end = byte_off + m.end();
                    while i < chars.len() && chars[i].0 < m_end {
                        i += 1;
                    }
                    continue;
                }
                i += 1;
                continue;
            }
            if ch == '\r' || ch == '\n' {
                *submit = true;
                return;
            }
            if ch == '\x7f' || ch == '\u{8}' {
                if *cursor > 0 {
                    let start = *cursor - 1;
                    let b0 = byte_index_of_char(text, start);
                    let b1 = byte_index_of_char(text, *cursor);
                    text.replace_range(b0..b1, "");
                    *cursor = start;
                }
                i += 1;
                continue;
            }
            if ch >= ' ' {
                insert_at(text, cursor, &ch.to_string());
            }
            i += 1;
        }
    }

    let mut text = current.to_owned();
    let mut cursor = current_cursor.min(text.chars().count());
    let mut submit = false;
    let mut is_pasting = pasting;
    let chunk_chars = chunk.chars().count();
    let mut pos = 0usize;

    while pos < chunk_chars && !submit {
        if is_pasting {
            let tail = slice_chars(chunk, pos, chunk_chars);
            if let Some(end_byte) = tail.find(PASTE_END) {
                let end_char = tail[..end_byte].chars().count();
                insert_paste(
                    app,
                    &mut text,
                    &mut cursor,
                    &slice_chars(chunk, pos, pos + end_char),
                );
                is_pasting = false;
                pos += end_char + PASTE_END.chars().count();
            } else {
                insert_paste(app, &mut text, &mut cursor, &tail);
                break;
            }
            continue;
        }

        let tail = slice_chars(chunk, pos, chunk_chars);
        match tail.find(PASTE_START) {
            Some(start_byte) => {
                let stop_char = tail[..start_byte].chars().count();
                normal(
                    &mut text,
                    &mut cursor,
                    &slice_chars(chunk, pos, pos + stop_char),
                    &mut submit,
                );
                if submit {
                    break;
                }
                let after_start = pos + stop_char + PASTE_START.chars().count();
                let after_slice = slice_chars(chunk, after_start, chunk_chars);
                match after_slice.find(PASTE_END) {
                    Some(end_byte) => {
                        let end_char = after_slice[..end_byte].chars().count();
                        insert_paste(
                            app,
                            &mut text,
                            &mut cursor,
                            &slice_chars(chunk, after_start, after_start + end_char),
                        );
                        pos = after_start + end_char + PASTE_END.chars().count();
                    }
                    None => {
                        insert_paste(app, &mut text, &mut cursor, &after_slice);
                        break;
                    }
                }
            }
            None => {
                normal(&mut text, &mut cursor, &tail, &mut submit);
                break;
            }
        }
    }

    EditResult {
        text,
        cursor,
        submit,
    }
}

// ---------------------------------------------------------------------------
// crossterm Event -> 终端字节序列块
// ---------------------------------------------------------------------------

fn key_event_to_text(key: &KeyEvent) -> String {
    if key.kind == KeyEventKind::Release {
        return String::new();
    }
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let m = 1 + u32::from(shift) + 2 * u32::from(alt) + 4 * u32::from(ctrl);

    match key.code {
        KeyCode::Enter => {
            if shift && !ctrl && !alt {
                "\x1b[13;2u".to_owned()
            } else if alt && !ctrl {
                "\x1b\r".to_owned()
            } else if ctrl {
                format!("\x1b[13;{m}u")
            } else {
                "\r".to_owned()
            }
        }
        KeyCode::Esc => "\x1b".to_owned(),
        KeyCode::Tab => {
            if shift {
                "\x1b[Z".to_owned()
            } else {
                "\t".to_owned()
            }
        }
        KeyCode::BackTab => "\x1b[Z".to_owned(),
        KeyCode::Backspace => {
            if alt {
                "\x1b\x7f".to_owned()
            } else {
                "\x7f".to_owned()
            }
        }
        KeyCode::Delete => "\x1b[3~".to_owned(),
        KeyCode::Up => arrow_seq('A', m),
        KeyCode::Down => arrow_seq('B', m),
        KeyCode::Right => arrow_seq('C', m),
        KeyCode::Left => arrow_seq('D', m),
        KeyCode::Home => {
            if m == 1 {
                "\x1b[H".to_owned()
            } else {
                format!("\x1b[1;{m}H")
            }
        }
        KeyCode::End => {
            if m == 1 {
                "\x1b[F".to_owned()
            } else {
                format!("\x1b[1;{m}F")
            }
        }
        KeyCode::PageUp => "\x1b[5~".to_owned(),
        KeyCode::PageDown => "\x1b[6~".to_owned(),
        KeyCode::Char(c) => {
            if ctrl && !alt {
                ctrl_char_seq(c)
            } else if alt {
                format!("\x1b{c}")
            } else {
                c.to_string()
            }
        }
        _ => String::new(),
    }
}

fn arrow_seq(letter: char, m: u32) -> String {
    if m == 1 {
        format!("\x1b[{letter}")
    } else {
        format!("\x1b[1;{m}{letter}")
    }
}

fn ctrl_char_seq(c: char) -> String {
    let lower = c.to_ascii_lowercase();
    if lower.is_ascii_lowercase() {
        return ((lower as u8 - b'a' + 1) as char).to_string();
    }
    match c {
        ' ' | '@' | '2' => "\0".to_owned(),
        '[' | '3' => "\x1b".to_owned(),
        '\\' | '4' => "\x1c".to_owned(),
        ']' | '5' => "\x1d".to_owned(),
        '^' | '6' => "\x1e".to_owned(),
        '_' | '-' | '7' => "\x1f".to_owned(),
        '?' | '8' => "\x7f".to_owned(),
        _ => format!("\x1b[{};5u", c as u32),
    }
}

fn mouse_event_to_sgr(me: &crossterm::event::MouseEvent) -> String {
    let col = me.column as u32 + 1;
    let row = me.row as u32 + 1;
    let mut base: i32 = match me.kind {
        MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left) => 0,
        MouseEventKind::Down(MouseButton::Middle) | MouseEventKind::Up(MouseButton::Middle) => 1,
        MouseEventKind::Down(MouseButton::Right) | MouseEventKind::Up(MouseButton::Right) => 2,
        MouseEventKind::Drag(MouseButton::Left) => 32,
        MouseEventKind::Drag(MouseButton::Middle) => 33,
        MouseEventKind::Drag(MouseButton::Right) => 34,
        MouseEventKind::Moved => 35,
        MouseEventKind::ScrollUp => 64,
        MouseEventKind::ScrollDown => 65,
        _ => return String::new(),
    };
    let suffix = match me.kind {
        MouseEventKind::Up(_) => 'm',
        _ => 'M',
    };
    let m = me.modifiers;
    if m.contains(KeyModifiers::SHIFT) {
        base += 4;
    }
    if m.contains(KeyModifiers::ALT) {
        base += 8;
    }
    if m.contains(KeyModifiers::CONTROL) {
        base += 16;
    }
    format!("\x1b[<{base};{col};{row}{suffix}")
}

fn event_to_chunk(event: &Event) -> Option<String> {
    match event {
        Event::Key(key) => {
            let s = key_event_to_text(key);
            if s.is_empty() { None } else { Some(s) }
        }
        Event::Mouse(me) => {
            let s = mouse_event_to_sgr(me);
            if s.is_empty() { None } else { Some(s) }
        }
        Event::Paste(text) => Some(format!("{PASTE_START}{text}{PASTE_END}")),
        Event::FocusGained => Some("\x1b[I".to_owned()),
        Event::FocusLost => Some("\x1b[O".to_owned()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::ApprovalPrompt;
    use std::path::PathBuf;

    fn dummy_meta() -> moros_core::session::SessionMeta {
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
        }
    }

    fn test_app() -> App {
        App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        )
    }

    #[test]
    fn incomplete_escape_start_matches_ts_rules() {
        assert_eq!(incomplete_escape_start("\x1b"), None);
        assert_eq!(incomplete_escape_start("\x1b["), Some(0));
        assert_eq!(incomplete_escape_start("ab\x1b[200"), Some(2));
        assert_eq!(incomplete_escape_start("\x1bO"), Some(0));
        assert_eq!(incomplete_escape_start("\x1b[A"), None);
        assert_eq!(incomplete_escape_start("\x1b]0;title"), Some(0));
        assert_eq!(incomplete_escape_start("\x1b]0;title\x07"), None);
    }

    #[test]
    fn approval_single_key_only_ignores_multichar_chunk() {
        let mut app = test_app();
        app.approval = Some(ApprovalPrompt::new(moros_core::harness::ApprovalRequest {
            id: "r".to_owned(),
            tool: "bash".to_owned(),
            args: serde_json::json!({}),
            reason: String::new(),
            risk: moros_core::events::Risk::Medium,
        }));
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let actions = handle_raw_chunk(&mut app, "ly");
        assert!(actions.is_empty());
        assert!(app.approval.is_some());
        let actions = handle_raw_chunk(&mut app, "y");
        assert!(matches!(
            actions.as_slice(),
            [Action::ResolveApproval(ApprovalDecision::Allow)]
        ));
        assert!(app.approval.is_none());
    }

    #[test]
    fn paste_block_folds_and_shift_enter_newlines() {
        let mut app = test_app();
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let body = (0..12)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let chunk = format!("{PASTE_START}{body}{PASTE_END}");
        handle_raw_chunk(&mut app, &chunk);
        assert!(app.input.text.contains("Pasted"), "got: {}", app.input.text);
        handle_raw_chunk(&mut app, "x");
        handle_raw_chunk(&mut app, "\x1b[13;2u");
        assert!(app.input.text.ends_with("x\n"));
        handle_raw_chunk(&mut app, "\x1b\r");
        assert!(app.input.text.ends_with("x\n"));
    }

    fn reset_machine() {
        MACHINE.with(|m| *m.borrow_mut() = InputMachine::default());
    }

    fn sample_approval_prompt() -> ApprovalPrompt {
        ApprovalPrompt::new(moros_core::harness::ApprovalRequest {
            id: "r1".to_owned(),
            tool: "bash".to_owned(),
            args: serde_json::json!({ "command": "cargo test" }),
            reason: String::new(),
            risk: moros_core::events::Risk::Medium,
        })
    }

    fn sample_question_request() -> crate::app::question::QuestionRequest {
        use crate::app::question::{QuestionItem, QuestionOption, QuestionRequest};
        let opt = |l: &str| QuestionOption {
            label: l.to_owned(),
            description: None,
        };
        QuestionRequest {
            id: "q1".to_owned(),
            tool_call_id: "tc1".to_owned(),
            questions: vec![
                QuestionItem {
                    header: "Q0".to_owned(),
                    question: "Pick one".to_owned(),
                    options: vec![opt("Alpha"), opt("Beta")],
                    multi_select: false,
                },
                QuestionItem {
                    header: "Q1".to_owned(),
                    question: "Pick many".to_owned(),
                    options: vec![opt("Gamma"), opt("Delta")],
                    multi_select: true,
                },
            ],
        }
    }

    #[test]
    fn ctrl_c_clears_draft_allows_undo_then_arms_and_exits() {
        reset_machine();
        let mut app = test_app();
        app.set_input("hello draft", 11);
        app.input.cursor = app.input.char_count();
        let a1 = handle_raw_chunk(&mut app, "\x03");
        assert!(a1.is_empty());
        assert!(app.input.text.is_empty());
        assert_eq!(
            app.banner.active_tip_kind(),
            Some(crate::app::banner::TipKind::Undo)
        );
        assert_eq!(app.toast.active_text(), None);
        assert!(app.exit_armed_until.is_none());

        handle_raw_chunk(&mut app, "\x1a");
        assert_eq!(app.input.text, "hello draft");

        handle_raw_chunk(&mut app, "\x03");
        assert!(app.input.text.is_empty());
        let a2 = handle_raw_chunk(&mut app, "\x03");
        assert!(a2.is_empty());
        assert!(app.exit_armed_until.is_some());
        assert!(!app.exit_requested);
        assert_eq!(app.toast.active_text(), Some("Ctrl+C: press again to exit"));
        let a3 = handle_raw_chunk(&mut app, "\x03");
        assert!(matches!(a3.as_slice(), [Action::Quit]));
        assert!(app.exit_requested);
    }

    #[test]
    fn ctrl_c_running_aborts_first_then_exits_and_page_dismisses_first() {
        reset_machine();
        let mut app = test_app();
        app.running = true;
        let a1 = handle_raw_chunk(&mut app, "\x03");
        assert!(matches!(a1.as_slice(), [Action::Abort]));
        assert_eq!(app.status.text, STOPPING);
        assert!(!app.exit_requested);
        let a2 = handle_raw_chunk(&mut app, "\x03");
        assert!(matches!(a2.as_slice(), [Action::Quit]));
        assert!(app.exit_requested);

        reset_machine();
        let mut page_app = test_app();
        page_app.page = Some(PageState::Help);
        handle_raw_chunk(&mut page_app, "\x03");
        assert!(page_app.page.is_none());
        assert!(!page_app.exit_requested);
        assert!(page_app.exit_armed_until.is_some());
        let a3 = handle_raw_chunk(&mut page_app, "\x03");
        assert!(matches!(a3.as_slice(), [Action::Quit]));
    }

    #[test]
    fn escape_tail_buffered_and_completed_across_chunks_or_flushed_by_tick() {
        reset_machine();
        let mut app = test_app();
        app.input.history = vec!["earlier command".to_owned()];
        assert!(handle_raw_chunk(&mut app, "\x1b[").is_empty());
        assert_eq!(app.input.text, "");
        handle_raw_chunk(&mut app, "A");
        assert_eq!(
            app.input.text, "earlier command",
            "combined CSI A must be Up, not literal [A"
        );

        reset_machine();
        let mut app2 = test_app();
        handle_raw_chunk(&mut app2, "\x1b[");
        assert_eq!(app2.input.text, "");
        MACHINE.with(|m| {
            m.borrow_mut().input_tail_since = Some(Instant::now() - Duration::from_millis(100));
        });
        let ticked = tick(&mut app2);
        assert!(ticked.is_some());
        assert!(
            app2.input.text.ends_with('['),
            "50ms tail timeout must flush as text, got {:?}",
            app2.input.text
        );
    }

    #[test]
    fn paste_split_across_chunks_folds_and_ctrl_z_undoes_whole_paste() {
        reset_machine();
        // 单块完整粘贴：一步撤销回空（对齐 TS recordUndo 对粘贴按 single 独立成步）
        let mut app = test_app();
        let body: String = (0..30)
            .map(|i| format!("row {i} of pasted content\n"))
            .collect();
        handle_raw_chunk(&mut app, &format!("{PASTE_START}{body}{PASTE_END}"));
        assert!(
            app.input.text.contains("Pasted #1"),
            "expected folded marker, got {:?}",
            app.input.text
        );
        handle_raw_chunk(&mut app, "\x1a");
        assert_eq!(
            app.input.text, "",
            "single-chunk paste undo restores pre-paste draft"
        );

        // 跨块粘贴：每块 pasteInsertion 各自折叠并 setInput，故每块是一步撤销（与 TS editInput 完全一致）
        reset_machine();
        let mut app2 = test_app();
        let bytes = body.as_bytes();
        let mid = bytes.len() / 2;
        handle_raw_chunk(&mut app2, &format!("{PASTE_START}{}", &body[..mid]));
        handle_raw_chunk(&mut app2, &format!("{}{PASTE_END}", &body[mid..]));
        assert!(
            app2.input.text.contains("Pasted #"),
            "chunked paste must fold"
        );
        handle_raw_chunk(&mut app2, "\x1a");
        assert!(
            app2.input.text.contains("Pasted #1"),
            "one Ctrl+Z undoes last paste chunk"
        );
        handle_raw_chunk(&mut app2, "\x1a");
        assert_eq!(
            app2.input.text, "",
            "second Ctrl+Z undoes first paste chunk"
        );
    }

    #[test]
    fn question_single_cancel_digit_other_editing_skip_and_decline() {
        reset_machine();
        let mut app = test_app();
        app.question = Some(crate::app::question::QuestionPromptState::new(
            sample_question_request(),
        ));

        handle_raw_chunk(&mut app, " ");
        assert_eq!(
            app.question.as_ref().unwrap().drafts[0].selected,
            vec!["Alpha"]
        );
        handle_raw_chunk(&mut app, " ");
        assert!(
            app.question.as_ref().unwrap().drafts[0].selected.is_empty(),
            "re-selecting single option cancels"
        );

        handle_raw_chunk(&mut app, "1");
        assert_eq!(
            app.question.as_ref().unwrap().drafts[0].selected,
            vec!["Alpha"]
        );
        handle_raw_chunk(&mut app, "2");
        assert_eq!(
            app.question.as_ref().unwrap().drafts[0].selected,
            vec!["Beta"]
        );

        handle_raw_chunk(&mut app, "\x1b[B");
        handle_raw_chunk(&mut app, "\x1b[B");
        assert_eq!(
            app.question.as_ref().unwrap().selection,
            2,
            "selection reaches Other row"
        );
        handle_raw_chunk(&mut app, "\r");
        assert!(app.question.as_ref().unwrap().editing);
        handle_raw_chunk(&mut app, "custom answer");
        assert_eq!(
            app.question.as_ref().unwrap().drafts[0].custom,
            "custom answer"
        );
        let esc_actions = handle_raw_chunk(&mut app, "\x1b");
        assert!(esc_actions.is_empty());
        assert!(
            !app.question.as_ref().unwrap().editing,
            "Esc in editing only exits editing"
        );
        assert!(app.question.is_some());

        handle_raw_chunk(&mut app, "\t");
        assert_eq!(app.question.as_ref().unwrap().index, 1);
        handle_raw_chunk(&mut app, " ");
        assert_eq!(
            app.question.as_ref().unwrap().drafts[1].selected,
            vec!["Gamma"]
        );
        handle_raw_chunk(&mut app, " ");
        assert!(
            app.question.as_ref().unwrap().drafts[1].selected.is_empty(),
            "multi-select toggles off on second Space"
        );
        handle_raw_chunk(&mut app, "1");
        handle_raw_chunk(&mut app, "2");
        assert_eq!(
            app.question.as_ref().unwrap().drafts[1].selected.len(),
            2,
            "digits accumulate multi-select"
        );
    }

    #[test]
    fn question_multiselect_skip_and_empty_submit_and_decline() {
        reset_machine();
        let mut app = test_app();
        app.question = Some(crate::app::question::QuestionPromptState::new(
            sample_question_request(),
        ));

        // 空答案 Tab 到最后一题不会提交也不会关闭（对齐 TS submitQuestion answers.length===0 return）
        handle_raw_chunk(&mut app, "\t");
        assert_eq!(app.question.as_ref().unwrap().index, 1);
        let tab_actions = handle_raw_chunk(&mut app, "\t");
        assert!(tab_actions.is_empty());
        assert!(
            app.question.is_some(),
            "empty submit must keep question open"
        );

        // 回到第 0 题填好答案，再 s 跳过第 0 题应清空草稿并前进
        handle_raw_chunk(&mut app, "\x1b[D");
        handle_raw_chunk(&mut app, "1");
        handle_raw_chunk(&mut app, "s");
        assert_eq!(app.question.as_ref().unwrap().index, 1);
        assert!(app.question.as_ref().unwrap().drafts[0].selected.is_empty());
        assert!(app.question.as_ref().unwrap().drafts[0].custom.is_empty());

        // 第 1 题多选两项后 Enter 提交成功
        handle_raw_chunk(&mut app, "1");
        handle_raw_chunk(&mut app, "2");
        let submit = handle_raw_chunk(&mut app, "\t");
        assert!(matches!(
            submit.as_slice(),
            [Action::ResolveQuestion(QuestionOutcome::Answered)]
        ));
        assert!(app.question.is_none());

        let mut app2 = test_app();
        app2.question = Some(crate::app::question::QuestionPromptState::new(
            sample_question_request(),
        ));
        let esc = handle_raw_chunk(&mut app2, "\x1b");
        assert!(matches!(
            esc.as_slice(),
            [Action::ResolveQuestion(QuestionOutcome::Declined)]
        ));
        assert!(app2.question.is_none());
        assert!(matches!(
            app2.pending_question_resolution,
            Some(QuestionOutcome::Declined)
        ));
    }

    #[test]
    fn approval_d_expand_escape_denies_and_shift_tab_cycles_mode() {
        reset_machine();
        let mut app = test_app();
        app.approval = Some(sample_approval_prompt());
        let _ = view_bridge::build_screen_frame(&mut app, 100, 24);
        handle_raw_chunk(&mut app, "d");
        assert!(
            app.approval.as_ref().unwrap().expanded,
            "d expands approval detail"
        );
        handle_raw_chunk(&mut app, "d");
        assert!(!app.approval.as_ref().unwrap().expanded);
        let esc = handle_raw_chunk(&mut app, "\x1b");
        assert!(matches!(
            esc.as_slice(),
            [Action::ResolveApproval(ApprovalDecision::Deny)]
        ));
        assert!(app.approval.is_none());

        reset_machine();
        let mut app2 = test_app();
        let mode_before = app2.approval_mode;
        let st = handle_raw_chunk(&mut app2, "\x1b[Z");
        assert_ne!(
            app2.approval_mode, mode_before,
            "Shift+Tab cycles approval mode in idle"
        );
        assert!(st.iter().any(|a| matches!(a, Action::SetApproval(_))) || !st.is_empty());
        assert_eq!(
            app2.banner.mode_text(),
            Some("Switched to mode: AUTO"),
            "Shift+Tab shows mode switch banner"
        );
        assert_eq!(
            app2.toast.active_text(),
            None,
            "mode switch must not use the toast channel"
        );
    }

    #[test]
    fn modal_menu_escape_closes_and_clears_input_without_submitting() {
        reset_machine();
        let mut app = test_app();
        app.menu = Some(Menu::Model {
            state: Default::default(),
            items: Vec::new(),
        });
        app.set_input("/model", 6);
        app.input.cursor = app.input.char_count();
        let actions = handle_raw_chunk(&mut app, "\x1b");
        assert!(app.menu.is_none(), "Esc closes modal menu");
        assert!(app.input.text.is_empty(), "Esc clears modal filter input");
        assert!(!actions.iter().any(|a| matches!(a, Action::Submit { .. })));
    }

    #[test]
    fn command_menu_tab_completes_command_without_submitting() {
        reset_machine();
        let mut app = test_app();
        app.set_input("/mod", 4);
        app.input.cursor = app.input.char_count();
        crate::app::input::refresh_menu_after_input(&mut app);
        assert!(
            matches!(app.menu, Some(Menu::Command { .. })),
            "slash prefix opens command menu"
        );
        handle_raw_chunk(&mut app, "\t");
        assert_eq!(app.input.text.trim_end(), "/model");
        assert!(
            matches!(app.menu, Some(Menu::Model { .. })),
            "TS completeCommandMenu(host, true) on Tab opens /model submenu"
        );
        assert!(app.page.is_none());
    }

    #[test]
    fn clearing_command_input_closes_command_menu() {
        reset_machine();
        let mut app = test_app();
        app.set_input("/mod", 4);
        app.input.cursor = app.input.char_count();
        let _ = crate::app::input::refresh_menu_after_input(&mut app);
        assert!(matches!(app.menu, Some(Menu::Command { .. })));

        handle_raw_chunk(&mut app, "\x7f\x7f\x7f\x7f");
        assert!(app.input.text.is_empty());
        assert!(
            app.menu.is_none(),
            "deleting back to empty input must close the command menu"
        );

        // Ctrl+C 清空草稿同样收起命令补全。
        let mut cleared = test_app();
        cleared.set_input("/review", 7);
        cleared.input.cursor = cleared.input.char_count();
        let _ = crate::app::input::refresh_menu_after_input(&mut cleared);
        assert!(matches!(cleared.menu, Some(Menu::Command { .. })));
        handle_raw_chunk(&mut cleared, "\x03");
        assert!(cleared.input.text.is_empty());
        assert!(
            cleared.menu.is_none(),
            "Ctrl+C clearing input must close the command menu"
        );
    }

    #[test]
    fn unavailable_config_submit_clears_input_and_keeps_error_turn() {
        reset_machine();
        let mut app = test_app();
        app.config_ready = false;
        app.set_input("hello", 5);
        app.input.cursor = 5;
        let actions = handle_raw_chunk(&mut app, "\r");
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Submit { .. })),
            "unavailable config must not submit turn"
        );
        assert!(
            app.input.text.is_empty(),
            "submitted draft must be cleared even when config is unavailable"
        );
        assert!(app.pending_images.is_empty());
        assert!(app.menu.is_none());
        assert_eq!(app.input.history.last().map(String::as_str), Some("hello"));
        let turn = app.turns.last().expect("error note turn");
        assert_eq!(turn.prompt, "hello");
        assert!(matches!(
            turn.response.first(),
            Some(crate::app::transcript::TranscriptLine::Note {
                kind: crate::app::transcript::NoteKind::Error,
                ..
            })
        ));
        assert!(app.has_input);
    }

    #[test]
    fn multiline_up_moves_cursor_to_previous_row_before_history_recall() {
        reset_machine();
        let mut app = test_app();
        app.input.history = vec!["history item".to_owned()];
        app.set_input("ab\ncd", 5);
        app.input.cursor = 5;
        handle_raw_chunk(&mut app, "\x1b[A");
        assert_eq!(
            app.input.text, "ab\ncd",
            "Up on second line moves cursor, not history"
        );
        assert!(app.input.history_index.is_none());
        assert_eq!(app.input.cursor, 2);

        handle_raw_chunk(&mut app, "\x1b[A");
        assert_eq!(
            app.input.text, "ab\ncd",
            "TS: non-browsing multi-line draft never recalls history via Up"
        );

        app.set_input("cd", 2);
        app.input.cursor = 2;
        handle_raw_chunk(&mut app, "\x1b[A");
        assert_eq!(
            app.input.text, "history item",
            "single-line draft recalls history via Up"
        );
    }

    #[test]
    fn tick_expires_exit_confirmation_and_clears_status() {
        reset_machine();
        let mut app = test_app();
        handle_raw_chunk(&mut app, "\x03");
        assert!(app.exit_armed_until.is_some());
        app.exit_armed_until = Some(Instant::now() - Duration::from_millis(1));
        let changed = tick(&mut app);
        assert!(changed.is_some());
        assert!(app.exit_armed_until.is_none());
        assert!(
            app.status.text.is_empty(),
            "expired exit confirm clears status"
        );
    }

    #[test]
    fn sgr_mouse_drag_release_copies_selection_to_clipboard_buffer() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: String::new(),
            response: vec![crate::app::transcript::TranscriptLine::Plain(
                "hello world from moros".to_owned(),
            )],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Running,
        });
        let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
        let mut target: Option<(usize, usize)> = None;
        for (r0, line) in frame.lines.iter().enumerate() {
            let plain = crate::term::text::strip_ansi(line);
            if let Some(pos) = plain.find("hello world") {
                let x0 = crate::term::text::display_width(&plain[..pos]);
                target = Some((r0, x0));
                break;
            }
        }
        let (r0, x0) = target.expect("rendered hello world line");
        let y1 = r0 + 1;
        let press = format!("\x1b[<0;{};{y1}M", x0 + 1);
        let drag = format!("\x1b[<32;{};{y1}M", x0 + 11);
        let release = format!("\x1b[<0;{};{y1}m", x0 + 11);
        handle_raw_chunk(&mut app, &press);
        handle_raw_chunk(&mut app, &drag);
        handle_raw_chunk(&mut app, &release);
        assert!(
            app.selection.is_none(),
            "selection highlight clears on release after copy"
        );
        let copied = app
            .pending_copy_text
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_owned();
        assert!(!copied.is_empty(), "mouse release must queue copied text");
        assert!(
            "hello world from moros".contains(&copied),
            "copied text {copied:?} should come from the line"
        );
    }

    fn link_test_app() -> App {
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: "ask".to_owned(),
            response: vec![crate::app::transcript::TranscriptLine::Markdown {
                text: "See [first](https://one.test) and [second](https://two.test).".to_owned(),
                streaming: false,
            }],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        app
    }

    fn find_plain_position(app: &mut App, needle: &str) -> (usize, usize) {
        let frame = view_bridge::build_screen_frame(app, 80, 24);
        for (row0, line) in frame.lines.iter().enumerate() {
            let plain = crate::render::transcript::selection::strip_terminal_styles(line);
            if let Some(pos) = plain.find(needle) {
                let col1 = crate::term::text::display_width(&plain[..pos]) + 1;
                return (row0 + 1, col1);
            }
        }
        panic!("missing rendered text {needle:?}");
    }

    #[test]
    fn single_click_on_link_opens_after_double_click_window() {
        reset_machine();
        let mut app = link_test_app();
        let (row1, col1) = find_plain_position(&mut app, "first");
        handle_raw_chunk(&mut app, &format!("\x1b[<0;{col1};{row1}M"));
        let actions = handle_raw_chunk(&mut app, &format!("\x1b[<0;{col1};{row1}m"));
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::OpenLink(_))),
            "single click waits for the double-click window: {actions:?}"
        );
        assert!(app.pending_copy_text.is_none());
        assert!(app.selection.is_none());
        assert_eq!(
            app.pending_link_open.as_ref().map(|p| p.target.as_str()),
            Some("https://one.test")
        );

        app.pending_link_open.as_mut().unwrap().at =
            Instant::now() - DOUBLE_CLICK_WINDOW - Duration::from_millis(1);
        let actions = tick(&mut app).expect("tick must flush the pending link click");
        assert!(
            matches!(actions.as_slice(), [Action::OpenLink(target)] if target == "https://one.test"),
            "unexpected actions: {actions:?}"
        );
        assert!(app.pending_link_open.is_none());
    }

    #[test]
    fn drag_starting_on_link_copies_without_opening() {
        reset_machine();
        let mut app = link_test_app();
        let (row1, col1) = find_plain_position(&mut app, "first");
        handle_raw_chunk(&mut app, &format!("\x1b[<0;{col1};{row1}M"));
        handle_raw_chunk(&mut app, &format!("\x1b[<32;{};{row1}M", col1 + 3));
        let actions = handle_raw_chunk(&mut app, &format!("\x1b[<0;{};{row1}m", col1 + 3));
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::OpenLink(_))),
            "drag must not open a link: {actions:?}"
        );
        assert!(app.pending_copy_text.is_some());
        assert!(app.pending_link_open.is_none());
        assert!(tick(&mut app).is_none());
    }

    #[test]
    fn keyboard_cycles_highlights_and_opens_visible_links() {
        reset_machine();
        let mut app = link_test_app();
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        handle_raw_chunk(&mut app, "\x1bo");
        assert_eq!(
            app.highlighted_link.as_ref().map(|l| l.target.as_str()),
            Some("https://one.test")
        );
        let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
        assert!(frame.lines.iter().any(|line| line.contains("\x1b[7m")));
        assert!(frame.lines.iter().any(|line| {
            crate::render::transcript::selection::strip_terminal_styles(line)
                .contains("Alt+Enter open")
        }));

        assert_eq!(view_bridge::last_visible_link_count(), 2);
        assert_eq!(
            view_bridge::last_visible_link_target(1).as_deref(),
            Some("https://two.test")
        );
        handle_raw_chunk(&mut app, "\x1bo");
        assert_eq!(
            app.highlighted_link.as_ref().map(|l| l.target.as_str()),
            Some("https://two.test")
        );
        // Kitty 编码的 Alt+Shift+O 回到上一条。
        handle_raw_chunk(&mut app, "\x1b[111;4u");
        assert_eq!(
            app.highlighted_link.as_ref().map(|l| l.target.as_str()),
            Some("https://one.test")
        );

        let actions = handle_raw_chunk(&mut app, "\x1b\r");
        assert!(
            matches!(actions.as_slice(), [Action::OpenLink(target)] if target == "https://one.test"),
            "unexpected actions: {actions:?}"
        );
        assert!(app.highlighted_link.is_none());

        handle_raw_chunk(&mut app, "\x1bo");
        assert!(app.highlighted_link.is_some());
        handle_raw_chunk(&mut app, "\x1b");
        assert!(app.highlighted_link.is_none());
    }

    fn click_mouse(app: &mut App, row1: usize, col1: usize, count: u8) -> Vec<Action> {
        let mut actions = Vec::new();
        for _ in 0..count {
            let _ = handle_raw_chunk(app, &format!("\x1b[<0;{col1};{row1}M"));
            actions = handle_raw_chunk(app, &format!("\x1b[<0;{col1};{row1}m"));
        }
        actions
    }

    fn word_select_text_app() -> App {
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: String::new(),
            response: vec![crate::app::transcript::TranscriptLine::Plain(
                "alpha beta gamma".to_owned(),
            )],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        app
    }

    fn table_test_app() -> App {
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: String::new(),
            response: vec![crate::app::transcript::TranscriptLine::Markdown {
                text: "| Name | Role |\n| --- | --- |\n| Alice | Eng |\n| Bob | Design |"
                    .to_owned(),
                streaming: false,
            }],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        app
    }

    #[test]
    fn double_click_selects_word_persistently_and_esc_clears_before_draft() {
        reset_machine();
        let mut app = word_select_text_app();

        app.set_input("draft", 5);
        app.running = true;
        let (row1, col1) = find_plain_position(&mut app, "beta");
        let actions = click_mouse(&mut app, row1, col1, 2);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Abort | Action::OpenLink(_))),
            "double click must not abort or open links: {actions:?}"
        );
        assert!(
            app.selection.as_ref().is_some_and(|s| s.persistent),
            "word selection must persist after release"
        );
        assert_eq!(app.pending_copy_text.as_deref(), Some("beta"));
        assert_eq!(app.input.text, "draft");
        assert_eq!(
            app.banner.active_tip_kind(),
            Some(crate::app::banner::TipKind::WordSelect),
            "double-click selection shows the word-select tip"
        );
        let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
        assert!(
            frame
                .lines
                .iter()
                .any(|line| line.contains(crate::term::theme::SELECTION_BG)),
            "persistent selection must stay highlighted"
        );

        app.pending_copy_text = None;
        let actions = handle_raw_chunk(&mut app, "\x1b");
        assert!(app.selection.is_none(), "Esc clears persistent selection");
        assert_eq!(app.input.text, "draft", "Esc must not clear the draft");
        assert!(app.running, "Esc must not abort the running turn");
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Abort | Action::AbortAndSend)),
            "Esc clearing selection must not interrupt: {actions:?}"
        );
    }

    #[test]
    fn single_cell_word_highlight_persists() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: String::new(),
            response: vec![crate::app::transcript::TranscriptLine::Plain(
                "x y z".to_owned(),
            )],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        let (row1, col1) = find_plain_position(&mut app, "x y");
        click_mouse(&mut app, row1, col1, 2);
        assert_eq!(app.pending_copy_text.as_deref(), Some("x"));
        let selection = app.selection.as_ref().expect("single-cell selection");
        assert!(selection.persistent);
        assert_eq!(selection.anchor, selection.focus);
        let frame = view_bridge::build_screen_frame(&mut app, 80, 24);
        assert!(
            frame
                .lines
                .iter()
                .any(|line| line.contains(crate::term::theme::SELECTION_BG)),
            "single-character word selection must render highlight"
        );
    }

    #[test]
    fn triple_click_selects_cell_and_border_whole_table() {
        reset_machine();
        let mut app = table_test_app();
        let (row1, col1) = find_plain_position(&mut app, "Eng");
        click_mouse(&mut app, row1, col1, 3);
        assert_eq!(app.pending_copy_text.as_deref(), Some("Eng"));
        assert!(app.selection.as_ref().is_some_and(|s| s.persistent));

        app.pending_copy_text = None;
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let (row1, col1) = find_plain_position(&mut app, "├");
        click_mouse(&mut app, row1, col1, 3);
        assert_eq!(
            app.pending_copy_text.as_deref(),
            Some("Name\tRole\nAlice\tEng\nBob\tDesign")
        );
    }

    #[test]
    fn double_click_suppresses_direct_link_open() {
        reset_machine();
        let mut app = link_test_app();
        let (row1, col1) = find_plain_position(&mut app, "first");
        let actions = click_mouse(&mut app, row1, col1, 2);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::OpenLink(_))),
            "double click must copy instead of opening: {actions:?}"
        );
        let tick_actions = tick(&mut app).unwrap_or_default();
        assert!(
            !tick_actions
                .iter()
                .any(|action| matches!(action, Action::OpenLink(_))),
            "double click must cancel the pending single-click open: {tick_actions:?}"
        );
        assert_eq!(app.pending_copy_text.as_deref(), Some("first"));
        assert!(app.selection.as_ref().is_some_and(|s| s.persistent));
    }

    #[test]
    fn double_click_folds_thinking_block() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: "ask".to_owned(),
            response: vec![crate::app::transcript::TranscriptLine::Thinking(
                crate::app::transcript::TranscriptThinking {
                    header: "Thought".to_owned(),
                    started_at: None,
                    body: vec!["deep".to_owned()],
                    partial: String::new(),
                    running: false,
                    expanded: false,
                },
            )],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        let (row1, col1) = find_plain_position(&mut app, "Thought");
        click_mouse(&mut app, row1, col1, 2);
        let crate::app::transcript::TranscriptLine::Thinking(thinking) = &app.turns[0].response[0]
        else {
            unreachable!()
        };
        assert!(
            thinking.expanded,
            "double-click expands a collapsed thinking block"
        );

        let (row1, col1) = find_plain_position(&mut app, "Thought");
        click_mouse(&mut app, row1, col1, 2);
        let crate::app::transcript::TranscriptLine::Thinking(thinking) = &app.turns[0].response[0]
        else {
            unreachable!()
        };
        assert!(
            !thinking.expanded,
            "double-click collapses an expanded thinking block"
        );
    }

    #[test]
    fn double_click_folds_tool_row() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: "ask".to_owned(),
            response: vec![crate::app::transcript::TranscriptLine::Tool(
                crate::app::transcript::TranscriptTool {
                    name: "bash".to_owned(),
                    detail: "git status".to_owned(),
                    full_detail: None,
                    detail_kind: "command",
                    link_target: None,
                    detail_expanded: false,
                    metric: None,
                    is_error: false,
                    duration_ms: Some(12),
                    started_at: None,
                    call_id: "call-1".to_owned(),
                    group: None,
                    result: Some("clean".to_owned()),
                    result_expanded: false,
                },
            )],
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        let (row1, col1) = find_plain_position(&mut app, "bash");
        click_mouse(&mut app, row1, col1, 2);
        let crate::app::transcript::TranscriptLine::Tool(tool) = &app.turns[0].response[0] else {
            unreachable!()
        };
        assert!(
            tool.detail_expanded && tool.result_expanded,
            "double-click expands tool row"
        );

        let (row1, col1) = find_plain_position(&mut app, "bash");
        click_mouse(&mut app, row1, col1, 2);
        let crate::app::transcript::TranscriptLine::Tool(tool) = &app.turns[0].response[0] else {
            unreachable!()
        };
        assert!(
            !tool.detail_expanded && !tool.result_expanded,
            "double-click collapses tool row"
        );
    }

    #[test]
    fn double_click_folds_todo_panel_header() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.current_todo = Some(crate::app::transcript::TranscriptTodo {
            items: vec![crate::app::transcript::TodoItem {
                content: "ship fix".to_owned(),
                status: crate::app::transcript::TodoStatus::Pending,
            }],
            explanation: None,
            running: false,
            collapsed: false,
            task_started_at: None,
        });
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let row1 = view_bridge::last_todo_panel_header_row1().expect("todo panel header");
        click_mouse(&mut app, row1, 4, 2);
        assert!(
            app.current_todo.as_ref().is_some_and(|todo| todo.collapsed),
            "double-click collapses todo panel header"
        );
    }

    #[test]
    fn page_scroll_rows_match_grok_formula() {
        assert_eq!(page_scroll_rows(20, 0), 18);
        assert_eq!(page_scroll_rows(20, 5), 13);
        assert_eq!(page_scroll_rows(3, 5), 1);
    }

    #[test]
    fn page_keys_subtract_sticky_header_height() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: "pinned prompt".to_owned(),
            response: (0..60)
                .map(|i| crate::app::transcript::TranscriptLine::Plain(format!("row {i}")))
                .collect(),
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let main_height = main_height_of(&app);
        app.follow = false;
        app.scroll_top = 8;
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let sticky = view_bridge::sticky_header_rows_for_scroll(app.scroll_top);
        assert!(
            sticky > 0,
            "prompt should be pinned after scrolling past it"
        );
        let step = page_scroll_rows(main_height, sticky);
        assert!(step < main_height);

        let before = app.scroll_top;
        handle_raw_chunk(&mut app, "\x1b[6~");
        assert_eq!(
            app.scroll_top,
            (before + step).min(app.transcript_max_scroll)
        );
        let after_down = app.scroll_top;
        let sticky_down = view_bridge::sticky_header_rows_for_scroll(after_down);
        let up_step = page_scroll_rows(main_height, sticky_down);
        handle_raw_chunk(&mut app, "\x1b[5~");
        assert_eq!(app.scroll_top, after_down.saturating_sub(up_step));
    }

    #[test]
    fn mouse_click_input_focuses_after_inline_completion_menu_opens() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.set_input("/mo", 3);
        app.input.cursor = app.input.char_count();
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(app.menu, Some(Menu::Command { .. })));
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let geom = view_bridge::last_menu_geom().expect("inline command menu geom");
        let input_top0 = app.layout.borrow().input_top.expect("input box row");
        let input_row1 = usize::from(input_top0) + 1;
        assert!(
            input_row1 >= geom.panel_top1 + geom.height,
            "input box must sit below the completion menu"
        );

        // 单击对话流让输入框失焦；补全菜单仍打开。
        click_mouse(&mut app, 1, 4, 1);
        assert!(!app.focused, "clicking transcript blurs the input");
        assert!(matches!(app.menu, Some(Menu::Command { .. })));

        click_mouse(&mut app, input_row1, 4, 1);
        assert!(app.focused, "clicking the input box must focus it");
    }

    #[test]
    fn mouse_click_input_focuses_after_modal_menu_opens() {
        reset_machine();
        let mut app = test_app();
        app.has_input = true;
        app.menu = Some(Menu::Model {
            state: Default::default(),
            items: vec![crate::app::menus::ModelItem {
                provider: "test-provider".to_owned(),
                model: "test-model".to_owned(),
                name: Some("Test Model".to_owned()),
                current: true,
            }],
        });
        let _ = view_bridge::build_screen_frame(&mut app, 80, 24);
        let input_top0 = app.layout.borrow().input_top.expect("input box row");
        app.focused = false;
        click_mouse(&mut app, usize::from(input_top0) + 1, 4, 1);
        assert!(app.focused, "clicking the input box must focus it");
    }
}
