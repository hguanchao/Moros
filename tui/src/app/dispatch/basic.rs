use super::*;

pub(super) const EXIT_CONFIRM_WINDOW: Duration = Duration::from_millis(2000);
pub(super) const CLEAR_CONFIRM_WINDOW: Duration = Duration::from_millis(800);
pub(super) const INPUT_TAIL_TIMEOUT: Duration = Duration::from_millis(50);
pub(super) const PASTE_STALL_TIMEOUT: Duration = Duration::from_millis(10_000);
pub(super) const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
pub(super) const WHEEL_STEP: isize = 3;
pub(super) const SCROLL_BUTTON_THRESHOLD: usize = 5;
pub(super) const EDGE_ROWS: isize = 2;
pub(super) const DRAG_TICK_INTERVAL: Duration = Duration::from_millis(50);
pub(super) const CUSTOM_TEXT_LIMIT: usize = 500;

pub(super) struct InputMachine {
    pub(super) input_tail: String,
    pub(super) input_tail_since: Option<Instant>,
    pub(super) pasting: bool,
    pub(super) pasting_since: Option<Instant>,
    pub(super) last_drag_tick: Instant,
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
    pub(super) static MACHINE: RefCell<InputMachine> = RefCell::new(InputMachine::default());
}

pub(super) fn non_empty(action: Action) -> Vec<Action> {
    if matches!(action, Action::None) {
        Vec::new()
    } else {
        vec![action]
    }
}

pub(super) fn push_action(out: &mut Vec<Action>, action: Action) {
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

pub(super) fn incomplete_escape_start(text: &str) -> Option<usize> {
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

pub(super) fn interactive_text(text: &str, pasting: bool) -> String {
    if !pasting {
        return strip_paste_content(text);
    }
    match text.find(PASTE_END) {
        Some(end) => strip_paste_content(&text[end + PASTE_END.len()..]),
        None => String::new(),
    }
}

pub(super) fn focus_of(text: &str) -> Option<bool> {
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

pub(super) fn handle_text(app: &mut App, text: &str) -> Vec<Action> {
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

pub(super) fn screen_width(app: &App) -> usize {
    let w = app.layout.borrow().width;
    if w == 0 { 80 } else { w }
}

pub(super) fn screen_rows(app: &App) -> usize {
    let h = app.layout.borrow().height;
    if h == 0 { 24 } else { h }
}

pub(super) fn main_height_of(app: &App) -> usize {
    let main = app.layout.borrow().main_height;
    if main > 0 {
        main
    } else {
        app.page_height.max(1)
    }
}

pub(super) fn max_scroll_of(app: &App) -> usize {
    app.transcript_max_scroll
}

pub(super) fn is_modal_menu(app: &App) -> bool {
    matches!(
        app.menu,
        Some(Menu::Model { .. } | Menu::Effort { .. } | Menu::Session { .. })
    )
}

pub(super) fn menu_move_with_limit(app: &mut App, delta: isize, wrap: bool, limit: usize) {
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

pub(super) fn menu_move_keyboard(app: &mut App, delta: isize) {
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

pub(super) fn track_click(app: &mut App, ev: &MouseInput) -> u8 {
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

pub(super) fn apply_wheel_scroll(app: &mut App, steps: isize) {
    if steps == 0 {
        return;
    }
    app.highlighted_link = None;
    let limit = max_scroll_of(app);
    app.scroll_top =
        (app.scroll_top as isize + steps * WHEEL_STEP).clamp(0, limit as isize) as usize;
    app.follow = app.scroll_top >= limit;
}

pub(super) fn apply_drag_scroll(app: &mut App, row1: usize, main_height: usize) {
    app.highlighted_link = None;
    let limit = max_scroll_of(app);
    app.scroll_top = view_bridge::scrollbar_scroll_top_for_row(row1, main_height, limit);
    app.follow = app.scroll_top >= limit;
}

/// PgUp/PgDn 步长对齐 Grok Build `scrollback/state/nav.rs::page_scroll_rows`：
/// 扣除当前吸顶头占用行与 2 行重叠，至少滚动 1 行。
pub(super) fn page_scroll_rows(main_height: usize, sticky_header_rows: usize) -> usize {
    main_height
        .saturating_sub(sticky_header_rows)
        .saturating_sub(2)
        .max(1)
}

pub(super) fn handle_scroll_key(app: &mut App, keys: &str, main_height: usize) -> bool {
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
pub(super) fn link_nav_step(keys: &str) -> Option<isize> {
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

pub(super) fn cycle_visible_link(app: &mut App, forward: bool) {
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

pub(super) fn handle_toggle_key(app: &mut App, keys: &str) -> bool {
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

pub(super) fn drag_scroll_speed(distance: isize) -> usize {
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

pub(super) fn edge_of(row1: usize, main_height: usize) -> Option<(isize, isize)> {
    let row = row1 as isize;
    if row <= EDGE_ROWS {
        Some((-1, EDGE_ROWS - row + 1))
    } else if row > main_height as isize - EDGE_ROWS {
        Some((1, row - (main_height as isize - EDGE_ROWS)))
    } else {
        None
    }
}

pub(super) fn selection_focus_at(app: &App, row1: usize, col1: usize) -> Option<TextPoint> {
    view_bridge::selection_point_on_last_view(main_height_of(app), app.scroll_top, row1, col1).map(
        |p| TextPoint {
            line: p.line,
            col: p.cell,
        },
    )
}

pub(super) fn update_drag_scroll(app: &mut App, row1: usize, col1: usize, main_height: usize) {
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

pub(super) fn tick_drag_scroll(app: &mut App) -> bool {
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

pub(super) fn apply_toggle_target(
    app: &mut App,
    target: crate::app::transcript::TranscriptHitTarget,
) -> bool {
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

pub(super) fn toggle_transcript_at_mouse(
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

pub(super) fn on_ctrl_c(app: &mut App) -> Action {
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

pub(super) fn abort_turn_action(app: &mut App) -> Action {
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

pub(super) fn close_page_dismiss_only(app: &mut App) {
    app.page = None;
    app.page_scroll = 0;
}

pub(super) fn close_page_and_resume_queue(app: &mut App) {
    close_page_dismiss_only(app);
    if !app.running {
        let _ = app.start_next_queued();
    }
}

pub(super) fn clear_draft(app: &mut App) -> bool {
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
