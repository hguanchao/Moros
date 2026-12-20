//! 技能扫描、frontmatter 解析与用户技能管理（对应原 `packages/core/src/skills.ts`）。
//!
//! 列表只解析 `SKILL.md` 的 frontmatter 摘要，正文由调用方按需读取；
//! 用户技能的增删改导入统一限制在 `~/.moros/skills` 内并原子写入。

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::session::normalize_project_root;
use crate::session::project_dir::resolve_project_path;
use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::is_missing_path;

const MAX_SKILL_BODY_BYTES: usize = 64 * 1024;
const MAX_SKILL_NAME_LENGTH: usize = 64;
const INVALID_NAME_MESSAGE: &str =
    "技能名只能使用小写字母、数字和连字符（kebab-case，最长 64 字符）";
const OUTSIDE_USER_SKILLS_MESSAGE: &str = "只能操作用户技能目录 ~/.moros/skills 内的技能";

/// 技能来源作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillScope {
    User,
    Project,
}

impl SkillScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

/// 技能清单条目，字段与 TS `SkillSummary` 对齐。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
    pub scope: SkillScope,
    /// `SKILL.md` 的路径（扫描结果保留传入目录的原始写法）。
    pub path: PathBuf,
}

/// 解析后的技能文档。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDocument {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// 创建/编辑技能时的输入。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDraft {
    pub description: String,
    pub body: String,
}

/// `list_skills` 的输入；`trusted` 由工作区信任判定结果驱动。
#[derive(Debug, Clone, Default)]
pub struct ListSkillsOptions {
    pub home_dir: PathBuf,
    pub project_root: Option<PathBuf>,
    pub roots: Vec<PathBuf>,
    pub trusted: bool,
}

/// 用户技能根目录：`<home>/.moros/skills`。
pub fn user_skills_directory(home_dir: &Path) -> PathBuf {
    home_dir.join(".moros").join("skills")
}

/// 用户技能扫描目录（固定顺序）：`.moros`、`.agents`、`.codex`、`.claude`。
pub fn user_skill_directories(home_dir: &Path) -> Vec<PathBuf> {
    [".moros", ".agents", ".codex", ".claude"]
        .into_iter()
        .map(|directory| home_dir.join(directory).join("skills"))
        .collect()
}

/// 项目技能目录：`<resolve(project_root)>/.moros/skills`。
pub fn project_skills_directory(project_root: &Path) -> PathBuf {
    resolve_project_path(project_root)
        .join(".moros")
        .join("skills")
}

/// 扫描单个技能根目录的一层子目录：只读取 `<entry>/SKILL.md`，跳过隐藏目录、
/// 非目录与读取失败项，不递归。
pub async fn scan_skills(directory: &Path, scope: SkillScope) -> Vec<SkillSummary> {
    let mut entries = match tokio::fs::read_dir(directory).await {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut skills = Vec::new();
    loop {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) | Err(_) => break,
        };
        let entry_name = entry.file_name().to_string_lossy().into_owned();
        if entry_name.starts_with('.') {
            continue;
        }
        match entry.file_type().await {
            Ok(file_type) if file_type.is_dir() => {}
            _ => continue,
        }

        let manifest = entry.path().join("SKILL.md");
        let bytes = match tokio::fs::read(&manifest).await {
            Ok(bytes) => bytes,
            Err(_) => continue,
        };
        let raw = String::from_utf8_lossy(&bytes);
        let metadata = frontmatter(&raw);
        let frontmatter_name = metadata.get("name").map_or("", String::as_str);
        let trimmed_name = trim_js(frontmatter_name);
        let name = if trimmed_name.is_empty() {
            entry_name
        } else {
            trimmed_name.to_owned()
        };
        let description = metadata.get("description").map_or("", String::as_str);
        skills.push(SkillSummary {
            name,
            description: trim_js(description).to_owned(),
            scope,
            path: manifest,
        });
    }
    skills
}

