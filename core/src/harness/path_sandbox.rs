use std::error::Error;
use std::fmt;
use std::future::Future;
use std::io::ErrorKind;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

const MSG_NO_ROOTS: &str = "No workspace roots configured";
const MSG_ESCAPES: &str = "Path escapes the project root";
const MSG_PROTECTED: &str = "Access to protected project metadata is not allowed";
const MSG_CROSS_DRIVE: &str = "UNC paths and cross-drive paths are not allowed";
const MSG_OUTSIDE_ROOTS: &str = "Path is outside all workspace roots";
const MSG_UNKNOWN_ROOT: &str = "Unknown workspace root in path: ";

/// Target platform semantics for lexical path handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathPlatform {
    Windows,
    Posix,
}

impl PathPlatform {
    /// Uses Windows semantics on Windows hosts and POSIX semantics elsewhere.
    pub fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Posix
        }
    }

    pub fn is_windows(self) -> bool {
        matches!(self, Self::Windows)
    }
}

/// Failure returned by path sandbox resolution and validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSandboxError {
    pub message: String,
    pub missing: bool,
}

impl PathSandboxError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            missing: false,
        }
    }

    pub fn missing(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            missing: true,
        }
    }

    pub fn is_missing(&self) -> bool {
        self.missing
    }
}

impl fmt::Display for PathSandboxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for PathSandboxError {}

pub type RealpathFuture =
    Pin<Box<dyn Future<Output = Result<String, PathSandboxError>> + Send + 'static>>;
pub type RealpathFn = Arc<dyn Fn(String) -> RealpathFuture + Send + Sync + 'static>;

#[derive(Clone, Default)]
pub struct PathSandboxOptions {
    pub platform: Option<PathPlatform>,
    pub realpath: Option<RealpathFn>,
    pub allow_missing_leaf: bool,
    pub home_dir: Option<String>,
    pub spill_directory: Option<String>,
}

