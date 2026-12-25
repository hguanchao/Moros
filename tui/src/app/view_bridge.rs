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
use crate::kit::toast::toast_text;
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
    TURN_STATUS_MIN_WIDTH, TurnStatusRender, TurnStatusView, render_turn_status,
};
use crate::term::ansi::RESET;
use crate::term::screen::{
    CursorPosition, OverlayPlacement, ScreenCell, ScreenFrame, overlay_cells,
};
use crate::term::text::{display_width, truncate_to_width};
use crate::term::theme::{SPINNER_FRAMES, WARNING};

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
    stop_button: Option<OverlayPlacement>,
    toast: Option<OverlayPlacement>,
    menu_geom: Option<MenuMouseGeom>,
    approval_geom: Option<ApprovalMouseGeom>,
    todo_panel_header_row1: Option<usize>,
    links: Vec<VisibleLink>,
}

impl FrameCache {
    fn toast_occludes(&self, row1: usize, col1: usize) -> bool {
        self.toast
            .as_ref()
            .is_some_and(|placement| crate::term::screen::overlay_hit(placement, row1, col1))
    }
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

pub fn last_stop_button_placement() -> Option<OverlayPlacement> {
    FRAME_CACHE.with(|cache| cache.borrow().stop_button)
}

pub fn last_toast_placement() -> Option<OverlayPlacement> {
    FRAME_CACHE.with(|cache| cache.borrow().toast)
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
        if cache.toast_occludes(row1, col1) {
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
        if cache.toast_occludes(row1, col1) {
            return None;
        }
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
        if cache.toast_occludes(row1, col1) {
            return None;
        }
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
    if FRAME_CACHE.with(|cache| cache.borrow().toast_occludes(row1, col1)) {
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

/// 独立 Turn 状态行是否显示（活动回合/Review 且无页面、审批、提问或菜单时）。
pub fn turn_status_visible(app: &App, width: usize) -> bool {
    width >= TURN_STATUS_MIN_WIDTH
        && !is_compact_footer(app)
        && app.trust.is_none()
        && app.page.is_none()
        && app.approval.is_none()
        && app.question.is_none()
        && (app.running || app.review_running)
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

fn build_runtime_status(app: &App) -> Option<RenderRuntimeStatus> {
    if let Some(_link) = &app.highlighted_link {
        return Some(RenderRuntimeStatus {
            symbol: "↗".to_owned(),
            text: "Alt+Enter open · Esc".to_owned(),
            phase_ms: None,
            elapsed_ms: None,
            tokens: None,
            sweep: None,
            tone: Some(RuntimeTone::Notice),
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
    })
}

fn build_turn_status(app: &App) -> Option<TurnStatusView> {
    if !app.running && !app.review_running {
        return None;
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
        can_stop: true,
        tone,
        sweep,
        hovered_stop: app.stop_hovered,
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
    let background_tasks = running_subagent_count(app) + usize::from(app.review_running);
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

/// 构建整屏 `ScreenFrame`，同时刷新 `app.layout` 与最近帧鼠标命中缓存。
pub fn build_screen_frame(app: &mut App, width: usize, rows: usize) -> ScreenFrame {
    let width = width.max(1);
    let prev_width = app.layout.borrow().width;
    if prev_width != 0 && prev_width != width {
        app.selection = None;
    }
    if rows == 0 {
        return ScreenFrame {
            columns: width,
            rows: 0,
            lines: Vec::new(),
            cells: Vec::new(),
            cursor: None,
        };
    }

    let command_length = command_length_of_input(&app.input.text);
    let limit = menu_visible_limit(width, rows, &app.input.text, app.input.cursor);
    let input_lines_count =
        input_view_lines(&app.input.text, width, app.input.cursor, command_length).len();

    let menu_lines = menu_lines_of(app, width, rows, limit);
    let menu_height = menu_lines.len();
    let footer_h_before_todo =
        footer_height_formula(app, width, rows, menu_height, input_lines_count);

    let clock = crate::app::bridge::Clock::now();
    let now_ms = epoch_now_ms();
    let anim = AnimationFrame {
        spinner: SPINNER_FRAMES[app.spinner_frame % SPINNER_FRAMES.len()].to_owned(),
        sweep_phase: app.sweep_phase,
    };

    let mut panel_lines: Vec<String> = Vec::new();
    if todo_panel_allowed(app)
        && let Some(todo) = app.current_todo.as_ref()
    {
        let r_todo = crate::app::bridge::todo_to_render(todo, &clock);
        panel_lines = todo_panel_lines(&r_todo, width, &anim, now_ms);
        if rows.saturating_sub(footer_h_before_todo) >= PANEL_BREATHING_MIN_HEIGHT {
            panel_lines.insert(0, " ".repeat(width));
        }
    }
    let todo_h = panel_lines.len();

    let footer_info = build_footer_info(app);
    let status = build_runtime_status(app);
    let turn_render: Option<TurnStatusRender> = if turn_status_visible(app, width) {
        build_turn_status(app).and_then(|view| render_turn_status(&view, width))
    } else {
        None
    };
    let turn_line = turn_render.as_ref().map(|render| render.line.clone());
    let queue_h = queue_height(app.queued.len());
    let banner_line = app.banner.render_line(width);
    let footer: Vec<String> = if app.trust.is_some()
        || app.page.is_some()
        || app.approval.is_some()
        || app.question.is_some()
    {
        Vec::new()
    } else if is_compact_footer(app) {
        render_footer(
            width,
            &app.input.text,
            app.focused,
            None,
            Some(&footer_info),
            &FooterLayout {
                leading_gap: Some(false),
                show_status: Some(false),
                turn_status: None,
                banner: banner_line,
                cursor: Some(app.input.cursor),
                command_length,
                queued: Vec::new(),
            },
        )
    } else {
        render_footer(
            width,
            &app.input.text,
            app.focused,
            status.as_ref(),
            Some(&footer_info),
            &FooterLayout {
                leading_gap: None,
                show_status: None,
                turn_status: turn_line,
                banner: banner_line,
                cursor: Some(app.input.cursor),
                command_length,
                queued: app.queued.iter().map(|q| q.text.clone()).collect(),
            },
        )
    };

    let footer_h = footer_h_before_todo;
    let main_height = rows.saturating_sub(footer_h + todo_h);
    app.page_height = main_height;

    // 信任页：可以是独立 `app.trust` 或 `PageState::Trust`。
    let page_trust = match app.page.as_ref() {
        Some(PageState::Trust(t)) => Some(t.clone()),
        _ => None,
    };
    let trust_ref = app.trust.as_ref().or(page_trust.as_ref()).cloned();

    let r_turns = crate::app::bridge::turns_to_render(&app.turns, &clock);
    let notice = app.notice_text();
    let view = build_transcript_view(width, &r_turns, notice.as_deref(), now_ms);
    let metrics = measure_transcript_view(&view, main_height);
    let max_scroll = metrics.scroll_lines.saturating_sub(main_height);

    if app.pin_prompt_once {
        app.pin_prompt_once = false;
        app.follow = true;
        app.scroll_top = max_scroll;
    } else if app.follow {
        app.scroll_top = max_scroll;
    } else {
        app.scroll_top = app.scroll_top.min(max_scroll);
    }
    let scroll_top = app.scroll_top;
    app.transcript_max_scroll = max_scroll;
    app.transcript_width = width;

    let transcript_shown = trust_ref.is_none()
        && app.page.is_none()
        && (app.has_input || !app.input.text.is_empty() || notice.is_some());

    let mut page_scrollbar_info: Option<(usize, Vec<String>, usize, usize)> = None;
    let (mut main_lines, todo_header_row1, is_trust_screen, is_page_screen) =
        if let Some(trust) = &trust_ref {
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
            let limit_scroll = trust_scroll_limit(&trust_input, width, main_height);
            if let Some(t) = app.trust.as_mut() {
                t.scroll = t.scroll.min(limit_scroll);
            }
            if let Some(PageState::Trust(t)) = app.page.as_mut() {
                t.scroll = t.scroll.min(limit_scroll);
            }
            let top = trust.scroll.min(limit_scroll);
            (
                trust_page_lines(&trust_input, width, main_height, top),
                None,
                true,
                false,
            )
        } else if app.page.is_some() {
            let page_width = width.saturating_sub(1).max(1);
            let (content, action_lines) = page_content_and_actions(app, page_width);
            let action_height = match app.page.as_ref() {
                Some(PageState::Plan(_)) => PLAN_ACTION_HEIGHT,
                Some(PageState::Spec(_)) => SPEC_ACTION_HEIGHT,
                Some(PageState::Mcps { .. }) => MCP_ACTION_HEIGHT,
                Some(PageState::Viewer(_)) => VIEWER_ACTION_HEIGHT,
                _ => 0,
            };
            let content_height = main_height.saturating_sub(action_height);
            app.page_scroll = app
                .page_scroll
                .min(content.len().saturating_sub(content_height));
            let top = app.page_scroll;
            let mut lines = if action_lines.is_empty() {
                render_page(&content, main_height, top)
            } else {
                framed_page(&content, &action_lines, main_height, top)
            };
            lines.resize(main_height, String::new());
            lines.truncate(main_height);
            if content_height > 0
                && content.len() > content_height
                && action_height == action_lines.len()
            {
                let gutter = scrollbar_column(content_height, content.len(), top);
                page_scrollbar_info = Some((content_height, gutter, top, content.len()));
            }
            (lines, None, false, true)
        } else {
            let mut lines = if transcript_shown {
                let persistent_selection = app.selection.as_ref().is_some_and(|s| s.persistent);
                let sel = app.selection.as_ref().map(|s| {
                    selection_region_of(
                        TextPointBridge {
                            line: s.anchor.line,
                            cell: s.anchor.col,
                        },
                        TextPointBridge {
                            line: s.focus.line,
                            cell: s.focus.col,
                        },
                    )
                });
                let sel_ref = sel
                    .as_ref()
                    .filter(|r| persistent_selection || selection_spans(r));
                render_transcript_view(&view, main_height, scroll_top, Some(&anim), sel_ref)
            } else {
                vec![String::new(); main_height]
            };
            lines.resize(main_height, String::new());
            lines.truncate(main_height);
            let header_row1 = if todo_h > 0 {
                Some(main_height + 1)
            } else {
                None
            };
            (lines, header_row1, false, false)
        };

    let visible_links = if transcript_shown && !is_page_screen && !is_trust_screen {
        let links = build_visible_links(&main_lines);
        match app.highlighted_link.as_ref() {
            Some(highlighted)
                if links
                    .get(highlighted.index)
                    .is_some_and(|link| link.target == highlighted.target) =>
            {
                highlight_link_segments(&mut main_lines, &links[highlighted.index].segments);
            }
            Some(_) => app.highlighted_link = None,
            None => {}
        }
        links
    } else {
        app.highlighted_link = None;
        Vec::new()
    };

    let mut all_lines: Vec<String> = Vec::new();
    all_lines.extend(main_lines.iter().cloned());
    all_lines.extend(panel_lines.iter().cloned());
    all_lines.extend(menu_lines.iter().cloned());
    all_lines.extend(footer.iter().cloned());

    let layout_overflow = all_lines.len() > rows;
    app.layout_overflow = layout_overflow;

    let has_input_box = !is_trust_screen
        && !is_page_screen
        && app.approval.is_none()
        && app.question.is_none()
        && !footer.is_empty();
    let footer_input_idx0 = footer
        .len()
        .saturating_sub(input_lines_count)
        .saturating_sub(2);
    let input_top_0_uncropped =
        (main_lines.len() + panel_lines.len() + menu_lines.len()) + footer_input_idx0;
    let metrics_input = input_metrics(
        &app.input.text,
        app.input.cursor,
        width,
        command_length,
        None,
    );
    let full_input_row1 = input_top_0_uncropped + 1 + metrics_input.row;

    let len = all_lines.len();
    let mut start = len.saturating_sub(rows);
    if rows > 0 && (full_input_row1 as isize - start as isize) < 1 {
        start = full_input_row1.saturating_sub(1);
    }
    start = start.min(len.saturating_sub(1));

    let end = (start + rows).min(len);
    let mut visible: Vec<String> = if start <= end {
        all_lines[start..end].to_vec()
    } else {
        Vec::new()
    };

    // 输入框可见首行（正文 `metrics_input.lines[0]`）与光标行在可见窗口内的位置（1 基行号）。
    let input_body0_offset_screen = input_top_0_uncropped as isize - start as isize;
    let input_row1 = input_body0_offset_screen + 1 + metrics_input.row as isize;

    if start > 0 && input_row1 != 1 && !visible.is_empty() {
        visible[0] = format!(
            "{WARNING}{}{RESET}",
            truncate_to_width(TERMINAL_TOO_SMALL, width)
        );
    }

    let show_cursor = app.focused
        && !is_trust_screen
        && !is_page_screen
        && app.approval.is_none()
        && app.question.is_none()
        && input_body0_offset_screen >= -1
        && input_row1 >= 1
        && input_row1 <= rows as isize;
    let cursor = if show_cursor {
        Some(CursorPosition {
            row: input_row1 as usize,
            column: metrics_input.column.clamp(1, width),
        })
    } else {
        None
    };

    let mut cells: Vec<ScreenCell> = Vec::new();
    let toast_snapshot = app
        .toast
        .active()
        .map(|toast| (toast.text.clone(), toast.tone));

    // 对话流最右列滚动条。
    let mut layout_scrollbar: Option<(u16, u16, u16)> = None;
    if transcript_shown && !layout_overflow {
        let gutter = scrollbar_column(main_height, metrics.scroll_lines, scroll_top);
        cells.extend(overlay_cells(&gutter, 1, width));
        if metrics.scroll_lines > main_height && main_height > 0 {
            let th = thumb(main_height, metrics.scroll_lines);
            let max_s = (metrics.scroll_lines - main_height).max(1);
            let ratio = scroll_top.min(max_s) as f64 / max_s as f64;
            let thumb_top = (ratio * th.max_top as f64).round() as usize;
            layout_scrollbar = Some((
                width.saturating_sub(1) as u16,
                thumb_top as u16,
                th.height as u16,
            ));
        }
    } else if is_page_screen
        && !layout_overflow
        && let Some((content_height, gutter, top, total)) = &page_scrollbar_info
    {
        cells.extend(overlay_cells(gutter, 1, width));
        let th = thumb(*content_height, *total);
        let max_s = (total.saturating_sub(*content_height)).max(1);
        let ratio = (*top).min(max_s) as f64 / max_s as f64;
        let thumb_top = (ratio * th.max_top as f64).round() as usize;
        layout_scrollbar = Some((
            width.saturating_sub(1) as u16,
            thumb_top as u16,
            th.height as u16,
        ));
    }

    // 置底胶囊按钮。
    let show_button = !layout_overflow
        && transcript_shown
        && !is_menu_open(app)
        && max_scroll.saturating_sub(scroll_top) >= SCROLL_BUTTON_THRESHOLD;
    if !show_button {
        app.button_hovered = false;
    }
    let button: Option<ScrollButtonPlacement> = if show_button {
        scroll_button_placement(width, main_height, app.button_hovered)
    } else {
        None
    };
    let mut layout_button: Option<(u16, u16, u16)> = None;
    let mut button_hit_overlay: Option<OverlayPlacement> = None;
    if let Some(btn) = &button {
        cells.extend(overlay_cells(
            std::slice::from_ref(&btn.text),
            btn.placement.row,
            btn.placement.column,
        ));
        layout_button = Some((
            btn.placement.column.saturating_sub(1) as u16,
            btn.placement.row.saturating_sub(1) as u16,
            btn.placement.width as u16,
        ));
        button_hit_overlay = Some(btn.placement);
    }

    // 独立 Toast 浮层：覆盖在对话流/页面内容右下角，不占布局高度；弹层面板打开时让位。
    let mut toast_overlay: Option<OverlayPlacement> = None;
    if !layout_overflow
        && main_height > 0
        && !is_trust_screen
        && app.approval.is_none()
        && app.question.is_none()
        && let Some((text, tone)) = toast_snapshot
    {
        let row = if is_page_screen {
            main_height.saturating_sub(page_action_height(app)).max(1)
        } else {
            main_height
        };
        let avail = width.saturating_sub(2);
        if let Some(fitted) = fit_toast_text(&text, avail) {
            let toast_width = display_width(&fitted);
            let column = width.saturating_sub(toast_width);
            if toast_width > 0 && column >= 1 && row <= rows {
                cells.push(ScreenCell {
                    row,
                    column,
                    text: toast_text(&fitted, tone),
                });
                toast_overlay = Some(OverlayPlacement {
                    row,
                    column,
                    width: toast_width,
                    hit_column: column,
                    hit_width: toast_width,
                });
            }
        }
    }

    // 审批面板鼠标几何（approvalPanelTop = 对话流底部 = 实际可见行内 main_height）。
    let approval_geom = app.approval.as_ref().map(|p| {
        let ph = approval_panel_height(&approval_prompt_data(p), p.expanded, width, rows);
        let panel_top = main_height.min(rows);
        let action_row1 = (panel_top + ph.saturating_sub(1)).min(rows);
        ApprovalMouseGeom {
            panel_top,
            panel_height: ph,
            detail_capacity: (ph as isize - APPROVAL_PANEL_BASE_HEIGHT as isize).max(0) as usize,
            action_row1,
        }
    });

    // 菜单鼠标几何（菜单顶部 1 基屏幕行）。
    let menu_geom =
        if app.menu.is_some() && !is_page_screen && !is_trust_screen && !menu_lines.is_empty() {
            let top0_on_screen = (main_lines.len() + panel_lines.len()) as isize - start as isize;
            if menu_height > 0 {
                Some(MenuMouseGeom {
                    panel_top1: (top0_on_screen + 1).max(1) as usize,
                    height: menu_height,
                    item_count: app.menu.as_ref().map(Menu::len).unwrap_or(0),
                    limit,
                    scroll: app.menu.as_ref().map(|m| m.state().scroll).unwrap_or(0),
                    cursor: app.menu.as_ref().map(|m| m.state().selected).unwrap_or(0),
                })
            } else {
                None
            }
        } else {
            None
        };

    // 兼容 `app/input.rs` 使用的 `layout.menu_rows`（0 基屏幕行）。
    let mut menu_rows: Vec<(u16, usize)> = Vec::new();
    if let Some(g) = &menu_geom {
        let bottom1 = (g.panel_top1 + g.height).min(rows + 1);
        for row1 in g.panel_top1..bottom1 {
            if let Some(idx) = g.hit_item(row1) {
                menu_rows.push(((row1 - 1) as u16, idx));
            }
        }
    }

    let input_top_layout = if has_input_box
        && input_body0_offset_screen >= -1
        && input_body0_offset_screen < rows as isize
        && input_row1 >= 1
        && input_row1 <= rows as isize
    {
        Some(input_body0_offset_screen.max(0) as u16)
    } else {
        None
    };

    let input_rows: Vec<String> = metrics_input.lines.iter().map(|l| l.text.clone()).collect();
    let input_lines_len = input_rows.len();

    // 为 `layout.transcript_hits`（按绝对 view 行下标索引）填充当前可视行命中，供旧调用兼容。
    let mut transcript_hits: Vec<Option<TranscriptHit>> = vec![None; view.lines.len()];
    for row1 in 1..=main_height {
        let Some(idx) = line_index_at_row(&view, main_height, scroll_top, row1) else {
            continue;
        };
        if let Some(hit) = toggle_target_on_last_view_unpublished(
            &view,
            &app.turns,
            main_height,
            scroll_top,
            row1,
            1,
            width,
        ) && idx < transcript_hits.len()
        {
            transcript_hits[idx] = Some(hit);
        }
    }

    {
        let mut layout = app.layout.borrow_mut();
        layout.width = width;
        layout.height = rows;
        layout.main_height = main_height;
        layout.main_width = view.width.max(1);
        layout.scroll = scroll_top;
        layout.transcript_total = view.lines.len();
        layout.transcript_hits = transcript_hits;
        layout.menu_rows = menu_rows;
        layout.approval_action_row = approval_geom.as_ref().and_then(|g| {
            if g.action_row1 >= 1 && g.action_row1 <= rows {
                Some((g.action_row1 - 1) as u16)
            } else {
                None
            }
        });
        layout.approval_actions = Vec::new();
        layout.scrollbar = layout_scrollbar;
        layout.scroll_button = layout_button;
        layout.input_top = input_top_layout;
        layout.input_lines = input_lines_len;
        layout.input_rows = input_rows;
    }

    let turn_stop_overlay = if !layout_overflow && !footer.is_empty() && turn_render.is_some() {
        turn_render.as_ref().and_then(|render| {
            let hit = render.stop?;
            let footer_start0 = main_lines.len() + panel_lines.len() + menu_lines.len();
            let turn_row0 = footer_start0 + 2 + queue_h;
            let row1 = turn_row0 as isize - start as isize + 1;
            if row1 >= 1
                && row1 <= rows as isize
                && hit.col0 + hit.width <= width
                && turn_row0 >= start
                && turn_row0 < end
            {
                Some(OverlayPlacement {
                    row: row1 as usize,
                    column: hit.col0 + 1,
                    width: hit.width,
                    hit_column: hit.col0 + 1,
                    hit_width: hit.width,
                })
            } else {
                None
            }
        })
    } else {
        None
    };
    if turn_stop_overlay.is_none() {
        app.stop_hovered = false;
    }

    FRAME_CACHE.with(|cache| {
        let mut c = cache.borrow_mut();
        c.view = Some(view);
        c.main_height = main_height;
        c.main_width = layout_main_width_safe(app);
        c.scroll_top = scroll_top;
        c.max_scroll = max_scroll;
        c.transcript_shown = transcript_shown;
        c.button = button_hit_overlay;
        c.stop_button = turn_stop_overlay;
        c.toast = toast_overlay;
        c.menu_geom = menu_geom;
        c.approval_geom = approval_geom;
        c.todo_panel_header_row1 = todo_header_row1.filter(|_| !layout_overflow);
        c.links = visible_links;
    });

    ScreenFrame {
        columns: width,
        rows,
        lines: visible,
        cells,
        cursor,
    }
}

fn layout_main_width_safe(app: &App) -> usize {
    app.layout.borrow().main_width.max(1)
}

/// 给 toast 两侧留 1 个空格；超宽时截断正文并以 `…` 结尾，至少保留 4 列才显示。
fn fit_toast_text(text: &str, avail_width: usize) -> Option<String> {
    if avail_width < 4 {
        return None;
    }
    let body = text.trim();
    if body.is_empty() {
        return None;
    }
    let full = format!(" {body} ");
    if display_width(&full) <= avail_width {
        return Some(full);
    }
    let head_width = avail_width.saturating_sub(display_width("…") + 1);
    let head = truncate_to_width(body, head_width);
    let fitted = format!(" {}…", head.trim_end());
    (display_width(&fitted) <= avail_width).then_some(fitted)
}

fn toggle_target_on_last_view_unpublished(
    view: &TranscriptView,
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
    if let Some((loc, call_id)) = subagent_failure_row_in_view(view, main_height, scroll_top, row1)
        && let Some(TranscriptLine::SubagentGroup(group)) =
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
}

/// 常驻任务面板行范围内滚轮/点击辅助（供鼠标处理）。
pub fn approval_action_at_column(
    width: usize,
    prompt: &ApprovalPrompt,
    col0: usize,
) -> Option<ApprovalAnswer> {
    approval_action_at(width.max(1), &approval_prompt_data(prompt), col0)
}

pub fn approval_selection_index_for_answer(
    prompt: &ApprovalPrompt,
    answer: ApprovalAnswer,
) -> usize {
    for i in 0..prompt.action_count() {
        if approval_selected_index(prompt, i) == answer {
            return i;
        }
    }
    prompt.selection
}

fn approval_selected_index(prompt: &ApprovalPrompt, selection: usize) -> ApprovalAnswer {
    match prompt.decision_for_selection(selection) {
        ApprovalDecision::Allow => ApprovalAnswer::Once,
        ApprovalDecision::AllowSession => ApprovalAnswer::Always,
        ApprovalDecision::Deny => ApprovalAnswer::Deny,
    }
}

/// 基于当前 `app.turns` 立即构建一份新的 `TranscriptView`（与 `build_screen_frame` 同一数据源）。
pub fn current_view(app: &App, width: usize) -> TranscriptView {
    let clock = crate::app::bridge::Clock::now();
    let r_turns = crate::app::bridge::turns_to_render(&app.turns, &clock);
    let notice = app.notice_text();
    build_transcript_view(width, &r_turns, notice.as_deref(), clock.now_ms)
}

pub fn toggle_target_in_view(
    turns: &[crate::app::transcript::TranscriptTurn],
    view: &TranscriptView,
    main_height: usize,
    scroll_top: usize,
    row1: usize,
    col1: usize,
    width: usize,
) -> Option<TranscriptHit> {
    toggle_target_on_last_view_unpublished(view, turns, main_height, scroll_top, row1, col1, width)
}

pub fn tool_header_call_id_in_view(
    turns: &[crate::app::transcript::TranscriptTurn],
    view: &TranscriptView,
    main_height: usize,
    scroll_top: usize,
    row1: usize,
) -> Option<String> {
    let (loc, member_index) = tool_header_in_view(view, main_height, scroll_top, row1)?;
    let line = turns.get(loc.turn)?.response.get(loc.line)?;
    match line {
        TranscriptLine::Tool(tool) if member_index.is_none() => Some(tool.call_id.clone()),
        TranscriptLine::ToolGroup { members, .. } => member_index
            .and_then(|m| members.get(m))
            .map(|t| t.call_id.clone()),
        _ => None,
    }
}

pub fn selection_point_for(
    view: &TranscriptView,
    main_height: usize,
    scroll_top: usize,
    row1: usize,
    col1: usize,
) -> Option<TextPointBridge> {
    let p = selection_point(view, main_height, scroll_top, row1, col1)?;
    Some(TextPointBridge {
        line: p.line,
        cell: p.cell,
    })
}

pub fn selection_text_for_view(
    view: &TranscriptView,
    anchor: TextPointBridge,
    focus: TextPointBridge,
) -> (bool, String) {
    let region = selection_region_of(anchor, focus);
    (selection_spans(&region), selection_text(view, &region))
}

pub fn page_total_lines(app: &mut App, width: usize) -> usize {
    page_content_and_actions(app, width.max(1)).0.len()
}

pub fn page_action_height(app: &App) -> usize {
    match app.page {
        Some(
            PageState::Plan(_) | PageState::Spec(_) | PageState::Mcps { .. } | PageState::Viewer(_),
        ) => PLAN_ACTION_HEIGHT,
        _ => 0,
    }
}

pub fn mcps_selected_line(app: &mut App, width: usize) -> Option<usize> {
    let PageState::Mcps {
        servers,
        status,
        status_tone,
    } = app.page.as_ref()?
    else {
        return None;
    };
    app.mcp_cursor = app.mcp_cursor.min(servers.len().saturating_sub(1));
    let entries: Vec<crate::kit::page::PageEntry> = servers
        .iter()
        .map(|s| crate::kit::page::PageEntry {
            name: s.name.clone(),
            description: s.description.clone(),
            note: s.note.clone(),
            selected: false,
        })
        .collect();
    let tone = status_tone.map(|t| match t {
        McpStatusTone::Notice => "notice",
        McpStatusTone::Warning => "warning",
        McpStatusTone::Error => "error",
    });
    let selected = mcps_page_lines(
        width.max(1),
        &entries,
        app.mcp_cursor,
        status.as_deref(),
        tone,
    );
    let unselected = mcps_page_lines(width.max(1), &entries, usize::MAX, status.as_deref(), tone);
    selected
        .iter()
        .zip(unselected.iter())
        .position(|(a, b)| a != b)
        .or(Some(0))
}