/// 列出用户技能与（`trusted` 为真时）项目根技能；项目根按规范化路径去重，
/// 结果按名称稳定排序。同名不同来源都保留。
pub async fn list_skills(options: &ListSkillsOptions) -> Vec<SkillSummary> {
    let mut skills = Vec::new();
    for directory in user_skill_directories(&options.home_dir) {
        skills.extend(scan_skills(&directory, SkillScope::User).await);
    }

    if options.trusted {
        let mut seen = HashSet::new();
        let mut roots: Vec<&Path> = Vec::new();
        if let Some(project_root) = options.project_root.as_deref() {
            roots.push(project_root);
        }
        for root in &options.roots {
            roots.push(root.as_path());
        }
        for root in roots {
            if !seen.insert(normalize_project_root(root)) {
                continue;
            }
            let directory = project_skills_directory(root);
            skills.extend(scan_skills(&directory, SkillScope::Project).await);
        }
    }

    sort_skills(&mut skills);
    skills
}

fn sort_skills(skills: &mut [SkillSummary]) {
    // 不引入 locale/ICU 依赖；UTF-16 code unit 字典序与 JS 默认 sort 一致，
    // ASCII 技能名与 TS localeCompare 结果相同。
    skills.sort_by(|left, right| left.name.encode_utf16().cmp(right.name.encode_utf16()));
}

/// 按技能摘要读取正文（缺失 frontmatter name 时以摘要 name 作为解析 fallback）。
pub async fn read_skill_body(skill: &SkillSummary) -> Result<String, String> {
    Ok(parse_skill_file(&skill.path, Some(&skill.name)).await?.body)
}

/// 读取并解析指定 `SKILL.md`。
pub async fn read_skill_document(skill_path: &Path) -> Result<SkillDocument, String> {
    parse_skill_file(skill_path, None).await
}

/// 在用户技能目录创建技能；名称非法或同名目录已存在时报错。
pub async fn create_user_skill(
    home_dir: &Path,
    name: &str,
    draft: &SkillDraft,
) -> Result<SkillSummary, String> {
    validate_skill_name(name)?;
    let path = skill_file_path(home_dir, name);
    assert_inside_user_skills(home_dir, &path).await?;
    let skill_dir = path
        .parent()
        .ok_or_else(|| "无法解析技能路径".to_owned())?
        .to_path_buf();
    ensure_target_absent(&skill_dir, name).await?;
    atomic_write_file(&path, serialize_skill_document(name, draft))
        .await
        .map_err(|error| error.to_string())?;
    Ok(SkillSummary {
        name: name.to_owned(),
        description: trim_js(&draft.description).to_owned(),
        scope: SkillScope::User,
        path,
    })
}

/// 更新用户技能；技能名沿用已有 frontmatter name，缺失时回退父目录名。
pub async fn update_user_skill(
    home_dir: &Path,
    skill_path: &Path,
    draft: &SkillDraft,
) -> Result<SkillSummary, String> {
    assert_inside_user_skills(home_dir, skill_path).await?;
    let existing = parse_skill_file(skill_path, None).await?;
    let name = if existing.name.is_empty() {
        skill_path
            .parent()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        existing.name
    };
    validate_skill_name(&name)?;
    atomic_write_file(skill_path, serialize_skill_document(&name, draft))
        .await
        .map_err(|error| error.to_string())?;
    Ok(SkillSummary {
        name,
        description: trim_js(&draft.description).to_owned(),
        scope: SkillScope::User,
        path: skill_path.to_path_buf(),
    })
}

