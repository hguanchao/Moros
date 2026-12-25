//! `/mcps` 页面的数据映射与状态助手：对齐旧 `adapter.ts`/`runtime/mcp.ts`。

use std::time::Instant;

use moros_core::mcp::{McpConnectionStatus, McpStatus};

use crate::app::copy;
use crate::app::state::{App, McpServerRow, McpStartup, McpStatusTone, McpSummary, PageState};

const MCP_CONNECTING_PREFIX: &str = "Connecting to MCP servers (";

/// 详情折叠成单行：折叠所有空白并去掉首尾空白。
pub fn normalize_detail(detail: &str) -> String {
    detail.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 把 Core 快照转成页面条目：connected 用原始 detail 作说明，其余状态用状态词作说明、
/// 非空 detail 作另起一行的 note。
pub fn server_row(status: McpStatus) -> McpServerRow {
    let connected = status.status == McpConnectionStatus::Connected;
    let detail = normalize_detail(&status.detail);
    McpServerRow {
        name: status.name,
        description: if connected {
            status.detail
        } else {
            status.status.as_str().to_owned()
        },
        note: (!connected && !detail.is_empty()).then_some(detail),
    }
}

pub fn server_rows(statuses: Vec<McpStatus>) -> Vec<McpServerRow> {
    statuses.into_iter().map(server_row).collect()
}

/// 汇总本次快照的非 disabled server 总数与 connected 数。
pub fn summarize_statuses(statuses: &[McpStatus]) -> McpSummary {
    let active = statuses
        .iter()
        .filter(|status| status.status != McpConnectionStatus::Disabled);
    let total = active.clone().count();
    let connected = active
        .filter(|status| status.status == McpConnectionStatus::Connected)
        .count();
    McpSummary { connected, total }
}

/// 打开 `/mcps` 页面：刷新清单、夹紧跨页面保留的游标、清空上次操作状态与滚动。
pub fn open_page(app: &mut App, statuses: Vec<McpStatus>) {
    app.mcp_summary = Some(summarize_statuses(&statuses));
    let servers = server_rows(statuses);
    app.mcp_cursor = app.mcp_cursor.min(servers.len().saturating_sub(1));
    app.page = Some(PageState::Mcps {
        servers,
        status: None,
        status_tone: None,
    });
    app.page_scroll = 0;
}

/// 页面打开期间刷新实时快照；清单或夹紧后的游标变化时返回 true。
pub fn refresh_servers(app: &mut App, statuses: Vec<McpStatus>) -> bool {
    app.mcp_summary = Some(summarize_statuses(&statuses));
    let servers = server_rows(statuses);
    let new_cursor = app.mcp_cursor.min(servers.len().saturating_sub(1));
    let cursor_changed = app.mcp_cursor != new_cursor;
    let Some(PageState::Mcps {
        servers: current, ..
    }) = app.page.as_mut()
    else {
        return false;
    };
    let changed = *current != servers;
    if changed {
        *current = servers;
    }
    app.mcp_cursor = new_cursor;
    changed || cursor_changed
}

pub fn set_page_status(app: &mut App, status: Option<String>, tone: Option<McpStatusTone>) {
    if let Some(PageState::Mcps {
        status: current,
        status_tone: current_tone,
        ..
    }) = app.page.as_mut()
    {
        *current = status;
        *current_tone = tone;
    }
}

pub fn selected_server_name(app: &App) -> Option<String> {
    let Some(PageState::Mcps { servers, .. }) = app.page.as_ref() else {
        return None;
    };
    servers
        .get(app.mcp_cursor)
        .map(|server| server.name.clone())
}

/// 汇总启动问题：已有 problems 在前，每个 unreachable server 追加一行原始 detail；
/// 全部非 disabled server 都失败时以 Error 起头，其余为 Warning；无任何问题返回 None。
pub fn settle_mcp_startup(problems: &[String], statuses: &[McpStatus]) -> Option<String> {
    let rows: Vec<&McpStatus> = statuses
        .iter()
        .filter(|status| status.status != McpConnectionStatus::Disabled)
        .collect();
    let failed: Vec<&McpStatus> = rows
        .iter()
        .copied()
        .filter(|status| status.status == McpConnectionStatus::Unreachable)
        .collect();
    let mut lines = problems.to_vec();
    for row in &failed {
        lines.push(format!("MCP server {}: {}", row.name, row.detail));
    }
    if lines.is_empty() {
        return None;
    }
    let lead = if !rows.is_empty() && failed.len() == rows.len() {
        "Error"
    } else {
        "Warning"
    };
    Some(format!("{lead}: {}", lines.join("\n")))
}

/// 启动进入界面前调用：无 connecting 立即落定问题；有则固定分母与初始问题并写入首次进度。
pub fn begin_mcp_startup(app: &mut App, statuses: &[McpStatus]) {
    app.mcp_summary = Some(summarize_statuses(statuses));
    let connecting = statuses
        .iter()
        .filter(|status| status.status == McpConnectionStatus::Connecting)
        .count();
    if connecting == 0 {
        if let Some(problems) = settle_mcp_startup(&app.launch_warnings, statuses) {
            app.startup_problems = Some(problems);
        }
        return;
    }
    let total = statuses
        .iter()
        .filter(|status| status.status != McpConnectionStatus::Disabled)
        .count();
    app.status.set(
        copy::mcp_connecting_status(total.saturating_sub(connecting), total),
        None,
    );
    app.mcp_startup = Some(McpStartup {
        total,
        problems: app.launch_warnings.clone(),
        last_poll: Instant::now(),
    });
}

/// 启动握手期间刷新进度；返回是否需要重绘。落定后退出加载状态并汇总问题。
pub fn tick_mcp_startup(app: &mut App, statuses: &[McpStatus]) -> bool {
    if app.mcp_startup.is_none() {
        return false;
    }
    app.mcp_summary = Some(summarize_statuses(statuses));
    let Some(startup) = app.mcp_startup.as_mut() else {
        return false;
    };
    startup.last_poll = Instant::now();
    let total = startup.total;
    let connecting = statuses
        .iter()
        .filter(|status| status.status == McpConnectionStatus::Connecting)
        .count();
    if connecting == 0 {
        let problems = startup.problems.clone();
        app.mcp_startup = None;
        if let Some(text) = settle_mcp_startup(&problems, statuses) {
            app.startup_problems = Some(text);
        }
        if app.status.text.starts_with(MCP_CONNECTING_PREFIX) {
            app.status.clear();
        }
        return true;
    }
    if !app.status.text.is_empty() && !app.status.text.starts_with(MCP_CONNECTING_PREFIX) {
        return false;
    }
    let text = copy::mcp_connecting_status(total.saturating_sub(connecting), total);
    if app.status.text == text {
        return false;
    }
    app.status.set(text, None);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn status(name: &str, state: McpConnectionStatus, detail: &str) -> McpStatus {
        McpStatus {
            name: name.to_owned(),
            status: state,
            detail: detail.to_owned(),
        }
    }

    fn test_app() -> App {
        App::new(
            "s".to_owned(),
            PathBuf::from("."),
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
            },
            PathBuf::from("."),
        )
    }

    #[test]
    fn open_page_keeps_cursor_within_bounds_and_clears_status() {
        let mut app = test_app();
        app.mcp_cursor = 5;
        app.page_scroll = 4;
        app.page = Some(PageState::Mcps {
            servers: Vec::new(),
            status: Some("old".to_owned()),
            status_tone: Some(McpStatusTone::Error),
        });
        open_page(
            &mut app,
            vec![
                status("one", McpConnectionStatus::Connected, "1 tool(s)"),
                status("two", McpConnectionStatus::Disabled, ""),
            ],
        );
        assert_eq!(app.mcp_cursor, 1);
        assert_eq!(app.page_scroll, 0);
        assert_eq!(selected_server_name(&app).as_deref(), Some("two"));
        let Some(PageState::Mcps {
            servers,
            status,
            status_tone,
        }) = app.page.as_ref()
        else {
            panic!("mcps page should open");
        };
        assert_eq!(servers.len(), 2);
        assert_eq!(*status, None);
        assert_eq!(*status_tone, None);

        open_page(&mut app, Vec::new());
        assert_eq!(app.mcp_cursor, 0);
        assert_eq!(selected_server_name(&app), None);
    }

    #[test]
    fn refresh_servers_updates_only_while_page_open_and_clamps_cursor() {
        let mut app = test_app();
        assert!(!refresh_servers(
            &mut app,
            vec![status("one", McpConnectionStatus::Connected, "1")]
        ));
        open_page(
            &mut app,
            vec![
                status("one", McpConnectionStatus::Connected, "1 tool(s)"),
                status("two", McpConnectionStatus::Unreachable, "failed"),
            ],
        );
        app.mcp_cursor = 1;
        assert!(!refresh_servers(
            &mut app,
            vec![
                status("one", McpConnectionStatus::Connected, "1 tool(s)"),
                status("two", McpConnectionStatus::Unreachable, "failed"),
            ]
        ));
        assert!(refresh_servers(
            &mut app,
            vec![status("one", McpConnectionStatus::Connected, "1 tool(s)")]
        ));
        assert_eq!(app.mcp_cursor, 0);
        assert_eq!(selected_server_name(&app).as_deref(), Some("one"));
        let Some(PageState::Mcps { servers, .. }) = app.page.as_ref() else {
            panic!("mcps page should stay open");
        };
        assert_eq!(servers.len(), 1);
    }

    #[test]
    fn rows_match_connected_and_unreachable_contract() {
        let rows = server_rows(vec![
            status("git", McpConnectionStatus::Connected, "3 tool(s)"),
            status(
                "docs",
                McpConnectionStatus::Unreachable,
                "spawn failed\n  stderr tail  ",
            ),
            status("off", McpConnectionStatus::Disabled, " \n\t "),
            status("slow", McpConnectionStatus::Connecting, ""),
        ]);
        assert_eq!(rows[0].description, "3 tool(s)");
        assert_eq!(rows[0].note, None);
        assert_eq!(rows[1].description, "unreachable");
        assert_eq!(rows[1].note.as_deref(), Some("spawn failed stderr tail"));
        assert_eq!(rows[2].description, "disabled");
        assert_eq!(rows[2].note, None);
        assert_eq!(rows[3].description, "connecting");
        assert_eq!(rows[3].note, None);
    }

    #[test]
    fn startup_progress_tracks_ready_count_and_clears_when_settled() {
        let mut app = test_app();
        let initial = vec![
            status("git", McpConnectionStatus::Connected, "1 tool(s)"),
            status("docs", McpConnectionStatus::Connecting, ""),
            status("web", McpConnectionStatus::Connecting, ""),
            status("off", McpConnectionStatus::Disabled, ""),
        ];
        begin_mcp_startup(&mut app, &initial);
        assert_eq!(app.status.text, "Connecting to MCP servers (1/3 ready)…");
        let startup = app.mcp_startup.as_ref().expect("startup loading");
        assert_eq!(startup.total, 3);
        assert!(startup.problems.is_empty());

        let one_more_ready = vec![
            status("git", McpConnectionStatus::Connected, "1 tool(s)"),
            status("docs", McpConnectionStatus::Connected, "2 tool(s)"),
            status("web", McpConnectionStatus::Connecting, ""),
            status("off", McpConnectionStatus::Disabled, ""),
        ];
        assert!(tick_mcp_startup(&mut app, &one_more_ready));
        assert_eq!(app.status.text, "Connecting to MCP servers (2/3 ready)…");
        assert!(!tick_mcp_startup(&mut app, &one_more_ready));

        let all_done = vec![
            status("git", McpConnectionStatus::Connected, "1 tool(s)"),
            status("docs", McpConnectionStatus::Connected, "2 tool(s)"),
            status("web", McpConnectionStatus::Connected, "3 tool(s)"),
            status("off", McpConnectionStatus::Disabled, ""),
        ];
        assert!(tick_mcp_startup(&mut app, &all_done));
        assert_eq!(app.status.text, "");
        assert!(app.mcp_startup.is_none());
        assert_eq!(app.startup_problems, None);
    }

    #[test]
    fn settle_mcp_startup_builds_warning_and_error_messages() {
        let partial = vec![
            status("git", McpConnectionStatus::Connected, "1 tool(s)"),
            status(
                "docs",
                McpConnectionStatus::Unreachable,
                "spawn failed\nstderr",
            ),
            status("off", McpConnectionStatus::Disabled, "ignored"),
        ];
        assert_eq!(
            settle_mcp_startup(&["Skipped invalid config entry".to_owned()], &partial).as_deref(),
            Some("Warning: Skipped invalid config entry\nMCP server docs: spawn failed\nstderr")
        );
        assert_eq!(
            settle_mcp_startup(&[], &partial).as_deref(),
            Some("Warning: MCP server docs: spawn failed\nstderr")
        );

        let all_failed = vec![
            status("docs", McpConnectionStatus::Unreachable, "spawn failed"),
            status("web", McpConnectionStatus::Unreachable, "timeout"),
            status("off", McpConnectionStatus::Disabled, "ignored"),
        ];
        assert_eq!(
            settle_mcp_startup(&["Launch warning".to_owned()], &all_failed).as_deref(),
            Some("Error: Launch warning\nMCP server docs: spawn failed\nMCP server web: timeout")
        );
        assert_eq!(
            settle_mcp_startup(&[], &all_failed).as_deref(),
            Some("Error: MCP server docs: spawn failed\nMCP server web: timeout")
        );

        let only_disabled = vec![status("off", McpConnectionStatus::Disabled, "")];
        assert_eq!(
            settle_mcp_startup(&["Launch warning".to_owned()], &only_disabled).as_deref(),
            Some("Warning: Launch warning")
        );
        assert_eq!(settle_mcp_startup(&[], &only_disabled), None);
        assert_eq!(settle_mcp_startup(&[], &[]), None);
    }

    #[test]
    fn begin_without_connecting_settles_before_first_frame() {
        let mut app = test_app();
        app.launch_warnings
            .push("Skipped invalid config entry".to_owned());
        begin_mcp_startup(
            &mut app,
            &[
                status("git", McpConnectionStatus::Connected, "1 tool(s)"),
                status("docs", McpConnectionStatus::Unreachable, "spawn failed"),
            ],
        );
        assert!(app.mcp_startup.is_none());
        assert_eq!(app.status.text, "");
        assert_eq!(
            app.startup_problems.as_deref(),
            Some("Warning: Skipped invalid config entry\nMCP server docs: spawn failed")
        );
        assert_eq!(
            app.notice_text().as_deref(),
            Some("Warning: Skipped invalid config entry\nMCP server docs: spawn failed")
        );

        let mut app = test_app();
        begin_mcp_startup(
            &mut app,
            &[status(
                "docs",
                McpConnectionStatus::Unreachable,
                "spawn failed",
            )],
        );
        assert_eq!(
            app.startup_problems.as_deref(),
            Some("Error: MCP server docs: spawn failed")
        );
    }

    #[test]
    fn startup_does_not_overwrite_or_clear_unrelated_status() {
        let mut app = test_app();
        let connecting = vec![status("docs", McpConnectionStatus::Connecting, "")];
        begin_mcp_startup(&mut app, &connecting);
        app.status.set("Session saved", None);
        assert!(!tick_mcp_startup(&mut app, &connecting));
        assert_eq!(app.status.text, "Session saved");
        let failed = vec![status(
            "docs",
            McpConnectionStatus::Unreachable,
            "spawn failed",
        )];
        assert!(tick_mcp_startup(&mut app, &failed));
        assert_eq!(app.status.text, "Session saved");
        assert!(app.mcp_startup.is_none());
        assert_eq!(
            app.startup_problems.as_deref(),
            Some("Error: MCP server docs: spawn failed")
        );

        let mut app = test_app();
        begin_mcp_startup(&mut app, &connecting);
        app.status.set("Running tool…", None);
        let connected = vec![status("docs", McpConnectionStatus::Connected, "2 tool(s)")];
        assert!(tick_mcp_startup(&mut app, &connected));
        assert_eq!(app.status.text, "Running tool…");
        assert_eq!(app.startup_problems, None);
    }

    #[test]
    fn summary_counts_connected_active_servers_and_ignores_disabled() {
        let statuses = vec![
            status("git", McpConnectionStatus::Connected, "1 tool(s)"),
            status("docs", McpConnectionStatus::Unreachable, "failed"),
            status("slow", McpConnectionStatus::Connecting, ""),
            status("off", McpConnectionStatus::Disabled, ""),
        ];
        assert_eq!(
            summarize_statuses(&statuses),
            McpSummary {
                connected: 1,
                total: 3
            }
        );

        let mut app = test_app();
        begin_mcp_startup(&mut app, &statuses);
        assert_eq!(
            app.mcp_summary,
            Some(McpSummary {
                connected: 1,
                total: 3
            })
        );
        let settled = vec![
            status("git", McpConnectionStatus::Connected, "1 tool(s)"),
            status("docs", McpConnectionStatus::Connected, "2 tool(s)"),
            status("slow", McpConnectionStatus::Unreachable, "timeout"),
            status("off", McpConnectionStatus::Disabled, ""),
        ];
        assert!(tick_mcp_startup(&mut app, &settled));
        assert!(app.mcp_startup.is_none());
        assert_eq!(
            app.mcp_summary,
            Some(McpSummary {
                connected: 2,
                total: 3
            })
        );

        let mut only_disabled = test_app();
        begin_mcp_startup(
            &mut only_disabled,
            &[status("off", McpConnectionStatus::Disabled, "")],
        );
        assert_eq!(
            only_disabled.mcp_summary,
            Some(McpSummary {
                connected: 0,
                total: 0
            })
        );
    }
}
