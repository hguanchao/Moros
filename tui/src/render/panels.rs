//! 斜杠、模型、推理、会话、文件、技能六类菜单面板，逐行对应 `app/panel/*-menu.ts`。

pub use crate::kit::menu::MENU_MAX_VISIBLE as MENU_VISIBLE_LIMIT;
use crate::kit::menu::{self, MenuListState, pad_end, pad_start};
use crate::render::copy::{
    PANEL_CURRENT, PANEL_NO_MATCHING_COMMANDS, PANEL_NO_MATCHING_FILES, PANEL_NO_MATCHING_SKILLS,
    PANEL_NO_OTHER_SESSIONS, effort_description, fork_of,
};
use crate::render::markers::is_image_path;
use crate::term::text::{character_width, display_width, fit_to_width, graphemes};
use crate::term::theme::{
    ACCENT, BOLD_OFF, HOVER_BG, RESET, SELECTED_TEXT, SURFACE, TEXT_DISABLED, TEXT_PRIMARY,
    TEXT_SECONDARY, TEXT_SUBTLE,
};

pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const PREFIX_WIDTH: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandMenuItem {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMenuItem {
    pub provider: String,
    pub model: String,
    pub name: Option<String>,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMenuItem {
    pub id: String,
    pub title: String,
    pub time: String,
    pub current: bool,
    pub forked_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillMenuItem {
    pub name: String,
    pub description: String,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerToken {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

// ── command-menu.ts ──────────────────────────────────────────────────────────

pub fn command_menu_height(item_count: usize, max_visible: usize) -> usize {
    menu::menu_list_height(item_count, true, max_visible)
}

pub fn render_command_menu(
    width: usize,
    state: &MenuListState,
    items: &[CommandMenuItem],
    max_visible: usize,
) -> Vec<String> {
    #[derive(Clone, Copy)]
    struct Cols {
        name_width: usize,
        description_width: usize,
    }
    let layout = |width: usize, items: &[CommandMenuItem]| -> Cols {
        let longest_name = items
            .iter()
            .map(|i| display_width(&format!("/{}", i.name)))
            .max()
            .unwrap_or(0)
            .max(1);
        let available = width.saturating_sub(PREFIX_WIDTH).max(1);
        let can_show_description = available.saturating_sub(longest_name) >= 8;
        let name_width = if can_show_description {
            longest_name.min(available.saturating_sub(8).max(1))
        } else {
            longest_name.min(available)
        };
        let remaining = (available as isize - name_width as isize - 4).max(0) as usize;
        let description_width = if can_show_description && remaining >= 4 {
            remaining
        } else {
            0
        };
        Cols {
            name_width,
            description_width,
        }
    };
    let row = |width: usize,
               item: &CommandMenuItem,
               selected: bool,
               hovered: bool,
               cols: &Cols|
     -> String {
        let background = if selected {
            SURFACE
        } else if hovered {
            HOVER_BG
        } else {
            SURFACE
        };
        let prefix = if selected { " › " } else { "   " };
        let name = pad_end(&format!("/{}", item.name), cols.name_width);
        let description = if cols.description_width > 0 {
            pad_end(&item.description, cols.description_width)
        } else {
            String::new()
        };
        let description_segment = if cols.description_width > 0 {
            format!("    {description}")
        } else {
            String::new()
        };
        let head = format!("{prefix}{name}{description_segment}");
        let padding = " ".repeat(width.saturating_sub(display_width(&head)));
        let name_color = if item.enabled {
            if selected {
                SELECTED_TEXT
            } else {
                TEXT_PRIMARY
            }
        } else {
            TEXT_DISABLED
        };
        let bold_off = if selected && item.enabled {
            BOLD_OFF
        } else {
            ""
        };
        let prefix_output = if selected {
            format!(" {ACCENT}›{name_color} ")
        } else {
            prefix.to_owned()
        };
        let description_output = if cols.description_width > 0 {
            format!("    {TEXT_SECONDARY}{description}")
        } else {
            String::new()
        };
        format!(
            "{background}{name_color}{prefix_output}{name}{bold_off}{description_output}{padding}{RESET}"
        )
    };
    menu::menu_list_lines(
        width,
        items,
        state,
        layout,
        row,
        Some(PANEL_NO_MATCHING_COMMANDS),
        max_visible,
    )
}

// ── model-menu.ts ────────────────────────────────────────────────────────────

pub fn model_menu_height(item_count: usize, max_visible: usize) -> usize {
    menu::menu_list_height(item_count, false, max_visible)
}

pub fn render_model_menu(
    width: usize,
    state: &MenuListState,
    items: &[ModelMenuItem],
    max_visible: usize,
) -> Vec<String> {
    #[derive(Clone, Copy)]
    struct Cols {
        table: bool,
        column_width: usize,
        key_width: usize,
        name_width: usize,
        current_width: usize,
    }
    let table_column_width = |width: usize| -> Option<usize> {
        let content = width.saturating_sub(PREFIX_WIDTH).max(1);
        let cw = ((content as isize - 6).max(0) as usize) / 4;
        if cw >= 8 { Some(cw) } else { None }
    };
    let layout = |width: usize, items: &[ModelMenuItem]| -> Cols {
        if let Some(cw) = table_column_width(width) {
            return Cols {
                table: true,
                column_width: cw,
                key_width: 0,
                name_width: 0,
                current_width: 0,
            };
        }
        let current_segment_width = 2 + 7;
        if width < PREFIX_WIDTH + 1 + current_segment_width {
            return Cols {
                table: false,
                column_width: 0,
                key_width: width.saturating_sub(PREFIX_WIDTH).max(1),
                name_width: 0,
                current_width: 0,
            };
        }
        let longest_key = items
            .iter()
            .map(|i| display_width(&format!("{}/{}", i.provider, i.model)))
            .max()
            .unwrap_or(0)
            .max(1);
        let key_width = longest_key.min(
            width
                .saturating_sub(PREFIX_WIDTH + current_segment_width)
                .max(1),
        );
        if key_width < longest_key.min(8) {
            return Cols {
                table: false,
                column_width: 0,
                key_width: longest_key.min(width.saturating_sub(PREFIX_WIDTH).max(1)),
                name_width: 0,
                current_width: 0,
            };
        }
        let remaining = width as isize
            - PREFIX_WIDTH as isize
            - key_width as isize
            - current_segment_width as isize;
        let name_width = if remaining >= 6 {
            (remaining - 2) as usize
        } else {
            0
        };
        Cols {
            table: false,
            column_width: 0,
            key_width,
            name_width,
            current_width: 7,
        }
    };
    let row = |width: usize,
               item: &ModelMenuItem,
               selected: bool,
               hovered: bool,
               cols: &Cols|
     -> String {
        let background = if selected {
            SURFACE
        } else if hovered {
            HOVER_BG
        } else {
            SURFACE
        };
        let prefix = if selected { " › " } else { "   " };
        let primary_color = if selected {
            SELECTED_TEXT
        } else {
            TEXT_PRIMARY
        };
        let bold_off = if selected { BOLD_OFF } else { "" };
        let prefix_output = if selected {
            format!(" {ACCENT}›{primary_color} ")
        } else {
            prefix.to_owned()
        };

        if cols.table {
            let cells = [
                pad_end(&item.model, cols.column_width),
                pad_end(item.name.as_deref().unwrap_or("-"), cols.column_width),
                pad_end(&item.provider, cols.column_width),
                pad_end(
                    if item.current { PANEL_CURRENT } else { "" },
                    cols.column_width,
                ),
            ];
            let plain_head = format!(
                "{prefix}{}{}  {}  {}  {}",
                "", cells[0], cells[1], cells[2], cells[3]
            );
            let padding = " ".repeat(width.saturating_sub(display_width(&plain_head)));
            return format!(
                "{background}{primary_color}{prefix_output}{}{bold_off}  {TEXT_SECONDARY}{}  {TEXT_SECONDARY}{}  {ACCENT}{}{padding}{RESET}",
                cells[0], cells[1], cells[2], cells[3]
            );
        }

        let key = pad_end(&format!("{}/{}", item.provider, item.model), cols.key_width);
        let name = if cols.name_width > 0 {
            pad_end(&display_name(item), cols.name_width)
        } else {
            String::new()
        };
        let current = if cols.current_width > 0 {
            pad_start(
                if item.current { PANEL_CURRENT } else { "" },
                cols.current_width,
            )
        } else {
            String::new()
        };
        let name_segment = if cols.name_width > 0 {
            format!("  {name}")
        } else {
            String::new()
        };
        let current_segment = if cols.current_width > 0 {
            format!("  {current}")
        } else {
            String::new()
        };
        let head = format!("{prefix}{key}{name_segment}{current_segment}");
        let padding = " ".repeat(width.saturating_sub(display_width(&head)));
        let name_output = if cols.name_width > 0 {
            format!("  {TEXT_SECONDARY}{name}")
        } else {
            String::new()
        };
        let current_output = if cols.current_width > 0 {
            format!("  {ACCENT}{current}")
        } else {
            String::new()
        };
        format!(
            "{background}{primary_color}{prefix_output}{key}{bold_off}{name_output}{current_output}{padding}{RESET}"
        )
    };
    menu::menu_list_lines(width, items, state, layout, row, None, max_visible)
}

fn display_name(item: &ModelMenuItem) -> String {
    let key = format!("{}/{}", item.provider, item.model);
    let name = item.name.as_deref().unwrap_or("");
    if name.is_empty() || name == item.model || name == key {
        String::new()
    } else {
        name.to_owned()
    }
}

// ── effort-menu.ts ───────────────────────────────────────────────────────────

pub fn effort_menu_height(max_visible: usize) -> usize {
    menu::menu_list_height(THINKING_LEVELS.len(), false, max_visible)
}

pub fn render_effort_menu(
    width: usize,
    state: &MenuListState,
    current_level: &str,
    max_visible: usize,
) -> Vec<String> {
    let items: Vec<String> = THINKING_LEVELS.iter().map(|s| s.to_string()).collect();
    #[derive(Clone, Copy)]
    struct Cols {
        level_width: usize,
        description_width: usize,
        current_width: usize,
        align_left: bool,
    }
    let layout = |width: usize, _items: &[String]| -> Cols {
        let content = width.saturating_sub(PREFIX_WIDTH).max(1);
        let column_width = ((content as isize - 6).max(0) as usize) / 4;
        if column_width >= 26 {
            return Cols {
                level_width: column_width,
                description_width: column_width * 2 + 2,
                current_width: column_width,
                align_left: true,
            };
        }
        let level_width = THINKING_LEVELS
            .iter()
            .map(|l| display_width(l))
            .max()
            .unwrap_or(1);
        let current_width = if width >= PREFIX_WIDTH + level_width + 4 + 7 {
            7
        } else {
            0
        };
        let description_width = (content as isize
            - level_width as isize
            - 2
            - if current_width > 0 {
                2 + current_width
            } else {
                0
            } as isize)
            .max(0) as usize;
        Cols {
            level_width,
            description_width: if description_width >= 4 {
                description_width
            } else {
                0
            },
            current_width,
            align_left: false,
        }
    };
    let row = |width: usize,
               level: &String,
               selected: bool,
               hovered: bool,
               cols: &Cols|
     -> String {
        let current = level.as_str() == current_level;
        let background = if selected {
            SURFACE
        } else if hovered {
            HOVER_BG
        } else {
            SURFACE
        };
        let prefix = if selected { " › " } else { "   " };
        let primary_color = if selected {
            SELECTED_TEXT
        } else {
            TEXT_PRIMARY
        };
        let bold_off = if selected { BOLD_OFF } else { "" };
        let prefix_output = if selected {
            format!(" {ACCENT}›{primary_color} ")
        } else {
            prefix.to_owned()
        };
        let level_text = pad_end(level, cols.level_width);
        let description = if cols.description_width > 0 {
            pad_end(effort_description(level), cols.description_width)
        } else {
            String::new()
        };
        let description_segment = if cols.description_width > 0 {
            format!("  {description}")
        } else {
            String::new()
        };
        let marker = if current { PANEL_CURRENT } else { "" };
        let current_text = if cols.current_width == 0 {
            String::new()
        } else if cols.align_left {
            pad_end(marker, cols.current_width)
        } else {
            pad_start(marker, cols.current_width)
        };
        let current_segment = if cols.current_width > 0 {
            format!("  {current_text}")
        } else {
            String::new()
        };
        let head = format!("{prefix}{level_text}{description_segment}{current_segment}");
        let padding = " ".repeat(width.saturating_sub(display_width(&head)));
        let description_output = if cols.description_width > 0 {
            format!("  {TEXT_SECONDARY}{description}")
        } else {
            String::new()
        };
        let current_output = if cols.current_width > 0 {
            format!("  {ACCENT}{current_text}")
        } else {
            String::new()
        };
        format!(
            "{background}{primary_color}{prefix_output}{level_text}{bold_off}{description_output}{current_output}{padding}{RESET}"
        )
    };
    menu::menu_list_lines(width, &items, state, layout, row, None, max_visible)
}

// ── session-menu.ts ──────────────────────────────────────────────────────────

pub fn session_menu_height(item_count: usize, max_visible: usize) -> usize {
    menu::menu_list_height(item_count, false, max_visible)
}

pub fn render_session_menu(
    width: usize,
    state: &MenuListState,
    items: &[SessionMenuItem],
    max_visible: usize,
) -> Vec<String> {
    #[derive(Clone, Copy)]
    struct Cols {
        id_width: usize,
        title_width: usize,
        time_width: usize,
        show_current: bool,
    }
    let layout = |width: usize, items: &[SessionMenuItem]| -> Cols {
        let content = width.saturating_sub(PREFIX_WIDTH).max(1);
        let table_width = ((content as isize - 6).max(0) as usize) / 4;
        if table_width >= 26 {
            return Cols {
                id_width: table_width,
                title_width: table_width,
                time_width: table_width,
                show_current: true,
            };
        }
        let longest_id = items
            .iter()
            .map(|i| display_width(&i.id))
            .max()
            .unwrap_or(0)
            .max(1);
        let longest_time = items
            .iter()
            .map(|i| display_width(&i.time))
            .max()
            .unwrap_or(0);
        let id_width = longest_id.min(26).min(content);
        let time_width = longest_time.min(24);
        let fixed = PREFIX_WIDTH + id_width + 6 + time_width + 7;
        let for_title_with_current = width as isize - fixed as isize;
        if for_title_with_current >= 8 {
            return Cols {
                id_width,
                title_width: for_title_with_current as usize,
                time_width,
                show_current: true,
            };
        }
        let for_title = width as isize - fixed as isize + 7 + 2;
        if for_title >= 8 {
            return Cols {
                id_width,
                title_width: for_title as usize,
                time_width,
                show_current: false,
            };
        }
        let for_time_without_title = width as isize - PREFIX_WIDTH as isize - id_width as isize - 2;
        if for_time_without_title >= 1 {
            return Cols {
                id_width,
                title_width: 0,
                time_width: time_width.min(for_time_without_title as usize),
                show_current: false,
            };
        }
        Cols {
            id_width,
            title_width: 0,
            time_width: 0,
            show_current: false,
        }
    };
    let row = |width: usize,
               item: &SessionMenuItem,
               selected: bool,
               hovered: bool,
               cols: &Cols|
     -> String {
        let background = if selected {
            SURFACE
        } else if hovered {
            HOVER_BG
        } else {
            SURFACE
        };
        let primary_color = if selected {
            SELECTED_TEXT
        } else {
            TEXT_PRIMARY
        };
        let bold_off = if selected { BOLD_OFF } else { "" };
        let prefix = if selected { " › " } else { "   " };
        let id_text = pad_end(&item.id, cols.id_width);
        let title_source = match &item.forked_from {
            Some(f) => fork_of(f),
            None => item.title.clone(),
        };
        let title_text = if cols.title_width > 0 {
            pad_end(&title_source, cols.title_width)
        } else {
            String::new()
        };
        let time_text = if cols.time_width > 0 {
            pad_end(&item.time, cols.time_width)
        } else {
            String::new()
        };
        let current_text = if item.current && cols.show_current {
            PANEL_CURRENT
        } else {
            ""
        };
        let plain = format!(
            "{prefix}{id_text}{}{}{}{}",
            if !title_text.is_empty() {
                format!("  {title_text}")
            } else {
                String::new()
            },
            if !time_text.is_empty() {
                format!("  {time_text}")
            } else {
                String::new()
            },
            if !current_text.is_empty() {
                format!("  {current_text}")
            } else {
                String::new()
            },
            "",
        );
        let padding = " ".repeat(width.saturating_sub(display_width(&plain)));
        let prefix_output = if selected {
            format!(" {ACCENT}›{primary_color} ")
        } else {
            prefix.to_owned()
        };
        let id = format!("{primary_color}{id_text}{bold_off}");
        let title = if !title_text.is_empty() {
            format!("  {TEXT_SECONDARY}{title_text}")
        } else {
            String::new()
        };
        let time = if !time_text.is_empty() {
            format!("  {TEXT_SECONDARY}{time_text}")
        } else {
            String::new()
        };
        let current = if !current_text.is_empty() {
            format!("  {ACCENT}{current_text}")
        } else {
            String::new()
        };
        format!(
            "{background}{primary_color}{prefix_output}{id}{title}{time}{current}{padding}{RESET}"
        )
    };
    menu::menu_list_lines(
        width,
        items,
        state,
        layout,
        row,
        Some(PANEL_NO_OTHER_SESSIONS),
        max_visible,
    )
}

// ── file-menu.ts ─────────────────────────────────────────────────────────────

pub fn find_at_token(text: &str, cursor: usize) -> Option<TriggerToken> {
    find_trigger_token(
        text,
        cursor,
        '@',
        |c| !c.is_whitespace(),
        None::<fn(&str) -> bool>,
    )
}

fn find_trigger_token<V>(
    text: &str,
    cursor: usize,
    trigger: char,
    end_of_token: impl Fn(char) -> bool,
    validate_query: Option<V>,
) -> Option<TriggerToken>
where
    V: Fn(&str) -> bool,
{
    let chars: Vec<char> = text.chars().collect();
    let position = cursor.min(chars.len());
    if position == 0 {
        return None;
    }
    let mut start = position - 1;
    while start > 0 && !chars[start - 1].is_whitespace() {
        start -= 1;
    }
    if chars.get(start).copied() != Some(trigger) {
        return None;
    }
    let query: String = chars[start + 1..position].iter().collect();
    if let Some(validate) = &validate_query
        && !validate(&query)
    {
        return None;
    }
    let mut end = position;
    while end < chars.len() && end_of_token(chars[end]) {
        end += 1;
    }
    Some(TriggerToken { start, end, query })
}

pub fn filter_files(files: &[String], query: &str, limit: usize) -> Vec<String> {
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return files.iter().take(limit).cloned().collect();
    }
    let mut scored: Vec<(usize, usize, usize, &String)> = Vec::new();
    for path in files {
        let lower = path.to_lowercase();
        let Some(index) = lower.find(&needle) else {
            continue;
        };
        let slash = lower.rfind('/');
        let name = match slash {
            Some(s) => &lower[s + 1..],
            None => lower.as_str(),
        };
        let score = if name.starts_with(&needle) {
            0
        } else if lower.starts_with(&needle) {
            1
        } else if name.contains(&needle) {
            2
        } else {
            3
        };
        scored.push((score, index, path.chars().count(), path));
    }
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(b.3))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|e| e.3.clone())
        .collect()
}

pub fn format_file_reference(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    }
}

pub fn file_menu_height(item_count: usize, max_visible: usize) -> usize {
    menu::menu_list_height(item_count, true, max_visible)
}

pub fn render_file_menu(
    width: usize,
    state: &MenuListState,
    items: &[String],
    max_visible: usize,
) -> Vec<String> {
    let row =
        |columns: usize, path: &String, selected: bool, hovered: bool, _cols: &()| -> String {
            let background = if selected {
                SURFACE
            } else if hovered {
                HOVER_BG
            } else {
                SURFACE
            };
            let image = is_image_path(path);
            let badge = if image { "  [image]" } else { "" };
            let show_badge = image && columns >= PREFIX_WIDTH + 12 + display_width(badge);
            let path_width = columns
                .saturating_sub(PREFIX_WIDTH + if show_badge { display_width(badge) } else { 0 })
                .max(1);
            let (dir, name_part) = path_parts(path, path_width);
            let path_text = if dir.is_empty() {
                name_part.clone()
            } else {
                format!("{dir}/{name_part}")
            };
            let plain = format!(
                "{}{path_text}{}",
                if selected { " › " } else { "   " },
                if show_badge { badge } else { "" }
            );
            let padding = " ".repeat(columns.saturating_sub(display_width(&plain)));
            let prefix = if selected {
                format!(" {ACCENT}›{SELECTED_TEXT} ")
            } else {
                "   ".to_owned()
            };
            let dir_out = if dir.is_empty() {
                String::new()
            } else if selected {
                format!("{BOLD_OFF}{TEXT_SECONDARY}{dir}/")
            } else {
                format!("{TEXT_SECONDARY}{dir}/")
            };
            let name = format!(
                "{}{name_part}",
                if selected {
                    SELECTED_TEXT
                } else {
                    TEXT_PRIMARY
                }
            );
            let badge_text = if show_badge {
                format!(
                    "{}{badge}",
                    if selected {
                        TEXT_SECONDARY
                    } else {
                        TEXT_SUBTLE
                    }
                )
            } else {
                String::new()
            };
            let bold_off = if selected { BOLD_OFF } else { "" };
            format!("{background}{prefix}{dir_out}{name}{bold_off}{badge_text}{padding}{RESET}")
        };
    menu::menu_list_lines(
        width,
        items,
        state,
        |_, _| (),
        row,
        Some(PANEL_NO_MATCHING_FILES),
        max_visible,
    )
}

fn path_parts(path: &str, width: usize) -> (String, String) {
    let slash = path.rfind('/');
    let (dir, name) = match slash {
        Some(s) => (&path[..s], &path[s + 1..]),
        None => ("", path),
    };
    let name_shown = fit_to_width(name, width);
    if dir.is_empty() {
        return (String::new(), name_shown);
    }
    let name_width = display_width(&name_shown);
    let room = width as isize - name_width as isize - 1;
    if room <= 0 {
        return (String::new(), name_shown);
    }
    (tail_to_width(dir, room as usize), name_shown)
}

fn tail_to_width(text: &str, width: usize) -> String {
    if width == 0 || display_width(text) <= width {
        return if width == 0 {
            String::new()
        } else {
            text.to_owned()
        };
    }
    let chars = graphemes(text);
    let mut tail = String::new();
    let mut used = 0usize;
    for ch in chars.into_iter().rev() {
        let w = character_width(ch);
        if used + w > width.saturating_sub(1) {
            break;
        }
        tail.insert_str(0, ch);
        used += w;
    }
    format!("…{tail}")
}

// ── skill-menu.ts ────────────────────────────────────────────────────────────

pub fn find_skill_token(text: &str, cursor: usize) -> Option<TriggerToken> {
    find_trigger_token(
        text,
        cursor,
        '$',
        |c| c.is_ascii_alphanumeric() || c == '_' || c == '-',
        Some(|q: &str| {
            q.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        }),
    )
}

pub fn filter_skills(skills: &[SkillMenuItem], query: &str, limit: usize) -> Vec<SkillMenuItem> {
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return skills.iter().take(limit).cloned().collect();
    }
    let mut scored: Vec<(usize, &SkillMenuItem)> = Vec::new();
    for skill in skills {
        let name = skill.name.to_lowercase();
        let desc = skill.description.to_lowercase();
        let score: i32 = if name.starts_with(&needle) {
            0
        } else if name.contains(&needle) {
            1
        } else if desc.contains(&needle) {
            2
        } else {
            -1
        };
        if score >= 0 {
            scored.push((score as usize, skill));
        }
    }
    scored.sort_by_key(|e| e.0);
    scored
        .into_iter()
        .take(limit)
        .map(|e| e.1.clone())
        .collect()
}