/// 删除用户技能所在目录；拒绝删除用户技能根目录，目标不存在视为成功。
pub async fn delete_user_skill(home_dir: &Path, skill_path: &Path) -> Result<(), String> {
    assert_inside_user_skills(home_dir, skill_path).await?;
    let resolved_skill = resolve_project_path(skill_path);
    let dir = resolved_skill
        .parent()
        .ok_or_else(|| "无法解析技能路径".to_owned())?
        .to_path_buf();
    let root = resolve_project_path(&user_skills_directory(home_dir));
    if normalize_project_root(&dir) == normalize_project_root(&root) {
        return Err("拒绝删除技能根目录".to_owned());
    }
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => Ok(()),
        Err(error) if is_missing_path(&error) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// 从目录导入技能到用户技能目录：复制 `SKILL.md` 所在目录的全部内容。
pub async fn import_skill_from_folder(
    home_dir: &Path,
    source_dir: &Path,
) -> Result<SkillSummary, String> {
    let source = resolve_project_path(source_dir);
    let manifest = source.join("SKILL.md");
    let document = parse_skill_file(&manifest, None)
        .await
        .map_err(|_| "所选目录不含可解析的 SKILL.md".to_owned())?;
    validate_skill_name(&document.name)?;
    let target_dir = user_skills_directory(home_dir).join(&document.name);
    let target_manifest = target_dir.join("SKILL.md");
    assert_inside_user_skills(home_dir, &target_manifest).await?;
    ensure_target_absent(&target_dir, &document.name).await?;
    tokio::fs::create_dir_all(&target_dir)
        .await
        .map_err(|error| error.to_string())?;
    copy_directory_contents(source, target_dir.clone()).await?;
    Ok(SkillSummary {
        name: document.name,
        description: document.description,
        scope: SkillScope::User,
        path: target_manifest,
    })
}

async fn ensure_target_absent(target_dir: &Path, name: &str) -> Result<(), String> {
    match tokio::fs::metadata(target_dir).await {
        Ok(_) => Err(format!("技能 {name} 已存在")),
        Err(error) if is_missing_path(&error) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn skill_file_path(home_dir: &Path, name: &str) -> PathBuf {
    user_skills_directory(home_dir).join(name).join("SKILL.md")
}

fn validate_skill_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= MAX_SKILL_NAME_LENGTH
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(INVALID_NAME_MESSAGE.to_owned())
    }
}

fn serialize_skill_document(name: &str, draft: &SkillDraft) -> String {
    let description = serde_json::to_string(trim_js(&draft.description))
        .expect("serializing a Rust string to JSON cannot fail");
    format!(
        "---\nname: {name}\ndescription: {description}\n---\n{}",
        draft.body
    )
}

async fn parse_skill_file(
    path: &Path,
    fallback_name: Option<&str>,
) -> Result<SkillDocument, String> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|error| error.to_string())?;
    let raw = String::from_utf8_lossy(&bytes);
    if raw.len() > MAX_SKILL_BODY_BYTES {
        let label = fallback_name
            .map(str::to_owned)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        return Err(format!("SKILL.md 超过 64 KB: {label}"));
    }
    let raw_str: &str = &raw;
    let content = raw_str.strip_prefix('\u{feff}').unwrap_or(raw_str);
    let metadata = frontmatter(content);
    let frontmatter_name = metadata.get("name").map_or("", String::as_str);
    let trimmed_name = trim_js(frontmatter_name);
    let name = if trimmed_name.is_empty() {
        fallback_name.unwrap_or("").to_owned()
    } else {
        trimmed_name.to_owned()
    };
    let description = metadata.get("description").map_or("", String::as_str);
    Ok(SkillDocument {
        name,
        description: trim_js(description).to_owned(),
        body: body_of(content),
    })
}

fn frontmatter(content: &str) -> HashMap<String, String> {
    let lines = split_lines(content);
    if lines.first().is_none_or(|line| trim_js(line) != "---") {
        return HashMap::new();
    }
    let mut metadata = HashMap::new();
    for line in lines.iter().skip(1) {
        if trim_js(line) == "---" {
            return metadata;
        }
        if let Some((key, raw_value)) = parse_frontmatter_line(line) {
            metadata.insert(key.to_owned(), parse_frontmatter_value(raw_value));
        }
    }
    HashMap::new()
}

fn parse_frontmatter_line(line: &str) -> Option<(&str, &str)> {
    let mut key_end = 0;
    for (index, character) in line.char_indices() {
        if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
            key_end = index + character.len_utf8();
        } else {
            break;
        }
    }
    if key_end == 0 {
        return None;
    }
    let key = &line[..key_end];
    let mut index = skip_js_whitespace(line, key_end);
    if !line[index..].starts_with(':') {
        return None;
    }
    index += 1;
    index = skip_js_whitespace(line, index);
    Some((key, &line[index..]))
}

