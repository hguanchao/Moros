//! 键盘分派：固定顺序对齐原 `app/input/dispatch.ts`。

#[cfg(test)]
use std::time::Instant;

use crossterm::event::KeyEvent;
use moros_core::events::QuestionOutcome;
use moros_core::harness::ApprovalDecision;

use crate::app::menus::{
    Menu, MenuListState, filter_commands, filter_files, filter_skills, find_at_token,
    find_skill_token, format_file_reference, is_image_path,
};
use crate::app::state::{App, PageState};
use crate::app::transcript::TranscriptLine;
#[cfg(test)]
use crossterm::event::{KeyCode, KeyModifiers};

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
    OpenLink(String),
    PluginCommand {
        name: String,
        args: String,
    },
}

pub fn handle_key(app: &mut App, key: KeyEvent) -> Action {
    first_action(crate::app::dispatch::handle_crossterm_event(
        app,
        crossterm::event::Event::Key(key),
    ))
}

#[cfg(test)]
pub(crate) fn handle_menu_key(app: &mut App, key: KeyEvent) -> Action {
    crate::app::dispatch::handle_menu_key_event(app, key)
}

#[cfg(test)]
pub(crate) fn handle_page_input(app: &mut App, key: KeyEvent) -> Action {
    crate::app::dispatch::handle_page_key_event(app, key)
}

fn first_action(actions: Vec<Action>) -> Action {
    actions
        .into_iter()
        .find(|a| !matches!(a, Action::None))
        .unwrap_or(Action::None)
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
    app.toast.notice(crate::app::copy::CONFIGURATION_INVALID);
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
        app.toast
            .warning(crate::app::copy::unknown_command(&format!("/{name}")));
        return Action::None;
    }
    // 一轮进行中只放行不碰对话的命令；输入保持原样便于修改。
    if app.running && !matches!(name, "help" | "model" | "effort") {
        app.menu = None;
        app.command_menu_dismissed = true;
        app.toast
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
            app.toast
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

    // 1. 命令补全（对应 updateCommandMenu）
    if let Some(after_slash) = text.strip_prefix('/') {
        app.file_menu_scan_start = None;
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
        if !after_slash.contains(' ') {
            let query = after_slash.to_ascii_lowercase();
            let previous = match &app.menu {
                Some(Menu::Command { items, state }) => {
                    items.get(state.selected).map(|item| item.name.clone())
                }
                _ => None,
            };
            let items = filter_commands(after_slash);
            let selected = if items.is_empty() {
                0
            } else {
                items
                    .iter()
                    .position(|item| item.name.to_lowercase() == query)
                    .or_else(|| {
                        previous
                            .as_deref()
                            .and_then(|name| items.iter().position(|item| item.name == name))
                    })
                    .unwrap_or(0)
            };
            app.menu = Some(Menu::Command {
                state: MenuListState {
                    selected,
                    scroll: 0,
                    hover: None,
                    pressed: None,
                },
                items,
            });
        } else {
            app.menu = None;
        }
        return Action::None;
    }

    // 2. 文件补全（对应 updateFileMenu，优先于技能补全）
    if matches!(app.menu, Some(Menu::Command { .. })) {
        app.menu = None;
    }
    if !app.file_menu_dismissed
        && let Some(token) = find_at_token(&text, cursor)
    {
        if app.file_menu_scan_start != Some(token.start) {
            app.file_menu_scan_start = Some(token.start);
            app.workspace_files = crate::app::menus::collect_workspace_files(&app.project_root);
        }
        let items = filter_files(&app.workspace_files, &token.query, 200);
        let previous = match &app.menu {
            Some(Menu::File {
                items: prev_items,
                state,
                ..
            }) => prev_items.get(state.selected).cloned(),
            _ => None,
        };
        let selected = previous
            .as_ref()
            .and_then(|prev| items.iter().position(|item| item == prev))
            .unwrap_or(0);
        app.menu = Some(Menu::File {
            state: MenuListState {
                selected,
                scroll: 0,
                hover: None,
                pressed: None,
            },
            items,
            token,
        });
        return Action::None;
    }
    if matches!(app.menu, Some(Menu::File { .. })) {
        app.menu = None;
    }
    app.file_menu_scan_start = None;

    // 3. 技能补全（对应 updateSkillMenu）
    if !app.skill_menu_dismissed
        && let Some(token) = find_skill_token(&text, cursor)
    {
        let items = filter_skills(&app.skills, &token.query, 100);
        app.menu = Some(Menu::Skill {
            state: Default::default(),
            items,
            token,
        });
        return Action::None;
    }
    if matches!(app.menu, Some(Menu::Skill { .. })) {
        app.menu = None;
    }
    Action::None
}
#[cfg(test)]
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

pub(crate) fn submit_input(app: &mut App) -> Action {
    if app.review_running {
        app.toast.notice(crate::app::copy::REVIEW_RUNNING_CANCEL);
        return Action::None;
    }
    if app.image_loading {
        app.toast.notice(crate::app::copy::IMAGE_STILL_READING);
        return Action::None;
    }
    let raw = app.input.text.clone();
    let prompt = raw.trim().to_owned();
    if prompt.is_empty() {
        if raw.is_empty() && !app.queued.is_empty() {
            if app.running {
                app.banner.clear_tip(crate::app::banner::TipKind::SendNow);
                return Action::AbortAndSend;
            }
            return Action::DrainQueue;
        }
        return Action::None;
    }
    app.input.esc_clear_armed = false;
    app.banner.clear_on_submit();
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
            app.toast.notice(format!(
                "{count} queued · showing first {}",
                crate::app::copy::QUEUE_MAX_VISIBLE
            ));
        }
        app.banner.show_send_now_tip();
        refresh_inline_menu(app);
        return Action::None;
    }
    if !app.config_ready {
        // 配置不可用也按一次完整发送处理：清空正文、附件与命令菜单，把原因写进对话流错误行，
        // 不把旧草稿留在输入框里让使用者误以为没发出去。
        let _ = app.input.take();
        app.clear_attachments();
        app.input.reset_undo();
        app.menu = None;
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
    Action::Submit {
        prompt: expanded,
        images: attachments,
        queue: false,
    }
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

pub(crate) fn open_latest_viewer(app: &mut App) {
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
        None => app.toast.notice(crate::app::copy::NOTHING_TO_VIEW),
    }
}
/// 供菜单补全：输入变化后刷新触发菜单。
pub fn refresh_menu_after_input(app: &mut App) -> Action {
    refresh_inline_menu(app)
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
