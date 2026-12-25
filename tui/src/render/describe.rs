//! 工具展示描述，逐行对应 `app/contract/describe.ts`。

use serde_json::Value;

use crate::render::command_summary::command_core;
use crate::term::text::strip_ansi;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroupKind {
    Read,
    List,
    Search,
    Command,
}

impl ToolGroupKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::List => "list",
            Self::Search => "search",
            Self::Command => "command",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescription {
    pub name: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

pub fn display_tool_name(tool: &str) -> String {
    if tool.is_empty() || tool.contains("__") || tool.contains(':') {
        return tool.to_owned();
    }
    match tool {
        "glob" => "Glob".to_owned(),
        "grep" => "Grep".to_owned(),
        "bash" => "Bash".to_owned(),
        "powershell" => "PowerShell".to_owned(),
        _ => {
            let mut chars = tool.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        }
    }
}

pub fn sanitize_line(value: &str) -> String {
    let stripped = strip_ansi(value);
    let mut out = String::with_capacity(stripped.len());
    let mut last_sep = false;
    for ch in stripped.chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' {
            if !last_sep {
                out.push(' ');
            }
            last_sep = true;
        } else {
            let code = ch as u32;
            if code > 0x1f && code != 0x7f {
                out.push(ch);
            }
            last_sep = false;
        }
    }
    out
}

pub fn sanitize_detail(text: &str) -> String {
    text.split('\n')
        .map(sanitize_line)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn is_command_tool(tool: &str) -> bool {
    tool == "bash" || tool == "powershell"
}

fn tool_group(tool: &str) -> Option<ToolGroupKind> {
    match tool {
        "read" => Some(ToolGroupKind::Read),
        "glob" => Some(ToolGroupKind::List),
        "grep" => Some(ToolGroupKind::Search),
        "bash" | "powershell" => Some(ToolGroupKind::Command),
        _ => None,
    }
}

pub fn describe_tool_call(
    tool: &str,
    args: &Value,
    workspace_root: Option<&str>,
) -> ToolDescription {
    let group = tool_group(tool);
    let detail = sanitize_line(&describe_detail(tool, args, workspace_root));
    let full_detail = describe_full_detail(tool, args, &detail);
    let link_target = file_link_target(tool, args, workspace_root);
    ToolDescription {
        name: display_tool_name(tool),
        detail,
        full_detail,
        link_target,
        group: group.map(|g| g.as_str().to_owned()),
    }
}

fn text_field<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    let value = args.get(key)?.as_str()?;
    if value.is_empty() { None } else { Some(value) }
}

fn describe_detail(tool: &str, args: &Value, workspace_root: Option<&str>) -> String {
    if is_command_tool(tool) {
        let cmd = text_field(args, "command").unwrap_or("(no command)");
        return command_core(&sanitize_line(cmd), workspace_root);
    }
    match tool {
        "read" | "write" | "edit" => {
            basename_path(text_field(args, "path").unwrap_or("(missing path)"))
        }
        "glob" => {
            let pattern = text_field(args, "pattern").unwrap_or("(no pattern)");
            with_modifiers(
                &shorten_text(pattern, 48),
                &scope_modifiers(args.get("path")),
            )
        }
        "grep" => {
            let pattern = text_field(args, "pattern").unwrap_or("(no pattern)");
            let mut modifiers = scope_modifiers(args.get("path"));
            if let Some(glob) = text_field(args, "glob") {
                modifiers.push(glob.to_owned());
            }
            with_modifiers(&shorten_text(pattern, 48), &modifiers)
        }
        _ => {
            let json = serde_json::to_string(args).unwrap_or_default();
            if json == "{}" {
                return String::new();
            }
            let chars: Vec<char> = json.chars().collect();
            if chars.len() > 160 {
                format!("{}…", chars[..160].iter().collect::<String>())
            } else {
                json
            }
        }
    }
}

fn describe_full_detail(tool: &str, args: &Value, detail: &str) -> Option<String> {
    if matches!(tool, "read" | "write" | "edit" | "glob" | "grep")
        && tool != "glob"
        && tool != "grep"
    {
        return None;
    }
    if is_command_tool(tool) {
        let full = sanitize_line(text_field(args, "command").unwrap_or("(no command)"));
        return if full == detail { None } else { Some(full) };
    }
    let json = serde_json::to_string_pretty(args).unwrap_or_default();
    if json == "{}" {
        return None;
    }
    Some(cap_detail(&json))
}

fn file_link_target(tool: &str, args: &Value, workspace_root: Option<&str>) -> Option<String> {
    if is_command_tool(tool) {
        return directory_url(".", workspace_root);
    }
    if matches!(tool, "read" | "write" | "edit") {
        return resolve_url(text_field(args, "path")?, workspace_root);
    }
    if tool == "glob" || tool == "grep" {
        return directory_url(text_field(args, "path").unwrap_or("."), workspace_root);
    }
    None
}

fn directory_url(path: &str, workspace_root: Option<&str>) -> Option<String> {
    let href = resolve_url(path, workspace_root)?;
    Some(if href.ends_with('/') {
        href
    } else {
        format!("{href}/")
    })
}

fn resolve_url(path: &str, workspace_root: Option<&str>) -> Option<String> {
    let expanded = expand_home(path);
    let is_abs = is_absolute_win(&expanded);
    if !is_abs && workspace_root.is_none() {
        return None;
    }
    let base = workspace_root.unwrap_or(".");
    let absolute = if is_abs {
        lexical_resolve(&expanded)
    } else {
        lexical_resolve(&format!("{base}\\{expanded}"))
    };
    Some(path_to_file_url(&absolute))
}