fn parse_frontmatter_value(raw_value: &str) -> String {
    let value = trim_js(raw_value);
    if value.starts_with('"') && value.ends_with('"') {
        if let Ok(parsed) = serde_json::from_str::<String>(value) {
            return parsed;
        }
        return if value.len() >= 2 {
            value[1..value.len() - 1].to_owned()
        } else {
            String::new()
        };
    }
    if value.starts_with('\'') && value.ends_with('\'') {
        return if value.len() >= 2 {
            value[1..value.len() - 1].to_owned()
        } else {
            String::new()
        };
    }
    value.to_owned()
}

fn body_of(content: &str) -> String {
    let lines = split_lines(content);
    if lines.first().is_none_or(|line| trim_js(line) != "---") {
        return content.to_owned();
    }
    let close = lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, line)| trim_js(line) == "---")
        .map(|(index, _)| index);
    match close {
        Some(close) => lines[close + 1..].join("\n"),
        None => content.to_owned(),
    }
}

fn is_js_whitespace(character: char) -> bool {
    character.is_whitespace() || character == '\u{feff}'
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

fn skip_js_whitespace(value: &str, mut index: usize) -> usize {
    while let Some(character) = value[index..].chars().next() {
        if !is_js_whitespace(character) {
            break;
        }
        index += character.len_utf8();
    }
    index
}

fn split_lines(content: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut remaining = content;
    loop {
        match remaining.find('\n') {
            Some(index) => {
                let line = &remaining[..index];
                lines.push(line.strip_suffix('\r').unwrap_or(line));
                remaining = &remaining[index + 1..];
            }
            None => {
                lines.push(remaining);
                break;
            }
        }
    }
    lines
}

#[cfg(windows)]
fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(not(windows))]
fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    path
}

