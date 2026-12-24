//! 键盘分派：固定顺序对齐原 `app/input/dispatch.ts`。

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use moros_core::events::QuestionOutcome;
use moros_core::harness::ApprovalDecision;

use crate::app::copy::{CLEAR_ARMED, CLEARED, RESTORED};
use crate::app::menus::{
    Menu, filter_commands, filter_files, filter_skills, find_at_token, find_skill_token,
    format_file_reference,
};
use crate::app::state::{App, PageState};
use crate::app::transcript::{TranscriptLine, toggle_last_expandable};

#[derive(Debug, Clone)]
pub enum Action {
    None,
    Quit,
    Submit {
        prompt: String,
        images: Vec<moros_core::session::SessionImageInput>,
        queue: bool,
    },
    ReadClipboard,
    AttachImage(String),
    CancelReview,
    Abort,
    AbortAndSend,
    Pause,
    Rollback,
    NewSession,
    DeleteSession,
    SwitchSession(String),
    ForkSession(String),
    SelectModel {
        provider: String,
        model: String,
    },
    SelectEffort(String),
    SetApproval(moros_core::harness::ApprovalMode),
    Compact,
    Review,
    UndoCheckpoint,
    Export(String),
    PlanToggle(bool),
    PlanApprove,
    PlanRevise(String),
    PlanCommand(String),
    SpecStart(String),
    SpecResume(String),
    SpecLeave,
    SpecApprove,
    SpecRevise(String),
    SpecCommand(String),
    ModelCommand(String),
    EffortCommand(String),
    ResolveTrust(crate::app::state::TrustAnswer),
    SkillsPage,
    McpsPage,
    McpHealthCheck,
    McpReconnect(String),
    RefreshFiles,
    RefreshModels,
    OpenEffortMenu,
    RefreshSessions,
    ResolveApproval(ApprovalDecision),
    ResolveQuestion(QuestionOutcome),
    OpenLatestPlan,
    OpenLatestSpec,
}

pub fn handle_key(app: &mut App, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    // 信任页最高优先级：Ctrl+C 直接退出。
    if app.trust.is_some() {
        if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
            return Action::Quit;
        }
        let pending = app.trust.as_ref().is_some_and(|trust| trust.pending);
        if pending {
            return Action::None;
        }
        use crate::app::state::TrustAnswer;
        match key.code {
            KeyCode::Up => {
                if let Some(trust) = app.trust.as_mut() {
                    trust.scroll = trust.scroll.saturating_sub(1);
                }
                return Action::None;
            }
            KeyCode::Down => {
                if let Some(trust) = app.trust.as_mut() {
                    trust.scroll = trust.scroll.saturating_add(1);
                }
                return Action::None;
            }
            KeyCode::PageUp => {
                let step = app.page_height.saturating_sub(4).max(1);
                if let Some(trust) = app.trust.as_mut() {
                    trust.scroll = trust.scroll.saturating_sub(step);
                }
                return Action::None;
            }
            KeyCode::PageDown => {
                let step = app.page_height.saturating_sub(4).max(1);
                if let Some(trust) = app.trust.as_mut() {
                    trust.scroll = trust.scroll.saturating_add(step);
                }
                return Action::None;
            }
            _ => {}
        }
        let literal = match key.code {
            KeyCode::Char(ch) if !ctrl && !alt => Some(ch),
            _ => None,
        };
        if let Some(ch) = literal {
            match ch.to_ascii_lowercase() {
                's' => return Action::ResolveTrust(TrustAnswer::Session),
                'y' => return Action::ResolveTrust(TrustAnswer::Trust),
                'n' => return Action::ResolveTrust(TrustAnswer::Skip),
                _ => {}
            }
        }
        return match key.code {
            KeyCode::Enter => {
                let answer = app
                    .trust
                    .as_ref()
                    .map(|trust| trust.selection)
                    .unwrap_or(TrustAnswer::Skip);
                Action::ResolveTrust(answer)
            }
            KeyCode::Esc => Action::ResolveTrust(TrustAnswer::Skip),
            KeyCode::Left => {
                if let Some(trust) = app.trust.as_mut() {
                    trust.selection = trust.selection.moved(-1);
                }
                Action::None
            }
            KeyCode::Right => {
                if let Some(trust) = app.trust.as_mut() {
                    trust.selection = trust.selection.moved(1);
                }
                Action::None
            }
            _ => Action::None,
        };
    }

    if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
        return handle_ctrl_c(app);
    }

    // 全局快捷键：Ctrl+P 暂停/继续、Ctrl+R 回滚、Ctrl+N 新建、Ctrl+L 会话列表、Ctrl+D 删除。
    if ctrl {
        match key.code {
            KeyCode::Char('p') | KeyCode::Char('P') => return Action::Pause,
            KeyCode::Char('r') | KeyCode::Char('R') => return Action::Rollback,
            KeyCode::Char('n') | KeyCode::Char('N') => return Action::NewSession,
            KeyCode::Char('l') | KeyCode::Char('L') => {
                if app.page.is_some() {
                    app.status.notice("Close the current page first");
                    return Action::None;
                }
                app.menu = Some(Menu::Session {
                    state: Default::default(),
                    items: Vec::new(),
                });
                return Action::RefreshSessions;
            }
            KeyCode::Char('d') | KeyCode::Char('D') => {
                if app
                    .delete_armed_until
                    .is_some_and(|until| Instant::now() < until)
                {
                    app.delete_armed_until = None;
                    return Action::DeleteSession;
                }
                app.delete_armed_until = Some(Instant::now() + std::time::Duration::from_secs(2));
                app.status
                    .notice("Ctrl+D: press again to delete the current session");
                return Action::None;
            }
            _ => {}
        }
    }

    // 全局热键：任何面板下都先于其它分支处理，循环 ask → auto → yolo。
    if shift && key.code == KeyCode::BackTab {
        let mode = app.cycle_approval();
        app.status
            .notice(format!("Approval mode: {}", app.approval_badge()));
        return Action::SetApproval(mode);
    }

    // 整屏页是模态视图：先于审批、菜单与对话流。
    if app.page.is_some() {
        return handle_page_input(app, key);
    }

    if app.approval.is_some() {
        return handle_approval_key(app, key);
    }
    if app.question.is_some() {
        return handle_question_key(app, key);
    }
    if app.menu.is_some() {
        let action = handle_menu_key(app, key);
        if !matches!(action, Action::None) {
            return action;
        }
        if app.menu.is_none() {
            return Action::None;
        }
    }

    handle_transcript_input(app, key, ctrl, alt, shift)
}

