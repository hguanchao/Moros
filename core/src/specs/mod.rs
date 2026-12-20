//! Spec 工作流底层辅助：三阶段文档、目录/slug、进度与提示词。
//!
//! 对应原 `packages/core/src/specs.ts`。文档落在
//! `<projectRoot>/.moros/specs/<slug>/{requirements,design,tasks}.md`，磁盘文件即
//! “已批准”的事实源；本模块不包含 Core 层的启动/恢复/审批状态机。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::fs;

use crate::events::{Event, EventRecord};
use crate::session::project_dir::resolve_project_path;
use crate::support::atomic_file::atomic_write_file;

/// 规格文档阶段，顺序与推进顺序一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpecStage {
    Requirements,
    Design,
    Tasks,
}

/// 固定阶段顺序：requirements → design → tasks。
pub const SPEC_STAGES: [SpecStage; 3] =
    [SpecStage::Requirements, SpecStage::Design, SpecStage::Tasks];

impl SpecStage {
    /// 阶段在参数、事件和前端协议里的字符串名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requirements => "requirements",
            Self::Design => "design",
            Self::Tasks => "tasks",
        }
    }

    /// 阶段对应的 Markdown 文件名。
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Requirements => "requirements.md",
            Self::Design => "design.md",
            Self::Tasks => "tasks.md",
        }
    }

    /// 从协议字符串解析阶段。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "requirements" => Some(Self::Requirements),
            "design" => Some(Self::Design),
            "tasks" => Some(Self::Tasks),
            _ => None,
        }
    }
}

/// 规格进行到哪一步：三个阶段之一，或三份文档就绪后的实现阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpecProgress {
    Requirements,
    Design,
    Tasks,
    Implementation,
}

impl SpecProgress {
    /// 进度在协议和提示词里的字符串名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requirements => "requirements",
            Self::Design => "design",
            Self::Tasks => "tasks",
            Self::Implementation => "implementation",
        }
    }
}

impl From<SpecStage> for SpecProgress {
    fn from(stage: SpecStage) -> Self {
        match stage {
            SpecStage::Requirements => Self::Requirements,
            SpecStage::Design => Self::Design,
            SpecStage::Tasks => Self::Tasks,
        }
    }
}

/// specs 根目录的项目相对路径（正斜杠），用于提示词与展示。
pub const SPECS_RELATIVE_DIRECTORY: &str = ".moros/specs";

/// specs 根目录的绝对路径（`<projectRoot>/.moros/specs`）。
pub fn specs_root(project_root: &Path) -> PathBuf {
    resolve_project_path(project_root)
        .join(".moros")
        .join("specs")
}

/// 单个规格目录的绝对路径；校验 slug 不能逃出 specs 根目录。
pub fn spec_directory(project_root: &Path, slug: &str) -> Result<PathBuf, String> {
    let root = specs_root(project_root);
    let directory = resolve_project_path(&root.join(slug));
    if directory != root && !directory.starts_with(&root) {
        return Err(format!("Invalid spec slug: {slug}"));
    }
    Ok(directory)
}

/// 规格目录的项目相对路径（正斜杠），用于提示词里的文件引用。
pub fn spec_relative_directory(slug: &str) -> String {
    format!("{SPECS_RELATIVE_DIRECTORY}/{slug}")
}

/// 校验外部传入的 slug：非空、无路径成分、无控制字符。
pub fn assert_spec_slug(slug: &str) -> Result<String, String> {
    let trimmed = trim_js(slug);
    if trimmed.is_empty() {
        return Err("Spec name is required".to_owned());
    }
    if trimmed == "." || trimmed == ".." {
        return Err(format!("Invalid spec name: {slug}"));
    }
    if trimmed
        .chars()
        .any(|character| matches!(character, '\\' | '/' | '\u{0000}'..='\u{001f}'))
    {
        return Err(format!("Invalid spec name: {slug}"));
    }
    Ok(trimmed.to_owned())
}

/// 从目标文本派生 slug 基名：去掉路径非法字符与控制字符，空白收成连字符。
pub fn spec_slug_from_goal(goal: &str) -> String {
    let trimmed = trim_js(goal);
    let mut normalized = String::new();
    let mut pending_separator = false;
    for character in trimmed.chars() {
        let character = if is_invalid_slug_character(character) {
            ' '
        } else {
            character
        };
        if is_js_whitespace(character) {
            if !pending_separator {
                normalized.push('-');
                pending_separator = true;
            }
        } else {
            normalized.push(character);
            pending_separator = false;
        }
    }
    let base = normalized.trim_matches(['.', '-']);
    let truncated: String = base.chars().take(40).collect();
    truncated.trim_end_matches(['.', '-']).to_owned()
}

/// 为新规格分配目录名：从目标派生，同名时追加 `-2`、`-3` 去重。
pub async fn allocate_spec_slug(project_root: &Path, goal: &str) -> Result<String, String> {
    allocate_spec_slug_at(project_root, goal, SystemTime::now()).await
}

