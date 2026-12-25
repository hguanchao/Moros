//! 输入框上方的补全与选择菜单：命令、模型、推理、会话、文件与技能。

use crate::app::copy::{
    COMMAND_COPY, CURRENT, NO_MATCHING_COMMANDS, NO_MATCHING_FILES, NO_MATCHING_SKILLS,
    NO_OTHER_SESSIONS,
};

#[derive(Debug, Clone, Default)]
pub struct MenuListState {
    pub selected: usize,
    pub scroll: usize,
    pub hover: Option<usize>,
    pub pressed: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct CommandItem {
    pub name: String,
    pub description: String,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct ModelItem {
    pub provider: String,
    pub model: String,
    pub name: Option<String>,
    pub current: bool,
}

#[derive(Debug, Clone)]
pub struct SessionItem {
    pub id: String,
    pub title: String,
    pub time: String,
    pub current: bool,
    pub forked_from: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SkillItem {
    pub name: String,
    pub description: String,
    pub scope: String,
}

#[derive(Debug, Clone)]
pub struct TriggerToken {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

#[derive(Debug, Clone)]
pub enum Menu {
    Command {
        state: MenuListState,
        items: Vec<CommandItem>,
    },
    Model {
        state: MenuListState,
        items: Vec<ModelItem>,
    },
    Effort {
        state: MenuListState,
        items: Vec<String>,
        current: String,
    },
    Session {
        state: MenuListState,
        items: Vec<SessionItem>,
    },
    File {
        state: MenuListState,
        items: Vec<String>,
        token: TriggerToken,
    },
    Skill {
        state: MenuListState,
        items: Vec<SkillItem>,
        token: TriggerToken,
    },
}

impl Menu {
    pub fn state(&self) -> &MenuListState {
        match self {
            Self::Command { state, .. }
            | Self::Model { state, .. }
            | Self::Effort { state, .. }
            | Self::Session { state, .. }
            | Self::File { state, .. }
            | Self::Skill { state, .. } => state,
        }
    }

    pub fn state_mut(&mut self) -> &mut MenuListState {
        match self {
            Self::Command { state, .. }
            | Self::Model { state, .. }
            | Self::Effort { state, .. }
            | Self::Session { state, .. }
            | Self::File { state, .. }
            | Self::Skill { state, .. } => state,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Command { items, .. } => items.len(),
            Self::Model { items, .. } => items.len(),
            Self::Effort { items, .. } => items.len(),
            Self::Session { items, .. } => items.len(),
            Self::File { items, .. } => items.len(),
            Self::Skill { items, .. } => items.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = self.len();
        if len == 0 {
            self.state_mut().selected = 0;
            return;
        }
        let current = self.state().selected as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.state_mut().selected = next;
    }

    pub fn empty_text(&self) -> Option<&'static str> {
        match self {
            Self::Command { .. } => Some(NO_MATCHING_COMMANDS),
            Self::Session { .. } => Some(NO_OTHER_SESSIONS),
            Self::File { .. } => Some(NO_MATCHING_FILES),
            Self::Skill { .. } => Some(NO_MATCHING_SKILLS),
            _ => None,
        }
    }
}

pub fn builtin_commands(enabled: impl Fn(&str) -> bool) -> Vec<CommandItem> {
    COMMAND_COPY
        .iter()
        .map(|(name, description)| CommandItem {
            name: (*name).to_owned(),
            description: if enabled(name) {
                (*description).to_owned()
            } else {
                format!("Not available in this session · {description}")
            },
            enabled: enabled(name),
        })
        .collect()
}

pub fn filter_commands(query: &str) -> Vec<CommandItem> {
    let needle = query.trim_start_matches('/').to_ascii_lowercase();
    let commands = builtin_commands(|_| true);
    let prefix: Vec<CommandItem> = commands
        .iter()
        .filter(|item| item.name.to_ascii_lowercase().starts_with(&needle))
        .cloned()
        .collect();
    if !prefix.is_empty() {
        return prefix;
    }
    commands
        .into_iter()
        .filter(|item| item.description.to_ascii_lowercase().contains(&needle))
        .collect()
}

pub fn find_trigger_token(
    text: &str,
    cursor: usize,
    trigger: char,
    end_of_token: impl Fn(char) -> bool,
    validate_query: Option<impl Fn(&str) -> bool>,
) -> Option<TriggerToken> {
    let chars: Vec<char> = text.chars().collect();
    let position = cursor.min(chars.len());
    if position == 0 {
        return None;
    }
    let mut start = position - 1;
    while start > 0 && !chars[start - 1].is_whitespace() {
        start -= 1;
    }
    if chars[start] != trigger {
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

pub fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

pub fn find_at_token(text: &str, cursor_char: usize) -> Option<TriggerToken> {
    find_trigger_token(
        text,
        cursor_char,
        '@',
        |ch| !ch.is_whitespace(),
        None::<fn(&str) -> bool>,
    )
}

pub fn find_skill_token(text: &str, cursor_char: usize) -> Option<TriggerToken> {
    find_trigger_token(
        text,
        cursor_char,
        '$',
        |ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-',
        Some(|query: &str| {
            query
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        }),
    )
}

pub fn filter_files(files: &[String], query: &str, limit: usize) -> Vec<String> {
    let needle = query.to_ascii_lowercase();
    if needle.is_empty() {
        return files.iter().take(limit).cloned().collect();
    }
    let mut scored: Vec<(u8, usize, usize, String)> = Vec::new();
    for path in files {
        let lower = path.to_ascii_lowercase();
        let Some(index) = lower.find(&needle) else {
            continue;
        };
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        let score = if name.starts_with(&needle) {
            0
        } else if lower.starts_with(&needle) {
            1
        } else if name.contains(&needle) {
            2
        } else {
            3
        };
        scored.push((score, index, path.chars().count(), path.clone()));
    }
    scored.sort_by(|left, right| {
        (left.0, left.1, left.2, &left.3).cmp(&(right.0, right.1, right.2, &right.3))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|entry| entry.3)
        .collect()
}

pub fn filter_skills(skills: &[SkillItem], query: &str, limit: usize) -> Vec<SkillItem> {
    let needle = query.to_ascii_lowercase();
    if needle.is_empty() {
        return skills.iter().take(limit).cloned().collect();
    }
    let mut scored: Vec<(u8, SkillItem)> = Vec::new();
    for skill in skills {
        let name = skill.name.to_ascii_lowercase();
        let description = skill.description.to_ascii_lowercase();
        let score = if name.starts_with(&needle) {
            0
        } else if name.contains(&needle) {
            1
        } else if description.contains(&needle) {
            2
        } else {
            continue;
        };
        scored.push((score, skill.clone()));
    }
    scored.sort_by_key(|entry| entry.0);
    scored
        .into_iter()
        .take(limit)
        .map(|entry| entry.1)
        .collect()
}

pub fn format_file_reference(path: &str) -> String {
    if path.chars().any(|ch| ch.is_whitespace()) {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    }
}

pub fn collect_workspace_files(root: &std::path::Path) -> Vec<String> {
    fn walk(
        root: &std::path::Path,
        current: &std::path::Path,
        output: &mut Vec<String>,
        depth: usize,
    ) {
        if depth > 8 || output.len() >= 4000 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(current) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | "dist" | ".next"
            ) || name.starts_with('.') && name != ".moros"
            {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, output, depth + 1);
            } else if let Ok(relative) = path.strip_prefix(root) {
                output.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files, 0);
    files
}

pub fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

pub fn display_current(current: bool) -> &'static str {
    if current { CURRENT } else { "" }
}

pub fn fork_title(item: &SessionItem) -> String {
    item.forked_from
        .as_ref()
        .map(|source| format!("↳ Fork of {source}"))
        .unwrap_or_else(|| item.title.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_tokens_only_fire_after_whitespace() {
        let text = "mail name@example.com @src/main.rs";
        let at = find_at_token(text, text.chars().count()).unwrap();
        assert_eq!(at.query, "src/main.rs");
        assert!(find_at_token("name@example.com", 16).is_none());
        let skill = find_skill_token("use $dep", 8).unwrap();
        assert_eq!(skill.query, "dep");
        assert!(find_skill_token("$a.b", 4).is_none());
    }

    #[test]
    fn file_filter_ranks_name_prefix_first() {
        let files = vec![
            "src/auth.ts".to_owned(),
            "auth-config.ts".to_owned(),
            "src/main.rs".to_owned(),
        ];
        let result = filter_files(&files, "auth", 10);
        assert_eq!(result[0], "auth-config.ts");
        assert!(result.contains(&"src/auth.ts".to_owned()));
    }
}