/// Resolves `input_path` against the first workspace root that succeeds.
pub async fn resolve_sandbox_path<R: AsRef<Path>>(
    project_roots: &[R],
    input_path: &str,
    options: &PathSandboxOptions,
) -> Result<String, PathSandboxError> {
    let platform = options.platform.unwrap_or_else(PathPlatform::host);
    let raw_roots = roots_to_strings(project_roots);
    let roots: Vec<String> = raw_roots
        .iter()
        .map(|root| resolve_platform(platform, &[root.as_str()]))
        .collect();

    let lookup = if has_workspace_root_prefix(input_path) {
        unqualify_workspace_path_inner(&roots, input_path, platform)?
    } else {
        input_path.to_owned()
    };
    let home_dir = options.home_dir.clone().unwrap_or_else(default_home_dir);
    let expanded = expand_home(&lookup, &home_dir, platform.is_windows());

    if roots.is_empty() {
        return Err(error_no_roots());
    }

    let realpath = options.realpath.clone().unwrap_or_else(default_realpath_fn);
    let mut last_error: Option<PathSandboxError> = None;
    for root in &roots {
        match resolve_against_root(root, &expanded, platform, options, &realpath).await {
            Ok(resolved) => return Ok(resolved),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(error_no_roots))
}

/// Converts an absolute workspace path to a portable root-qualified path.
pub fn qualify_workspace_path<R: AsRef<Path>>(
    roots: &[R],
    absolute_path: &str,
    platform: PathPlatform,
) -> Result<String, PathSandboxError> {
    let root_strings = roots_to_strings(roots);
    let target = resolve_platform(platform, &[absolute_path]);
    let mut best_index: Option<usize> = None;
    let mut best_length = 0usize;
    let mut best_root = String::new();

    for (index, root) in root_strings.iter().enumerate() {
        let normalized_root = resolve_platform(platform, &[root.as_str()]);
        if !is_contained(platform, &normalized_root, &target) {
            continue;
        }
        if best_index.is_some() && normalized_root.len() <= best_length {
            continue;
        }
        best_index = Some(index);
        best_length = normalized_root.len();
        best_root = normalized_root;
    }

    let Some(index) = best_index else {
        return Err(PathSandboxError::new(MSG_OUTSIDE_ROOTS));
    };
    let relative = relative_platform(platform, &best_root, &target);
    let portable = relative.split(['\\', '/']).collect::<Vec<_>>().join("/");
    if root_strings.len() == 1 {
        Ok(portable)
    } else {
        Ok(format!("root:{}/{}", index + 1, portable))
    }
}

/// Converts a portable path back to an absolute path using the workspace roots.
pub fn unqualify_workspace_path<R: AsRef<Path>>(
    roots: &[R],
    path: &str,
    platform: PathPlatform,
) -> Result<String, PathSandboxError> {
    let root_strings = roots_to_strings(roots);
    unqualify_workspace_path_inner(&root_strings, path, platform)
}

/// Lexically checks whether `target` is inside the spill directory.
pub fn is_inside_spill_directory(
    spill_directory: &str,
    target: &str,
    platform: PathPlatform,
) -> bool {
    let root = resolve_platform(platform, &[spill_directory]);
    let absolute = resolve_platform(platform, &[target]);
    is_contained(platform, &root, &absolute)
}

/// Validates a target against a root using Windows path rules on any host.
pub fn validate_windows_path(root: &str, target: &str) -> Result<(), PathSandboxError> {
    let normalized_root = win32_resolve(&[root]);
    let normalized_target = if win32_is_absolute(target) {
        win32_resolve(&[target])
    } else {
        win32_resolve(&[normalized_root.as_str(), target])
    };
    if win32_is_unc(&normalized_target)
        || win32_root_key(&normalized_root) != win32_root_key(&normalized_target)
    {
        return Err(PathSandboxError::new(MSG_CROSS_DRIVE));
    }
    assert_contained(PathPlatform::Windows, &normalized_root, &normalized_target)?;
    assert_protected(PathPlatform::Windows, &normalized_root, &normalized_target)?;
    Ok(())
}

async fn resolve_against_root(
    root: &str,
    expanded: &str,
    platform: PathPlatform,
    options: &PathSandboxOptions,
    realpath: &RealpathFn,
) -> Result<String, PathSandboxError> {
    let windows = platform.is_windows();
    let target_input = if windows {
        if win32_is_absolute(expanded) {
            win32_resolve(&[expanded])
        } else {
            win32_resolve(&[root, expanded])
        }
    } else if posix_is_absolute(expanded) {
        posix_resolve(&[expanded])
    } else {
        posix_resolve(&[root, expanded])
    };

    let spill_root = options
        .spill_directory
        .as_deref()
        .map(|directory| resolve_platform(platform, &[directory]));
    let (inside_spill, authority_root) = match spill_root.as_deref() {
        Some(spill) if is_contained(platform, spill, &target_input) => (true, spill),
        _ => (false, root),
    };

    if !inside_spill
        && windows
        && (win32_is_unc(&target_input) || win32_root_key(root) != win32_root_key(&target_input))
    {
        return Err(PathSandboxError::new(MSG_CROSS_DRIVE));
    }

    assert_contained(platform, authority_root, &target_input)?;
    assert_protected(platform, authority_root, &target_input)?;

    let actual_root = call_realpath(realpath, authority_root).await?;
    if !options.allow_missing_leaf {
        let actual_target = call_realpath(realpath, &target_input).await?;
        assert_contained(platform, &actual_root, &actual_target)?;
        assert_protected(platform, &actual_root, &actual_target)?;
        return Ok(actual_target);
    }

    let mut candidate = target_input;
    let mut missing_segments: Vec<String> = Vec::new();
    loop {
        match call_realpath(realpath, &candidate).await {
            Ok(existing_parent) => {
                assert_contained(platform, &actual_root, &existing_parent)?;
                assert_protected(platform, &actual_root, &existing_parent)?;
                missing_segments.reverse();
                let mut parts: Vec<&str> = Vec::with_capacity(missing_segments.len() + 1);
                parts.push(existing_parent.as_str());
                parts.extend(missing_segments.iter().map(String::as_str));
                let resolved = resolve_platform(platform, &parts);
                assert_contained(platform, &actual_root, &resolved)?;
                assert_protected(platform, &actual_root, &resolved)?;
                return Ok(resolved);
            }
            Err(error) => {
                if !error.missing {
                    return Err(error);
                }
                let parent = dirname_platform(platform, &candidate);
                if parent == candidate {
                    return Err(error);
                }
                missing_segments.push(leaf_name_platform(platform, &candidate));
                candidate = parent;
            }
        }
    }
}

fn unqualify_workspace_path_inner(
    roots: &[String],
    path: &str,
    platform: PathPlatform,
) -> Result<String, PathSandboxError> {
    if let Some(rest) = path.strip_prefix("root:") {
        let digits_len = rest
            .bytes()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits_len > 0 && rest.as_bytes().get(digits_len) == Some(&b'/') {
            let digits = &rest[..digits_len];
            let remainder = &rest[digits_len + 1..];
            let index = digits
                .parse::<usize>()
                .ok()
                .and_then(|value| value.checked_sub(1));
            let Some(root) = index.and_then(|index| roots.get(index)) else {
                return Err(PathSandboxError::new(format!("{MSG_UNKNOWN_ROOT}{path}")));
            };
            return Ok(resolve_platform(platform, &[root.as_str(), remainder]));
        }
    }

    let Some(primary) = roots.first() else {
        return Err(error_no_roots());
    };
    Ok(resolve_platform(platform, &[primary.as_str(), path]))
}

fn has_workspace_root_prefix(input: &str) -> bool {
    input.strip_prefix("root:").is_some_and(|rest| {
        let digits_len = rest
            .bytes()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        digits_len > 0 && rest.as_bytes().get(digits_len) == Some(&b'/')
    })
}

fn expand_home(input: &str, home_dir: &str, windows: bool) -> String {
    if input == "~" {
        return home_dir.to_owned();
    }
    if let Some(rest) = input
        .strip_prefix("~/")
        .or_else(|| input.strip_prefix("~\\"))
    {
        return resolve_platform(
            if windows {
                PathPlatform::Windows
            } else {
                PathPlatform::Posix
            },
            &[home_dir, rest],
        );
    }
    input.to_owned()
}

fn default_home_dir() -> String {
    #[cfg(windows)]
    let keys: &[&str] = &["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    let keys: &[&str] = &["HOME"];

    for key in keys {
        if let Some(value) = std::env::var_os(key).filter(|value| !value.is_empty()) {
            return value.to_string_lossy().into_owned();
        }
    }
    String::new()
}

fn default_realpath_fn() -> RealpathFn {
    Arc::new(|path: String| -> RealpathFuture {
        Box::pin(async move {
            match tokio::fs::canonicalize(&path).await {
                Ok(actual) => Ok(plain_canonical_path(&actual)),
                Err(error) => {
                    let missing = is_missing_io(&error);
                    Err(PathSandboxError {
                        message: error.to_string(),
                        missing,
                    })
                }
            }
        })
    })
}

async fn call_realpath(realpath: &RealpathFn, path: &str) -> Result<String, PathSandboxError> {
    realpath(path.to_owned()).await
}

pub(crate) fn plain_canonical_path(path: &Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        const UNC_PREFIX: &str = "\\\\?\\UNC\\";
        const VERBATIM_PREFIX: &str = "\\\\?\\";
        if let Some(rest) = text.strip_prefix(UNC_PREFIX) {
            text = format!("\\\\{rest}");
        } else if let Some(rest) = text.strip_prefix(VERBATIM_PREFIX) {
            let bytes = rest.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/')
            {
                text = rest.to_owned();
            }
        }
    }
    text
}

fn is_missing_io(error: &std::io::Error) -> bool {
    let mut missing = error.kind() == ErrorKind::NotFound;
    #[cfg(windows)]
    {
        missing |= matches!(error.raw_os_error(), Some(2 | 3 | 267));
    }
    #[cfg(unix)]
    {
        missing |= error.raw_os_error() == Some(20);
    }
    missing
}

fn roots_to_strings<R: AsRef<Path>>(roots: &[R]) -> Vec<String> {
    roots
        .iter()
        .map(|root| root.as_ref().to_string_lossy().into_owned())
        .collect()
}

fn error_no_roots() -> PathSandboxError {
    PathSandboxError::new(MSG_NO_ROOTS)
}

fn resolve_platform(platform: PathPlatform, parts: &[&str]) -> String {
    if platform.is_windows() {
        win32_resolve(parts)
    } else {
        posix_resolve(parts)
    }
}

fn relative_platform(platform: PathPlatform, from: &str, to: &str) -> String {
    if platform.is_windows() {
        win32_relative(from, to)
    } else {
        posix_relative(from, to)
    }
}

fn dirname_platform(platform: PathPlatform, path: &str) -> String {
    if platform.is_windows() {
        win32_dirname(path)
    } else {
        posix_dirname(path)
    }
}

fn leaf_name_platform(platform: PathPlatform, path: &str) -> String {
    if platform.is_windows() {
        win32_leaf_name(path)
    } else {
        posix_leaf_name(path)
    }
}

fn normalize_platform(platform: PathPlatform, value: &str) -> String {
    if platform.is_windows() {
        win32_normalize_for_containment(value)
    } else {
        posix_normalize_for_containment(value)
    }
}

fn is_absolute_platform(platform: PathPlatform, value: &str) -> bool {
    if platform.is_windows() {
        win32_is_absolute(value)
    } else {
        posix_is_absolute(value)
    }
}

fn relative_escapes(platform: PathPlatform, relative: &str) -> bool {
    if relative == ".." {
        return true;
    }
    let parent_prefix = if platform.is_windows() { "..\\" } else { "../" };
    relative.starts_with(parent_prefix) || is_absolute_platform(platform, relative)
}

fn is_contained(platform: PathPlatform, root: &str, target: &str) -> bool {
    let normalized_root = normalize_platform(platform, root);
    let normalized_target = normalize_platform(platform, target);
    let relative = relative_platform(platform, &normalized_root, &normalized_target);
    !relative_escapes(platform, &relative)
}

fn assert_contained(
    platform: PathPlatform,
    root: &str,
    target: &str,
) -> Result<(), PathSandboxError> {
    let normalized_root = normalize_platform(platform, root);
    let normalized_target = normalize_platform(platform, target);
    let relative = relative_platform(platform, &normalized_root, &normalized_target);
    if relative_escapes(platform, &relative) {
        return Err(PathSandboxError::new(MSG_ESCAPES));
    }
    Ok(())
}

fn assert_protected(
    platform: PathPlatform,
    root: &str,
    target: &str,
) -> Result<(), PathSandboxError> {
    let relative = relative_platform(platform, root, target);
    for segment in relative.split(['\\', '/']) {
        let protected = if platform.is_windows() {
            segment.eq_ignore_ascii_case(".git") || segment.eq_ignore_ascii_case(".moros")
        } else {
            segment == ".git" || segment == ".moros"
        };
        if protected {
            return Err(PathSandboxError::new(MSG_PROTECTED));
        }
    }
    Ok(())
}

fn current_dir_string() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| {
            if cfg!(windows) {
                "C:\\".to_owned()
            } else {
                "/".to_owned()
            }
        })
}