pub fn skill_menu_height(item_count: usize, max_visible: usize) -> usize {
    menu::menu_list_height(item_count, true, max_visible)
}

pub fn render_skill_menu(
    width: usize,
    state: &MenuListState,
    items: &[SkillMenuItem],
    max_visible: usize,
) -> Vec<String> {
    let name_column = items
        .iter()
        .map(|s| display_width(&s.name))
        .max()
        .unwrap_or(0)
        .min(30);
    let row = |columns: usize,
               skill: &SkillMenuItem,
               selected: bool,
               hovered: bool,
               _cols: &()|
     -> String {
        let background = if selected {
            SURFACE
        } else if hovered {
            HOVER_BG
        } else {
            SURFACE
        };
        let budget = columns.saturating_sub(PREFIX_WIDTH);
        let show_badge = budget >= 1 + 7 + 1 + 8;
        let name_width = name_column
            .min(budget.saturating_sub((if show_badge { 7 + 1 } else { 0 }) + 1 + 8))
            .max(1);
        let badge_width = if show_badge {
            7.min(budget.saturating_sub(name_width + 1))
        } else {
            0
        };
        let name = fit_to_width(&skill.name, name_width);
        let description = fit_to_width(
            &skill.description,
            budget.saturating_sub(name_width + badge_width + 2),
        );

        let name_padding = " ".repeat(name_width.saturating_sub(display_width(&name)));
        let scope = fit_to_width(&skill.scope, badge_width);
        let scope_padding = " ".repeat(badge_width.saturating_sub(scope.chars().count()));
        let plain = format!(
            "{}{name}{name_padding} {scope}{scope_padding} {description}",
            if selected { " › " } else { "   " }
        );
        let padding = " ".repeat(columns.saturating_sub(display_width(&plain)));
        let prefix = if selected {
            format!(" {ACCENT}›{SELECTED_TEXT} ")
        } else {
            "   ".to_owned()
        };
        let bold_off = if selected { BOLD_OFF } else { "" };
        format!(
            "{background}{prefix}{name_color}{name}{bold_off}{name_padding} {scope_color}{scope}{scope_padding} {TEXT_SUBTLE}{description}{padding}{RESET}",
            name_color = if selected {
                SELECTED_TEXT
            } else {
                TEXT_PRIMARY
            },
            scope_color = if selected {
                TEXT_SECONDARY
            } else {
                TEXT_SUBTLE
            },
        )
    };
    menu::menu_list_lines(
        width,
        items,
        state,
        |_, _| (),
        row,
        Some(PANEL_NO_MATCHING_SKILLS),
        max_visible,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::text::{display_width, set_ambiguous_wide_override, strip_ansi};

    #[test]
    fn command_menu_row_with_middle_dots_fills_full_width() {
        set_ambiguous_wide_override(None);
        let items = vec![CommandMenuItem {
            name: "spec".to_owned(),
            description:
                "Author a spec · requirements, design, tasks · approve each stage before the next"
                    .to_owned(),
            enabled: true,
            hidden: false,
        }];
        let lines = render_command_menu(120, &MenuListState::default(), &items, 8);
        let row = strip_ansi(&lines[1]);
        assert_eq!(row.chars().count(), 120, "menu row must fill every column");
        assert_eq!(display_width(&row), 120);
    }
}