fn handle_ctrl_c(app: &mut App) -> Action {
    let now = Instant::now();
    let armed = app.exit_armed_until.is_some_and(|until| now < until);
    if app.running {
        if armed {
            return Action::Quit;
        }
        app.exit_armed_until = Some(now + std::time::Duration::from_secs(2));
        app.status.set(crate::app::copy::STOPPING, None);
        return Action::Abort;
    }
    if app.review_running {
        if armed {
            return Action::Quit;
        }
        app.exit_armed_until = Some(now + std::time::Duration::from_secs(2));
        app.status.notice(crate::app::copy::CANCELLING_REVIEW);
        return Action::CancelReview;
    }
    if app.page.is_some() {
        if armed {
            return Action::Quit;
        }
        app.page = None;
        app.exit_armed_until = Some(now + std::time::Duration::from_secs(2));
        return Action::None;
    }
    if !app.input.text.is_empty() || !app.pending_images.is_empty() {
        app.input.clear();
        app.clear_attachments();
        app.exit_armed_until = None;
        app.status.notice(CLEARED);
        return Action::None;
    }
    if armed {
        return Action::Quit;
    }
    app.exit_armed_until = Some(now + std::time::Duration::from_secs(2));
    app.status.notice("Ctrl+C: press again to exit");
    Action::None
}

