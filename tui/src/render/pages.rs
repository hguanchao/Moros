//! 整屏页渲染（逐字移植原版 `app/page/{chrome,frame,plan,spec,viewer,trust}.ts`）。
//!
//! 返回的字符串已带全部 ANSI 样式且补齐到指定宽度；滚动与视口裁切由 `render_page` / `framed_page` /
//! `trust_page_lines` 完成。

use std::path::Path;

use crate::kit::page::{
    PageEntry, PageLayoutKind, PageProps, PageSection, PageStatus, PageStatusTone,
    page_content_lines,
};
use crate::render::copy::{
    PANEL_NO_CONTENT, actions, page as copy, scanning_directory, spec_stage_label,
    status as status_copy,
};
use crate::render::markdown::render_markdown;
use crate::render::panels::CommandMenuItem;
use crate::term::ansi::RESET;
use crate::term::text::{
    display_width, fit_to_width, sanitize_for_display, truncate_to_width, wrap_text, wrap_words,
};
use crate::term::theme::{
    ACCENT, BORDER, ERROR, PATH, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_SUBTLE, WARNING,
};

const BOLD: &str = "\x1b[1m";
const BOLD_OFF: &str = "\x1b[22m";
const TEXT_MAX_WIDTH: usize = 72;

pub const MCP_ACTION_HEIGHT: usize = 2;
pub const PLAN_ACTION_HEIGHT: usize = 2;
pub const SPEC_ACTION_HEIGHT: usize = 2;
pub const VIEWER_ACTION_HEIGHT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustSelection {
    Trust,
    Session,
    Skip,
}

