use super::*;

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
    let turn_line = if turn_status_visible(app, width) {
        build_turn_status(app)
            .and_then(|view| render_turn_status(&view, width))
            .map(|render| render.line)
    } else {
        None
    };
    let status = build_runtime_status(app, turn_line.is_none());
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

    FRAME_CACHE.with(|cache| {
        let mut c = cache.borrow_mut();
        c.view = Some(view);
        c.main_height = main_height;
        c.main_width = layout_main_width_safe(app);
        c.scroll_top = scroll_top;
        c.max_scroll = max_scroll;
        c.transcript_shown = transcript_shown;
        c.button = button_hit_overlay;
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

pub(super) fn layout_main_width_safe(app: &App) -> usize {
    app.layout.borrow().main_width.max(1)
}

pub(super) fn toggle_target_on_last_view_unpublished(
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

pub(super) fn approval_selected_index(prompt: &ApprovalPrompt, selection: usize) -> ApprovalAnswer {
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