fn handle_page_input(app: &mut App, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let page_kind = app.page.as_ref().map(PageState::kind);
    if page_kind == Some(crate::app::state::PageKind::Mcps) {
        match key.code {
            KeyCode::Up => {
                if let Some(PageState::Mcps { cursor, .. }) = app.page.as_mut() {
                    *cursor = cursor.saturating_sub(1);
                }
                return Action::None;
            }
            KeyCode::Down => {
                if let Some(PageState::Mcps { cursor, entries }) = app.page.as_mut()
                    && *cursor + 1 < entries.len()
                {
                    *cursor += 1;
                }
                return Action::None;
            }
            KeyCode::Char('r') => {
                if let Some(PageState::Mcps { entries, cursor }) = app.page.as_ref()
                    && let Some(entry) = entries.get(*cursor)
                {
                    let name = entry.split_whitespace().next().unwrap_or("").to_owned();
                    if !name.is_empty() {
                        return Action::McpReconnect(name);
                    }
                }
                return Action::None;
            }
            KeyCode::Char('h') => return Action::McpHealthCheck,
            KeyCode::Esc => {
                app.page = None;
                return Action::None;
            }
            _ => {}
        }
    }
    if page_kind == Some(crate::app::state::PageKind::Plan) {
        match key.code {
            KeyCode::Char('a') => {
                app.page = None;
                return Action::PlanApprove;
            }
            KeyCode::Char('r') => {
                app.page = None;
                return Action::PlanRevise(crate::app::copy::REVISE_PLAN_PREFIX.to_owned());
            }
            KeyCode::Char('q') => {
                app.page = None;
                return Action::PlanToggle(false);
            }
            _ => {}
        }
    }
    if page_kind == Some(crate::app::state::PageKind::Spec) {
        match key.code {
            KeyCode::Char('a') => {
                app.page = None;
                return Action::SpecApprove;
            }
            KeyCode::Char('r') => {
                app.page = None;
                return Action::SpecRevise(crate::app::copy::REVISE_SPEC_PREFIX.to_owned());
            }
            KeyCode::Char('q') => {
                app.page = None;
                return Action::SpecLeave;
            }
            _ => {}
        }
    }
    match key.code {
        KeyCode::Esc => {
            app.page = None;
            Action::None
        }
        KeyCode::Up | KeyCode::Char('k') if !ctrl => {
            if let Some(scroll) = app.page.as_mut().and_then(PageState::scroll_mut) {
                *scroll = scroll.saturating_sub(1);
            }
            Action::None
        }
        KeyCode::Down | KeyCode::Char('j') if !ctrl => {
            if let Some(scroll) = app.page.as_mut().and_then(PageState::scroll_mut) {
                *scroll += 1;
            }
            Action::None
        }
        KeyCode::PageUp => {
            if let Some(scroll) = app.page.as_mut().and_then(PageState::scroll_mut) {
                *scroll = scroll.saturating_sub(app.page_height.max(1));
            }
            Action::None
        }
        KeyCode::PageDown => {
            if let Some(scroll) = app.page.as_mut().and_then(PageState::scroll_mut) {
                *scroll += app.page_height.max(1);
            }
            Action::None
        }
        _ => Action::None,
    }
}

fn handle_approval_key(app: &mut App, key: KeyEvent) -> Action {
    let Some(prompt) = app.approval.as_ref() else {
        return Action::None;
    };
    let can_always = prompt.can_always();
    let selection = prompt.selection;
    match key.code {
        KeyCode::Left | KeyCode::Char('h') => {
            if let Some(prompt) = app.approval.as_mut() {
                prompt.selection = prompt.selection.saturating_sub(1);
            }
            Action::None
        }
        KeyCode::Right | KeyCode::Char('l') => {
            if let Some(prompt) = app.approval.as_mut() {
                prompt.selection = (prompt.selection + 1).min(prompt.action_count() - 1);
            }
            Action::None
        }
        KeyCode::Char('y') | KeyCode::Char('Y') => {
            resolve_approval_action(app, ApprovalDecision::Allow)
        }
        KeyCode::Char('a') | KeyCode::Char('A') => {
            if can_always {
                resolve_approval_action(app, ApprovalDecision::AllowSession)
            } else {
                Action::None
            }
        }
        KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
            resolve_approval_action(app, ApprovalDecision::Deny)
        }
        KeyCode::Char('d') | KeyCode::Char('D') => {
            if let Some(prompt) = app.approval.as_mut() {
                prompt.expanded = !prompt.expanded;
                if !prompt.expanded {
                    prompt.scroll = 0;
                }
            }
            Action::None
        }
        KeyCode::Up => {
            if let Some(prompt) = app.approval.as_mut()
                && prompt.expanded
            {
                prompt.scroll = prompt.scroll.saturating_sub(1);
            }
            Action::None
        }
        KeyCode::Down => {
            if let Some(prompt) = app.approval.as_mut()
                && prompt.expanded
            {
                prompt.scroll += 1;
            }
            Action::None
        }
        KeyCode::PageUp => {
            if let Some(prompt) = app.approval.as_mut()
                && prompt.expanded
            {
                prompt.scroll = prompt.scroll.saturating_sub(10);
            }
            Action::None
        }
        KeyCode::PageDown => {
            if let Some(prompt) = app.approval.as_mut()
                && prompt.expanded
            {
                prompt.scroll += 10;
            }
            Action::None
        }
        KeyCode::Enter => match selection {
            0 => resolve_approval_action(app, ApprovalDecision::Allow),
            1 if can_always => resolve_approval_action(app, ApprovalDecision::AllowSession),
            _ => resolve_approval_action(app, ApprovalDecision::Deny),
        },
        _ => Action::None,
    }
}