// ---------- POSIX lexical paths ----------

fn posix_is_absolute(value: &str) -> bool {
    value.starts_with('/')
}

fn posix_resolve(parts: &[&str]) -> String {
    let mut resolved = String::new();
    let mut absolute = false;
    for part in parts.iter().rev() {
        if part.is_empty() {
            continue;
        }
        if resolved.is_empty() {
            resolved.push_str(part);
        } else {
            resolved = format!("{part}/{resolved}");
        }
        if part.starts_with('/') {
            absolute = true;
            break;
        }
    }
    if !absolute {
        let cwd = current_dir_string();
        if !cwd.is_empty() {
            if resolved.is_empty() {
                resolved = cwd;
            } else {
                resolved = format!("{cwd}/{resolved}");
            }
        }
        absolute = resolved.starts_with('/');
    }
    let normalized = normalize_posix_tail(&resolved, !absolute);
    if absolute {
        format!("/{normalized}")
    } else if normalized.is_empty() {
        ".".to_owned()
    } else {
        normalized
    }
}

fn normalize_posix_tail(path: &str, allow_above_root: bool) -> String {
    let mut output: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => continue,
            ".." => match output.last().copied() {
                Some("..") => {
                    if allow_above_root {
                        output.push("..");
                    }
                }
                Some(_) => {
                    output.pop();
                }
                None => {
                    if allow_above_root {
                        output.push("..");
                    }
                }
            },
            _ => output.push(segment),
        }
    }
    output.join("/")
}

