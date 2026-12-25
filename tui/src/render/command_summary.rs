//! 命令核心摘要，逐行对应 `app/contract/command-summary.ts`。

use regex::Regex;
use std::sync::LazyLock;

static COMPOUND_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:for|while|until|if|case)\b").unwrap());
static CD_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^\s*cd\s+(?:"([^"]*)"|'([^']*)'|([^\s;&|]+))\s*(?:&&|;)\s*"#).unwrap()
});
static REDIRECTION_TAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\s+(?:\d?>>?|<<?|&>)\s*\S+)+$").unwrap());
static INLINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z0-9._/-]+)\s+(\S+)\s+(.+)$").unwrap());
static CD_TARGET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^cd\s+(?:"([^"]*)"|'([^']*)'|(\S+))\s*$"#).unwrap());
static CD_START_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^cd(?:\s|$)").unwrap());
static ECHO_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^echo\b").unwrap());

const CORE_MAX_CHARS: usize = 72;

fn inline_script_flags(base: &str) -> Option<&'static [&'static str]> {
    match base {
        "python" => Some(&["-c"]),
        "node" | "nodejs" => Some(&["-e", "--eval", "-p", "--print"]),
        "bun" => Some(&["-e", "--eval"]),
        "deno" => Some(&["eval", "-e"]),
        "ruby" => Some(&["-e"]),
        "perl" => Some(&["-e"]),
        "php" => Some(&["-r"]),
        "bash" | "sh" | "zsh" | "dash" => Some(&["-c", "-lc", "-ic", "-ec"]),
        "fish" => Some(&["-c"]),
        "pwsh" | "powershell" => Some(&["-c", "-command", "-encodedcommand"]),
        _ => None,
    }
}

pub fn command_core(command: &str, workspace_root: Option<&str>) -> String {
    let trimmed = command.trim();
    let rest = peel_workspace_cd(trimmed, workspace_root);
    if rest.is_empty() {
        return shorten_core(trimmed);
    }
    if COMPOUND_START.is_match(&rest) {
        return shorten_core(&rest);
    }

    let segments = split_segments(&rest);
    let scope = if segments.len() > 1 {
        scope_of(&segments[0], workspace_root)
    } else {
        None
    };
    if segments.len() > 1 && is_cd_segment(&segments[0]) && scope.is_none() {
        return shorten_core(&rest);
    }
    let candidates: &[String] = if scope.is_some() {
        &segments[1..]
    } else {
        &segments[..]
    };

    let mut index = 0usize;
    while index + 1 < candidates.len() && is_banner(&candidates[index]) {
        index += 1;
    }
    let core = strip_redirection(&candidates[index]);
    if core.is_empty() {
        return shorten_core(&rest);
    }
    let summary = inline_script_core(&core).unwrap_or(core);
    match scope {
        Some(s) => shorten_core(&format!("[{s}] {summary}")),
        None => shorten_core(&summary),
    }
}

fn inline_script_core(core: &str) -> Option<String> {
    let caps = INLINE_RE.captures(core)?;
    let executable = caps.get(1)?.as_str();
    let flag = caps.get(2)?.as_str();
    let raw_base = executable.rsplit(['/', '\\']).next().unwrap_or("");
    let base_lower = raw_base
        .strip_suffix(".exe")
        .or_else(|| raw_base.strip_suffix(".EXE"))
        .unwrap_or(raw_base)
        .to_ascii_lowercase();
    let interpreter = if base_lower.starts_with("python")
        && base_lower[6..]
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.')
    {
        "python"
    } else {
        base_lower.as_str()
    };
    let flags = inline_script_flags(interpreter)?;
    let lower_flag = flag.to_ascii_lowercase();
    if !flags.contains(&lower_flag.as_str()) {
        return None;
    }
    Some(format!("{executable} {flag} [inline script]"))
}

fn shorten_core(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= CORE_MAX_CHARS {
        return text.to_owned();
    }
    let head: String = chars[..CORE_MAX_CHARS - 1].iter().collect();
    let head = head.trim_end();
    let visible = match head.rfind(' ') {
        Some(boundary) if boundary > 0 => &head[..boundary],
        _ => head,
    };
    format!("{}…", visible.trim_end())
}