fn resolve_approval_action(app: &mut App, decision: ApprovalDecision) -> Action {
    app.approval = None;
    app.pending_approval_resolution = Some(decision);
    Action::ResolveApproval(decision)
}

fn finish_question(app: &mut App, outcome: QuestionOutcome) -> Action {
    app.pending_question = app.question.take();
    app.pending_question_resolution = Some(outcome);
    Action::ResolveQuestion(outcome)
}

fn handle_question_key(app: &mut App, key: KeyEvent) -> Action {
    let Some(state) = app.question.as_ref() else {
        return Action::None;
    };
    let total_questions = state.request.questions.len();
    let current_index = state.index;
    let editing = state.editing;
    let selection = state.selection;
    let total_options = state
        .question()
        .map(|question| question.options.len() + 1)
        .unwrap_or(1);
    match key.code {
        KeyCode::Esc => {
            if editing {
                if let Some(state) = app.question.as_mut() {
                    state.editing = false;
                }
                return Action::None;
            }
            return finish_question(app, QuestionOutcome::Declined);
        }
        KeyCode::Up if !editing => {
            if let Some(state) = app.question.as_mut() {
                state.selection = if state.selection == 0 {
                    total_options - 1
                } else {
                    state.selection - 1
                };
            }
        }
        KeyCode::Down if !editing => {
            if let Some(state) = app.question.as_mut() {
                state.selection = (state.selection + 1) % total_options;
            }
        }
        KeyCode::Left | KeyCode::Right if !editing => {
            let delta = if key.code == KeyCode::Left {
                -1isize
            } else {
                1
            };
            if let Some(state) = app.question.as_mut() {
                state.selection =
                    (state.selection as isize + delta).rem_euclid(total_options as isize) as usize;
            }
        }
        KeyCode::Char(' ') if !editing => {
            let other_index = total_options - 1;
            if selection == other_index {
                if let Some(state) = app.question.as_mut() {
                    state.editing = true;
                }
            } else {
                let question = app
                    .question
                    .as_ref()
                    .and_then(|state| state.question())
                    .cloned();
                if let Some(question) = question
                    && let Some(option) = question.options.get(selection)
                {
                    let label = option.label.clone();
                    if let Some(state) = app.question.as_mut() {
                        if question.multi_select {
                            state.toggle_selection(&label);
                        } else if let Some(draft) = state.draft_mut() {
                            draft.selected = vec![label];
                        }
                    }
                }
            }
        }
        KeyCode::Enter if editing => {
            if let Some(state) = app.question.as_mut() {
                state.editing = false;
            }
        }
        KeyCode::Backspace if editing => {
            if let Some(draft) = app.question.as_mut().and_then(|state| state.draft_mut()) {
                draft.custom.pop();
            }
        }
        KeyCode::Char(ch) if editing && !key.modifiers.contains(KeyModifiers::CONTROL) => {
            if let Some(draft) = app.question.as_mut().and_then(|state| state.draft_mut()) {
                draft.custom.push(ch);
            }
        }
        KeyCode::Char('o') | KeyCode::Char('O') if !editing => {
            if let Some(state) = app.question.as_mut() {
                state.selection = total_options - 1;
                state.editing = true;
            }
        }
        KeyCode::Char('s') | KeyCode::Char('S') if !editing => {
            if current_index + 1 < total_questions
                && let Some(state) = app.question.as_mut()
            {
                state.index += 1;
                state.selection = 0;
            }
        }
        KeyCode::Char(ch) if !editing && ch.is_ascii_digit() => {
            let number = ch.to_digit(10).unwrap_or(0) as usize;
            if number > 0 && number <= total_options {
                let option_index = number - 1;
                if option_index == total_options - 1 {
                    if let Some(state) = app.question.as_mut() {
                        state.selection = option_index;
                        state.editing = true;
                    }
                } else {
                    let question = app
                        .question
                        .as_ref()
                        .and_then(|state| state.question())
                        .cloned();
                    if let Some(question) = question
                        && let Some(option) = question.options.get(option_index)
                    {
                        let label = option.label.clone();
                        if let Some(state) = app.question.as_mut() {
                            state.selection = option_index;
                            if question.multi_select {
                                state.toggle_selection(&label);
                            } else if let Some(draft) = state.draft_mut() {
                                draft.selected = vec![label];
                            }
                        }
                    }
                }
            }
        }
        KeyCode::Tab if !editing => {
            if key.modifiers.contains(KeyModifiers::SHIFT) {
                if current_index > 0
                    && let Some(state) = app.question.as_mut()
                {
                    state.index -= 1;
                    state.selection = 0;
                }
            } else if current_index + 1 < total_questions {
                if let Some(state) = app.question.as_mut() {
                    state.index += 1;
                    state.selection = 0;
                }
            } else {
                return finish_question(app, QuestionOutcome::Answered);
            }
        }
        KeyCode::Enter if !editing => {
            if current_index + 1 < total_questions {
                if let Some(state) = app.question.as_mut() {
                    state.index += 1;
                    state.selection = 0;
                }
            } else if app
                .question
                .as_ref()
                .is_some_and(|state| state.answered(state.index))
            {
                return finish_question(app, QuestionOutcome::Answered);
            }
        }
        _ => {}
    }
    Action::None
}