/// 解析路径的真实路径；路径尚不存在时，对最近存在的祖先做 realpath 后拼回
/// 缺失段（缺失段本身不做符号链接解析）。
async fn realpath_allow_missing(path: &Path) -> Result<PathBuf, String> {
    let resolved = resolve_project_path(path);
    let mut cursor = resolved.as_path();
    let mut missing: Vec<OsString> = Vec::new();
    loop {
        match tokio::fs::canonicalize(cursor).await {
            Ok(existing) => {
                let mut rebuilt = strip_windows_verbatim(existing);
                for segment in missing.iter().rev() {
                    rebuilt.push(segment);
                }
                return Ok(rebuilt);
            }
            Err(error) if is_missing_path(&error) => {
                let Some(parent) = cursor.parent() else {
                    return Err("无法解析技能路径".to_owned());
                };
                if parent == cursor {
                    return Err("无法解析技能路径".to_owned());
                }
                let Some(name) = cursor.file_name() else {
                    return Err("无法解析技能路径".to_owned());
                };
                missing.push(name.to_os_string());
                cursor = parent;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn is_strict_descendant(root: &Path, target: &Path) -> bool {
    if cfg!(windows) {
        let root = root.to_string_lossy().to_lowercase();
        let target = target.to_string_lossy().to_lowercase();
        match target.strip_prefix(&root) {
            Some(rest) => rest.starts_with('\\') || rest.starts_with('/'),
            None => false,
        }
    } else {
        target
            .strip_prefix(root)
            .is_ok_and(|rest| !rest.as_os_str().is_empty())
    }
}

async fn assert_inside_user_skills(home_dir: &Path, target_path: &Path) -> Result<(), String> {
    let root = realpath_allow_missing(&user_skills_directory(home_dir)).await?;
    let target = realpath_allow_missing(target_path).await?;
    if is_strict_descendant(&root, &target) {
        Ok(())
    } else {
        Err(OUTSIDE_USER_SKILLS_MESSAGE.to_owned())
    }
}

async fn copy_directory_contents(source: PathBuf, target: PathBuf) -> Result<(), String> {
    tokio::task::spawn_blocking(move || copy_directory_contents_blocking(&source, &target))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn copy_directory_contents_blocking(source: &Path, target: &Path) -> io::Result<()> {
    std::fs::create_dir_all(target)?;
    let mut stack = vec![(source.to_path_buf(), target.to_path_buf())];
    while let Some((source_dir, target_dir)) = stack.pop() {
        for entry in std::fs::read_dir(&source_dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let entry_target = target_dir.join(entry.file_name());
            if file_type.is_symlink() {
                copy_symlink(&entry.path(), &entry_target)?;
            } else if file_type.is_dir() {
                std::fs::create_dir_all(&entry_target)?;
                stack.push((entry.path(), entry_target));
            } else if file_type.is_file() {
                std::fs::copy(entry.path(), &entry_target)?;
            }
        }
    }
    Ok(())
}

fn copy_symlink(source: &Path, target: &Path) -> io::Result<()> {
    let link = std::fs::read_link(source)?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(link, target)
    }
    #[cfg(windows)]
    {
        let is_dir = std::fs::metadata(source)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        if is_dir {
            std::os::windows::fs::symlink_dir(link, target)
        } else {
            std::os::windows::fs::symlink_file(link, target)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = link;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "symlinks are not supported on this platform",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_parses_quotes_colons_and_unclosed() {
        let content = concat!(
            "---\n",
            "name: \"quoted \\\"name\\\"\"\n",
            "description: 'single: value'\n",
            "note: plain: colon\n",
            "name2 \t: padded\n",
            "json_desc: \"line1\\nline2\"\n",
            "not a pair\n",
            "---\n",
            "body\n",
        );
        let metadata = frontmatter(content);
        assert_eq!(
            metadata.get("name").map(String::as_str),
            Some("quoted \"name\"")
        );
        assert_eq!(
            metadata.get("description").map(String::as_str),
            Some("single: value")
        );
        assert_eq!(
            metadata.get("note").map(String::as_str),
            Some("plain: colon")
        );
        assert_eq!(metadata.get("name2").map(String::as_str), Some("padded"));
        assert_eq!(
            metadata.get("json_desc").map(String::as_str),
            Some("line1\nline2")
        );
        assert!(!metadata.contains_key("not a pair"));

        let unclosed = "---\nname: demo\nbody\n";
        assert!(frontmatter(unclosed).is_empty());
        assert_eq!(body_of(unclosed), unclosed);
    }

    #[test]
    fn split_lines_and_body_preserve_trailing_newline_and_crlf() {
        assert_eq!(split_lines("a\r\nb\n"), vec!["a", "b", ""]);
        let content = "---\r\nname: demo\r\ndescription: desc\r\n---\r\n\r\nline1\r\nline2\r\n";
        assert_eq!(body_of(content), "\nline1\nline2\n");
        assert_eq!(body_of("plain\ntext"), "plain\ntext");
    }

    #[test]
    fn serialize_round_trips_special_descriptions() {
        let draft = SkillDraft {
            description: "  含 \"引号\" 与 \\ 反斜杠\n换行  ".to_owned(),
            body: "\n## 内容\n第一行\n".to_owned(),
        };
        let serialized = serialize_skill_document("demo", &draft);
        let metadata = frontmatter(&serialized);
        assert_eq!(
            metadata.get("description").map(String::as_str),
            Some("含 \"引号\" 与 \\ 反斜杠\n换行")
        );
        assert_eq!(body_of(&serialized), draft.body);
    }

    #[test]
    fn validates_skill_names_kebab_case() {
        assert!(validate_skill_name("a").is_ok());
        assert!(validate_skill_name("a-b").is_ok());
        assert!(validate_skill_name("a1-b2").is_ok());
        assert!(validate_skill_name(&"a".repeat(64)).is_ok());

        for invalid in [
            "",
            "A",
            "a_b",
            "a b",
            "-a",
            "a-",
            "a--b",
            "技能",
            &"a".repeat(65),
        ] {
            assert_eq!(
                validate_skill_name(invalid),
                Err(INVALID_NAME_MESSAGE.to_owned())
            );
        }
    }
}