fn posix_relative(from: &str, to: &str) -> String {
    let from_resolved = posix_resolve(&[from]);
    let to_resolved = posix_resolve(&[to]);
    if from_resolved == to_resolved {
        return String::new();
    }
    let from_parts: Vec<&str> = from_resolved
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let to_parts: Vec<&str> = to_resolved
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let mut common = 0usize;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut output: Vec<&str> = Vec::new();
    output.extend(std::iter::repeat_n("..", from_parts.len() - common));
    output.extend_from_slice(&to_parts[common..]);
    output.join("/")
}

fn posix_normalize_for_containment(value: &str) -> String {
    let resolved = posix_resolve(&[value]);
    resolved.trim_end_matches(['/', '\\']).to_owned()
}

fn posix_dirname(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_owned();
    }
    match trimmed.rfind('/') {
        None => ".".to_owned(),
        Some(0) => "/".to_owned(),
        Some(index) => {
            let parent = trimmed[..index].trim_end_matches('/');
            if parent.is_empty() {
                "/".to_owned()
            } else {
                parent.to_owned()
            }
        }
    }
}

fn posix_leaf_name(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or("").to_owned()
}

// ---------- Windows lexical paths ----------

fn is_win_separator(character: char) -> bool {
    character == '\\' || character == '/'
}