fn menu_move(menu: &mut Menu, delta: isize) {
    menu.move_selection(delta);
}

fn known_command(name: &str) -> bool {
    matches!(
        name,
        "model"
            | "effort"
            | "plan"
            | "spec"
            | "session"
            | "review"
            | "compact"
            | "undo"
            | "export"
            | "skills"
            | "mcps"
            | "help"
    )
}

/// 路由内置斜杠命令。返回 `None` 时命令已在本地处理或给出了提示。
fn route_command(app: &mut App, name: &str, args: &str) -> Action {
    let args = args.trim();
    if !known_command(name) {
        app.menu = None;
        app.status
            .notice(crate::app::copy::unknown_command(&format!("/{name}")));
        return Action::None;
    }
    // 一轮进行中只放行不碰对话的命令；输入保持原样便于修改。
    if app.running && !matches!(name, "help" | "model" | "effort") {
        app.menu = None;
        app.status
            .notice(crate::app::copy::wait_for_turn(&format!("/{name}")));
        return Action::None;
    }
    app.menu = None;
    match name {
        "help" => {
            app.input.take();
            app.page = Some(PageState::Help);
            Action::None
        }
        "skills" => {
            app.input.take();
            Action::SkillsPage
        }
        "mcps" => {
            app.input.take();
            Action::McpsPage
        }
        "model" => {
            if args.is_empty() {
                app.input.text = "/model ".to_owned();
                app.input.cursor = app.input.char_count();
                Action::ModelCommand(String::new())
            } else {
                app.input.take();
                Action::ModelCommand(args.to_owned())
            }
        }
        "effort" => {
            if args.is_empty() {
                app.input.text = "/effort ".to_owned();
                app.input.cursor = app.input.char_count();
                Action::EffortCommand(String::new())
            } else {
                app.input.take();
                Action::EffortCommand(args.to_owned())
            }
        }
        "session" => {
            if args.is_empty() {
                app.input.text = "/session ".to_owned();
                app.input.cursor = app.input.char_count();
                Action::RefreshSessions
            } else {
                app.input.take();
                Action::SwitchSession(args.to_owned())
            }
        }
        "plan" => {
            app.input.take();
            Action::PlanCommand(args.to_owned())
        }
        "spec" => {
            app.input.take();
            Action::SpecCommand(args.to_owned())
        }
        "compact" => {
            app.input.take();
            Action::Compact
        }
        "review" => {
            app.input.take();
            Action::Review
        }
        "undo" => {
            app.input.take();
            Action::UndoCheckpoint
        }
        "export" => {
            app.input.take();
            Action::Export(args.to_owned())
        }
        _ => Action::None,
    }
}

