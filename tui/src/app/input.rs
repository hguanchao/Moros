//! 键盘分派：固定顺序对齐原 `app/input/dispatch.ts`。

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use moros_core::events::QuestionOutcome;
use moros_core::harness::ApprovalDecision;

use crate::app::copy::{CLEAR_ARMED, CLEARED, RESTORED};
use crate::app::menus::{
    Menu, MenuListState, filter_commands, filter_files, filter_skills, find_at_token,
    find_skill_token, format_file_reference, is_image_path,
};
use crate::app::state::{App, PageState};
use crate::app::transcript::{TranscriptLine, toggle_last_expandable};

#[derive(Debug, Clone)]
pub enum Action {
    None,
    Quit,
    Submit {
        prompt: String,
        images: Vec<crate::app::paste::PendingImage>,
        queue: bool,
    },
    ReadClipboard,
    DrainQueue,
    AttachImage {
        source: String,
        at: usize,
    },
    CancelReview,
    Review(String),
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
    PluginCommand {
        name: String,
        args: String,
    },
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
        if matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Tab) {
            return Action::None;
        }
        if key.code == KeyCode::Enter
            && !matches!(
                app.menu,
                Some(Menu::Command { .. } | Menu::File { .. } | Menu::Skill { .. })
            )
        {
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
        app.status.set(
            crate::app::copy::CANCELLING_REVIEW,
            Some(crate::app::state::StatusTone::Notice),
        );
        return Action::CancelReview;
    }
    if app.page.is_some() {
        if armed {
            return Action::Quit;
        }
        app.page = None;
        app.page_scroll = 0;
        app.exit_armed_until = Some(now + std::time::Duration::from_secs(2));
        return Action::None;
    }
    if !app.input.text.is_empty() || !app.pending_images.is_empty() {
        app.clear_draft();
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

fn close_page(app: &mut App) {
    app.page = None;
    app.page_scroll = 0;
}

fn close_page_and_resume_queue(app: &mut App) {
    close_page(app);
    if !app.running {
        let _ = app.start_next_queued();
    }
}

fn page_visible_rows(app: &App) -> usize {
    // 底部动作条占 1 行、页标题占 1 行，其余为正文可视行。
    let height = app.layout.borrow().height;
    height.saturating_sub(2).max(1)
}

/// 整屏页通用滚动：所有页面共用 page_scroll，夹紧到 [0, 正文总行数 - 可视行数]。
pub(crate) fn scroll_page_by(app: &mut App, delta: isize) {
    let (width, rows) = {
        let layout = app.layout.borrow();
        (
            layout.width.saturating_sub(1).max(1),
            layout.height.saturating_sub(2).max(1),
        )
    };
    let total = crate::ui::page_total_lines(app, width);
    let max_scroll = total.saturating_sub(rows);
    app.page_scroll = (app.page_scroll as isize + delta).clamp(0, max_scroll as isize) as usize;
}
const MCP_ACTION_HEIGHT: usize = 2;

fn move_mcp_cursor(app: &mut App, delta: isize) {
    let len = match app.page.as_ref() {
        Some(PageState::Mcps { servers, .. }) => servers.len(),
        _ => return,
    };
    if len == 0 {
        return;
    }
    let max = (len - 1) as isize;
    app.mcp_cursor = (app.mcp_cursor as isize + delta).clamp(0, max) as usize;
    let (width, height) = {
        let layout = app.layout.borrow();
        (layout.width.saturating_sub(1).max(1), layout.height)
    };
    let Some(selected_line) = crate::ui::page_selected_line(app, width) else {
        return;
    };
    let visible_rows = height.saturating_sub(MCP_ACTION_HEIGHT).max(1);
    if selected_line < app.page_scroll {
        app.page_scroll = selected_line;
    } else if selected_line >= app.page_scroll + visible_rows {
        app.page_scroll = selected_line + 1 - visible_rows;
    }
}

fn handle_page_input(app: &mut App, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let page_kind = app.page.as_ref().map(PageState::kind);
    if page_kind == Some(crate::app::state::PageKind::Mcps) {
        match key.code {
            KeyCode::Up => {
                move_mcp_cursor(app, -1);
                return Action::None;
            }
            KeyCode::Down => {
                move_mcp_cursor(app, 1);
                return Action::None;
            }
            KeyCode::Char('r') => {
                if let Some(name) = crate::app::mcp::selected_server_name(app)
                    && !name.is_empty()
                {
                    return Action::McpReconnect(name);
                }
                return Action::None;
            }
            KeyCode::Char('h') => return Action::McpHealthCheck,
            KeyCode::Esc => {
                close_page(app);
                return Action::None;
            }
            _ => {}
        }
    }
    if page_kind == Some(crate::app::state::PageKind::Plan) {
        match key.code {
            KeyCode::Char('a') => {
                close_page(app);
                if app.running {
                    app.status.notice(crate::app::copy::PLAN_APPROVE_WHILE_TURN);
                    return Action::None;
                }
                return Action::PlanApprove;
            }
            KeyCode::Char('r') => {
                close_page(app);
                if app.running {
                    app.status
                        .notice(crate::app::copy::wait_for_turn("Plan mode"));
                    return Action::None;
                }
                return Action::PlanRevise(crate::app::copy::REVISE_PLAN_PREFIX.to_owned());
            }
            KeyCode::Char('q') => {
                if app.running {
                    close_page(app);
                    app.status
                        .notice(crate::app::copy::wait_for_turn("Plan mode"));
                    return Action::None;
                }
                close_page_and_resume_queue(app);
                return Action::PlanToggle(false);
            }
            _ => {}
        }
    }
    if page_kind == Some(crate::app::state::PageKind::Spec) {
        match key.code {
            KeyCode::Char('a') => {
                close_page(app);
                if app.running {
                    app.status.notice(crate::app::copy::SPEC_APPROVE_WHILE_TURN);
                    return Action::None;
                }
                return Action::SpecApprove;
            }
            KeyCode::Char('r') => {
                close_page(app);
                if app.running {
                    app.status
                        .notice(crate::app::copy::wait_for_turn("Spec mode"));
                    return Action::None;
                }
                return Action::SpecRevise(crate::app::copy::REVISE_SPEC_PREFIX.to_owned());
            }
            KeyCode::Char('q') => {
                if app.running {
                    close_page(app);
                    app.status
                        .notice(crate::app::copy::wait_for_turn("Spec mode"));
                    return Action::None;
                }
                close_page_and_resume_queue(app);
                return Action::SpecLeave;
            }
            _ => {}
        }
    }
    match key.code {
        KeyCode::Esc => {
            if matches!(
                page_kind,
                Some(crate::app::state::PageKind::Plan | crate::app::state::PageKind::Spec)
            ) {
                close_page_and_resume_queue(app);
            } else {
                close_page(app);
            }
            Action::None
        }
        KeyCode::Up | KeyCode::Char('k') if !ctrl => {
            scroll_page_by(app, -1);
            Action::None
        }
        KeyCode::Down | KeyCode::Char('j') if !ctrl => {
            scroll_page_by(app, 1);
            Action::None
        }
        KeyCode::PageUp => {
            let rows = page_visible_rows(app) as isize;
            scroll_page_by(app, -rows);
            Action::None
        }
        KeyCode::PageDown => {
            let rows = page_visible_rows(app) as isize;
            scroll_page_by(app, rows);
            Action::None
        }
        _ => Action::None,
    }
}

/// 审批详情滚动：按当前终端几何夹紧到 [0, 总预览行数 - 可视行数]。
pub(crate) fn scroll_approval_preview(app: &mut App, delta: isize) {
    let (width, height) = {
        let layout = app.layout.borrow();
        (layout.width, layout.height)
    };
    let Some(prompt) = app.approval.as_mut() else {
        return;
    };
    let limit = crate::ui::approval_preview_scroll_limit(prompt, width, height);
    prompt.scroll = (prompt.scroll as isize + delta).clamp(0, limit as isize) as usize;
}

fn handle_approval_key(app: &mut App, key: KeyEvent) -> Action {
    let Some(prompt) = app.approval.as_ref() else {
        return Action::None;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let plain = !ctrl && !alt;
    let (width, height, main_height) = {
        let layout = app.layout.borrow();
        (layout.width, layout.height, layout.main_height.max(1))
    };
    let can_always = prompt.can_always();
    let action_count = prompt.action_count();
    let selection = prompt.selection.min(action_count - 1);
    let detail_capacity =
        crate::ui::approval_detail_capacity(prompt, width, height, prompt.expanded);

    // d / D 展开或收起详情：收起永远有效；展开必须当前终端确实放得下。
    if plain && matches!(key.code, KeyCode::Char('d') | KeyCode::Char('D')) {
        if let Some(prompt) = app.approval.as_mut() {
            if prompt.expanded {
                prompt.expanded = false;
                prompt.scroll = 0;
            } else if crate::ui::approval_detail_capacity(prompt, width, height, true) > 0 {
                prompt.expanded = true;
                prompt.scroll = 0;
            }
        }
        return Action::None;
    }

    // 展开且详情有可视容量时，上下/翻页键滚详情；否则按键继续交给对话流滚动。
    if detail_capacity > 0 {
        let delta = match key.code {
            KeyCode::Up => Some(-1),
            KeyCode::Down => Some(1),
            KeyCode::PageUp => Some(-(detail_capacity as isize)),
            KeyCode::PageDown => Some(detail_capacity as isize),
            _ => None,
        };
        if let Some(delta) = delta {
            scroll_approval_preview(app, delta);
            return Action::None;
        }
    }

    // 对话流翻页与 Ctrl+E 展开最近可展开项：与原版一致，在审批按键前消费。
    if plain {
        match key.code {
            KeyCode::PageUp => {
                scroll_transcript(app, -(main_height as isize));
                return Action::None;
            }
            KeyCode::PageDown => {
                scroll_transcript(app, main_height as isize);
                return Action::None;
            }
            _ => {}
        }
    }
    if ctrl && matches!(key.code, KeyCode::Char('e') | KeyCode::Char('E')) {
        if toggle_last_expandable(&mut app.turns) {
            app.follow = false;
        }
        return Action::None;
    }

    if !plain {
        return Action::None;
    }
    match key.code {
        KeyCode::Left => {
            if let Some(prompt) = app.approval.as_mut() {
                prompt.selection = prompt.selection.saturating_sub(1);
            }
            Action::None
        }
        KeyCode::Right => {
            if let Some(prompt) = app.approval.as_mut() {
                prompt.selection = (prompt.selection + 1).min(prompt.action_count() - 1);
            }
            Action::None
        }
        KeyCode::Char('y') | KeyCode::Char('Y') => {
            resolve_approval_action(app, ApprovalDecision::Allow)
        }
        KeyCode::Char('a') | KeyCode::Char('A') if can_always => {
            resolve_approval_action(app, ApprovalDecision::AllowSession)
        }
        KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
            resolve_approval_action(app, ApprovalDecision::Deny)
        }
        KeyCode::Enter => {
            let decision = prompt.decision_for_selection(selection);
            resolve_approval_action(app, decision)
        }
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
            | "new"
            | "diff"
    )
}

/// 配置不可用：状态行只给短提示，对话流追加带原因的独立命令回合。
fn report_config_unavailable(app: &mut App, prompt: &str) {
    app.menu = None;
    app.status.notice(crate::app::copy::CONFIGURATION_INVALID);
    let reason = app.configuration_reason();
    app.command_note(
        prompt.to_owned(),
        crate::app::copy::configuration_unavailable(&reason),
        crate::app::transcript::NoteKind::Error,
    );
}

/// 路由内置斜杠命令。返回 `None` 时命令已在本地处理或给出了提示。
fn route_command(app: &mut App, name: &str, args: &str) -> Action {
    let args = args.trim();
    if !known_command(name) {
        app.menu = None;
        app.status
            .warning(crate::app::copy::unknown_command(&format!("/{name}")));
        return Action::None;
    }
    // 一轮进行中只放行不碰对话的命令；输入保持原样便于修改。
    if app.running && !matches!(name, "help" | "model" | "effort") {
        app.menu = None;
        app.command_menu_dismissed = true;
        app.status
            .notice(crate::app::copy::wait_for_turn(&format!("/{name}")));
        return Action::None;
    }
    app.menu = None;
    if !app.config_ready && matches!(name, "model" | "effort" | "compact") {
        app.set_input("", 0);
        report_config_unavailable(app, &format!("/{name}"));
        return Action::None;
    }
    // 原版 executeCommand 首行先写回规范化的 `/name `，再交给各处理器清空或保留。
    app.set_input(format!("/{name} "), usize::MAX);
    if crate::app::plugin::is_plugin_command(name) {
        app.set_input("", 0);
        if app.plan_mode || app.spec_active.is_some() {
            app.status
                .notice(crate::app::copy::plugin_commands_blocked(app.plan_mode));
            return Action::None;
        }
        return Action::PluginCommand {
            name: name.to_owned(),
            args: args.to_owned(),
        };
    }
    match name {
        "help" => {
            app.set_input("", 0);
            app.page = Some(PageState::Help);
            app.page_scroll = 0;
            Action::None
        }
        "skills" => {
            app.set_input("", 0);
            Action::SkillsPage
        }
        "mcps" => {
            app.set_input("", 0);
            Action::McpsPage
        }
        "model" => {
            if args.is_empty() {
                Action::ModelCommand(String::new())
            } else {
                app.set_input("", 0);
                Action::ModelCommand(args.to_owned())
            }
        }
        "effort" => {
            if args.is_empty() {
                Action::EffortCommand(String::new())
            } else {
                app.set_input("", 0);
                Action::EffortCommand(args.to_owned())
            }
        }
        "session" => {
            if args.is_empty() {
                Action::RefreshSessions
            } else {
                app.set_input("", 0);
                Action::SwitchSession(args.to_owned())
            }
        }
        "plan" => {
            app.set_input("", 0);
            Action::PlanCommand(args.to_owned())
        }
        "spec" => {
            app.set_input("", 0);
            Action::SpecCommand(args.to_owned())
        }
        "compact" => {
            app.set_input("", 0);
            Action::Compact
        }
        "review" => {
            app.set_input("", 0);
            Action::Review(args.to_owned())
        }
        "undo" => {
            app.set_input("", 0);
            Action::UndoCheckpoint
        }
        "export" => {
            app.set_input("", 0);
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
            app.set_input("", 0);
            return Action::ForkSession(id);
        }
    }
    match key.code {
        KeyCode::Esc => {
            // 原版 cancelMenu：模态选择面板 Esc 清空输入；行内补全 Esc 只关闭保留输入。
            if is_command {
                app.command_menu_dismissed = true;
            }
            if matches!(
                &app.menu,
                Some(Menu::Model { .. } | Menu::Effort { .. } | Menu::Session { .. })
            ) {
                app.set_input("", 0);
            }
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
                // 原版命令菜单不拦截 Enter：交给统一提交流程按当前高亮项执行。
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

pub fn complete_command_menu(app: &mut App, open_submenu: bool) -> Action {
    let Some(Menu::Command { items, .. }) = app.menu.clone() else {
        return Action::None;
    };
    let selected = app
        .menu
        .as_ref()
        .map(|menu| menu.state().selected)
        .unwrap_or(0);
    let Some(item) = items.get(selected) else {
        return Action::None;
    };
    app.set_input(format!("/{} ", item.name), usize::MAX);
    app.menu = None;
    if !open_submenu {
        return Action::None;
    }
    if !app.config_ready && matches!(item.name.as_str(), "model" | "effort") {
        app.set_input("", 0);
        report_config_unavailable(app, &format!("/{}", item.name));
        return Action::None;
    }
    match item.name.as_str() {
        "model" => {
            app.menu = Some(Menu::Model {
                state: Default::default(),
                items: Vec::new(),
            });
            Action::RefreshModels
        }
        "effort" => Action::OpenEffortMenu,
        "session" => {
            app.menu = Some(Menu::Session {
                state: Default::default(),
                items: Vec::new(),
            });
            Action::RefreshSessions
        }
        _ => Action::None,
    }
}

pub fn complete_menu_selection(app: &mut App, confirm: bool) -> Action {
    let Some(menu) = app.menu.clone() else {
        return Action::None;
    };
    let selected = menu.state().selected;
    match menu {
        Menu::Command { .. } => complete_command_menu(app, !confirm),
        Menu::Model { items, .. } => {
            if confirm {
                let Some(item) = items.get(selected).cloned() else {
                    return Action::None;
                };
                app.menu = None;
                app.set_input("", 0);
                Action::SelectModel {
                    provider: item.provider,
                    model: item.model,
                }
            } else {
                let Some(item) = items.get(selected) else {
                    return Action::None;
                };
                let text = format!("/model {}/{}", item.provider, item.model);
                app.set_input(text, usize::MAX);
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
                app.set_input("", 0);
                Action::SelectEffort(level)
            } else {
                let Some(level) = items.get(selected) else {
                    return Action::None;
                };
                let text = format!("/effort {level}");
                app.set_input(text, usize::MAX);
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
                app.set_input("", 0);
                if item.current {
                    return Action::None;
                }
                Action::SwitchSession(item.id)
            } else {
                let Some(item) = items.get(selected) else {
                    return Action::None;
                };
                let text = format!("/session {}", item.id);
                app.set_input(text, usize::MAX);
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
            if is_image_path(&path) {
                app.set_input(format!("{before}{after}"), start);
                app.menu = None;
                return Action::AttachImage {
                    source: path,
                    at: start,
                };
            }
            let reference = format_file_reference(&path);
            let cursor = before.chars().count() + reference.chars().count() + 1;
            app.set_input(format!("{before}{reference} {after}"), cursor);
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
            let cursor = before.chars().count() + reference.chars().count() + 1;
            app.set_input(format!("{before}{reference} {after}"), cursor);
            app.menu = None;
            Action::None
        }
    }
}

fn refresh_inline_menu(app: &mut App) -> Action {
    if matches!(
        app.menu,
        Some(Menu::Model { .. } | Menu::Effort { .. } | Menu::Session { .. })
    ) {
        return Action::None;
    }
    let text = app.input.text.clone();
    let cursor = app.input.cursor;
    if let Some(rest) = text.strip_prefix('/') {
        if app.command_menu_dismissed {
            app.menu = None;
            return Action::None;
        }
        if text.ends_with(' ') {
            let trimmed = text.trim_end();
            let name_part = trimmed.strip_prefix('/').unwrap_or("");
            if !name_part.contains(' ') {
                let name = name_part.to_ascii_lowercase();
                app.menu = None;
                if known_command(&name) {
                    if !app.config_ready && matches!(name.as_str(), "model" | "effort") {
                        app.set_input("", 0);
                        report_config_unavailable(app, &format!("/{name}"));
                        return Action::None;
                    }
                    match name.as_str() {
                        "model" => return Action::RefreshModels,
                        "effort" => return Action::OpenEffortMenu,
                        "session" => return Action::RefreshSessions,
                        _ => {}
                    }
                }
                return Action::None;
            }
        }
        if !rest.contains(' ') {
            let query = rest.to_ascii_lowercase();
            let previous = match &app.menu {
                Some(Menu::Command { items, state }) => {
                    items.get(state.selected).map(|item| item.name.clone())
                }
                _ => None,
            };
            let items = filter_commands(rest);
            let selected = items
                .iter()
                .position(|item| item.name.eq_ignore_ascii_case(&query))
                .or_else(|| {
                    previous
                        .as_deref()
                        .and_then(|name| items.iter().position(|item| item.name == name))
                })
                .unwrap_or(0);
            app.menu = Some(Menu::Command {
                state: MenuListState {
                    selected,
                    scroll: 0,
                },
                items,
            });
            return Action::None;
        }
        app.menu = None;
        return Action::None;
    }
    if let Some(token) = find_skill_token(&text, cursor) {
        let items = filter_skills(&app.skills, &token.query, 100);
        app.menu = Some(Menu::Skill {
            state: Default::default(),
            items,
            token,
        });
        return Action::None;
    }
    if let Some(token) = find_at_token(&text, cursor) {
        let items = filter_files(&app.workspace_files, &token.query, 200);
        app.menu = Some(Menu::File {
            state: Default::default(),
            items,
            token,
        });
        return Action::None;
    }
    app.menu = None;
    Action::None
}

fn focus_input(app: &mut App) {
    app.focused = true;
}

/// 点击输入框（正文行及上下边框）聚焦，点击其余位置失焦；模态视图不改变底层焦点。
pub(crate) fn focus_from_input_click(app: &mut App, row: usize) {
    if app.page.is_some() || app.approval.is_some() || app.question.is_some() || app.trust.is_some()
    {
        return;
    }
    let inside = {
        let layout = app.layout.borrow();
        layout.input_top.is_some_and(|top| {
            let top = usize::from(top);
            row >= top.saturating_sub(1) && row <= top + layout.input_lines
        })
    };
    app.focused = inside;
}

/// 双击可见输入行中的已登记粘贴标记时展开原文；命中并展开返回 true。
pub(crate) fn expand_paste_at_click(app: &mut App, row: usize, col: usize) -> bool {
    let line = {
        let layout = app.layout.borrow();
        layout.input_top.and_then(|top| {
            let index = row.checked_sub(usize::from(top))?;
            layout.input_rows.get(index).cloned()
        })
    };
    let Some(line) = line else {
        return false;
    };
    let prefix_width = crate::term::text::display_width(app.input_prefix());
    if col < prefix_width {
        return false;
    }
    let column = (col - prefix_width) as isize;
    let Some(id) = crate::app::paste::marker_at_column(&line, column) else {
        return false;
    };
    let Some((text, cursor)) = app.paste_store.expand_paste(&app.input.text, id) else {
        return false;
    };
    app.snapshot_input();
    app.input.text = text;
    app.input.cursor = cursor.min(app.input.char_count());
    app.input.history_index = None;
    app.focused = true;
    app.note_input_edited();
    let _ = refresh_inline_menu(app);
    true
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
    // 失焦时一次普通回车只负责把焦点抢回输入框，这一下不提交。
    if !app.focused && key.code == KeyCode::Enter && !alt && !shift {
        focus_input(app);
        return Action::None;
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
            if matches!(app.menu, Some(Menu::Command { .. })) {
                app.command_menu_dismissed = true;
            }
            app.menu = None;
            return Action::None;
        }
        if app.running {
            return if app.queued.is_empty() {
                Action::Abort
            } else {
                Action::AbortAndSend
            };
        }
        if !app.input.text.is_empty() || !app.pending_images.is_empty() {
            if app.input.esc_clear_armed {
                app.clear_draft();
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
            focus_input(app);
            app.clear_input();
            app.note_input_edited();
            app.status.notice("Input cleared");
            return refresh_inline_menu(app);
        }
        KeyCode::Char('z') | KeyCode::Char('Z') if ctrl => {
            if app.undo_input() {
                app.status.notice_with_timeout(
                    RESTORED,
                    Duration::from_millis(crate::app::state::UNDO_HINT_MS),
                );
                return refresh_inline_menu(app);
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
            focus_input(app);
            app.status.notice("Reading clipboard…");
            return Action::ReadClipboard;
        }
        KeyCode::Enter if alt || shift => {
            focus_input(app);
            let before = app.input.text.clone();
            app.input_insert("\n");
            if app.input.text != before {
                app.note_input_edited();
            }
            return refresh_inline_menu(app);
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
                if raw.is_empty() && !app.running && !app.queued.is_empty() {
                    return Action::DrainQueue;
                }
                return Action::None;
            }
            app.input.esc_clear_armed = false;
            if let Some(rest) = prompt.strip_prefix('/') {
                let selected = match app.menu.as_ref() {
                    Some(Menu::Command { items, state }) => {
                        items.get(state.selected).map(|item| item.name.clone())
                    }
                    _ => None,
                };
                let (name, args) = if let Some(name) = selected {
                    (name, String::new())
                } else {
                    let mut parts = rest.splitn(2, char::is_whitespace);
                    let name = parts.next().unwrap_or("").to_owned();
                    let args = parts.next().unwrap_or("").trim().to_owned();
                    if name.is_empty() {
                        return Action::None;
                    }
                    (name, args)
                };
                let known = known_command(&name);
                let blocked = app.running && !matches!(name.as_str(), "help" | "model" | "effort");
                let action = route_command(app, &name, &args);
                if known && !blocked {
                    app.input.record_history(&prompt);
                }
                return action;
            }
            let expanded = app.paste_store.expand(&prompt);
            let attachments = app.attachments_for_prompt(&raw);
            if app.running {
                let _ = app.input.take();
                app.clear_attachments();
                app.input.reset_undo();
                app.menu = None;
                app.input.record_history(&expanded);
                let count = {
                    app.queued.push(crate::app::state::QueuedMessage {
                        text: expanded,
                        images: attachments,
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
            if !app.config_ready {
                // 配置不可用时仍保留输入与图片标记，原因写进对话流错误行，状态行只给短提示。
                app.input.record_history(&expanded);
                report_config_unavailable(app, &expanded);
                return Action::None;
            }
            let _ = app.input.take();
            app.clear_attachments();
            app.input.reset_undo();
            app.menu = None;
            app.input.record_history(&expanded);
            refresh_inline_menu(app);
            return Action::Submit {
                prompt: expanded,
                images: attachments,
                queue: false,
            };
        }
        KeyCode::Backspace => {
            focus_input(app);
            let before = app.input.text.clone();
            app.input_backspace();
            if app.input.text != before {
                app.note_input_edited();
            }
            return refresh_inline_menu(app);
        }
        KeyCode::Delete => {
            focus_input(app);
            let before = app.input.text.clone();
            app.input_delete();
            if app.input.text != before {
                app.note_input_edited();
            }
            return refresh_inline_menu(app);
        }
        KeyCode::Left => {
            focus_input(app);
            app.input.move_left();
        }
        KeyCode::Right => {
            focus_input(app);
            app.input.move_right();
        }
        KeyCode::Home => {
            focus_input(app);
            app.input.home();
        }
        KeyCode::End => {
            focus_input(app);
            app.input.end();
        }
        KeyCode::Up if alt && !ctrl && !shift => {
            if let Some(last) = app.queued.pop() {
                focus_input(app);
                // 队列里的正文已带图片标记；把附件数据接回来，删掉标记仍能取消该图。
                for image in last.images {
                    if !app
                        .pending_images
                        .iter()
                        .any(|item| item.token == image.token)
                    {
                        app.pending_images.push(image);
                    }
                }
                let combined = if app.input.text.is_empty() {
                    last.text
                } else {
                    format!("{}\n{}", last.text, app.input.text)
                };
                if combined != app.input.text {
                    app.snapshot_input();
                }
                app.input.text = combined;
                app.input.cursor = app.input.char_count();
                return refresh_inline_menu(app);
            }
            return Action::None;
        }
        KeyCode::Down if alt && !ctrl && !shift => {
            app.queued.pop();
        }
        KeyCode::Up => {
            if app.input.history_up() {
                focus_input(app);
            } else {
                scroll_transcript(app, -1);
            }
        }
        KeyCode::Down => {
            if app.input.history_down() {
                focus_input(app);
            } else {
                scroll_transcript(app, 1);
            }
        }
        KeyCode::PageUp => scroll_transcript(app, -(app.page_height.max(1) as isize)),
        KeyCode::PageDown => scroll_transcript(app, app.page_height.max(1) as isize),
        KeyCode::Char(ch) if !ctrl && !alt => {
            focus_input(app);
            let before = app.input.text.clone();
            app.input_insert(&ch.to_string());
            if app.input.text != before {
                app.note_input_edited();
            }
            return refresh_inline_menu(app);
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

fn find_tool_by_call_id<'a>(
    turns: &'a [crate::app::transcript::TranscriptTurn],
    call_id: &str,
) -> Option<&'a crate::app::transcript::TranscriptTool> {
    for turn in turns {
        for line in &turn.response {
            match line {
                TranscriptLine::Tool(tool) if tool.call_id == call_id => return Some(tool),
                TranscriptLine::ToolGroup { members, .. } => {
                    if let Some(tool) = members.iter().find(|tool| tool.call_id == call_id) {
                        return Some(tool);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn tool_viewer_block(
    tool: &crate::app::transcript::TranscriptTool,
    include_detail: bool,
) -> Option<(String, String)> {
    if let Some(result) = &tool.result
        && !result.is_empty()
    {
        return Some((
            crate::app::copy::tool_output_title(&tool.name),
            result.clone(),
        ));
    }
    if let Some(full) = &tool.full_detail
        && !full.is_empty()
    {
        return Some((
            crate::app::copy::tool_details_title(&tool.name),
            full.clone(),
        ));
    }
    if include_detail && !tool.detail.is_empty() {
        return Some((
            crate::app::copy::tool_details_title(&tool.name),
            tool.detail.clone(),
        ));
    }
    None
}

/// 回退路径：优先工具结果/详情，其次推理，最后是最近一条提示。
fn latest_viewer_block(
    turns: &[crate::app::transcript::TranscriptTurn],
) -> Option<(String, String)> {
    for turn in turns.iter().rev() {
        for line in turn.response.iter().rev() {
            match line {
                TranscriptLine::Tool(tool) => {
                    if let Some(block) = tool_viewer_block(tool, false) {
                        return Some(block);
                    }
                }
                TranscriptLine::ToolGroup { members, .. } => {
                    for member in members.iter().rev() {
                        if let Some(block) = tool_viewer_block(member, false) {
                            return Some(block);
                        }
                    }
                }
                TranscriptLine::Thinking(block) if !block.text().trim().is_empty() => {
                    return Some(("Thinking".to_owned(), block.text()));
                }
                _ => {}
            }
        }
        if !turn.prompt.trim().is_empty() {
            return Some(("Prompt".to_owned(), turn.prompt.clone()));
        }
    }
    None
}

fn open_latest_viewer(app: &mut App) {
    // 点选过工具优先查看该工具；否则回退到最近可查看内容。
    let selected = app
        .viewer_tool
        .as_deref()
        .and_then(|call_id| find_tool_by_call_id(&app.turns, call_id))
        .and_then(|tool| tool_viewer_block(tool, true));
    let found = selected.or_else(|| latest_viewer_block(&app.turns));
    match found {
        Some((title, text)) => {
            app.page = Some(PageState::Viewer(crate::app::state::Viewer { title, text }));
            app.page_scroll = 0;
        }
        None => app.status.notice(crate::app::copy::NOTHING_TO_VIEW),
    }
}
/// 供菜单补全：输入变化后刷新触发菜单。
pub fn refresh_menu_after_input(app: &mut App) -> Action {
    refresh_inline_menu(app)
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
        app.input_insert("hello");
        app.clear_draft();
        assert!(app.input.text.is_empty());
        let action = handle_transcript_input(&mut app, key(KeyCode::Esc), false, false, false);
        // Esc on empty with nothing armed is a no-op.
        assert!(matches!(action, Action::None));
        assert!(app.undo_input());
        assert_eq!(app.input.text, "hello");
    }

    #[test]
    fn undo_restores_text_cursor_and_image_attachments_after_clear() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.input_insert("see ");
        app.insert_image_marker("pic.png", sample_image("QkJCQg=="))
            .unwrap();
        let full_text = app.input.text.clone();
        let full_cursor = app.input.cursor;
        assert_eq!(app.attachments_for_prompt(&full_text).len(), 1);

        // 第一次 Esc 只武装清空，不改正文与附件。
        let _ = handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.input.esc_clear_armed);
        assert_eq!(app.input.text, full_text);
        assert_eq!(app.pending_images.len(), 1);

        // 第二次 Esc 清空正文和附件，但仍保留快照，Ctrl+Z 一起找回。
        let _ = handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.input.text.is_empty());
        assert!(app.pending_images.is_empty());

        let _ = handle_key(&mut app, key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(app.input.text, full_text);
        assert_eq!(app.input.cursor, full_cursor);
        assert_eq!(app.pending_images.len(), 1);
        assert_eq!(app.pending_images[0].name, "pic.png");
        assert_eq!(app.attachments_for_prompt(&app.input.text).len(), 1);

        // 再撤一步回到插图片之前：正文与光标回退，新增附件也消失。
        let _ = handle_key(&mut app, key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(app.input.text, "see ");
        assert_eq!(app.input.cursor, 4);
        assert!(app.pending_images.is_empty());
    }

    #[test]
    fn typing_and_backspace_runs_coalesce_within_window_and_split_after_pause() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        for ch in ['a', 'b', 'c'] {
            let _ = handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        assert_eq!(app.input.text, "abc");
        assert_eq!(app.input.undo.len(), 1);

        let last = app.input.undo.last_mut().unwrap();
        last.at = last
            .at
            .checked_sub(std::time::Duration::from_millis(601))
            .unwrap();
        let _ = handle_key(&mut app, key(KeyCode::Char('d')));
        assert_eq!(app.input.undo.len(), 2, "超过 600ms 应新开一步");
        assert!(app.undo_input());
        assert_eq!(app.input.text, "abc");
        assert!(app.undo_input());
        assert_eq!(app.input.text, "");
        assert_eq!(app.input.cursor, 0);

        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        for ch in ['a', 'b', 'c', 'd'] {
            app.input_insert(&ch.to_string());
        }
        assert_eq!(app.input.undo.len(), 1);
        app.input_backspace();
        app.input_backspace();
        assert_eq!(app.input.text, "ab");
        assert_eq!(app.input.undo.len(), 2, "连删合并成一步，且不并入连打");
        assert!(app.undo_input());
        assert_eq!(app.input.text, "abcd");
        assert_eq!(app.input.cursor, 4);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "");
        assert_eq!(app.input.cursor, 0);
    }

    #[test]
    fn middle_typing_keeps_separate_step_and_restores_cursor() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.input_insert("hello world");
        let steps = app.input.undo.len();
        app.input.move_left();
        let _ = handle_key(&mut app, key(KeyCode::Left));
        assert_eq!(app.input.undo.len(), steps, "仅移动光标不产生撤销步");

        app.input.cursor = 5;
        let _ = handle_key(&mut app, key(KeyCode::Char('X')));
        assert_eq!(app.input.text, "helloX world");
        assert_eq!(app.input.cursor, 6);
        assert_eq!(app.input.undo.len(), steps + 1);

        let _ = handle_key(&mut app, key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(app.input.text, "hello world");
        assert_eq!(app.input.cursor, 5);
    }

    #[test]
    fn undo_filters_snapshot_images_by_restored_text_markers() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.input_insert("look ");
        app.insert_image_marker("one.png", sample_image("RkFBQQ=="))
            .unwrap();
        app.insert_image_marker("two.png", sample_image("U0VDTw=="))
            .unwrap();
        let one_token = app.pending_images[0].token.clone();
        let two_token = app.pending_images[1].token.clone();
        assert_eq!(app.pending_images.len(), 2);

        // 从正文删掉 one 的标记但保留 pending 缓存，再触发一次快照。
        app.input.text = app.input.text.replace(&one_token, "");
        app.input.cursor = app.input.char_count();
        app.input_insert("!");
        assert!(app.undo_input());
        let restored_text = app.input.text.clone();
        assert!(!restored_text.contains(&one_token));
        assert!(restored_text.contains(&two_token));
        assert_eq!(app.pending_images.len(), 1);
        assert_eq!(app.pending_images[0].name, "two.png");
        assert_eq!(app.attachments_for_prompt(&restored_text).len(), 1);
    }

    #[test]
    fn submit_resets_undo_stack_and_ctrl_z_cannot_resurrect_sent_draft() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.input_insert("send me");
        app.insert_image_marker("pic.png", sample_image("QkJCQg=="))
            .unwrap();
        assert!(!app.input.undo.is_empty());
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(action, Action::Submit { .. }));
        assert!(app.input.text.is_empty());
        assert!(app.pending_images.is_empty());
        assert!(app.input.undo.is_empty());

        let _ = handle_key(&mut app, key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert!(app.input.text.is_empty());
        assert!(app.pending_images.is_empty());

        // 运行中排队同样清栈，已排队内容不能被 Ctrl+Z 拉回输入框。
        app.running = true;
        app.input_insert("queued");
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(action, Action::None));
        assert_eq!(app.queued.len(), 1);
        assert!(app.input.undo.is_empty());
        let _ = handle_key(&mut app, key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert!(app.input.text.is_empty());
        assert_eq!(app.queued.len(), 1);
    }

    #[test]
    fn set_input_snapshots_images_only_when_text_changes_and_clamps_cursor() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.insert_image_marker("pic.png", sample_image("QkJCQg=="))
            .unwrap();
        let marker_text = app.input.text.clone();
        app.input.undo.clear();

        app.set_input("hello", usize::MAX);
        assert_eq!(app.input.text, "hello");
        assert_eq!(app.input.cursor, 5);
        let snapshot = app.input.undo.last().unwrap();
        assert_eq!(snapshot.text, marker_text);
        assert_eq!(snapshot.cursor, marker_text.chars().count());
        assert_eq!(snapshot.images.len(), 1);
        assert_eq!(app.pending_images.len(), 1);

        app.set_input("hello", 2);
        assert_eq!(app.input.cursor, 2);
        assert_eq!(app.input.undo.len(), 1);
        assert!(app.undo_input());
        assert_eq!(app.input.text, marker_text);
        assert_eq!(app.pending_images.len(), 1);
    }

    #[test]
    fn command_menu_completion_and_modal_tab_fill_are_undoable() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/he", usize::MAX);
        app.input.undo.clear();
        app.menu = Some(Menu::Command {
            state: Default::default(),
            items: vec![crate::app::menus::CommandItem {
                name: "help".to_owned(),
                description: "help".to_owned(),
                enabled: true,
            }],
        });
        let _ = handle_menu_key(&mut app, key(KeyCode::Tab));
        assert_eq!(app.input.text, "/help ");
        assert_eq!(app.input.cursor, 6);
        assert_eq!(app.input.undo.len(), 1);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/he");
        assert_eq!(app.input.cursor, 3);

        app.input.undo.clear();
        app.menu = Some(Menu::Model {
            state: Default::default(),
            items: vec![crate::app::menus::ModelItem {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                name: None,
                current: false,
            }],
        });
        let _ = handle_menu_key(&mut app, key(KeyCode::Tab));
        assert_eq!(app.input.text, "/model p/m");
        assert_eq!(app.input.cursor, 10);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/he");

        for (menu, expected) in [
            (
                Menu::Effort {
                    state: Default::default(),
                    items: vec!["high".to_owned()],
                    current: String::new(),
                },
                "/effort high",
            ),
            (
                Menu::Session {
                    state: Default::default(),
                    items: vec![crate::app::menus::SessionItem {
                        id: "s2".to_owned(),
                        title: "two".to_owned(),
                        time: String::new(),
                        current: false,
                        forked_from: None,
                    }],
                },
                "/session s2",
            ),
        ] {
            app.set_input("old", usize::MAX);
            app.input.undo.clear();
            app.menu = Some(menu);
            let _ = handle_menu_key(&mut app, key(KeyCode::Tab));
            assert_eq!(app.input.text, expected);
            assert_eq!(app.input.cursor, expected.chars().count());
            assert!(app.undo_input());
            assert_eq!(app.input.text, "old");
        }
    }

    #[test]
    fn modal_confirm_escape_and_session_fork_snapshot_input_while_inline_escape_keeps_it() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        // 模态面板 Esc 清空输入且可撤销。
        app.set_input("/model ", usize::MAX);
        app.input.undo.clear();
        app.menu = Some(Menu::Model {
            state: Default::default(),
            items: Vec::new(),
        });
        let _ = handle_menu_key(&mut app, key(KeyCode::Esc));
        assert!(app.menu.is_none());
        assert!(app.input.text.is_empty());
        assert_eq!(app.input.undo.len(), 1);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/model ");

        // 行内补全面板 Esc 只关闭菜单，保留原输入且不压空快照。
        app.set_input("/he", usize::MAX);
        app.input.undo.clear();
        app.menu = Some(Menu::Command {
            state: Default::default(),
            items: Vec::new(),
        });
        let _ = handle_menu_key(&mut app, key(KeyCode::Esc));
        assert!(app.menu.is_none());
        assert_eq!(app.input.text, "/he");
        assert!(app.input.undo.is_empty());

        // 模态 Enter 确认清空输入并把清空前的草稿留给 Ctrl+Z。
        app.set_input("/model ", usize::MAX);
        app.input.undo.clear();
        app.menu = Some(Menu::Model {
            state: Default::default(),
            items: vec![crate::app::menus::ModelItem {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                name: None,
                current: true,
            }],
        });
        assert!(matches!(
            handle_menu_key(&mut app, key(KeyCode::Enter)),
            Action::SelectModel { .. }
        ));
        assert!(app.input.text.is_empty());
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/model ");

        // 会话菜单 f 分叉同样先快照再清空。
        app.set_input("/session ", usize::MAX);
        app.input.undo.clear();
        app.menu = Some(Menu::Session {
            state: Default::default(),
            items: vec![crate::app::menus::SessionItem {
                id: "s2".to_owned(),
                title: "two".to_owned(),
                time: String::new(),
                current: false,
                forked_from: None,
            }],
        });
        assert!(matches!(
            handle_menu_key(&mut app, key(KeyCode::Char('f'))),
            Action::ForkSession(id) if id == "s2"
        ));
        assert!(app.input.text.is_empty());
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/session ");
    }

    #[test]
    fn file_and_skill_completion_insert_trailing_space_and_can_undo() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("see @sr end", 7);
        app.input.undo.clear();
        app.menu = Some(Menu::File {
            state: Default::default(),
            items: vec!["src/main.rs".to_owned()],
            token: crate::app::menus::TriggerToken {
                start: 4,
                end: 7,
                query: "sr".to_owned(),
            },
        });
        let _ = complete_menu_selection(&mut app, false);
        assert_eq!(app.input.text, "see @src/main.rs  end");
        assert_eq!(app.input.cursor, 17);
        assert_eq!(app.input.undo.len(), 1);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "see @sr end");
        assert_eq!(app.input.cursor, 7);

        app.set_input("use $sk", 7);
        app.input.undo.clear();
        app.menu = Some(Menu::Skill {
            state: Default::default(),
            items: vec![crate::app::menus::SkillItem {
                name: "skill-one".to_owned(),
                description: String::new(),
                scope: String::new(),
            }],
            token: crate::app::menus::TriggerToken {
                start: 4,
                end: 7,
                query: "sk".to_owned(),
            },
        });
        let _ = complete_menu_selection(&mut app, false);
        assert_eq!(app.input.text, "use $skill-one ");
        assert_eq!(app.input.cursor, 15);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "use $sk");
        assert_eq!(app.input.cursor, 7);
    }

    #[test]
    fn image_path_completion_removes_token_and_dispatches_attachment_at_token_start() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("look @pic end", 9);
        app.input.undo.clear();
        app.menu = Some(Menu::File {
            state: Default::default(),
            items: vec!["shots/pic.png".to_owned()],
            token: crate::app::menus::TriggerToken {
                start: 5,
                end: 9,
                query: "pic".to_owned(),
            },
        });
        let action = complete_menu_selection(&mut app, false);
        assert!(matches!(
            action,
            Action::AttachImage { source, at } if source == "shots/pic.png" && at == 5
        ));
        assert_eq!(app.input.text, "look  end");
        assert_eq!(app.input.cursor, 5);
        assert!(app.menu.is_none());
        assert_eq!(app.input.undo.len(), 1);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "look @pic end");
        assert_eq!(app.input.cursor, 9);
    }

    #[test]
    fn insert_image_marker_at_uses_pinned_position_and_pads_spaces() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("ab  cd", 6);
        app.input.undo.clear();
        // 读取结束时用户光标已在末尾，仍应插回读取开始时固定的字符位置 2。
        app.insert_image_marker_at("pic.png", sample_image("QkJCQg=="), 2)
            .unwrap();
        assert_eq!(app.input.text, "ab [image: pic.png]  cd");
        let aligned = "ab [image: pic.png]";
        assert_eq!(app.input.cursor, aligned.chars().count());
        assert_eq!(app.pending_images.len(), 1);
        assert_eq!(app.pending_images[0].name, "pic.png");
        assert_eq!(app.attachments_for_prompt(&app.input.text).len(), 1);
        assert_eq!(app.input.undo.len(), 1);

        assert!(app.undo_input());
        assert_eq!(app.input.text, "ab  cd");
        assert_eq!(app.input.cursor, 6);
        assert!(app.pending_images.is_empty());
    }

    #[test]
    fn insert_image_marker_at_clamps_position_and_deduplicates_names() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.input.undo.clear();
        app.insert_image_marker_at("pic.png", sample_image("QkJCQg=="), 99)
            .unwrap();
        assert_eq!(app.input.text, "[image: pic.png] ");
        assert_eq!(app.input.cursor, app.input.text.chars().count());

        app.insert_image_marker_at("pic.png", sample_image("RkFBQQ=="), 999)
            .unwrap();
        assert_eq!(app.input.text, "[image: pic.png] [image: pic-2.png] ");
        assert_eq!(app.input.cursor, app.input.text.chars().count());
        assert_eq!(
            app.pending_images
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            vec!["pic.png", "pic-2.png"]
        );
    }

    #[test]
    fn insert_image_marker_warns_without_vision_using_unique_name() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.input.undo.clear();
        app.insert_image_marker_at("pic.png", sample_image("QkJCQg=="), 0)
            .unwrap();
        assert_eq!(
            app.status.text,
            "Attached pic.png · this model can't read images, so it gets a placeholder"
        );
        assert_eq!(
            app.status.tone,
            Some(crate::app::state::StatusTone::Warning)
        );
        assert!(app.status.notice_until.is_some());

        app.insert_image_marker_at("pic.png", sample_image("RkFBQQ=="), 999)
            .unwrap();
        assert_eq!(
            app.status.text,
            "Attached pic-2.png · this model can't read images, so it gets a placeholder"
        );
        assert_eq!(
            app.status.tone,
            Some(crate::app::state::StatusTone::Warning)
        );
    }

    #[test]
    fn insert_image_marker_keeps_status_when_model_accepts_images() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.model_accepts_images = true;
        app.status.notice("before");
        app.insert_image_marker_at("pic.png", sample_image("QkJCQg=="), 0)
            .unwrap();
        assert_eq!(app.status.text, "before");
        assert_eq!(app.status.tone, Some(crate::app::state::StatusTone::Notice));
        assert_eq!(app.pending_images.len(), 1);
    }

    #[test]
    fn runtime_status_matches_original_clear_durations() {
        let check = |until: Option<Instant>, before: Instant, expected_ms: u64| {
            let until = until.expect("timeout set");
            let elapsed = until.duration_since(before).as_millis() as u64;
            assert!(
                (expected_ms.saturating_sub(50)..=expected_ms + 50).contains(&elapsed),
                "expected ~{expected_ms}ms, got {elapsed}ms"
            );
        };
        let mut status = crate::app::state::RuntimeStatus::default();
        let before = Instant::now();
        status.notice("plain");
        check(status.notice_until, before, 1500);

        let before = Instant::now();
        status.warning("warn");
        check(status.notice_until, before, 8000);

        let before = Instant::now();
        status.error("error");
        check(status.notice_until, before, 8000);

        let before = Instant::now();
        status.notice_with_timeout(
            crate::app::copy::RESTORED,
            Duration::from_millis(crate::app::state::UNDO_HINT_MS),
        );
        check(status.notice_until, before, 4000);
    }

    #[test]
    fn slash_command_route_snapshots_typed_input_and_cleared_prefix() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/help", usize::MAX);
        app.input.undo.clear();
        assert!(matches!(route_command(&mut app, "help", ""), Action::None));
        assert!(app.input.text.is_empty());
        assert!(app.page.is_some());
        assert_eq!(app.input.undo.len(), 2);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/help ");
        assert_eq!(app.input.cursor, 6);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/help");
        assert_eq!(app.input.cursor, 5);

        // /model 带参：原输入 → /model  → 空；无参保留 /model 前缀。
        app.set_input("/model p/m", usize::MAX);
        app.input.undo.clear();
        assert!(matches!(
            route_command(&mut app, "model", "p/m"),
            Action::ModelCommand(target) if target == "p/m"
        ));
        assert!(app.input.text.is_empty());
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/model ");
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/model p/m");

        app.set_input("/model", usize::MAX);
        app.input.undo.clear();
        assert!(matches!(
            route_command(&mut app, "model", ""),
            Action::ModelCommand(target) if target.is_empty()
        ));
        assert_eq!(app.input.text, "/model ");
        assert_eq!(app.input.cursor, 7);
        assert_eq!(app.input.undo.len(), 1);
        assert!(app.undo_input());
        assert_eq!(app.input.text, "/model");

        // 运行中拦截不修改输入也不压快照。
        app.set_input("/compact", usize::MAX);
        app.input.undo.clear();
        app.running = true;
        assert!(matches!(
            route_command(&mut app, "compact", ""),
            Action::None
        ));
        assert_eq!(app.input.text, "/compact");
        assert!(app.input.undo.is_empty());
    }

    #[test]
    fn revision_prefix_prefills_only_empty_draft_and_is_undoable() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("my draft", usize::MAX);
        app.input.undo.clear();
        app.prefill_input_if_empty("Revise the plan: ".to_owned());
        assert_eq!(app.input.text, "my draft");
        assert!(app.input.undo.is_empty());

        app.set_input("", 0);
        app.input.undo.clear();
        app.prefill_input_if_empty("Revise the plan: ".to_owned());
        assert_eq!(app.input.text, "Revise the plan: ");
        assert_eq!(app.input.cursor, 17);
        assert_eq!(app.input.undo.len(), 1);
        assert!(app.undo_input());
        assert!(app.input.text.is_empty());
    }

    #[test]
    fn page_scroll_is_shared_clamped_and_reset_on_close() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        {
            let mut layout = app.layout.borrow_mut();
            layout.width = 50;
            layout.height = 8;
        }
        app.page = Some(PageState::Help);
        handle_page_input(&mut app, key(KeyCode::Down));
        assert_eq!(app.page_scroll, 1);
        handle_page_input(&mut app, key(KeyCode::Up));
        assert_eq!(app.page_scroll, 0);

        let total = crate::ui::page_total_lines(&app, 49);
        let max_scroll = total.saturating_sub(6);
        assert!(
            max_scroll > 0,
            "help page should overflow an 8-row terminal"
        );
        for _ in 0..50 {
            handle_page_input(&mut app, key(KeyCode::PageDown));
        }
        assert_eq!(app.page_scroll, max_scroll);
        handle_page_input(&mut app, key(KeyCode::Esc));
        assert!(app.page.is_none());
        assert_eq!(app.page_scroll, 0);

        // MCP 页方向键移动选中项，翻页键滚动页面。
        app.page = Some(PageState::Mcps {
            servers: vec![
                crate::app::state::McpServerRow {
                    name: "one".to_owned(),
                    description: "connected".to_owned(),
                    note: None,
                },
                crate::app::state::McpServerRow {
                    name: "two".to_owned(),
                    description: "unreachable".to_owned(),
                    note: None,
                },
            ],
            status: None,
            status_tone: None,
        });
        app.mcp_cursor = 0;
        handle_page_input(&mut app, key(KeyCode::Down));
        assert_eq!(app.mcp_cursor, 1);
        assert_eq!(app.page_scroll, 0);
    }

    #[test]
    fn mcps_page_moves_selection_without_wrap_and_follows_viewport() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        {
            let mut layout = app.layout.borrow_mut();
            layout.width = 36;
            layout.height = 7;
        }
        let servers = (0..10)
            .map(|index| crate::app::state::McpServerRow {
                name: format!("server-{index}"),
                description: "connected".to_owned(),
                note: None,
            })
            .collect();
        app.page = Some(PageState::Mcps {
            servers,
            status: None,
            status_tone: None,
        });
        app.mcp_cursor = 0;
        app.page_scroll = 0;

        handle_page_input(&mut app, key(KeyCode::Up));
        assert_eq!(app.mcp_cursor, 0);
        for _ in 0..20 {
            handle_page_input(&mut app, key(KeyCode::Down));
        }
        assert_eq!(app.mcp_cursor, 9);
        let visible_rows = 7 - 2;
        let selected = crate::ui::page_selected_line(&app, 35).expect("selected line");
        assert!(app.page_scroll > 0);
        assert!(selected >= app.page_scroll);
        assert!(selected < app.page_scroll + visible_rows);

        assert!(matches!(
            handle_page_input(&mut app, key(KeyCode::Char('r'))),
            Action::McpReconnect(name) if name == "server-9"
        ));
        assert!(matches!(
            handle_page_input(&mut app, key(KeyCode::Char('h'))),
            Action::McpHealthCheck
        ));
        for _ in 0..9 {
            handle_page_input(&mut app, key(KeyCode::Up));
        }
        assert_eq!(app.mcp_cursor, 0);
        assert_eq!(app.page_scroll, 1);
        let selected = crate::ui::page_selected_line(&app, 35).expect("selected line");
        assert!(selected >= app.page_scroll);
        assert!(selected < app.page_scroll + visible_rows);
    }

    #[test]
    fn mcps_page_reconnect_ignores_empty_list() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.page = Some(PageState::Mcps {
            servers: Vec::new(),
            status: None,
            status_tone: None,
        });
        handle_page_input(&mut app, key(KeyCode::Down));
        assert_eq!(app.mcp_cursor, 0);
        assert!(matches!(
            handle_page_input(&mut app, key(KeyCode::Char('r'))),
            Action::None
        ));
    }

    fn key_mod(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        }
    }

    #[test]
    fn input_focus_click_hits_input_and_borders_and_ignores_pages() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        {
            let mut layout = app.layout.borrow_mut();
            layout.input_top = Some(10);
            layout.input_lines = 2;
        }
        app.focused = false;
        for row in [9, 10, 11, 12] {
            app.focused = false;
            focus_from_input_click(&mut app, row);
            assert!(app.focused, "row {row} should focus the input box");
        }
        app.focused = true;
        focus_from_input_click(&mut app, 8);
        assert!(!app.focused);
        app.focused = true;
        focus_from_input_click(&mut app, 13);
        assert!(!app.focused);

        app.page = Some(PageState::Help);
        app.focused = false;
        focus_from_input_click(&mut app, 10);
        assert!(!app.focused, "modal page keeps the underlying focus");
    }

    #[test]
    fn blurred_enter_only_focuses_and_editing_keys_refocus() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.input.text = "hello".to_owned();
        app.input.cursor = 5;
        app.focused = false;
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(action, Action::None));
        assert!(app.focused);
        assert_eq!(app.input.text, "hello");

        app.focused = false;
        let action = handle_key(&mut app, key(KeyCode::Char('x')));
        assert!(matches!(action, Action::None));
        assert!(app.focused);
        assert_eq!(app.input.text, "hellox");

        for code in [
            KeyCode::Backspace,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::End,
        ] {
            app.focused = false;
            let _ = handle_key(&mut app, key(code));
            assert!(app.focused, "{code:?} should refocus the input");
        }

        app.focused = false;
        let action = handle_key(&mut app, key_mod(KeyCode::Char('v'), KeyModifiers::CONTROL));
        assert!(matches!(action, Action::ReadClipboard));
        assert!(app.focused);

        app.focused = false;
        let action = handle_key(&mut app, key_mod(KeyCode::Enter, KeyModifiers::SHIFT));
        assert!(matches!(action, Action::None));
        assert!(app.focused);
        assert!(app.input.text.ends_with('\n'));
    }

    #[test]
    fn scrolling_and_ctrl_g_do_not_steal_focus_but_recall_does() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.focused = false;
        let action = handle_key(&mut app, key(KeyCode::PageDown));
        assert!(matches!(action, Action::None));
        assert!(!app.focused);
        let action = handle_key(&mut app, key(KeyCode::Down));
        assert!(matches!(action, Action::None));
        assert!(!app.focused);
        let action = handle_key(&mut app, key_mod(KeyCode::Char('g'), KeyModifiers::CONTROL));
        assert!(matches!(action, Action::None));
        assert!(!app.focused);

        app.input.history.push("recalled".to_owned());
        let action = handle_key(&mut app, key(KeyCode::Up));
        assert!(matches!(action, Action::None));
        assert!(app.focused);
        assert_eq!(app.input.text, "recalled");

        app.focused = false;
        app.queued.push(crate::app::state::QueuedMessage {
            text: "queued".to_owned(),
            images: Vec::new(),
        });
        let action = handle_key(&mut app, key_mod(KeyCode::Up, KeyModifiers::ALT));
        assert!(matches!(action, Action::None));
        assert!(app.focused);
        assert_eq!(app.input.text, "queued\nrecalled");
    }

    fn sample_image(data: &str) -> moros_core::session::SessionImageInput {
        moros_core::session::SessionImageInput {
            media_type: moros_core::events::ImageMediaType::Png,
            data: data.to_owned(),
            width: 2,
            height: 2,
            source_url: None,
        }
    }

    #[test]
    fn queued_recall_restores_images_and_prepends_draft() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.input_insert("keep ");
        app.insert_image_marker("draft.png", sample_image("RERERA=="))
            .unwrap();
        app.input_insert("tail");
        let draft_text = app.input.text.clone();
        let draft_token = app.pending_images[0].token.clone();

        let queued_image = crate::app::paste::pending_image("queued.png", sample_image("QkJCQg=="));
        let queued_token = queued_image.token.clone();
        let queued_text = format!("queued {queued_token}");
        app.queued.push(crate::app::state::QueuedMessage {
            text: queued_text.clone(),
            images: vec![queued_image.clone()],
        });
        app.focused = false;

        let action = handle_key(&mut app, key_mod(KeyCode::Up, KeyModifiers::ALT));
        assert!(matches!(action, Action::None));
        assert!(app.focused);
        assert_eq!(app.input.text, format!("{queued_text}\n{draft_text}"));
        assert_eq!(app.input.cursor, app.input.char_count());
        assert_eq!(app.pending_images.len(), 2);

        let attachments = app.attachments_for_prompt(&app.input.text);
        assert_eq!(
            attachments
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            vec!["queued.png", "draft.png"]
        );
        assert_eq!(attachments[0].token, queued_token);
        assert_eq!(attachments[1].token, draft_token);
        assert_eq!(attachments[0].image.data, "QkJCQg==");

        // 同 token 的再次撤回不重复堆叠附件，正文仍按原版前置拼接。
        let previous = app.input.text.clone();
        app.queued.push(crate::app::state::QueuedMessage {
            text: format!("again {queued_token}"),
            images: vec![queued_image],
        });
        let _ = handle_key(&mut app, key_mod(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.pending_images.len(), 2);
        assert_eq!(app.input.text, format!("again {queued_token}\n{previous}"));
    }

    #[test]
    fn queued_recall_keeps_draft_undo_and_marker_filter_removes_cancelled_image() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.input_insert("draft");
        let queued_image = crate::app::paste::pending_image("queued.png", sample_image("QkJCQg=="));
        let token = queued_image.token.clone();
        app.queued.push(crate::app::state::QueuedMessage {
            text: format!("queued {token}"),
            images: vec![queued_image],
        });

        let _ = handle_key(&mut app, key_mod(KeyCode::Up, KeyModifiers::ALT));
        let recalled_text = app.input.text.clone();
        assert_eq!(app.attachments_for_prompt(&recalled_text).len(), 1);

        // 删除正文里的图片标记后，仍留在 pending_images 的缓存数据不会被发送。
        app.input.text = recalled_text.replace(&token, "");
        app.input.cursor = app.input.char_count();
        assert!(app.attachments_for_prompt(&app.input.text).is_empty());

        // Ctrl+Z 恢复撤回前的草稿；残留附件也按旧正文过滤，不会误发。
        let _ = handle_key(&mut app, key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(app.input.text, "draft");
        assert!(app.pending_images.is_empty());
        assert!(app.attachments_for_prompt(&app.input.text).is_empty());
    }

    #[test]
    fn submit_while_running_queues_full_attachment_and_recall_restores_it() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.running = true;
        app.input_insert("look ");
        app.insert_image_marker("shot.png", sample_image("QkJCQg=="))
            .unwrap();
        let sent_text = app.input.text.trim().to_owned();
        let token = app.pending_images[0].token.clone();

        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(action, Action::None));
        assert!(app.pending_images.is_empty());
        assert!(app.input.text.is_empty());
        assert_eq!(app.queued.len(), 1);
        assert_eq!(app.queued[0].text, sent_text);
        assert_eq!(app.queued[0].images.len(), 1);
        assert_eq!(app.queued[0].images[0].name, "shot.png");
        assert_eq!(app.queued[0].images[0].token, token);

        app.running = false;
        let _ = handle_key(&mut app, key_mod(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.input.text, sent_text);
        let attachments = app.attachments_for_prompt(&app.input.text);
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].name, "shot.png");
        assert_eq!(attachments[0].image.data, "QkJCQg==");
    }

    #[test]
    fn direct_submit_filters_removed_marker_and_keeps_order() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.insert_image_marker("first.png", sample_image("RkFBQQ=="))
            .unwrap();
        app.insert_image_marker("second.png", sample_image("U0VDTw=="))
            .unwrap();
        let first_token = app.pending_images[0].token.clone();
        let second_token = app.pending_images[1].token.clone();
        app.input.text = format!("second {second_token} first {first_token}");
        app.input.cursor = app.input.char_count();

        let action = handle_key(&mut app, key(KeyCode::Enter));
        let Action::Submit { prompt, images, .. } = action else {
            panic!("expected submit");
        };
        assert!(prompt.contains(&first_token));
        assert_eq!(
            images
                .iter()
                .map(|item| item.image.data.as_str())
                .collect::<Vec<_>>(),
            vec!["U0VDTw==", "RkFBQQ=="]
        );

        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.insert_image_marker("keep.png", sample_image("RkFBQQ=="))
            .unwrap();
        let keep_token = app.pending_images[0].token.clone();
        app.insert_image_marker("drop.png", sample_image("U0VDTw=="))
            .unwrap();
        let drop_token = app.pending_images[1].token.clone();
        app.input.text = format!("keep {keep_token}");
        app.input.cursor = app.input.char_count();
        let action = handle_key(&mut app, key(KeyCode::Enter));
        let Action::Submit { prompt, images, .. } = action else {
            panic!("expected submit");
        };
        assert!(!prompt.contains(&drop_token));
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].image.data, "RkFBQQ==");
    }

    #[test]
    fn alt_down_discards_and_extra_modifiers_do_not_touch_queue() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.input_insert("draft");
        let queued_image = crate::app::paste::pending_image("queued.png", sample_image("QkJCQg=="));
        for text in ["older", "newer"] {
            app.queued.push(crate::app::state::QueuedMessage {
                text: text.to_owned(),
                images: vec![queued_image.clone()],
            });
        }

        for modifiers in [
            KeyModifiers::ALT | KeyModifiers::CONTROL,
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        ] {
            let _ = handle_key(&mut app, key_mod(KeyCode::Up, modifiers));
            assert_eq!(app.queued.len(), 2);
            assert_eq!(app.input.text, "draft");
            assert!(app.pending_images.is_empty());
            let _ = handle_key(&mut app, key_mod(KeyCode::Down, modifiers));
            assert_eq!(app.queued.len(), 2);
        }

        let _ = handle_key(&mut app, key_mod(KeyCode::Down, KeyModifiers::ALT));
        assert_eq!(app.queued.len(), 1);
        assert_eq!(app.queued[0].text, "older");
        assert_eq!(app.input.text, "draft");
        assert!(app.pending_images.is_empty());
    }

    #[test]
    fn expand_paste_click_requires_registered_marker_and_resets_history() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        let pasted = "一\n二\n三\n四";
        let (marker, _) = app.paste_store.insertion(pasted, "");
        app.input.text = format!("ab {marker} cd");
        app.input.cursor = app.input.char_count();
        app.input.history_index = Some(0);
        app.focused = false;
        let prefix_width = crate::term::text::display_width(app.input_prefix());
        let marker_col = prefix_width + 3;
        {
            let mut layout = app.layout.borrow_mut();
            layout.input_top = Some(7);
            layout.input_lines = 1;
            layout.input_rows = vec![app.input.text.clone()];
        }
        assert!(!expand_paste_at_click(&mut app, 6, marker_col));
        assert!(!expand_paste_at_click(&mut app, 7, prefix_width - 1));
        assert!(!expand_paste_at_click(&mut app, 7, marker_col - 1));
        assert_eq!(app.input.text, format!("ab {marker} cd"));
        assert!(!app.focused);

        assert!(expand_paste_at_click(&mut app, 7, marker_col));
        assert_eq!(app.input.text, format!("ab {pasted} cd"));
        assert_eq!(
            app.input.cursor,
            "ab ".chars().count() + pasted.chars().count()
        );
        assert!(app.focused);
        assert!(app.input.history_index.is_none());
        assert!(!app.paste_store.entries.is_empty());

        // 未登记的伪造标记不能展开。
        app.input.text = "[Pasted #99: 4 lines]".to_owned();
        app.paste_store.entries.clear();
        app.layout.borrow_mut().input_rows = vec![app.input.text.clone()];
        let before = app.input.text.clone();
        assert!(!expand_paste_at_click(&mut app, 7, prefix_width + 3));
        assert_eq!(app.input.text, before);
    }

    fn test_app_with_layout(width: usize, height: usize, main_height: usize) -> App {
        let app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        let mut layout = app.layout.borrow_mut();
        layout.width = width;
        layout.height = height;
        layout.main_height = main_height;
        drop(layout);
        app
    }

    fn approval_prompt(tool: &str, args: serde_json::Value) -> crate::app::state::ApprovalPrompt {
        crate::app::state::ApprovalPrompt::new(moros_core::harness::ApprovalRequest {
            id: "req".to_owned(),
            tool: tool.to_owned(),
            args,
            reason: String::new(),
            risk: moros_core::events::Risk::Medium,
        })
    }

    #[test]
    fn approval_two_action_mapping_ignores_h_l_and_blocks_always() {
        let mut app = test_app_with_layout(80, 24, 18);
        let mut prompt = approval_prompt("bash", serde_json::json!({"command": "git status"}));
        prompt.save_short = None;
        app.approval = Some(prompt);

        // 原版只认左右方向键，h/l 不再在动作间移动。
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('l'))),
            Action::None
        ));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('h'))),
            Action::None
        ));
        assert_eq!(app.approval.as_ref().unwrap().selection, 0);
        // 两动作模式下没有「本会话放行」。
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('a'))),
            Action::None
        ));
        assert!(app.approval.is_some());

        let _ = handle_key(&mut app, key(KeyCode::Right));
        assert_eq!(app.approval.as_ref().unwrap().selection, 1);
        let _ = handle_key(&mut app, key(KeyCode::Right));
        assert_eq!(app.approval.as_ref().unwrap().selection, 1);
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            action,
            Action::ResolveApproval(ApprovalDecision::Deny)
        ));
        assert!(app.approval.is_none());
        assert_eq!(
            app.pending_approval_resolution,
            Some(ApprovalDecision::Deny)
        );

        let mut app = test_app_with_layout(80, 24, 18);
        app.approval = Some(approval_prompt(
            "bash",
            serde_json::json!({"command": "git status"}),
        ));
        let _ = handle_key(&mut app, key(KeyCode::Right));
        assert_eq!(app.approval.as_ref().unwrap().selection, 1);
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            action,
            Action::ResolveApproval(ApprovalDecision::AllowSession)
        ));
    }

    #[test]
    fn approval_detail_guard_scroll_falls_back_to_transcript_and_ctrl_e() {
        let mut app = test_app_with_layout(80, 24, 8);
        app.approval = Some(approval_prompt(
            "bash",
            serde_json::Value::String("line\n".repeat(20)),
        ));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('d'))),
            Action::None
        ));
        assert!(app.approval.as_ref().unwrap().expanded);
        assert_eq!(app.approval.as_ref().unwrap().scroll, 0);

        let _ = handle_key(&mut app, key(KeyCode::PageDown));
        // 可视 15 行、总 21 行，上限 6。
        assert_eq!(app.approval.as_ref().unwrap().scroll, 6);
        let _ = handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(app.approval.as_ref().unwrap().scroll, 6);
        let _ = handle_key(&mut app, key(KeyCode::Up));
        let _ = handle_key(&mut app, key(KeyCode::Up));
        assert_eq!(app.approval.as_ref().unwrap().scroll, 4);
        let _ = handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(app.approval.as_ref().unwrap().scroll, 0);

        let _ = handle_key(&mut app, key(KeyCode::Char('d')));
        assert!(!app.approval.as_ref().unwrap().expanded);
        assert_eq!(app.approval.as_ref().unwrap().scroll, 0);

        // 终端过矮（rows=8）时不允许展开，d 不再把面板撑出屏幕。
        app.layout.borrow_mut().height = 8;
        let _ = handle_key(&mut app, key(KeyCode::Char('d')));
        assert!(!app.approval.as_ref().unwrap().expanded);

        // 未展开时 PageUp/PageDown 滚对话流；Ctrl+E 切换最近可展开项。
        app.layout.borrow_mut().height = 24;
        app.layout.borrow_mut().main_height = 5;
        app.turns.push(crate::app::transcript::TranscriptTurn {
            prompt: "hello".to_owned(),
            response: vec![TranscriptLine::Thinking(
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
        app.scroll_top = 2;
        app.follow = false;
        let _ = handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(app.scroll_top, 0);
        let _ = handle_key(&mut app, key(KeyCode::PageDown));
        assert!(app.scroll_top > 0);

        app.follow = true;
        let mut ctrl_e = key(KeyCode::Char('e'));
        ctrl_e.modifiers = KeyModifiers::CONTROL;
        let _ = handle_key(&mut app, ctrl_e);
        let TranscriptLine::Thinking(thinking) = &app.turns[0].response[0] else {
            unreachable!()
        };
        assert!(thinking.expanded);
        assert!(!app.follow);
        assert!(app.approval.is_some());
    }

    #[test]
    fn command_menu_filter_prefers_prefix_and_falls_back_to_description() {
        let names = |query: &str| {
            filter_commands(query)
                .into_iter()
                .map(|item| item.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(""),
            vec![
                "model", "effort", "plan", "spec", "session", "review", "compact", "undo",
                "export", "skills", "mcps", "help", "new", "diff"
            ]
        );
        assert_eq!(names("re"), vec!["review"]);
        assert_eq!(names("summary"), vec!["compact"]);
        assert_eq!(names("MCP SERVER"), vec!["mcps"]);
        assert!(names("no-such-command").is_empty());
    }

    #[test]
    fn command_menu_refresh_preserves_highlight_and_keeps_empty_menu() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.input.history.push("old prompt".to_owned());
        app.set_input("/", usize::MAX);
        assert!(matches!(refresh_menu_after_input(&mut app), Action::None));
        assert!(matches!(
            app.menu.as_ref(),
            Some(Menu::Command { items, state }) if items.len() == 14 && state.selected == 0
        ));
        for _ in 0..4 {
            let _ = handle_key(&mut app, key(KeyCode::Down));
        }
        assert_eq!(app.menu.as_ref().unwrap().state().selected, 4);
        assert_eq!(app.input.text, "/");
        assert!(app.input.history_index.is_none());

        let _ = handle_key(&mut app, key(KeyCode::Char('s')));
        assert_eq!(app.input.text, "/s");
        let names = |menu: &Menu| match menu {
            Menu::Command { items, state } => (
                items
                    .iter()
                    .map(|item| item.name.clone())
                    .collect::<Vec<_>>(),
                state.selected,
            ),
            _ => unreachable!(),
        };
        assert_eq!(
            names(app.menu.as_ref().unwrap()),
            (
                vec!["spec".to_owned(), "session".to_owned(), "skills".to_owned()],
                1
            )
        );

        let _ = handle_key(&mut app, key(KeyCode::Char('p')));
        assert_eq!(
            names(app.menu.as_ref().unwrap()),
            (vec!["spec".to_owned()], 0)
        );

        for ch in ['x', 'y', 'z'] {
            let _ = handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        assert_eq!(app.input.text, "/spxyz");
        assert!(matches!(
            app.menu.as_ref(),
            Some(Menu::Command { items, state }) if items.is_empty() && state.selected == 0
        ));
    }

    #[test]
    fn command_menu_escape_stays_dismissed_until_text_is_edited() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/he", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(app.menu, Some(Menu::Command { .. })));

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Action::None
        ));
        assert!(app.menu.is_none());
        assert!(app.command_menu_dismissed);
        assert_eq!(app.input.text, "/he");

        assert!(matches!(refresh_menu_after_input(&mut app), Action::None));
        assert!(app.menu.is_none());

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('l'))),
            Action::None
        ));
        assert_eq!(app.input.text, "/hel");
        assert!(!app.command_menu_dismissed);
        assert!(matches!(
            app.menu.as_ref(),
            Some(Menu::Command { items, state })
                if items.len() == 1 && items[0].name == "help" && state.selected == 0
        ));
    }

    #[test]
    fn command_space_opens_submenus_and_other_commands_close_menu() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/model", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char(' '))),
            Action::RefreshModels
        ));
        assert_eq!(app.input.text, "/model ");
        assert!(app.menu.is_none());

        app.set_input("/effort ", usize::MAX);
        assert!(matches!(
            refresh_menu_after_input(&mut app),
            Action::OpenEffortMenu
        ));
        assert!(app.menu.is_none());

        app.set_input("/session ", usize::MAX);
        assert!(matches!(
            refresh_menu_after_input(&mut app),
            Action::RefreshSessions
        ));
        assert!(app.menu.is_none());

        for text in ["/model p/m ", "/help ", "/unknown "] {
            app.set_input(text, usize::MAX);
            assert!(matches!(refresh_menu_after_input(&mut app), Action::None));
            assert!(app.menu.is_none());
        }
    }

    #[test]
    fn command_menu_refresh_keeps_modal_menu_and_edit_closes_modal() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/he", usize::MAX);
        app.menu = Some(Menu::Effort {
            state: MenuListState {
                selected: 1,
                scroll: 0,
            },
            items: vec!["low".to_owned(), "high".to_owned()],
            current: "low".to_owned(),
        });
        assert!(matches!(refresh_menu_after_input(&mut app), Action::None));
        assert!(matches!(
            app.menu.as_ref(),
            Some(Menu::Effort { state, items, .. })
                if state.selected == 1 && items == &["low".to_owned(), "high".to_owned()]
        ));

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('l'))),
            Action::None
        ));
        assert_eq!(app.input.text, "/hel");
        assert!(matches!(
            app.menu.as_ref(),
            Some(Menu::Command { items, .. }) if items.len() == 1 && items[0].name == "help"
        ));
    }

    #[test]
    fn command_menu_enter_executes_highlighted_command_and_records_typed_input() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/he", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert!(matches!(app.page, Some(PageState::Help)));
        assert!(app.input.text.is_empty());
        assert!(app.menu.is_none());
        assert_eq!(app.input.history, vec!["/he".to_owned()]);

        app.page = None;
        app.input.history.clear();
        app.set_input("/", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::ModelCommand(target) if target.is_empty()
        ));
        assert_eq!(app.input.text, "/model ");
        assert!(app.menu.is_none());
        assert_eq!(app.input.history, vec!["/".to_owned()]);
    }

    #[test]
    fn unknown_command_enter_uses_warning_and_does_not_record_history() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/xyz", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(
            app.menu.as_ref(),
            Some(Menu::Command { items, .. }) if items.is_empty()
        ));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert_eq!(app.input.text, "/xyz");
        assert!(app.menu.is_none());
        assert_eq!(
            app.status.tone,
            Some(crate::app::state::StatusTone::Warning)
        );
        assert_eq!(app.status.text, crate::app::copy::unknown_command("/xyz"));
        assert!(app.status.notice_until.is_some());
        assert!(app.input.history.is_empty());
    }

    #[test]
    fn command_enter_respects_running_and_image_loading_guards() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/compact", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        app.running = true;
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert_eq!(app.input.text, "/compact");
        assert!(app.menu.is_none());
        assert!(app.command_menu_dismissed);
        assert_eq!(app.status.text, crate::app::copy::wait_for_turn("/compact"));
        assert!(app.input.history.is_empty());

        app.running = false;
        app.command_menu_dismissed = false;
        app.set_input("/he", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        app.image_loading = true;
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert_eq!(app.input.text, "/he");
        assert!(matches!(app.menu, Some(Menu::Command { .. })));
        assert_eq!(app.status.text, crate::app::copy::IMAGE_STILL_READING);
        assert!(app.page.is_none());
        assert!(app.input.history.is_empty());
    }

    #[test]
    fn command_menu_mouse_completion_only_fills_without_executing_or_opening_submenu() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.set_input("/he", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(
            complete_command_menu(&mut app, false),
            Action::None
        ));
        assert_eq!(app.input.text, "/help ");
        assert!(app.menu.is_none());
        assert!(app.page.is_none());

        app.set_input("/mo", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(
            complete_command_menu(&mut app, false),
            Action::None
        ));
        assert_eq!(app.input.text, "/model ");
        assert!(app.menu.is_none());

        app.set_input("/mo", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        assert!(matches!(
            complete_menu_selection(&mut app, false),
            Action::RefreshModels
        ));
        assert_eq!(app.input.text, "/model ");
        assert!(matches!(app.menu, Some(Menu::Model { .. })));
    }

    #[test]
    fn review_command_routes_trimmed_scope_through_enter() {
        let meta = dummy_meta();
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            meta.clone(),
            PathBuf::from("."),
        );
        app.set_input("/review src/app.rs", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(action, Action::Review(args) if args == "src/app.rs"));
        assert!(app.input.text.is_empty());
        assert_eq!(
            app.input.history.last().map(String::as_str),
            Some("/review src/app.rs")
        );

        app.set_input("/review", usize::MAX);
        let _ = refresh_menu_after_input(&mut app);
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(action, Action::Review(args) if args.is_empty()));
        assert!(app.input.text.is_empty());
    }

    #[test]
    fn review_ctrl_c_keeps_cancelling_status_until_review_finishes() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));
        app.review_running = true;
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

        assert!(matches!(handle_key(&mut app, ctrl_c), Action::CancelReview));
        assert_eq!(app.status.text, crate::app::copy::CANCELLING_REVIEW);
        assert_eq!(app.status.tone, Some(crate::app::state::StatusTone::Notice));
        assert!(app.status.notice_until.is_none());
        assert!(app.exit_armed_until.is_some());

        assert!(matches!(handle_key(&mut app, ctrl_c), Action::Quit));
    }

    #[test]
    fn plugin_commands_route_and_block_in_plan_or_spec() {
        let meta = dummy_meta();
        let mut app = App::new("s".to_owned(), PathBuf::from("."), meta, PathBuf::from("."));

        app.set_input("/new", usize::MAX);
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            action,
            Action::PluginCommand { ref name, ref args } if name == "new" && args.is_empty()
        ));
        assert!(app.input.text.is_empty());
        assert_eq!(app.input.history.last().map(String::as_str), Some("/new"));

        app.set_input("/diff 12", usize::MAX);
        let action = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            action,
            Action::PluginCommand { ref name, ref args } if name == "diff" && args == "12"
        ));
        assert_eq!(
            app.input.history.last().map(String::as_str),
            Some("/diff 12")
        );

        app.plan_mode = true;
        app.set_input("/diff 12", usize::MAX);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert!(app.input.text.is_empty());
        assert_eq!(
            app.status.text,
            crate::app::copy::plugin_commands_blocked(true)
        );

        app.plan_mode = false;
        app.spec_active = Some(crate::app::state::SpecActive {
            slug: "demo".to_owned(),
            stage: crate::app::transcript::SpecStage::Requirements,
        });
        app.set_input("/new", usize::MAX);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert!(app.input.text.is_empty());
        assert_eq!(
            app.status.text,
            crate::app::copy::plugin_commands_blocked(false)
        );
    }

    #[test]
    fn config_unavailable_blocks_submit_preserves_draft_and_reports_reason() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.record_config_problem("bad providers.json");
        app.input_insert("hello ");
        app.insert_image_marker("pic.png", sample_image("QkJCQg=="))
            .unwrap();
        let before = app.input.text.clone();
        let expected_prompt = before.trim().to_owned();

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert_eq!(app.input.text, before);
        assert_eq!(app.pending_images.len(), 1);
        assert_eq!(app.input.history, vec![expected_prompt.clone()]);
        assert_eq!(app.status.text, crate::app::copy::CONFIGURATION_INVALID);
        let turn = app.turns.last().unwrap();
        assert_eq!(turn.prompt, expected_prompt);
        assert!(matches!(
            turn.response.last(),
            Some(TranscriptLine::Note { text, kind: crate::app::transcript::NoteKind::Error })
                if text == "Configuration unavailable · bad providers.json"
        ));
    }

    #[test]
    fn config_unavailable_blocks_model_effort_compact_and_submenu_completion() {
        for command in ["/model", "/effort", "/compact"] {
            let mut app = App::new(
                "s".to_owned(),
                PathBuf::from("."),
                dummy_meta(),
                PathBuf::from("."),
            );
            app.record_config_problem("broken config.toml");
            app.set_input(command, usize::MAX);
            assert!(matches!(
                handle_key(&mut app, key(KeyCode::Enter)),
                Action::None
            ));
            assert!(app.input.text.is_empty());
            assert_eq!(app.status.text, crate::app::copy::CONFIGURATION_INVALID);
            let turn = app.turns.last().unwrap();
            assert_eq!(turn.prompt, command);
            assert!(matches!(
                turn.response.last(),
                Some(TranscriptLine::Note { text, kind: crate::app::transcript::NoteKind::Error })
                    if text == "Configuration unavailable · broken config.toml"
            ));
        }

        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.record_config_problem("broken config.toml");
        app.menu = Some(Menu::Command {
            state: Default::default(),
            items: vec![crate::app::menus::CommandItem {
                name: "model".to_owned(),
                description: String::new(),
                enabled: true,
            }],
        });
        assert!(matches!(
            complete_command_menu(&mut app, true),
            Action::None
        ));
        assert!(app.input.text.is_empty());
        assert!(matches!(
            app.turns.last().and_then(|turn| turn.response.last()),
            Some(TranscriptLine::Note { text, .. })
                if text == "Configuration unavailable · broken config.toml"
        ));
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

    #[test]
    fn empty_enter_drains_queue_only_when_idle_and_input_is_empty() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.queued.push(crate::app::state::QueuedMessage {
            text: "queued".to_owned(),
            images: Vec::new(),
        });

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::DrainQueue
        ));
        app.set_input("   ", 3);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        app.set_input("", 0);
        app.running = true;
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::None
        ));
        assert_eq!(app.queued.len(), 1);
    }

    #[test]
    fn esc_while_running_requests_abort_and_send_only_when_queue_has_messages() {
        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        app.running = true;
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Action::Abort
        ));
        app.queued.push(crate::app::state::QueuedMessage {
            text: "next".to_owned(),
            images: Vec::new(),
        });
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Action::AbortAndSend
        ));
    }

    #[test]
    fn plan_and_spec_escape_or_leave_resume_queue_while_approve_and_revise_wait() {
        use crate::app::state::{PlanReview, QueuedMessage, SpecReview};
        use crate::app::transcript::{SpecStage, TranscriptPlan, TranscriptSpec};

        let mut app = App::new(
            "s".to_owned(),
            PathBuf::from("."),
            dummy_meta(),
            PathBuf::from("."),
        );
        let push = |app: &mut App, text: &str| {
            app.queued.push(QueuedMessage {
                text: text.to_owned(),
                images: Vec::new(),
            });
        };

        push(&mut app, "after esc");
        app.page = Some(PageState::Plan(PlanReview {
            plan: TranscriptPlan {
                text: "plan".to_owned(),
            },
        }));
        let _ = handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.page.is_none());
        assert_eq!(app.pending_prompt.as_deref(), Some("after esc"));
        assert!(app.queued.is_empty());

        app.pending_prompt = None;
        push(&mut app, "after q");
        app.page = Some(PageState::Spec(SpecReview {
            spec: TranscriptSpec {
                stage: SpecStage::Requirements,
                text: "req".to_owned(),
            },
        }));
        let action = handle_key(&mut app, key(KeyCode::Char('q')));
        assert!(matches!(action, Action::SpecLeave));
        assert!(app.page.is_none());
        assert_eq!(app.pending_prompt.as_deref(), Some("after q"));
        assert!(app.queued.is_empty());

        app.pending_prompt = None;
        push(&mut app, "waits for approval");
        app.page = Some(PageState::Plan(PlanReview {
            plan: TranscriptPlan {
                text: "plan".to_owned(),
            },
        }));
        let action = handle_key(&mut app, key(KeyCode::Char('a')));
        assert!(matches!(action, Action::PlanApprove));
        assert!(app.pending_prompt.is_none());
        assert_eq!(app.queued.len(), 1);

        app.page = Some(PageState::Spec(SpecReview {
            spec: TranscriptSpec {
                stage: SpecStage::Tasks,
                text: "tasks".to_owned(),
            },
        }));
        let action = handle_key(&mut app, key(KeyCode::Char('r')));
        assert!(matches!(action, Action::SpecRevise(ref prefix) if !prefix.is_empty()));
        assert!(app.pending_prompt.is_none());
        assert_eq!(app.queued.len(), 1);

        app.running = true;
        app.page = Some(PageState::Plan(PlanReview {
            plan: TranscriptPlan {
                text: "plan".to_owned(),
            },
        }));
        let _ = handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.page.is_none());
        assert!(app.pending_prompt.is_none());
        assert_eq!(app.queued.len(), 1);
    }

    #[test]
    fn running_plan_and_spec_page_actions_wait_close_with_notice_and_keep_state() {
        use crate::app::copy::{PLAN_APPROVE_WHILE_TURN, SPEC_APPROVE_WHILE_TURN, wait_for_turn};
        use crate::app::state::{PlanReview, QueuedMessage, SpecActive, SpecReview, StatusTone};
        use crate::app::transcript::{SpecStage, TranscriptPlan, TranscriptSpec};

        let cases = vec![
            ("plan", 'a', PLAN_APPROVE_WHILE_TURN.to_owned()),
            ("plan", 'r', wait_for_turn("Plan mode")),
            ("plan", 'q', wait_for_turn("Plan mode")),
            ("spec", 'a', SPEC_APPROVE_WHILE_TURN.to_owned()),
            ("spec", 'r', wait_for_turn("Spec mode")),
            ("spec", 'q', wait_for_turn("Spec mode")),
        ];
        for (kind, ch, expected_notice) in cases {
            let mut app = App::new(
                "s".to_owned(),
                PathBuf::from("."),
                dummy_meta(),
                PathBuf::from("."),
            );
            app.running = true;
            app.plan_mode = true;
            app.spec_active = Some(SpecActive {
                slug: "demo".to_owned(),
                stage: SpecStage::Design,
            });
            app.info.spec = app.spec_active.clone();
            app.set_input("draft stays", 5);
            app.queued.push(QueuedMessage {
                text: "next".to_owned(),
                images: Vec::new(),
            });
            app.page = Some(if kind == "plan" {
                PageState::Plan(PlanReview {
                    plan: TranscriptPlan {
                        text: "plan".to_owned(),
                    },
                })
            } else {
                PageState::Spec(SpecReview {
                    spec: TranscriptSpec {
                        stage: SpecStage::Design,
                        text: "design".to_owned(),
                    },
                })
            });

            let action = handle_key(&mut app, key(KeyCode::Char(ch)));

            assert!(
                matches!(action, Action::None),
                "{kind} page '{ch}' must not dispatch an action while running"
            );
            assert!(app.page.is_none(), "{kind} page '{ch}' closes immediately");
            assert_eq!(app.input.text, "draft stays");
            assert_eq!(app.input.cursor, 5);
            assert!(app.pending_prompt.is_none());
            assert_eq!(app.queued.len(), 1);
            assert!(app.plan_mode);
            let active = app.spec_active.as_ref().expect("spec remains active");
            assert_eq!(active.slug, "demo");
            assert_eq!(active.stage, SpecStage::Design);
            assert_eq!(app.status.text, expected_notice);
            assert_eq!(app.status.tone, Some(StatusTone::Notice));
            assert!(app.status.notice_until.is_some());
        }
    }
}