fn is_ascii_drive_letter(character: char) -> bool {
    character.is_ascii_alphabetic()
}

fn win32_is_absolute(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    let Some(&first) = chars.first() else {
        return false;
    };
    if is_win_separator(first) {
        return true;
    }
    chars.len() > 2 && is_ascii_drive_letter(first) && chars[1] == ':' && is_win_separator(chars[2])
}

fn normalize_win_tail(path: &str, allow_above_root: bool) -> String {
    let mut output: Vec<&str> = Vec::new();
    for segment in path.split(is_win_separator) {
        match segment {
            "" | "." => continue,
            ".." => match output.last().copied() {
                Some("..") => {
                    if allow_above_root {
                        output.push("..");
                    }
                }
                Some(_) => {
                    output.pop();
                }
                None => {
                    if allow_above_root {
                        output.push("..");
                    }
                }
            },
            _ => output.push(segment),
        }
    }
    output.join("\\")
}

fn win32_resolve(parts: &[&str]) -> String {
    let mut resolved_device = String::new();
    let mut resolved_tail = String::new();
    let mut resolved_absolute = false;
    let mut index = parts.len() as isize - 1;

    while index >= -1 {
        let path_text = if index >= 0 {
            let part = parts[index as usize];
            if part.is_empty() {
                index -= 1;
                continue;
            }
            part.to_owned()
        } else if resolved_device.is_empty() {
            current_dir_string()
        } else {
            format!("{resolved_device}\\")
        };

        let chars: Vec<char> = path_text.chars().collect();
        let len = chars.len();
        if len == 0 {
            index -= 1;
            continue;
        }
        let mut root_end = 0usize;
        let mut device = String::new();
        let mut is_absolute = false;
        let first = chars[0];

        if len == 1 {
            if is_win_separator(first) {
                root_end = 1;
                is_absolute = true;
            }
        } else if is_win_separator(first) {
            is_absolute = true;
            if is_win_separator(chars[1]) {
                let mut scan = 2usize;
                while scan < len && !is_win_separator(chars[scan]) {
                    scan += 1;
                }
                if scan < len && scan != 2 {
                    let first_part: String = chars[2..scan].iter().collect();
                    let server_end = scan;
                    let mut after_server = scan;
                    while after_server < len && is_win_separator(chars[after_server]) {
                        after_server += 1;
                    }
                    if after_server < len && after_server != server_end {
                        let share_start = after_server;
                        let mut share_end = share_start;
                        while share_end < len && !is_win_separator(chars[share_end]) {
                            share_end += 1;
                        }
                        if share_end > share_start {
                            if first_part != "." && first_part != "?" {
                                let share: String = chars[share_start..share_end].iter().collect();
                                device = format!("\\\\{first_part}\\{share}");
                                root_end = share_end;
                            } else {
                                device = format!("\\\\{first_part}");
                                root_end = 4.min(len);
                            }
                        }
                    }
                }
            } else {
                root_end = 1;
            }
        } else if len >= 2 && is_ascii_drive_letter(first) && chars[1] == ':' {
            device = chars[0..2].iter().collect();
            root_end = 2;
            if len > 2 && is_win_separator(chars[2]) {
                is_absolute = true;
                root_end = 3;
            }
        }

        if !device.is_empty() {
            if !resolved_device.is_empty() {
                if !device.eq_ignore_ascii_case(&resolved_device) {
                    index -= 1;
                    continue;
                }
            } else {
                resolved_device = device;
            }
        }

        if resolved_absolute {
            if !resolved_device.is_empty() {
                break;
            }
        } else {
            let tail: String = chars[root_end..].iter().collect();
            resolved_tail = format!("{tail}\\{resolved_tail}");
            resolved_absolute = is_absolute;
            if is_absolute && !resolved_device.is_empty() {
                break;
            }
        }
        index -= 1;
    }

    let normalized_tail = normalize_win_tail(&resolved_tail, !resolved_absolute);
    if resolved_absolute {
        format!("{resolved_device}\\{normalized_tail}")
    } else {
        let joined = format!("{resolved_device}{normalized_tail}");
        if joined.is_empty() {
            ".".to_owned()
        } else {
            joined
        }
    }
}