impl TrustSelection {
    pub fn answer(self) -> &'static str {
        match self {
            Self::Trust => "trust",
            Self::Session => "session",
            Self::Skip => "skip",
        }
    }

    pub fn moved(self, delta: i32) -> Self {
        const ORDER: [TrustSelection; 3] = [
            TrustSelection::Trust,
            TrustSelection::Session,
            TrustSelection::Skip,
        ];
        let current = ORDER.iter().position(|item| *item == self).unwrap_or(0) as i32;
        let next = (current + delta).clamp(0, 2) as usize;
        ORDER[next]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPageEntry {
    pub name: String,
    pub description: String,
    pub note: Option<String>,
    pub scope: SkillScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillScope {
    User,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustPageInput {
    pub root: String,
    pub files: Vec<String>,
    pub skill_directories: Vec<String>,
    pub selection: TrustSelection,
    pub pending: bool,
}

/// 页面标题行：主色标题，右侧用空格铺满整行。
pub fn page_title(text: &str, width: usize) -> String {
    let columns = width;
    let visible = truncate_to_width(text, columns);
    format!(
        "{ACCENT}{visible}{RESET}{}",
        " ".repeat(columns.saturating_sub(display_width(&visible)))
    )
}

/// 底部动作条：一条分隔线加一行按键提示；放不下时退回纯文本截断。
pub fn action_lines(width: usize, keys: &[(&str, &str, &str)]) -> Vec<String> {
    let columns = width;
    let rule = format!("{BORDER}{}{RESET}", "─".repeat(columns));
    if columns == 0 {
        return vec!["".to_string(), "".to_string()];
    }
    let plain = keys
        .iter()
        .map(|(key, label, _)| format!("{key} {label}"))
        .collect::<Vec<_>>()
        .join("  ");
    let fits = display_width(&plain) <= columns;
    let visible = if fits {
        keys.iter()
            .map(|(key, label, color)| {
                format!("{color}{key}{RESET} {TEXT_SECONDARY}{label}{RESET}")
            })
            .collect::<Vec<_>>()
            .join("  ")
    } else {
        truncate_to_width(&plain, columns)
    };
    let used = if fits {
        display_width(&plain)
    } else {
        display_width(&visible)
    };
    vec![
        rule,
        format!("{visible}{}", " ".repeat(columns.saturating_sub(used))),
    ]
}

fn key_entries() -> Vec<PageEntry> {
    crate::render::copy::KEY_HINTS
        .iter()
        .map(|(keys, description)| PageEntry {
            name: (*keys).to_string(),
            description: (*description).to_string(),
            note: None,
            selected: false,
        })
        .collect()
}

pub fn help_page_lines(width: usize, commands: &[CommandMenuItem]) -> Vec<String> {
    let props = PageProps {
        title: copy::HELP_TITLE.to_string(),
        status: None,
        sections: vec![
            PageSection {
                title: copy::COMMANDS_SECTION.to_string(),
                entries: commands
                    .iter()
                    .map(|command| PageEntry {
                        name: format!("/{}", command.name),
                        description: command.description.clone(),
                        note: None,
                        selected: false,
                    })
                    .collect(),
                empty: None,
                layout: None,
            },
            PageSection {
                title: copy::KEYS_SECTION.to_string(),
                entries: key_entries(),
                empty: None,
                layout: None,
            },
        ],
        footnotes: vec![copy::HELP_FOOTNOTE.to_string()],
        actions: vec![],
        scroll_top: 0,
    };
    page_content_lines(&props, width)
}

pub fn skills_page_lines(
    width: usize,
    skills: &[SkillPageEntry],
    directories: &[String],
) -> Vec<String> {
    let to_entry = |s: &SkillPageEntry| PageEntry {
        name: s.name.clone(),
        description: s.description.clone(),
        note: s.note.clone(),
        selected: false,
    };
    let user: Vec<PageEntry> = skills
        .iter()
        .filter(|s| s.scope == SkillScope::User)
        .map(to_entry)
        .collect();
    let project: Vec<PageEntry> = skills
        .iter()
        .filter(|s| s.scope == SkillScope::Project)
        .map(to_entry)
        .collect();
    let mut sections: Vec<PageSection> = Vec::new();
    if skills.is_empty() {
        sections.push(PageSection {
            title: copy::SKILLS_SECTION.to_string(),
            entries: vec![],
            empty: Some(copy::NO_SKILLS.to_string()),
            layout: None,
        });
    } else {
        if !user.is_empty() {
            sections.push(PageSection {
                title: copy::USER_SKILLS_SECTION.to_string(),
                entries: user,
                empty: None,
                layout: Some(PageLayoutKind::Card),
            });
        }
        if !project.is_empty() {
            sections.push(PageSection {
                title: copy::PROJECT_SKILLS_SECTION.to_string(),
                entries: project,
                empty: None,
                layout: Some(PageLayoutKind::Card),
            });
        }
    }
    let mut footnotes: Vec<String> = directories
        .iter()
        .map(|dir| scanning_directory(dir))
        .collect();
    footnotes.push(copy::SKILLS_EFFECT_NOTE.to_string());
    let props = PageProps {
        title: copy::SKILLS_TITLE.to_string(),
        status: None,
        sections,
        footnotes,
        actions: vec![],
        scroll_top: 0,
    };
    page_content_lines(&props, width)
}

pub fn mcps_page_lines(
    width: usize,
    servers: &[PageEntry],
    cursor: usize,
    status: Option<&str>,
    tone: Option<&str>,
) -> Vec<String> {
    let entries: Vec<PageEntry> = servers
        .iter()
        .enumerate()
        .map(|(index, entry)| PageEntry {
            name: entry.name.clone(),
            description: entry.description.clone(),
            note: entry.note.clone(),
            selected: index == cursor,
        })
        .collect();
    let status_prop = status.filter(|s| !s.is_empty()).map(|text| PageStatus {
        text: text.to_string(),
        tone: tone.and_then(|t| match t {
            "notice" => Some(PageStatusTone::Notice),
            "warning" => Some(PageStatusTone::Warning),
            "error" => Some(PageStatusTone::Error),
            _ => None,
        }),
    });
    let props = PageProps {
        title: copy::MCPS_TITLE.to_string(),
        status: status_prop,
        sections: vec![PageSection {
            title: copy::SERVERS_SECTION.to_string(),
            entries,
            empty: Some(copy::NO_MCP_SERVERS.to_string()),
            layout: None,
        }],
        footnotes: vec![copy::MCP_CONFIG_NOTE.to_string()],
        actions: vec![],
        scroll_top: 0,
    };
    page_content_lines(&props, width)
}

pub fn mcps_action_lines(width: usize) -> Vec<String> {
    action_lines(
        width,
        &[
            ("↑↓", actions::SELECT, TEXT_SUBTLE),
            ("r", actions::RECONNECT, TEXT_SUBTLE),
            ("h", actions::HEALTH_CHECK, TEXT_SUBTLE),
            ("Esc", actions::CLOSE, TEXT_SUBTLE),
        ],
    )
}

pub fn render_page(lines: &[String], height: usize, scroll_top: usize) -> Vec<String> {
    let rows = height;
    if rows == 0 {
        return Vec::new();
    }
    let top = scroll_top.min(lines.len().saturating_sub(rows));
    (0..rows)
        .map(|index| lines.get(top + index).cloned().unwrap_or_default())
        .collect()
}

pub fn framed_page(
    content: &[String],
    actions_lines: &[String],
    height: usize,
    scroll_top: usize,
) -> Vec<String> {
    let rows = height;
    let content_height = rows.saturating_sub(actions_lines.len());
    let mut out = render_page(content, content_height, scroll_top);
    out.extend(actions_lines.iter().cloned());
    out.truncate(rows);
    out
}

pub fn plan_review_lines(text: &str, width: usize) -> Vec<String> {
    let columns = width;
    let mut out = vec![page_title(copy::PLAN_TITLE, columns), " ".repeat(columns)];
    out.extend(render_markdown(text, columns));
    out
}

#[derive(Debug, Clone, Copy)]
pub struct ReviewActionLabels<'a> {
    pub approve: &'a str,
    pub approve_short: &'a str,
    pub leave: &'a str,
    pub leave_short: &'a str,
}

pub fn plan_action_lines(width: usize) -> Vec<String> {
    review_action_lines(
        width,
        &ReviewActionLabels {
            approve: actions::APPROVE,
            approve_short: actions::APPROVE_SHORT,
            leave: actions::LEAVE,
            leave_short: actions::LEAVE_SHORT,
        },
    )
}

fn action_line_text(keys: &[(&str, &str, &str)], gap: &str) -> (String, usize) {
    let text = keys
        .iter()
        .map(|(key, label, color)| format!("{color}{key}{RESET} {TEXT_SECONDARY}{label}{RESET}"))
        .collect::<Vec<_>>()
        .join(gap);
    let plain = keys
        .iter()
        .map(|(key, label, _)| format!("{key} {label}"))
        .collect::<Vec<_>>()
        .join(gap);
    let width = display_width(&plain);
    (text, width)
}

pub fn review_action_lines(width: usize, labels: &ReviewActionLabels) -> Vec<String> {
    let columns = width;
    let rule = format!("{BORDER}{}{RESET}", "─".repeat(columns));
    if columns == 0 {
        return vec!["".to_string(), "".to_string()];
    }
    let scroll_hint = format!("↑/↓ {}", actions::SCROLL);
    let full_keys = [
        ("a", labels.approve, ACCENT),
        ("r", actions::REVISE, ACCENT),
        ("q", labels.leave, WARNING),
        ("Esc", actions::CLOSE, TEXT_SUBTLE),
    ];
    let compact_keys = [
        ("a", labels.approve_short, ACCENT),
        ("r", actions::REVISE_SHORT, ACCENT),
        ("q", labels.leave_short, WARNING),
        ("Esc", actions::CLOSE, TEXT_SUBTLE),
    ];

    let (full, full_w) = action_line_text(&full_keys, "   ");
    if full_w + 2 + display_width(&scroll_hint) <= columns {
        let gap = " ".repeat(columns - full_w - display_width(&scroll_hint));
        return vec![
            rule,
            format!("{full}{gap}{TEXT_SUBTLE}{scroll_hint}{RESET}"),
        ];
    }
    if full_w <= columns {
        return vec![rule, format!("{full}{}", " ".repeat(columns - full_w))];
    }
    let (compact, compact_w) = action_line_text(&compact_keys, "  ");
    if compact_w <= columns {
        return vec![
            rule,
            format!("{compact}{}", " ".repeat(columns - compact_w)),
        ];
    }
    let compact_actions = format!(
        "a {}  r {}  q {}  Esc {}",
        labels.approve_short,
        actions::REVISE_SHORT,
        labels.leave_short,
        actions::CLOSE
    );
    let plain = truncate_to_width(&compact_actions, columns);
    let pad = columns.saturating_sub(display_width(&plain));
    vec![rule, format!("{plain}{}", " ".repeat(pad))]
}

pub fn spec_review_lines(stage: &str, text: &str, width: usize) -> Vec<String> {
    let columns = width;
    let title = format!("{} · {}", copy::SPEC_TITLE, spec_stage_label(stage));
    let mut out = vec![page_title(&title, columns), " ".repeat(columns)];
    out.extend(render_markdown(text, columns));
    out
}

pub fn spec_action_lines(width: usize, stage: &str) -> Vec<String> {
    let tasks = stage == "tasks";
    review_action_lines(
        width,
        &ReviewActionLabels {
            approve: if tasks {
                actions::APPROVE
            } else {
                actions::CONTINUE_APPROVE
            },
            approve_short: if tasks {
                actions::APPROVE_SHORT
            } else {
                actions::CONTINUE_APPROVE_SHORT
            },
            leave: actions::LEAVE_SPEC,
            leave_short: actions::LEAVE_SHORT,
        },
    )
}

pub fn viewer_page_lines(title: &str, text: &str, width: usize) -> Vec<String> {
    let columns = width;
    let mut lines = vec![
        page_title(&format!("{}{}", copy::VIEWER_TITLE_PREFIX, title), columns),
        " ".repeat(columns),
    ];
    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let cleaned = sanitize_for_display(&normalized);
    if cleaned.trim().is_empty() {
        lines.push(subtle_line(PANEL_NO_CONTENT, columns));
        return lines;
    }
    for raw in wrap_text(&cleaned, columns) {
        if raw.is_empty() {
            lines.push("".to_string());
            continue;
        }
        let padding = " ".repeat(columns.saturating_sub(display_width(&raw)));
        lines.push(format!("{TEXT_SECONDARY}{raw}{RESET}{padding}"));
    }
    lines
}

fn subtle_line(text: &str, width: usize) -> String {
    let visible: String = text.chars().take(width).collect();
    let pad = width.saturating_sub(display_width(&visible));
    format!("{TEXT_SUBTLE}{visible}{RESET}{}", " ".repeat(pad))
}

pub fn viewer_action_lines(width: usize) -> Vec<String> {
    action_lines(
        width,
        &[
            ("Esc", actions::CLOSE, TEXT_SUBTLE),
            ("↑/↓", actions::SCROLL, ACCENT),
            ("PgUp/PgDn", actions::PAGE, ACCENT),
        ],
    )
}

pub fn trust_page_lines(
    input: &TrustPageInput,
    width: usize,
    height: usize,
    scroll_top: usize,
) -> Vec<String> {
    let columns = width.max(1);
    let rows = height;
    let actions_lines = trust_action_lines(input, columns);
    let content_height = rows.saturating_sub(actions_lines.len());

    let body = trust_body_lines(input, columns);
    let title = body.first().cloned().unwrap_or_default();
    let rest: &[String] = if body.len() > 1 { &body[1..] } else { &[] };
    let available = content_height.saturating_sub(1);
    let fits = rest.len() <= available;
    let margin = if fits {
        (available - rest.len()) / 2
    } else {
        0
    };
    let start = if fits {
        0
    } else {
        scroll_top.min(rest.len().saturating_sub(available))
    };

    let mut lines: Vec<String> = vec![String::new(); content_height];
    if content_height > 0 {
        lines[0] = title;
    }
    for index in 0..available {
        if start + index >= rest.len() {
            break;
        }
        if 1 + margin + index < lines.len() {
            lines[1 + margin + index] = rest[start + index].clone();
        }
    }
    lines.extend(actions_lines);
    lines.truncate(rows);
    lines
}

pub fn trust_scroll_limit(input: &TrustPageInput, width: usize, height: usize) -> usize {
    let columns = width.max(1);
    let rows = height;
    let content_height = rows.saturating_sub(4);
    let body = trust_body_lines(input, columns);
    let rest_len = body.len().saturating_sub(1);
    let available = content_height.saturating_sub(1);
    rest_len.saturating_sub(available)
}

fn trust_body_lines(input: &TrustPageInput, width: usize) -> Vec<String> {
    let mut lines = vec![page_title(copy::TRUST_TITLE, width), String::new()];
    let text_width = TEXT_MAX_WIDTH.min(width).max(1);
    lines.extend(centered(
        copy::TRUST_INTRO,
        text_width,
        width,
        TEXT_SECONDARY,
    ));
    lines.push(String::new());
    if !input.files.is_empty() {
        lines.extend(centered(
            copy::TRUST_FILES_SECTION,
            text_width,
            width,
            TEXT_SUBTLE,
        ));
        for file in &input.files {
            lines.extend(centered_path(&input.root, file, text_width, width));
        }
        lines.push(String::new());
    }
    if !input.skill_directories.is_empty() {
        lines.extend(centered(
            copy::TRUST_SKILLS_SECTION,
            text_width,
            width,
            TEXT_SUBTLE,
        ));
        for directory in &input.skill_directories {
            lines.extend(centered_path(&input.root, directory, text_width, width));
        }
        lines.push(String::new());
    }
    lines.extend(centered(
        copy::TRUST_NOTE,
        text_width,
        width,
        TEXT_SECONDARY,
    ));
    lines.push(String::new());
    lines.extend(centered(
        copy::TRUST_SKIP_NOTE,
        text_width,
        width,
        TEXT_SECONDARY,
    ));
    lines
}

fn trust_action_lines(input: &TrustPageInput, width: usize) -> Vec<String> {
    let rule = format!("{BORDER}{}{RESET}", "─".repeat(width));
    if input.pending {
        return vec![
            rule,
            String::new(),
            center(status_copy::RECORDING_DECISION, width, TEXT_SECONDARY),
            String::new(),
        ];
    }
    vec![
        rule,
        String::new(),
        option_row(input.selection, width),
        String::new(),
    ]
}

const MARKER: &str = "› ";
const SLOT: &str = "  ";
const GAP: &str = "   ";

fn option_text(selection: TrustSelection, labels: &[&str]) -> String {
    let answers = [
        TrustSelection::Trust,
        TrustSelection::Session,
        TrustSelection::Skip,
    ];
    labels
        .iter()
        .zip(answers.iter())
        .map(|(label, answer)| {
            format!(
                "{}{}",
                if *answer == selection { MARKER } else { SLOT },
                label
            )
        })
        .collect::<Vec<_>>()
        .join(GAP)
}

fn option_row(selection: TrustSelection, width: usize) -> String {
    let labels = if display_width(&option_text(selection, &crate::render::copy::TRUST_FULL))
        <= width
    {
        &crate::render::copy::TRUST_FULL[..]
    } else if display_width(&option_text(selection, &crate::render::copy::TRUST_SHORT)) <= width {
        &crate::render::copy::TRUST_SHORT[..]
    } else {
        &crate::render::copy::TRUST_MINIMAL[..]
    };
    let answers = [
        TrustSelection::Trust,
        TrustSelection::Session,
        TrustSelection::Skip,
    ];
    let plain = option_text(selection, labels);
    if display_width(&plain) > width {
        let t = truncate_to_width(&plain, width);
        return format!("{TEXT_SUBTLE}{t}{RESET}");
    }
    let styled = labels
        .iter()
        .zip(answers.iter())
        .map(|(label, answer)| {
            let head = if *answer == selection { MARKER } else { SLOT };
            let label_str = format!("{head}{label}");
            if *answer != selection {
                return format!("{TEXT_SUBTLE}{label_str}{RESET}");
            }
            let color = if *answer == TrustSelection::Skip {
                ERROR
            } else {
                ACCENT
            };
            format!("{BOLD}{color}{label_str}{BOLD_OFF}{TEXT_PRIMARY}")
        })
        .collect::<Vec<_>>()
        .join(GAP);
    let pad = (width - display_width(&plain)) / 2;
    format!("{}{styled}", " ".repeat(pad))
}

fn centered(text: &str, text_width: usize, width: usize, color: &str) -> Vec<String> {
    wrap_words(text, text_width)
        .into_iter()
        .map(|line| center(&line, width, color))
        .collect()
}

fn center(text: &str, width: usize, color: &str) -> String {
    let visible = fit_to_width(text, width);
    let pad = width.saturating_sub(display_width(&visible)) / 2;
    format!("{}{color}{visible}{RESET}", " ".repeat(pad))
}

fn centered_path(root: &str, path: &str, text_width: usize, width: usize) -> Vec<String> {
    wrap_words(&display_path(root, path), text_width)
        .into_iter()
        .map(|line| center(&line, width, PATH))
        .collect()
}

fn display_path(root: &str, path: &str) -> String {
    if root.is_empty() {
        return path.to_string();
    }
    if let Ok(rel) = Path::new(path).strip_prefix(Path::new(root)) {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let first = rel_str.split('/').next().unwrap_or("");
        if !rel_str.is_empty() && first != ".." {
            return rel_str;
        }
    }
    path.to_string()
}
