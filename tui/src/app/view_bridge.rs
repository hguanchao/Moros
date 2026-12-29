//! 把 `App` 状态装配成整屏 `ScreenFrame`，逐行对齐原版 `runtime/geometry.ts`、`runtime/render.ts` 与 `runtime/pages.ts`。
//! 同时把最近一帧的 `TranscriptView`、菜单/审批/按钮命中几何缓存在线程本地，供鼠标处理按原版 `input/*.ts` 语义查询。

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use moros_core::harness::{ApprovalDecision, ApprovalMode};

use crate::app::copy::TERMINAL_TOO_SMALL;
use crate::app::menus::Menu;
use crate::app::question::QuestionPromptState as AppQuestionState;
use crate::app::state::{App, ApprovalPrompt, McpStatusTone, PageState, StatusTone, TrustAnswer};
use crate::app::transcript::{SubagentStatus, TranscriptHit, TranscriptHitTarget, TranscriptLine};
use crate::kit::input::input_metrics;
use crate::kit::menu::{MENU_MAX_VISIBLE, MenuListState as KitMenuState, keep_visible};
use crate::kit::sweep::AnimationFrame;
use crate::render::approval::{
    APPROVAL_PANEL_BASE_HEIGHT, ApprovalAnswer, ApprovalPromptData, approval_action_at,
    approval_panel_height, approval_preview_scroll_limit, render_approval_panel,
};
use crate::render::footer::{
    ChipTone, FooterChip, FooterChipKind, FooterInfo, FooterLayout,
    RuntimeStatus as RenderRuntimeStatus, RuntimeTone, input_view_lines, queue_height,
    render_footer,
};
use crate::render::pages::{
    MCP_ACTION_HEIGHT, PLAN_ACTION_HEIGHT, SPEC_ACTION_HEIGHT, SkillPageEntry, SkillScope,
    TrustPageInput, TrustSelection, VIEWER_ACTION_HEIGHT, framed_page, help_page_lines,
    mcps_action_lines, mcps_page_lines, plan_action_lines, plan_review_lines, render_page,
    skills_page_lines, spec_action_lines, spec_review_lines, trust_page_lines, trust_scroll_limit,
    viewer_action_lines, viewer_page_lines,
};
use crate::render::panels::{
    CommandMenuItem, ModelMenuItem, SessionMenuItem, SkillMenuItem, render_command_menu,
    render_effort_menu, render_file_menu, render_model_menu, render_session_menu,
    render_skill_menu,
};
use crate::render::question::{
    QuestionDraft, QuestionItem, QuestionOption, QuestionPromptState, QuestionRequestData,
    render_question_panel,
};
use crate::render::scroll_button::{ScrollButtonPlacement, scroll_button_placement};
use crate::render::todo::{TODO_PANEL_MAX_ITEMS, todo_panel_lines};
use crate::render::transcript::links::{VisibleLink, build_visible_links, highlight_link_segments};
use crate::render::transcript::scroll::{
    compute_sticky_layout, line_index_at_row, scroll_state, scrollbar_column, thumb,
};
use crate::render::transcript::selection::{
    SelectionPoint, SelectionRegion, selection_point, selection_spans, selection_text,
};
use crate::render::transcript::types::TranscriptView;
use crate::render::transcript::view::{
    build_transcript_view, measure_transcript_view, plan_header_in_view, render_transcript_view,
    spec_header_in_view, subagent_failure_row_in_view, subagent_group_header_in_view,
    thinking_block_in_view, todo_header_in_view, tool_block_in_view, tool_group_header_in_view,
    tool_header_in_view,
};
use crate::render::turn_status::{
    TURN_STATUS_MIN_WIDTH, TurnNotice, TurnStatusView, render_turn_status,
};
use crate::term::ansi::RESET;
use crate::term::screen::{
    CursorPosition, OverlayPlacement, ScreenCell, ScreenFrame, overlay_cells,
};
use crate::term::text::truncate_to_width;
use crate::term::theme::{MONITOR_FRAMES, SPINNER_FRAMES, WARNING};

pub const WHEEL_STEP: usize = 3;
pub const SCROLL_BUTTON_THRESHOLD: usize = 5;
pub const FULL_FOOTER_FIXED_LINES: usize = 5;
pub const COMPACT_FOOTER_FIXED_LINES: usize = 3;
pub const PANEL_BREATHING_MIN_HEIGHT: usize = 8;

#[derive(Debug, Clone, Copy)]
pub struct MenuMouseGeom {
    /// 菜单上边框在屏幕上的 1 基行号。
    pub panel_top1: usize,
    pub height: usize,
    pub item_count: usize,
    pub limit: usize,
    pub scroll: usize,
    pub cursor: usize,
}

impl MenuMouseGeom {
    pub fn contains(&self, row1: usize) -> bool {
        self.height > 0
            && row1 >= self.panel_top1
            && row1 < self.panel_top1.saturating_add(self.height)
    }