fn handle_menu_key(app: &mut App, key: KeyEvent) -> Action {
    let Some(menu) = app.menu.as_ref() else {
        return Action::None;
    };
    let is_command = matches!(menu, Menu::Command { .. });
    let is_inline = matches!(menu, Menu::File { .. } | Menu::Skill { .. });
    if let Some(Menu::Session { items, .. }) = app.menu.as_ref()
        && key.code == KeyCode::Char('f')
        && !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT)
    {
        let selected = app
            .menu
            .as_ref()
            .map(|menu| menu.state().selected)
            .unwrap_or(0);
        if let Some(item) = items.get(selected) {
            let id = item.id.clone();
            app.menu = None;
            app.input.take();
            return Action::ForkSession(id);
        }
    }
    match key.code {
        KeyCode::Esc => {
            app.menu = None;
            return Action::None;
        }
        KeyCode::Up => {
            if let Some(menu) = app.menu.as_mut() {
                menu_move(menu, -1);
            }
            return Action::None;
        }
        KeyCode::Down => {
            if let Some(menu) = app.menu.as_mut() {
                menu_move(menu, 1);
            }
            return Action::None;
        }
        KeyCode::Enter => {
            if is_command {
                if let Some(Menu::Command { items, .. }) = app.menu.clone() {
                    let selected = app
                        .menu
                        .as_ref()
                        .map(|menu| menu.state().selected)
                        .unwrap_or(0);
                    if let Some(item) = items.get(selected) {
                        app.input.text = format!("/{} ", item.name);
                        app.input.cursor = app.input.char_count();
                        return route_command(app, &item.name, "");
                    }
                }
                return Action::None;
            }
            return complete_menu_selection(app, true);
        }
        KeyCode::Tab => return complete_menu_selection(app, false),
        _ => {}
    }
    if is_command || is_inline {
        // 继续输入时菜单跟随过滤；不拦截文字输入。
        return Action::None;
    }
    Action::None
}

pub fn complete_menu_selection(app: &mut App, confirm: bool) -> Action {
    let Some(menu) = app.menu.clone() else {
        return Action::None;
    };
    let selected = menu.state().selected;
    match menu {
        Menu::Command { items, .. } => {
            let Some(item) = items.get(selected) else {
                return Action::None;
            };
            app.input.text = format!("/{} ", item.name);
            app.input.cursor = app.input.char_count();
            app.menu = None;
            if confirm {
                return route_command(app, &item.name, "");
            }
            if item.name == "model" {
                app.menu = Some(Menu::Model {
                    state: Default::default(),
                    items: Vec::new(),
                });
                return Action::RefreshModels;
            }
            if item.name == "effort" {
                return Action::OpenEffortMenu;
            }
            if item.name == "session" {
                app.menu = Some(Menu::Session {
                    state: Default::default(),
                    items: Vec::new(),
                });
                return Action::RefreshSessions;
            }
            Action::None
        }
        Menu::Model { items, .. } => {
            if confirm {
                let Some(item) = items.get(selected).cloned() else {
                    return Action::None;
                };
                app.menu = None;
                app.input.take();
                Action::SelectModel {
                    provider: item.provider,
                    model: item.model,
                }
            } else {
                let Some(item) = items.get(selected) else {
                    return Action::None;
                };
                let text = format!("/model {}/{}", item.provider, item.model);
                app.input.text = text;
                app.input.cursor = app.input.char_count();
                app.menu = None;
                Action::None
            }
        }
        Menu::Effort { items, .. } => {
            if confirm {
                let Some(level) = items.get(selected).cloned() else {
                    return Action::None;
                };
                app.menu = None;
                app.input.take();
                Action::SelectEffort(level)
            } else {
                let Some(level) = items.get(selected) else {
                    return Action::None;
                };
                let text = format!("/effort {level}");
                app.input.text = text;
                app.input.cursor = app.input.char_count();
                app.menu = None;
                Action::None
            }
        }
        Menu::Session { items, .. } => {
            if confirm {
                let Some(item) = items.get(selected).cloned() else {
                    return Action::None;
                };
                app.menu = None;
                app.input.take();
                if item.current {
                    return Action::None;
                }
                Action::SwitchSession(item.id)
            } else {
                let Some(item) = items.get(selected) else {
                    return Action::None;
                };
                let text = format!("/session {}", item.id);
                app.input.text = text;
                app.input.cursor = app.input.char_count();
                app.menu = None;
                Action::None
            }
        }
        Menu::File { items, token, .. } => {
            let Some(path) = items.get(selected).cloned() else {
                return Action::None;
            };
            let chars: Vec<char> = app.input.text.chars().collect();
            let start = token.start.min(chars.len());
            let end = token.end.min(chars.len());
            let before: String = chars[..start].iter().collect();
            let after: String = chars[end..].iter().collect();
            let reference = format_file_reference(&path);
            app.input.text = format!("{before}{reference}{after}");
            app.input.cursor = before.chars().count() + reference.chars().count();
            app.menu = None;
            Action::RefreshFiles
        }
        Menu::Skill { items, token, .. } => {
            let Some(skill) = items.get(selected).cloned() else {
                return Action::None;
            };
            let chars: Vec<char> = app.input.text.chars().collect();
            let start = token.start.min(chars.len());
            let end = token.end.min(chars.len());
            let before: String = chars[..start].iter().collect();
            let after: String = chars[end..].iter().collect();
            let reference = format!("${}", skill.name);
            app.input.text = format!("{before}{reference}{after}");
            app.input.cursor = before.chars().count() + reference.chars().count();
            app.menu = None;
            Action::None
        }
    }
}

