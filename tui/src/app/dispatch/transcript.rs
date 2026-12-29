use super::*;

pub(super) fn handle_transcript_chunk(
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

pub(super) fn inline_menu_keys_only(
    app: &mut App,
    keys: &str,
    _actions: &mut Vec<Action>,
) -> Option<Action> {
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

pub(super) fn recall_history(app: &mut App, delta: i32) -> bool {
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

pub(super) struct EditResult {
    text: String,
    cursor: usize,
    submit: bool,
}

pub(super) static ESCAPE_SEQ_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\x1b(?:\[[0-9;?]*[A-Za-z~]|O[A-Za-z])").unwrap());

pub(super) fn byte_index_of_char(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

pub(super) fn slice_chars(s: &str, start: usize, end: usize) -> String {
    s.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

pub(super) fn edit_input(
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

pub(super) fn key_event_to_text(key: &KeyEvent) -> String {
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

pub(super) fn arrow_seq(letter: char, m: u32) -> String {
    if m == 1 {
        format!("\x1b[{letter}")
    } else {
        format!("\x1b[1;{m}{letter}")
    }
}

pub(super) fn ctrl_char_seq(c: char) -> String {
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

pub(super) fn mouse_event_to_sgr(me: &crossterm::event::MouseEvent) -> String {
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

pub(super) fn event_to_chunk(event: &Event) -> Option<String> {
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