    pub fn hit_item(&self, row1: usize) -> Option<usize> {
        menu_index_at_row(
            row1,
            self.panel_top1,
            self.item_count,
            self.scroll,
            self.cursor,
            self.limit,
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ApprovalMouseGeom {
    /// 对应原版 `approvalPanelTop()`（= 对话流主区域底部，0 基下边界值）。
    pub panel_top: usize,
    pub panel_height: usize,
    pub detail_capacity: usize,
    pub action_row1: usize,
}

#[derive(Default)]
struct FrameCache {
    view: Option<TranscriptView>,
    main_height: usize,
    main_width: usize,
    scroll_top: usize,
    max_scroll: usize,
    transcript_shown: bool,
    button: Option<OverlayPlacement>,
    menu_geom: Option<MenuMouseGeom>,
    approval_geom: Option<ApprovalMouseGeom>,
    todo_panel_header_row1: Option<usize>,
    links: Vec<VisibleLink>,
}

thread_local! {
    static FRAME_CACHE: RefCell<FrameCache> = RefCell::new(FrameCache::default());
}

/// 在给定闭包里借用最近一帧的 `TranscriptView`（不克隆整棵视图）。
pub fn with_last_view<R>(f: impl FnOnce(&TranscriptView) -> R) -> Option<R> {
    FRAME_CACHE.with(|cache| {
        let cache = cache.borrow();
        cache.view.as_ref().map(f)
    })
}

pub fn last_frame_geometry() -> (usize, usize, usize, usize, bool) {
    FRAME_CACHE.with(|cache| {
        let c = cache.borrow();
        (
            c.main_height,
            c.main_width,
            c.scroll_top,
            c.max_scroll,
            c.transcript_shown,
        )
    })
}

pub fn last_menu_geom() -> Option<MenuMouseGeom> {
    FRAME_CACHE.with(|cache| cache.borrow().menu_geom)
}

pub fn last_approval_geom() -> Option<ApprovalMouseGeom> {
    FRAME_CACHE.with(|cache| cache.borrow().approval_geom)
}

pub fn last_button_placement() -> Option<OverlayPlacement> {
    FRAME_CACHE.with(|cache| cache.borrow().button)
}

pub fn last_todo_panel_header_row1() -> Option<usize> {
    FRAME_CACHE.with(|cache| cache.borrow().todo_panel_header_row1)
}

/// 最近一帧可见对话流中的逻辑链接数量（无对话流或页面时为 0）。
pub fn last_visible_link_count() -> usize {
    FRAME_CACHE.with(|cache| cache.borrow().links.len())
}

/// 最近一帧第 `index` 条可见链接的目标。
pub fn last_visible_link_target(index: usize) -> Option<String> {
    FRAME_CACHE.with(|cache| {
        cache
            .borrow()
            .links
            .get(index)
            .map(|link| link.target.clone())
    })
}

/// 1 基屏幕行列命中的可见链接目标。
pub fn link_at_last_view(row1: usize, col1: usize) -> Option<String> {
    FRAME_CACHE.with(|cache| {
        let cache = cache.borrow();
        if !cache.transcript_shown || row1 == 0 || col1 == 0 || row1 > cache.main_height {
            return None;
        }
        cache
            .links
            .iter()
            .find(|link| link.contains(row1, col1))
            .map(|link| link.target.clone())
    })
}

/// 给定滚动顶时，当前吸顶头占用的屏幕行数（含间隔行）。
pub fn sticky_header_rows_for_scroll(scroll_top: usize) -> usize {
    FRAME_CACHE.with(|cache| {
        let cache = cache.borrow();
        if !cache.transcript_shown {
            return 0;
        }
        let Some(view) = cache.view.as_ref() else {
            return 0;
        };
        let (top,) = scroll_state(view, cache.main_height, scroll_top);
        compute_sticky_layout(top, cache.main_height, &view.prompts)
            .header_rows()
            .min(cache.main_height)
    })
}

/// 用最近一帧的 `TranscriptView` 计算选区端点；`row1`/`col1` 为 1 基屏幕坐标。
pub fn selection_point_on_last_view(
    main_height: usize,
    scroll_top: usize,
    row1: usize,
    col1: usize,
) -> Option<TextPointBridge> {
    FRAME_CACHE.with(|cache| {
        let cache = cache.borrow();
        let view = cache.view.as_ref()?;
        let p = selection_point(view, main_height, scroll_top, row1, col1)?;
        Some(TextPointBridge {
            line: p.line,
            cell: p.cell,
        })
    })
}

/// 用最近一帧 `TranscriptView` 计算语义选区（双击选词 / 三击整段或表格），返回选区和复制文本。
pub fn semantic_selection_on_last_view(
    main_height: usize,
    scroll_top: usize,
    row1: usize,
    col1: usize,
    click_count: u8,
) -> Option<(SelectionRegion, String)> {
    FRAME_CACHE.with(|cache| {
        let cache = cache.borrow();
        let view = cache.view.as_ref()?;
        let hit = selection_point(view, main_height, scroll_top, row1, col1)?;
        let selection =
            crate::render::transcript::semantic::semantic_selection(view, hit, click_count)?;
        Some((
            SelectionRegion {
                anchor: selection.anchor,
                focus: selection.focus,
            },
            selection.text,
        ))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextPointBridge {
    pub line: usize,
    pub cell: usize,
}

pub fn selection_region_of(anchor: TextPointBridge, focus: TextPointBridge) -> SelectionRegion {
    SelectionRegion {
        anchor: SelectionPoint {
            line: anchor.line,
            cell: anchor.cell,
        },
        focus: SelectionPoint {
            line: focus.line,
            cell: focus.cell,
        },
    }
}

pub fn selection_text_on_last_view(region: &SelectionRegion) -> String {
    FRAME_CACHE.with(|cache| {
        let cache = cache.borrow();
        cache
            .view
            .as_ref()
            .map(|view| selection_text(view, region))
            .unwrap_or_default()
    })
}

pub fn tool_call_id_at_tool_header(
    turns: &[crate::app::transcript::TranscriptTurn],
    main_height: usize,
    scroll_top: usize,
    row1: usize,
) -> Option<String> {
    with_last_view(|view| {
        let (loc, member_index) = tool_header_in_view(view, main_height, scroll_top, row1)?;
        let line = turns.get(loc.turn)?.response.get(loc.line)?;
        match line {
            TranscriptLine::Tool(tool) if member_index.is_none() => Some(tool.call_id.clone()),
            TranscriptLine::ToolGroup { members, .. } => member_index
                .and_then(|m| members.get(m))
                .map(|t| t.call_id.clone()),
            _ => None,
        }
    })
    .flatten()
}

fn hit_from_loc(
    loc: crate::render::transcript::types::LineLoc,
    member: Option<usize>,
) -> TranscriptHit {
    let target = match member {
        Some(member) => TranscriptHitTarget::ToolMember {
            turn: loc.turn,
            line: loc.line,
            member,
        },
        None => TranscriptHitTarget::Tool {
            turn: loc.turn,
            line: loc.line,
        },
    };
    TranscriptHit::new(target)
}

/// 对应原版 `togglingTranscriptAt`（`runtime/view.ts`）的命中优先级与行/列边界。
pub fn toggle_target_on_last_view(
    turns: &[crate::app::transcript::TranscriptTurn],
    main_height: usize,
    scroll_top: usize,
    row1: usize,
    col1: usize,
    width: usize,
) -> Option<TranscriptHit> {
    if row1 == 0 || row1 > main_height || col1 == 0 || col1 >= width.saturating_sub(1) {
        return None;
    }
    with_last_view(|view| {
        if let Some(loc) = plan_header_in_view(view, main_height, scroll_top, row1) {
            return Some(TranscriptHit::new(TranscriptHitTarget::Plan {
                turn: loc.turn,
                line: loc.line,
            }));
        }
        if let Some(loc) = spec_header_in_view(view, main_height, scroll_top, row1) {
            return Some(TranscriptHit::new(TranscriptHitTarget::Spec {
                turn: loc.turn,
                line: loc.line,
            }));
        }
        if let Some(loc) = thinking_block_in_view(view, main_height, scroll_top, row1) {
            return Some(TranscriptHit::new(TranscriptHitTarget::Thinking {
                turn: loc.turn,
                line: loc.line,
            }));
        }
        if let Some(loc) = tool_group_header_in_view(view, main_height, scroll_top, row1) {
            return Some(TranscriptHit::new(TranscriptHitTarget::ToolGroup {
                turn: loc.turn,
                line: loc.line,
            }));
        }
        if let Some((loc, member_index)) = tool_block_in_view(view, main_height, scroll_top, row1) {
            return Some(hit_from_loc(loc, member_index));
        }
        if let Some(loc) = todo_header_in_view(view, main_height, scroll_top, row1) {
            return Some(TranscriptHit::new(TranscriptHitTarget::Todo {
                turn: loc.turn,
                line: loc.line,
            }));
        }
        if let Some(loc) = subagent_group_header_in_view(view, main_height, scroll_top, row1) {
            return Some(TranscriptHit::new(TranscriptHitTarget::SubagentGroup {
                turn: loc.turn,
                line: loc.line,
            }));
        }
        if let Some((loc, call_id)) =
            subagent_failure_row_in_view(view, main_height, scroll_top, row1)
            && let Some(crate::app::transcript::TranscriptLine::SubagentGroup(group)) =
                turns.get(loc.turn).and_then(|t| t.response.get(loc.line))
            && let Some(member) = group.members.iter().position(|m| m.call_id == call_id)
        {
            return Some(TranscriptHit::new(TranscriptHitTarget::SubagentMember {
                turn: loc.turn,
                line: loc.line,
                member,
            }));
        }
        None
    })
    .flatten()
}

pub fn scrollbar_scroll_top_for_row(row1: usize, main_height: usize, max_scroll: usize) -> usize {
    crate::render::transcript::scroll::scroll_top_for(row1, main_height, max_scroll)
}

pub fn menu_index_at_row(
    row1: usize,
    panel_top1: usize,
    item_count: usize,
    scroll_top: usize,
    cursor: usize,
    max_visible: usize,
) -> Option<usize> {
    let visible = item_count.min(max_visible);
    if visible == 0 {
        return None;
    }
    let offset = row1.checked_sub(panel_top1.saturating_add(1))?;
    if offset >= visible {
        return None;
    }
    let index = keep_visible(scroll_top, cursor, item_count, max_visible) + offset;
    (index < item_count).then_some(index)
}

pub fn epoch_now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn command_names() -> Vec<&'static str> {
    crate::app::copy::COMMAND_COPY
        .iter()
        .map(|(n, _)| *n)
        .collect()
}

pub fn command_name_of(input: &str) -> &str {
    if !input.starts_with('/') {
        return "";
    }
    let rest = &input[1..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    &rest[..end]
}

pub fn command_length_of_input(input: &str) -> usize {
    let typed = command_name_of(input);
    if !typed.is_empty() && command_names().contains(&typed) {
        typed.chars().count() + 1
    } else {
        0
    }
}

pub fn menu_visible_limit(width: usize, rows: usize, input: &str, cursor: usize) -> usize {
    let command_length = command_length_of_input(input);
    let input_lines = input_view_lines(input, width, cursor, command_length).len();
    let available = rows.saturating_sub(COMPACT_FOOTER_FIXED_LINES + input_lines + 2);
    available.clamp(1, MENU_MAX_VISIBLE)
}

pub fn is_menu_open(app: &App) -> bool {
    app.approval.is_some() || app.question.is_some() || app.menu.is_some()
}

pub fn is_modal_menu_open(app: &App) -> bool {
    matches!(
        app.menu,
        Some(Menu::Model { .. } | Menu::Effort { .. } | Menu::Session { .. })
    )
}

pub fn is_compact_footer(app: &App) -> bool {
    is_menu_open(app) || app.page.is_some()
}

/// 独立 Turn 状态行是否显示（活动回合/Review，或 idle 且仍有后台任务 watcher；
/// 无页面、审批、提问或菜单时）。
pub fn turn_status_visible(app: &App, width: usize) -> bool {
    width >= TURN_STATUS_MIN_WIDTH
        && !is_compact_footer(app)
        && app.trust.is_none()
        && app.page.is_none()
        && app.approval.is_none()
        && app.question.is_none()
        && (app.running || app.review_running || !app.background_tasks.is_empty())
}

fn risk_slug(risk: &moros_core::harness::RiskLevel) -> String {
    serde_json::to_value(risk)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{risk:?}").to_ascii_lowercase())
}

fn first_line_limit(text: &str, limit: usize) -> String {
    let line = text.split('\n').next().unwrap_or_default();
    let mut chars = line.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

pub fn approval_prompt_data(prompt: &ApprovalPrompt) -> ApprovalPromptData {
    let args = match &prompt.request.args {
        serde_json::Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    let summary_args = args.replace('\n', " ");
    ApprovalPromptData {
        tool: prompt.request.tool.clone(),
        risk: risk_slug(&prompt.request.risk),
        detail: prompt.request.reason.clone(),
        summary: Some(format!(
            "{} · {}",
            prompt.request.tool,
            first_line_limit(&summary_args, 120)
        )),
        preview: Some(args),
        preview_label: Some("Arguments".to_owned()),
        save_short: prompt.save_short.clone(),
    }
}

pub fn approval_selected(prompt: &ApprovalPrompt) -> ApprovalAnswer {
    match prompt.decision_for_selection(prompt.selection) {
        ApprovalDecision::Allow => ApprovalAnswer::Once,
        ApprovalDecision::AllowSession => ApprovalAnswer::Always,
        ApprovalDecision::Deny => ApprovalAnswer::Deny,
    }
}

pub fn answer_to_decision(answer: ApprovalAnswer) -> ApprovalDecision {
    match answer {
        ApprovalAnswer::Once => ApprovalDecision::Allow,
        ApprovalAnswer::Always => ApprovalDecision::AllowSession,
        ApprovalAnswer::Deny => ApprovalDecision::Deny,
    }
}

pub fn question_render_state(state: &AppQuestionState) -> QuestionPromptState {
    QuestionPromptState {
        id: state.id.clone(),
        request: QuestionRequestData {
            questions: state
                .request
                .questions
                .iter()
                .map(|q| QuestionItem {
                    header: q.header.clone(),
                    question: q.question.clone(),
                    options: q
                        .options
                        .iter()
                        .map(|o| QuestionOption {
                            label: o.label.clone(),
                            description: o.description.clone(),
                        })
                        .collect(),
                    multiple: Some(q.multi_select),
                })
                .collect(),
        },
        index: state.index,
        selection: state.selection,
        editing: state.editing,
        drafts: state
            .drafts
            .iter()
            .map(|d| QuestionDraft {
                selected: d.selected.clone(),
                custom: d.custom.clone(),
            })
            .collect(),
    }
}

fn kit_menu_state(
    state: &crate::app::menus::MenuListState,
    item_count: usize,
    limit: usize,
) -> KitMenuState {
    KitMenuState {
        cursor: if item_count == 0 {
            0
        } else {
            state.selected.min(item_count - 1)
        },
        scroll_top: keep_visible(state.scroll, state.selected, item_count, limit),
        hover: state.hover.filter(|&i| i < item_count),
        pressed: state.pressed.filter(|&i| i < item_count),
    }
}

pub fn menu_lines_of(app: &App, width: usize, rows: usize, limit: usize) -> Vec<String> {
    if app.page.is_some() || app.trust.is_some() {
        return Vec::new();
    }
    if let Some(prompt) = app.approval.as_ref() {
        return render_approval_panel(
            width,
            rows,
            &approval_prompt_data(prompt),
            approval_selected(prompt),
            prompt.expanded,
            prompt.scroll,
        );
    }
    if let Some(question) = app.question.as_ref() {
        return render_question_panel(width, &question_render_state(question));
    }
    let Some(menu) = app.menu.as_ref() else {
        return Vec::new();
    };
    let state = kit_menu_state(menu.state(), menu.len(), limit);
    match menu {
        Menu::Command { items, .. } => {
            let items: Vec<CommandMenuItem> = items
                .iter()
                .map(|item| CommandMenuItem {
                    name: item.name.clone(),
                    description: item.description.clone(),
                    enabled: item.enabled,
                    hidden: false,
                })
                .collect();
            render_command_menu(width, &state, &items, limit)
        }
        Menu::Model { items, .. } => {
            let items: Vec<ModelMenuItem> = items
                .iter()
                .map(|item| ModelMenuItem {
                    provider: item.provider.clone(),
                    model: item.model.clone(),
                    name: item.name.clone(),
                    current: item.current,
                })
                .collect();
            render_model_menu(width, &state, &items, limit)
        }
        Menu::Effort { current, .. } => {
            let level = if current.is_empty() {
                &app.effort
            } else {
                current
            };
            render_effort_menu(width, &state, level, limit)
        }
        Menu::Session { items, .. } => {
            let items: Vec<SessionMenuItem> = items
                .iter()
                .map(|item| SessionMenuItem {
                    id: item.id.clone(),
                    title: item.title.clone(),
                    time: item.time.clone(),
                    current: item.current,
                    forked_from: item.forked_from.clone(),
                })
                .collect();
            render_session_menu(width, &state, &items, limit)
        }
        Menu::File { items, .. } => render_file_menu(width, &state, items, limit),
        Menu::Skill { items, .. } => {
            let items: Vec<SkillMenuItem> = items
                .iter()
                .map(|item| SkillMenuItem {
                    name: item.name.clone(),
                    description: item.description.clone(),
                    scope: item.scope.clone(),
                })
                .collect();
            render_skill_menu(width, &state, &items, limit)
        }
    }
}

pub fn approval_detail_capacity(app: &App, width: usize, rows: usize) -> isize {
    let Some(prompt) = app.approval.as_ref() else {
        return 0;
    };
    let height = approval_panel_height(&approval_prompt_data(prompt), prompt.expanded, width, rows);
    height as isize - APPROVAL_PANEL_BASE_HEIGHT as isize
}

pub fn approval_scroll_limit(app: &App, width: usize, rows: usize) -> usize {
    let Some(prompt) = app.approval.as_ref() else {
        return 0;
    };
    approval_preview_scroll_limit(&approval_prompt_data(prompt), true, width, rows)
}

pub fn menu_height_of(app: &App, width: usize, rows: usize, limit: usize) -> usize {
    menu_lines_of(app, width, rows, limit).len()
}

fn footer_height_formula(
    app: &App,
    width: usize,
    _rows: usize,
    menu_h: usize,
    input_lines: usize,
) -> usize {
    if app.approval.is_some() || app.question.is_some() {
        return menu_h;
    }
    if app.page.is_some() || app.trust.is_some() {
        return 0;
    }
    let banner_h = usize::from(app.banner.has_visible(width));
    if !is_compact_footer(app) {
        let turn_h = usize::from(turn_status_visible(app, width));
        return FULL_FOOTER_FIXED_LINES
            + queue_height(app.queued.len())
            + turn_h
            + input_lines
            + banner_h;
    }
    COMPACT_FOOTER_FIXED_LINES + input_lines + menu_h + banner_h
}

pub fn footer_height(app: &App, width: usize, rows: usize) -> usize {
    let limit = menu_visible_limit(width, rows, &app.input.text, app.input.cursor);
    let menu_h = menu_height_of(app, width, rows, limit);
    let input_lines = input_view_lines(
        &app.input.text,
        width,
        app.input.cursor,
        command_length_of_input(&app.input.text),
    )
    .len();
    footer_height_formula(app, width, rows, menu_h, input_lines)
}

fn todo_panel_allowed(app: &App) -> bool {
    app.trust.is_none()
        && app.page.is_none()
        && app.approval.is_none()
        && app.question.is_none()
        && !app.plan_mode
        && app.spec_active.is_none()
        && app
            .current_todo
            .as_ref()
            .is_some_and(|todo| !todo.items.is_empty() && !todo.is_finished())
}

pub fn todo_panel_height(app: &App, width: usize, rows: usize) -> usize {
    if !todo_panel_allowed(app) {
        return 0;
    }
    let footer_h = footer_height(app, width, rows);
    let breathing = if rows.saturating_sub(footer_h) >= PANEL_BREATHING_MIN_HEIGHT {
        1
    } else {
        0
    };
    let todo = app.current_todo.as_ref().expect("checked");
    let shown = todo.items.len().min(TODO_PANEL_MAX_ITEMS);
    let overflow = usize::from(todo.items.len() > TODO_PANEL_MAX_ITEMS);
    if todo.collapsed {
        breathing + 1
    } else {
        breathing + 1 + shown + overflow
    }
}

pub fn main_area_height(app: &App, width: usize, rows: usize) -> usize {
    rows.saturating_sub(footer_height(app, width, rows) + todo_panel_height(app, width, rows))
}

pub fn approval_panel_top(app: &App, width: usize, rows: usize) -> usize {
    rows.saturating_sub(footer_height(app, width, rows))
}

fn help_command_items() -> Vec<CommandMenuItem> {
    crate::app::menus::builtin_commands(|_| true)
        .into_iter()
        .map(|c| CommandMenuItem {
            name: c.name,
            description: c.description,
            enabled: c.enabled,
            hidden: false,
        })
        .collect()
}

fn user_home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn page_content_and_actions(app: &mut App, width: usize) -> (Vec<String>, Vec<String>) {
    let Some(page) = app.page.as_ref() else {
        return (Vec::new(), Vec::new());
    };
    match page {
        PageState::Help => (help_page_lines(width, &help_command_items()), Vec::new()),
        PageState::Skills { user, project } => {
            let mut entries: Vec<SkillPageEntry> = app
                .skills
                .iter()
                .map(|s| SkillPageEntry {
                    name: s.name.clone(),
                    description: s.description.clone(),
                    note: None,
                    scope: if s.scope == "user" {
                        SkillScope::User
                    } else {
                        SkillScope::Project
                    },
                })
                .collect();
            if entries.is_empty() {
                for name in user {
                    entries.push(SkillPageEntry {
                        name: name.clone(),
                        description: String::new(),
                        note: None,
                        scope: SkillScope::User,
                    });
                }
                for name in project {
                    entries.push(SkillPageEntry {
                        name: name.clone(),
                        description: String::new(),
                        note: None,
                        scope: SkillScope::Project,
                    });
                }
            }
            let dirs = vec![
                moros_core::skills::user_skills_directory(&user_home_dir())
                    .display()
                    .to_string(),
                moros_core::skills::project_skills_directory(&app.project_root)
                    .display()
                    .to_string(),
            ];
            (skills_page_lines(width, &entries, &dirs), Vec::new())
        }
        PageState::Mcps {
            servers,
            status,
            status_tone,
        } => {
            let entries: Vec<crate::kit::page::PageEntry> = servers
                .iter()
                .map(|s| crate::kit::page::PageEntry {
                    name: s.name.clone(),
                    description: s.description.clone(),
                    note: s.note.clone(),
                    selected: false,
                })
                .collect();
            app.mcp_cursor = app.mcp_cursor.min(servers.len().saturating_sub(1));
            let tone = status_tone.map(|t| match t {
                McpStatusTone::Notice => "notice",
                McpStatusTone::Warning => "warning",
                McpStatusTone::Error => "error",
            });
            let content = mcps_page_lines(width, &entries, app.mcp_cursor, status.as_deref(), tone);
            (content, mcps_action_lines(width))
        }
        PageState::Plan(review) => (
            plan_review_lines(&review.plan.text, width),
            plan_action_lines(width),
        ),
        PageState::Spec(review) => (
            spec_review_lines(review.spec.stage.slug(), &review.spec.text, width),
            spec_action_lines(width, review.spec.stage.slug()),
        ),
        PageState::Viewer(viewer) => (
            viewer_page_lines(&viewer.title, &viewer.text, width),
            viewer_action_lines(width),
        ),
        PageState::Trust(_) | PageState::Sessions => (Vec::new(), Vec::new()),
    }
}

fn toast_notice_parts(app: &App) -> Option<(String, String, Option<RuntimeTone>)> {
    let toast = app.toast.active()?;
    let tone = match toast.tone {
        crate::kit::toast::ToastTone::Warning => Some(RuntimeTone::Warning),
        crate::kit::toast::ToastTone::Error => Some(RuntimeTone::Error),
        crate::kit::toast::ToastTone::Info | crate::kit::toast::ToastTone::Success => {
            Some(RuntimeTone::Notice)
        }
    };
    let symbol = match toast.tone {
        crate::kit::toast::ToastTone::Warning | crate::kit::toast::ToastTone::Error => "!",
        crate::kit::toast::ToastTone::Info | crate::kit::toast::ToastTone::Success => "·",
    };
    Some((symbol.to_owned(), toast.text.clone(), tone))
}

fn build_toast_turn_notice(app: &App) -> Option<TurnNotice> {
    let (symbol, text, tone) = toast_notice_parts(app)?;
    Some(TurnNotice { symbol, text, tone })
}

fn build_runtime_status(app: &App, include_toast: bool) -> Option<RenderRuntimeStatus> {
    // Toast 浮层已移除：短提示/错误/双按确认改在布局内状态行右对齐展示，
    // 有 Turn 状态行时让位给 Turn 行右侧；过期后恢复原有状态或悬停链接。
    if include_toast && let Some((symbol, text, tone)) = toast_notice_parts(app) {
        return Some(RenderRuntimeStatus {
            symbol,
            text,
            phase_ms: None,
            elapsed_ms: None,
            tokens: None,
            sweep: None,
            tone,
            right_align: true,
        });
    }
    if let Some(_link) = &app.highlighted_link {
        return Some(RenderRuntimeStatus {
            symbol: "↗".to_owned(),
            text: "Alt+Enter open · Esc".to_owned(),
            phase_ms: None,
            elapsed_ms: None,
            tokens: None,
            sweep: None,
            tone: Some(RuntimeTone::Notice),
            right_align: false,
        });
    }
    if app.status.text.is_empty() || app.status.turn_activity {
        return None;
    }
    // 底部状态行只承载非 Turn 的短状态/notice：不再显示 spinner、阶段/回合耗时或 token。
    let tone = match app.status.tone {
        Some(StatusTone::Warning) => Some(RuntimeTone::Warning),
        Some(StatusTone::Error) => Some(RuntimeTone::Error),
        Some(StatusTone::Notice) => Some(RuntimeTone::Notice),
        Some(StatusTone::Accent) | None => None,
    };
    let symbol = match app.status.tone {
        Some(StatusTone::Warning) | Some(StatusTone::Error) => "!",
        _ => "·",
    };
    Some(RenderRuntimeStatus {
        symbol: symbol.to_owned(),
        text: app.status.text.clone(),
        phase_ms: None,
        elapsed_ms: None,
        tokens: None,
        sweep: None,
        tone,
        right_align: false,
    })
}

fn build_turn_status(app: &App) -> Option<TurnStatusView> {
    if !app.running && !app.review_running {
        if app.background_tasks.is_empty() {
            return None;
        }
        let count = app.background_tasks.len();
        return Some(TurnStatusView {
            symbol: MONITOR_FRAMES[(app.spinner_frame / 4) % MONITOR_FRAMES.len()].to_owned(),
            label: format!(
                "{count} command{} still running",
                if count == 1 { "" } else { "s" }
            ),
            watchers: count,
            notice: build_toast_turn_notice(app),
            ..Default::default()
        });
    }
    let has_activity = app.status.turn_activity && !app.status.text.is_empty();
    let (label, base_tone) = if has_activity {
        let tone = match app.status.tone {
            Some(StatusTone::Warning) => Some(RuntimeTone::Warning),
            Some(StatusTone::Error) => Some(RuntimeTone::Error),
            Some(StatusTone::Notice) => Some(RuntimeTone::Notice),
            Some(StatusTone::Accent) | None => None,
        };
        (app.status.text.clone(), tone)
    } else if app.review_running {
        (crate::app::copy::REVIEWING.to_owned(), None)
    } else if app.paused {
        (
            crate::app::copy::PAUSED.to_owned(),
            Some(RuntimeTone::Notice),
        )
    } else {
        (crate::app::copy::WORKING.to_owned(), None)
    };
    let tone =
        if label == crate::app::copy::STOPPING || label == crate::app::copy::CANCELLING_REVIEW {
            Some(RuntimeTone::Error)
        } else {
            base_tone
        };
    let phase_ms =
        if has_activity && label != crate::app::copy::PAUSED && tone != Some(RuntimeTone::Error) {
            app.status
                .phase_started
                .map(|t| t.elapsed().as_secs_f64() * 1000.0)
        } else {
            None
        };
    let elapsed_ms = if app.running {
        app.turns
            .last()
            .filter(|t| t.outcome == crate::app::transcript::TurnOutcome::Running)
            .map(|t| t.started_at.elapsed().as_secs_f64() * 1000.0)
            .or_else(|| {
                app.status
                    .started
                    .map(|t| t.elapsed().as_secs_f64() * 1000.0)
            })
    } else if app.review_running {
        app.review_started_at
            .map(|t| t.elapsed().as_secs_f64() * 1000.0)
    } else {
        None
    };
    let tokens = if app.running {
        app.turns
            .last()
            .map(|t| t.tokens_used as f64)
            .or(Some(app.tokens_used as f64))
    } else if app.status.status_tokens > 0 {
        Some(app.status.status_tokens as f64)
    } else {
        None
    };
    let sweep = if tone.is_none() {
        Some(app.sweep_phase)
    } else {
        None
    };
    Some(TurnStatusView {
        symbol: SPINNER_FRAMES[app.spinner_frame % SPINNER_FRAMES.len()].to_owned(),
        label,
        phase_ms,
        elapsed_ms,
        tokens,
        queued: if app.running { app.queued.len() } else { 0 },
        watchers: 0,
        tone,
        sweep,
        notice: build_toast_turn_notice(app),
    })
}

fn running_subagent_count(app: &App) -> usize {
    app.turns
        .last()
        .map(|turn| {
            turn.response
                .iter()
                .filter_map(|line| match line {
                    TranscriptLine::SubagentGroup(group) => Some(
                        group
                            .members
                            .iter()
                            .filter(|member| member.status == SubagentStatus::Running)
                            .count(),
                    ),
                    _ => None,
                })
                .sum()
        })
        .unwrap_or(0)
}

fn build_footer_chips(app: &App) -> Vec<FooterChip> {
    let mut chips = Vec::new();
    if let Some(link) = &app.highlighted_link {
        chips.push(FooterChip {
            kind: FooterChipKind::Link,
            text: format!("↗ {}", link.target),
            tone: ChipTone::Link,
        });
    }
    if !app.queued.is_empty() {
        chips.push(FooterChip {
            kind: FooterChipKind::Queue,
            text: format!("{} queued", app.queued.len()),
            tone: ChipTone::Accent,
        });
    }
    let background_tasks =
        running_subagent_count(app) + usize::from(app.review_running) + app.background_tasks.len();
    if background_tasks > 0 {
        chips.push(FooterChip {
            kind: FooterChipKind::Tasks,
            text: format!(
                "◆ {background_tasks} task{}",
                if background_tasks == 1 { "" } else { "s" }
            ),
            tone: ChipTone::Accent,
        });
    }
    if app.mcp_startup.is_none()
        && let Some(summary) = app.mcp_summary
        && summary.total > 0
    {
        let tone = if summary.connected == summary.total {
            ChipTone::Accent
        } else {
            ChipTone::Warning
        };
        chips.push(FooterChip {
            kind: FooterChipKind::Mcp,
            text: format!("MCP {}/{}", summary.connected, summary.total),
            tone,
        });
    }
    chips
}

fn build_footer_info(app: &App) -> FooterInfo {
    let model = if app.model_label.is_empty() {
        app.info.model.clone()
    } else {
        app.model_label.clone()
    };
    let effort = if app.effort.is_empty() {
        app.info.effort.clone()
    } else {
        app.effort.clone()
    };
    let plan_mode = app.plan_mode || app.info.plan_mode;
    let spec = if app.plan_mode {
        None
    } else {
        app.spec_active
            .as_ref()
            .map(|s| s.slug.clone())
            .or_else(|| app.info.spec.as_ref().map(|s| s.slug.clone()))
    };
    FooterInfo {
        project: app.info.project.clone(),
        branch: app.info.branch.clone(),
        model,
        effort,
        context_used: app.info.context_used as f64,
        context_window: app.info.context_window.map(|v| v as f64),
        cache_hit_rate: app.info.cache_hit_rate,
        approval: Some(
            match app.approval_mode {
                ApprovalMode::Ask => "ask",
                ApprovalMode::Auto => "auto",
                ApprovalMode::Yolo => "yolo",
            }
            .to_owned(),
        ),
        plan_mode,
        spec,
        chips: Some(build_footer_chips(app)),
    }
}

mod frame;
use frame::*;
pub use frame::*;