fn split_win_root_rest(path: &str) -> (String, String) {
    let chars: Vec<char> = path.chars().collect();
    let len = chars.len();
    if len == 0 {
        return (String::new(), String::new());
    }
    if is_win_separator(chars[0]) {
        if len > 1 && is_win_separator(chars[1]) {
            let mut scan = 2usize;
            while scan < len && !is_win_separator(chars[scan]) {
                scan += 1;
            }
            if scan < len && scan != 2 {
                let after_server = scan;
                let mut share_start = scan;
                while share_start < len && is_win_separator(chars[share_start]) {
                    share_start += 1;
                }
                if share_start < len && share_start != after_server {
                    let mut share_end = share_start;
                    while share_end < len && !is_win_separator(chars[share_end]) {
                        share_end += 1;
                    }
                    let mut prefix_end = share_end;
                    if prefix_end < len && is_win_separator(chars[prefix_end]) {
                        prefix_end += 1;
                    }
                    let prefix: String = chars[..prefix_end].iter().collect();
                    let rest: String = chars[prefix_end..].iter().collect();
                    return (prefix, rest);
                }
            }
        } else {
            let prefix: String = chars[..1].iter().collect();
            let rest: String = chars[1..].iter().collect();
            return (prefix, rest);
        }
        return (String::new(), path.to_owned());
    }
    if len >= 2 && is_ascii_drive_letter(chars[0]) && chars[1] == ':' {
        let prefix_end = if len >= 3 && is_win_separator(chars[2]) {
            3
        } else {
            2
        };
        let prefix: String = chars[..prefix_end].iter().collect();
        let rest: String = chars[prefix_end..].iter().collect();
        return (prefix, rest);
    }
    (String::new(), path.to_owned())
}

fn split_win_components(rest: &str) -> Vec<String> {
    rest.split(is_win_separator)
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect()
}

fn win32_root_key(path: &str) -> String {
    let (prefix, _) = split_win_root_rest(path);
    prefix.trim_end_matches(is_win_separator).to_lowercase()
}

fn win32_relative(from: &str, to: &str) -> String {
    let from_resolved = win32_resolve(&[from]);
    let to_resolved = win32_resolve(&[to]);
    if from_resolved == to_resolved {
        return String::new();
    }
    if win32_root_key(&from_resolved) != win32_root_key(&to_resolved) {
        return to_resolved;
    }
    let (_, from_rest) = split_win_root_rest(&from_resolved);
    let (_, to_rest) = split_win_root_rest(&to_resolved);
    let from_parts = split_win_components(&from_rest);
    let to_parts = split_win_components(&to_rest);
    let from_lower: Vec<String> = from_parts.iter().map(|part| part.to_lowercase()).collect();
    let to_lower: Vec<String> = to_parts.iter().map(|part| part.to_lowercase()).collect();
    let mut common = 0usize;
    while common < from_lower.len()
        && common < to_lower.len()
        && from_lower[common] == to_lower[common]
    {
        common += 1;
    }
    if common == from_parts.len() && common == to_parts.len() {
        return String::new();
    }
    let mut output: Vec<String> = Vec::new();
    output.extend(std::iter::repeat_n(
        "..".to_owned(),
        from_parts.len() - common,
    ));
    output.extend(to_parts[common..].iter().cloned());
    output.join("\\")
}

fn win32_normalize_for_containment(value: &str) -> String {
    let resolved = win32_resolve(&[value]);
    resolved.trim_end_matches(is_win_separator).to_lowercase()
}

fn win32_dirname(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let (prefix, rest) = split_win_root_rest(path);
    let trimmed = rest.trim_end_matches(is_win_separator);
    if trimmed.is_empty() {
        return if prefix.is_empty() {
            path.to_owned()
        } else {
            prefix
        };
    }
    match trimmed.rfind(is_win_separator) {
        Some(index) => format!("{prefix}{}", &trimmed[..index]),
        None => prefix,
    }
}

fn win32_leaf_name(path: &str) -> String {
    let (_, rest) = split_win_root_rest(path);
    let trimmed = rest.trim_end_matches(is_win_separator);
    if trimmed.is_empty() {
        return String::new();
    }
    match trimmed.rfind(is_win_separator) {
        Some(index) => trimmed[index + 1..].to_owned(),
        None => trimmed.to_owned(),
    }
}

fn win32_is_unc(value: &str) -> bool {
    value.starts_with("\\\\") || value.starts_with("//")
}