/// 与 [`allocate_spec_slug`] 相同，但允许注入时间源（测试与确定性调用）。
pub async fn allocate_spec_slug_at(
    project_root: &Path,
    goal: &str,
    now: SystemTime,
) -> Result<String, String> {
    let root = specs_root(project_root);
    let derived = spec_slug_from_goal(goal);
    let base = if derived.is_empty() {
        timestamp_slug(now)
    } else {
        derived
    };
    let mut slug = base.clone();
    let mut index: u32 = 2;
    loop {
        if !path_exists(&root.join(&slug)).await {
            return Ok(slug);
        }
        if index > 99 {
            return Err(format!("Too many specs named \"{base}\""));
        }
        slug = format!("{base}-{index}");
        index += 1;
    }
}

/// 规格目录是否已存在（resume 校验用；只看存在性，不读内容）。
pub async fn spec_exists(project_root: &Path, slug: &str) -> Result<bool, String> {
    let directory = spec_directory(project_root, slug)?;
    Ok(path_exists(&directory).await)
}

/// 读取某个规格已进行到哪一步：第一个缺失的文档即当前阶段；三份齐了即待实现。
pub async fn infer_spec_progress(project_root: &Path, slug: &str) -> Result<SpecProgress, String> {
    let directory = spec_directory(project_root, slug)?;
    for stage in SPEC_STAGES {
        if !path_exists(&directory.join(stage.file_name())).await {
            return Ok(stage.into());
        }
    }
    Ok(SpecProgress::Implementation)
}

/// 创建规格目录（幂等；首次落盘前先建目录，让文件系统立刻有迹可循）。
pub async fn ensure_spec_directory(project_root: &Path, slug: &str) -> Result<(), String> {
    let directory = spec_directory(project_root, slug)?;
    fs::create_dir_all(directory)
        .await
        .map_err(|error| error.to_string())
}

/// 写入一份已批准的规格文档（原子替换，允许覆盖）。
///
/// 内容不以 `\n` 结尾时补一个换行；返回写入的文件绝对路径。
pub async fn write_spec_document(
    project_root: &Path,
    slug: &str,
    stage: SpecStage,
    content: &str,
) -> Result<PathBuf, String> {
    let path = spec_directory(project_root, slug)?.join(stage.file_name());
    let content = if content.ends_with('\n') {
        content.to_owned()
    } else {
        format!("{content}\n")
    };
    atomic_write_file(&path, content)
        .await
        .map_err(|error| error.to_string())?;
    Ok(path)
}

/// 取事件流里指定阶段最后一次规格提交的正文（`spec` 工具调用载荷）。
///
/// 批准时以事件流为准而不是内存暂存：应用重启后点击旧的提交卡也走同一条路径。
pub fn latest_spec_submission(events: &[EventRecord], stage: SpecStage) -> Option<String> {
    for event in events.iter().rev() {
        let Event::ToolCall { payload } = &event.event else {
            continue;
        };
        if payload.tool != "spec" {
            continue;
        }
        let Some(arguments) = payload.args.as_object() else {
            continue;
        };
        let Some(submitted_stage) = arguments
            .get("stage")
            .and_then(serde_json::Value::as_str)
            .and_then(SpecStage::parse)
        else {
            continue;
        };
        let Some(content) = arguments.get("content").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if content.is_empty() || submitted_stage != stage {
            continue;
        }
        return Some(content.to_owned());
    }
    None
}

/// 阶段推进：requirements → design → tasks → 无（tasks 之后进入实现）。
pub fn next_spec_stage(stage: SpecStage) -> Option<SpecStage> {
    let index = SPEC_STAGES
        .iter()
        .position(|candidate| *candidate == stage)?;
    SPEC_STAGES.get(index + 1).copied()
}

/// 阶段批准后交给模型的继续指令；批准阶段的文档已落盘，指令引用其相对路径。
pub fn spec_stage_prompt(slug: &str, stage: SpecStage) -> String {
    let directory = spec_relative_directory(slug);
    match stage {
        SpecStage::Requirements => format!(
            "Spec \"{slug}\": resume at the requirements stage (directory {directory}/). Explore the workspace as needed, then submit the requirements document with the spec tool (stage \"requirements\"): the goal, scope in and out, and numbered requirements with acceptance criteria."
        ),
        SpecStage::Design => format!(
            "Spec \"{slug}\": the requirements are approved and saved to {directory}/requirements.md. Read them first, then produce the design document: the technical approach, interfaces and data changes, a file-level change plan, risks, and the test strategy. Submit it with the spec tool (stage \"design\")."
        ),
        SpecStage::Tasks => format!(
            "Spec \"{slug}\": the design is approved and saved to {directory}/design.md. Read it first, then produce the task list: ordered, independently verifiable implementation tasks; each states what to change, where, and how to verify it. Submit it with the spec tool (stage \"tasks\")."
        ),
    }
}