fn peel_workspace_cd(command: &str, workspace_root: Option<&str>) -> String {
    let mut rest = command.to_owned();
    loop {
        let Some(caps) = CD_PREFIX.captures(&rest) else {
            return rest;
        };
        let target = caps
            .get(1)
            .or_else(|| caps.get(2))
            .or_else(|| caps.get(3))
            .map(|m| m.as_str())
            .unwrap_or("");
        if !same_path(target, workspace_root) {
            return rest;
        }
        let whole = caps.get(0).unwrap();
        rest = rest[whole.end()..].trim().to_owned();
    }
}

fn same_path(target: &str, workspace_root: Option<&str>) -> bool {
    if target == "." || target == "./" {
        return true;
    }
    let Some(root) = workspace_root else {
        return false;
    };
    if root.is_empty() {
        return false;
    }
    comparable_path(target) == comparable_path(root)
}

fn comparable_path(value: &str) -> String {
    let text = value.trim().replace('\\', "/");
    let text = text.trim_end_matches('/');
    let chars: Vec<char> = text.chars().collect();
    let normalized =
        if chars.len() >= 4 && chars[0] == '/' && chars[1].is_ascii_alphabetic() && chars[2] == '/'
        {
            format!("{}:/{}", chars[1], &text[3..])
        } else {
            text.to_owned()
        };
    if normalized.as_bytes().get(1) == Some(&b':')
        && normalized
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic())
    {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn cd_target(segment: &str) -> Option<String> {
    let caps = CD_TARGET_RE.captures(segment.trim())?;
    let m = caps
        .get(1)
        .or_else(|| caps.get(2))
        .or_else(|| caps.get(3))?;
    Some(m.as_str().to_owned())
}

fn is_cd_segment(segment: &str) -> bool {
    CD_START_RE.is_match(segment.trim())
}

fn scope_of(segment: &str, workspace_root: Option<&str>) -> Option<String> {
    let target = cd_target(segment)?;
    let trimmed = target.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return None;
    }
    if let Some(relative) = relative_to_root(trimmed, workspace_root) {
        return if relative.is_empty() {
            None
        } else {
            Some(relative)
        };
    }
    if is_absolute_shaped(trimmed) {
        return None;
    }
    workspace_root.map(|_| trimmed.to_owned())
}

fn is_absolute_shaped(value: &str) -> bool {
    if value.starts_with('/') || value.starts_with(r"\\") {
        return true;
    }
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn relative_to_root(target: &str, workspace_root: Option<&str>) -> Option<String> {
    let root = workspace_root?;
    if root.is_empty() {
        return None;
    }
    let t = comparable_path(target);
    let r = comparable_path(root);
    if t == r {
        return Some(String::new());
    }
    let prefix = format!("{r}/");
    t.strip_prefix(&prefix).map(str::to_owned)
}

fn is_banner(segment: &str) -> bool {
    let trimmed = segment.trim();
    ECHO_RE.is_match(trimmed) || trimmed == "true" || trimmed == ":"
}

fn strip_redirection(segment: &str) -> String {
    REDIRECTION_TAIL.replace(segment, "").trim().to_owned()
}

fn split_segments(command: &str) -> Vec<String> {
    let chars: Vec<char> = command.chars().collect();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            current.push(ch);
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' {
            current.push(ch);
            escaped = true;
            index += 1;
            continue;
        }
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            current.push(ch);
            quote = Some(ch);
            index += 1;
            continue;
        }
        if (ch == '&' || ch == '|') && chars.get(index + 1) == Some(&ch) {
            segments.push(std::mem::take(&mut current));
            index += 2;
            continue;
        }
        if ch == '|' || ch == ';' {
            segments.push(std::mem::take(&mut current));
            index += 1;
            continue;
        }
        current.push(ch);
        index += 1;
    }
    segments.push(current);
    segments
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}
