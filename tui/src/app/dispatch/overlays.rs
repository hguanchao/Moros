use super::*;

pub(super) fn handle_trust_chunk(app: &mut App, text: &str) -> Action {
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

pub(super) fn scroll_approval_preview(app: &mut App, delta: isize) {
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

pub(super) fn resolve_approval_action(app: &mut App, decision: ApprovalDecision) -> Action {
    app.approval = None;
    app.pending_approval_resolution = Some(decision);
    Action::ResolveApproval(decision)
}

pub(super) fn handle_approval_chunk(app: &mut App, text: &str, mouse: &[MouseInput]) -> Action {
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

pub(super) fn question_key(text: &str) -> Option<&'static str> {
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

pub(super) fn q_move_selection(app: &mut App, delta: isize) {
    if let Some(p) = app.question.as_mut()
        && !p.editing
        && let Some(item) = p.request.questions.get(p.index)
    {
        let count = item.options.len() + 1;
        p.selection = (p.selection as isize + delta).clamp(0, count as isize - 1) as usize;
    }
}

pub(super) fn q_toggle_option_at(app: &mut App, option_index: usize) {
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

pub(super) fn q_next_question(app: &mut App) -> Action {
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

pub(super) fn finish_question(app: &mut App, outcome: QuestionOutcome) -> Action {
    app.pending_question = app.question.take();
    app.pending_question_resolution = Some(outcome);
    Action::ResolveQuestion(outcome)
}

pub(super) fn handle_question_chunk(app: &mut App, text: &str) -> Action {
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

pub(super) fn menu_geom_for(app: &App) -> MenuMouseGeom {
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

pub(super) fn hit_item_for_geom(geom: &MenuMouseGeom, row1: usize) -> Option<usize> {
    view_bridge::menu_index_at_row(
        row1,
        geom.panel_top1,
        geom.item_count,
        geom.scroll,
        geom.cursor,
        geom.limit,
    )
}

pub(super) fn handle_menu_mouse_chunk<F>(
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

pub(super) fn handle_modal_menu_chunk(
    app: &mut App,
    text: &str,
    mouse: &[MouseInput],
) -> (bool, Vec<Action>) {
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

pub(super) fn handle_page_chunk(app: &mut App, text: &str, mouse: &[MouseInput]) -> Action {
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
pub(super) fn push_one(mut v: Vec<Action>, a: Action) -> Vec<Action> {
    v.push(a);
    v
}

#[cfg(test)]
pub(super) fn first_action(actions: Vec<Action>) -> Action {
    actions
        .into_iter()
        .find(|a| !matches!(a, Action::None))
        .unwrap_or(Action::None)
}

// ---------------------------------------------------------------------------
// input/transcript.ts
// ---------------------------------------------------------------------------