fn refresh_inline_menu(app: &mut App) {
    let text = app.input.text.clone();
    let cursor = app.input.cursor;
    if text.starts_with('/') && !text.contains('\n') && !text.contains(' ') {
        let items = filter_commands(&text);
        if items.is_empty() {
            app.menu = None;
        } else {
            app.menu = Some(Menu::Command {
                state: Default::default(),
                items,
            });
        }
        return;
    }
    if let Some(token) = find_skill_token(&text, cursor) {
        let items = filter_skills(&app.skills, &token.query, 100);
        app.menu = Some(Menu::Skill {
            state: Default::default(),
            items,
            token,
        });
        return;
    }
    if let Some(token) = find_at_token(&text, cursor) {
        let items = filter_files(&app.workspace_files, &token.query, 200);
        app.menu = Some(Menu::File {
            state: Default::default(),
            items,
            token,
        });
        return;
    }
    app.menu = None;
}

fn handle_transcript_input(
    app: &mut App,
    key: KeyEvent,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> Action {
    // 输入态：菜单打开时先处理 Tab 补全与 Esc 关闭，再处理编辑。
    if let KeyCode::Tab = key.code
        && app.menu.is_some()
    {
        return complete_menu_selection(app, false);
    }
    if let KeyCode::Esc = key.code {
        if app.selection.is_some() {
            app.selection = None;
            app.dragging_scrollbar = false;
            app.drag_mouse_row = None;
            app.drag_mouse_col = None;
            return Action::None;
        }
        if app.menu.is_some() {
            app.menu = None;
            return Action::None;
        }
        if app.running {
            return Action::Abort;
        }
        if !app.input.text.is_empty() {
            if app.input.esc_clear_armed {
                app.input.clear();
                app.status.notice(CLEARED);
                return Action::None;
            }
            app.input.esc_clear_armed = true;
            app.status.notice(CLEAR_ARMED);
            return Action::None;
        }
        return Action::None;
    }

    match key.code {
        KeyCode::Char('u') | KeyCode::Char('U') if ctrl => {
            app.input.clear();
            app.status.notice("Input cleared");
            return Action::None;
        }
        KeyCode::Char('z') | KeyCode::Char('Z') if ctrl => {
            if app.input.restore_cleared() || app.input.undo() {
                app.status.notice(RESTORED);
            }
            return Action::None;
        }
        KeyCode::Char('e') | KeyCode::Char('E') if ctrl => {
            if toggle_last_expandable(&mut app.turns) {
                app.follow = true;
            }
            return Action::None;
        }
        KeyCode::Char('g') | KeyCode::Char('G') if ctrl => {
            open_latest_viewer(app);
            return Action::None;
        }
        KeyCode::Char('v') | KeyCode::Char('V') if ctrl => {
            app.status.notice("Reading clipboard…");
            return Action::ReadClipboard;
        }
        KeyCode::Enter if alt || shift => {
            app.input.insert("\n");
            refresh_inline_menu(app);
            return Action::None;
        }
        KeyCode::Enter => {
            if app.review_running {
                app.status.notice(crate::app::copy::REVIEW_RUNNING_CANCEL);
                return Action::None;
            }
            if app.image_loading {
                app.status.notice(crate::app::copy::IMAGE_STILL_READING);
                return Action::None;
            }
            let raw = app.input.text.clone();
            let prompt = raw.trim().to_owned();
            if prompt.is_empty() {
                return Action::None;
            }
            app.input.esc_clear_armed = false;
            if let Some(rest) = prompt.strip_prefix('/') {
                let mut parts = rest.splitn(2, char::is_whitespace);
                let name = parts.next().unwrap_or("").to_owned();
                let args = parts.next().unwrap_or("").trim().to_owned();
                if name.is_empty() {
                    return Action::None;
                }
                return route_command(app, &name, &args);
            }
            let expanded = app.paste_store.expand(&prompt);
            let images = app.images_for_prompt(&raw);
            let _ = app.input.take();
            app.clear_attachments();
            app.menu = None;
            if app.running {
                app.input.record_history(&expanded);
                let count = {
                    app.queued.push(crate::app::state::QueuedMessage {
                        text: expanded,
                        images,
                    });
                    app.queued.len()
                };
                if count > crate::app::copy::QUEUE_MAX_VISIBLE {
                    app.status.notice(format!(
                        "{} messages queued · showing the first {}",
                        count,
                        crate::app::copy::QUEUE_MAX_VISIBLE
                    ));
                }
                refresh_inline_menu(app);
                return Action::None;
            }
            app.input.record_history(&expanded);
            refresh_inline_menu(app);
            return Action::Submit {
                prompt: expanded,
                images,
                queue: false,
            };
        }
        KeyCode::Backspace => {
            app.input.backspace();
            refresh_inline_menu(app);
        }
        KeyCode::Delete => {
            app.input.delete();
            refresh_inline_menu(app);
        }
        KeyCode::Left => app.input.move_left(),
        KeyCode::Right => app.input.move_right(),
        KeyCode::Home => app.input.home(),
        KeyCode::End => app.input.end(),
        KeyCode::Up if alt => {
            if let Some(last) = app.queued.pop() {
                app.input.text = last.text;
                app.input.cursor = app.input.char_count();
                refresh_inline_menu(app);
            }
        }
        KeyCode::Down if alt => {
            app.queued.pop();
        }
        KeyCode::Up => {
            if !app.input.history_up() {
                scroll_transcript(app, -1);
            }
        }
        KeyCode::Down => {
            if !app.input.history_down() {
                scroll_transcript(app, 1);
            }
        }
        KeyCode::PageUp => scroll_transcript(app, -(app.page_height.max(1) as isize)),
        KeyCode::PageDown => scroll_transcript(app, app.page_height.max(1) as isize),
        KeyCode::Char(ch) if !ctrl && !alt => {
            app.input.insert(&ch.to_string());
            refresh_inline_menu(app);
        }
        _ => {}
    }
    Action::None
}

fn scroll_transcript(app: &mut App, delta: isize) {
    let max_scroll = app.transcript_visible_text(app.transcript_width).len();
    let current = app.scroll_top as isize;
    let next = (current + delta).clamp(0, max_scroll as isize) as usize;
    app.scroll_top = next;
    app.follow = next == max_scroll;
}

fn open_latest_viewer(app: &mut App) {
    let mut found: Option<(String, String)> = None;
    for turn in app.turns.iter().rev() {
        for line in turn.response.iter().rev() {
            match line {
                TranscriptLine::Thinking(block) if !block.text().trim().is_empty() => {
                    found = Some(("Thinking".to_owned(), block.text()));
                    break;
                }
                TranscriptLine::Tool(tool) => {
                    if let Some(detail) = tool.result.clone().or_else(|| tool.full_detail.clone()) {
                        found = Some((format!("{} output", tool.name), detail));
                        break;
                    }
                }
                TranscriptLine::ToolGroup { members, .. } => {
                    if let Some(tool) = members.last()
                        && let Some(detail) =
                            tool.result.clone().or_else(|| tool.full_detail.clone())
                    {
                        found = Some((format!("{} output", tool.name), detail));
                        break;
                    }
                }
                _ => {}
            }
        }
        if found.is_some() {
            break;
        }
    }
    match found {
        Some((title, text)) => {
            app.page = Some(PageState::Viewer(crate::app::state::Viewer {
                title,
                text,
                scroll: 0,
            }));
        }
        None => app.status.notice(crate::app::copy::NOTHING_TO_VIEW),
    }
}

/// 供菜单补全：输入变化后刷新触发菜单。
pub fn refresh_menu_after_input(app: &mut App) {
    refresh_inline_menu(app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventKind;
    use std::path::PathBuf;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        }
    }

    #[test]
    fn undo_restores_cleared_draft() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.input.insert("hello");
        app.input.clear();
        assert!(app.input.text.is_empty());
        let action = handle_transcript_input(&mut app, key(KeyCode::Esc), false, false, false);
        // Esc on empty with nothing armed is a no-op.
        assert!(matches!(action, Action::None));
        assert!(app.input.restore_cleared());
        assert_eq!(app.input.text, "hello");
    }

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
}