#[cfg(windows)]
fn is_absolute_win(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with('\\') {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

#[cfg(not(windows))]
fn is_absolute_win(path: &str) -> bool {
    std::path::Path::new(path).is_absolute()
}

fn expand_home(input: &str) -> String {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| "C:\\Users\\User".to_owned());
    if input == "~" {
        return home;
    }
    if input.starts_with("~/") || input.starts_with("~\\") {
        return lexical_resolve(&format!(
            "{}\\{}",
            home.trim_end_matches(['\\', '/']),
            &input[2..]
        ));
    }
    input.to_owned()
}

#[cfg(windows)]
fn lexical_resolve(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    let (prefix, rest) = if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        let drive = normalized[..2].to_ascii_uppercase();
        let body = normalized[2..].trim_start_matches('\\');
        let drive_root = format!("{drive}\\");
        (drive_root, body.to_owned())
    } else if let Some(stripped) = normalized.strip_prefix("\\\\") {
        ("\\\\".to_owned(), stripped.to_owned())
    } else if normalized.starts_with('\\') {
        // 盘符相对根路径（/Users/...）：落当前工作目录所在盘符
        let base = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("C:\\"));
        let base_str = base.to_string_lossy().to_string();
        let drive = if base_str.len() >= 2 && base_str.as_bytes()[1] == b':' {
            base_str[..2].to_owned()
        } else {
            "C:".to_owned()
        };
        (
            format!("{drive}\\"),
            normalized.trim_start_matches('\\').to_owned(),
        )
    } else {
        let base = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("C:\\"));
        let base_str = base.to_string_lossy().to_string();
        let drive = if base_str.len() >= 2 && base_str.as_bytes()[1] == b':' {
            base_str[..2].to_owned()
        } else {
            "C:".to_owned()
        };
        let prefix = format!("{drive}\\");
        (
            prefix,
            format!("{}\\{}", base_str, normalized.trim_start_matches('\\')),
        )
    };

    let mut stack: Vec<String> = Vec::new();
    for part in rest.split('\\') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            stack.pop();
        } else {
            stack.push(part.to_owned());
        }
    }
    format!("{}{}", prefix, stack.join("\\"))
}

#[cfg(not(windows))]
fn lexical_resolve(path: &str) -> String {
    let p = std::path::Path::new(path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("/"))
            .join(p)
    };
    let mut parts: Vec<String> = Vec::new();
    for comp in abs.components() {
        use std::path::Component;
        match comp {
            Component::RootDir => parts.push(String::new()),
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(s) => parts.push(s.to_string_lossy().to_string()),
            Component::CurDir | Component::Prefix(_) => {}
        }
    }
    if parts.len() <= 1 {
        "/".to_owned()
    } else {
        parts.join("/")
    }
}

fn path_to_file_url(absolute: &str) -> String {
    #[cfg(windows)]
    let path_part = absolute.replace('\\', "/");
    #[cfg(not(windows))]
    let path_part = absolute.to_owned();

    let path_with_slash = if path_part.starts_with('/') {
        path_part
    } else {
        format!("/{path_part}")
    };
    let mut encoded = String::with_capacity(path_with_slash.len() + 8);
    for byte in path_with_slash.as_bytes() {
        let b = *byte;
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'/' | b':'
                    | b'-'
                    | b'_'
                    | b'.'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b'@'
            );
        if keep {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!("file://{encoded}")
}

fn basename_path(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    trimmed
        .split(['\\', '/'])
        .next_back()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_owned()
}

fn shorten_path(path: &str, limit: usize) -> String {
    if path.chars().count() <= limit {
        return path.to_owned();
    }
    let normalized = path.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() <= 1 {
        return shorten_text(path, limit);
    }
    let mut tail = parts[parts.len() - 1].to_owned();
    if tail.chars().count() + 2 > limit {
        return format!("…/{}", shorten_text(&tail, limit.saturating_sub(2).max(1)));
    }
    for part in parts[..parts.len() - 1].iter().rev() {
        let candidate = format!("{part}/{tail}");
        if candidate.chars().count() + 2 > limit {
            break;
        }
        tail = candidate;
    }
    format!("…/{tail}")
}

fn shorten_text(value: &str, limit: usize) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= limit {
        return value.to_owned();
    }
    let head: String = chars[..limit.saturating_sub(1).max(1)].iter().collect();
    format!("{head}…")
}

fn scope_modifiers(path: Option<&Value>) -> Vec<String> {
    let value = path.and_then(Value::as_str).unwrap_or("");
    if value.is_empty() || value == "." {
        Vec::new()
    } else {
        vec![format!("in {}", shorten_path(value, 36))]
    }
}

fn with_modifiers(base: &str, modifiers: &[String]) -> String {
    if modifiers.is_empty() {
        base.to_owned()
    } else {
        format!("{base}  [{}]", modifiers.join(", "))
    }
}

fn cap_detail(text: &str) -> String {
    let lines: Vec<String> = sanitize_detail(text)
        .split('\n')
        .map(str::to_owned)
        .collect();
    let mut result = if lines.len() > 40 {
        let mut head = lines[..39].to_vec();
        head.push(format!("… ({} more lines)", lines.len() - 40 + 1));
        head.join("\n")
    } else {
        lines.join("\n")
    };
    let chars: Vec<char> = result.chars().collect();
    if chars.len() > 8 * 1024 {
        result = format!("{}…", chars[..8 * 1024 - 1].iter().collect::<String>());
    }
    result
}