/// 全部文档获批后交给模型的实现指令：整轮实现 + todo 跟踪任务进度。
pub fn spec_implementation_prompt(slug: &str) -> String {
    format!(
        "Spec \"{slug}\" is approved; the documents are at {}/. Read requirements.md, design.md, and tasks.md, then implement the spec: follow tasks.md in order, keep the task list updated with the todo tool (exactly one item in_progress at a time), re-read files before changing them, and verify each task before marking it done.",
        spec_relative_directory(slug)
    )
}

/// 只检查路径是否存在（权限错误等一律视为不存在，与原 TS `access` 语义一致）。
async fn path_exists(path: &Path) -> bool {
    fs::metadata(path).await.is_ok()
}

/// 本地时间戳 slug 的兜底格式：`spec-YYYYMMDD-HHMMSS`。
///
/// std 不提供本地时区且本 crate 不引入时间依赖，这里使用 UTC civil 时间；
/// 仅当目标无法派生任何可用字符时触发。
fn timestamp_slug(now: SystemTime) -> String {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |elapsed| {
        i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
    });
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("spec-{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

/// Howard Hinnant 的 civil-from-days 算法：Unix 天数 → (年, 月, 日)。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + if month <= 2 { 1 } else { 0 }, month, day)
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

/// 与 JavaScript `\s` / `String.prototype.trim` 对齐的空白字符集合。
fn is_js_whitespace(character: char) -> bool {
    character.is_whitespace()
        || matches!(
            character,
            '\u{00a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
        )
}

fn is_invalid_slug_character(character: char) -> bool {
    matches!(
        character,
        '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{0000}'..='\u{001f}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn timestamp_slug_formats_utc_civil_time() {
        assert_eq!(timestamp_slug(UNIX_EPOCH), "spec-19700101-000000");
        assert_eq!(
            timestamp_slug(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            "spec-20231114-221320"
        );
        assert_eq!(
            timestamp_slug(UNIX_EPOCH + Duration::from_secs(1_709_164_800)),
            "spec-20240229-000000"
        );
    }

    #[test]
    fn stages_and_progress_expose_names_files_and_serde() {
        assert_eq!(SpecStage::Requirements.as_str(), "requirements");
        assert_eq!(SpecStage::Design.file_name(), "design.md");
        assert_eq!(SpecStage::parse("tasks"), Some(SpecStage::Tasks));
        assert_eq!(SpecStage::parse("implementation"), None);
        assert_eq!(
            serde_json::to_string(&SpecStage::Design).unwrap(),
            "\"design\""
        );
        assert_eq!(
            serde_json::to_string(&SpecProgress::Implementation).unwrap(),
            "\"implementation\""
        );
        assert_eq!(
            SpecProgress::from(SpecStage::Requirements).as_str(),
            "requirements"
        );
        assert_eq!(SPEC_STAGES.len(), 3);
    }

    #[test]
    fn spec_slug_from_goal_matches_typescript_cases() {
        assert_eq!(
            spec_slug_from_goal("Fix the login flow: v2?"),
            "Fix-the-login-flow-v2"
        );
        assert_eq!(spec_slug_from_goal("  登录 流程 重构  "), "登录-流程-重构");
        assert_eq!(spec_slug_from_goal("***"), "");
        assert_eq!(spec_slug_from_goal("foo/bar:baz"), "foo-bar-baz");
        let long = "a".repeat(60);
        assert_eq!(spec_slug_from_goal(&long), "a".repeat(40));
        let trailing = format!("{}-{}", "a".repeat(39), "bbb");
        assert_eq!(spec_slug_from_goal(&trailing), "a".repeat(39));
        assert_eq!(spec_slug_from_goal("\u{feff} demo \u{feff}"), "demo");
    }

    #[test]
    fn assert_spec_slug_trims_and_rejects_invalid_names() {
        assert_eq!(assert_spec_slug(" 正常-名字 ").unwrap(), "正常-名字");
        assert_eq!(assert_spec_slug("\u{feff}demo\u{feff}").unwrap(), "demo");
        assert_eq!(assert_spec_slug("").unwrap_err(), "Spec name is required");
        assert_eq!(
            assert_spec_slug("   ").unwrap_err(),
            "Spec name is required"
        );
        for invalid in ["..", ".", "a/b", "a\\b", "a\u{0000}b", "a\nb"] {
            assert_eq!(
                assert_spec_slug(invalid).unwrap_err(),
                format!("Invalid spec name: {invalid}")
            );
        }
        // 首尾空白属于 trim 范围：去掉后合法。
        assert_eq!(
            assert_spec_slug("  ..  ").unwrap_err(),
            "Invalid spec name:   ..  "
        );
    }
}
