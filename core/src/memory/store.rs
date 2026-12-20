//! 长期记忆文件存储实现（对应原 `packages/core/src/memory.ts`）。
//!
//! 每个项目在 `<home>/.moros/memory/<projectDirName>/` 下保存：
//! - `topics/<id>.md`：单条记忆（frontmatter + Current / History / Related）；
//! - `MEMORY.md`：所有主题的索引；
//! - `state.json`：增量提取已处理的最后事件序号；
//! - `.trash/`：软删除的记忆文件。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::{Captures, Regex};
use tokio::fs;
use uuid::Uuid;

use super::{
    MemoryEntry, MemoryFuture, MemoryStore, MemoryType, MemoryUpdateInput, MemoryWriteInput,
};
use crate::session::project_dir::project_dir_name;
use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::is_missing_path;

const MAX_INDEX_LINES: usize = 200;
/// 默认注入索引的字节上限。
pub const MAX_INDEX_BYTES: usize = 25 * 1024;
const MAX_TITLE_CHARS: usize = 120;
const MAX_SUMMARY_CHARS: usize = 240;
const MAX_BODY_CHARS: usize = 8_192;
const MAX_HISTORY_LINES: usize = 8;
const MAX_RELATED_ITEMS: usize = 20;
const EPOCH_UPDATED_AT: &str = "1970-01-01T00:00:00.000Z";

static SLUG_SEPARATORS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").expect("slug regex is valid"));
static MEMORY_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_-]+$").expect("memory id regex is valid"));
static SECRET_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(api[_-]?key|token|password|secret)\s*[:=]\s*\S+")
        .expect("secret assignment regex is valid")
});
static SK_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"sk-[A-Za-z0-9_-]{16,}").expect("sk token regex is valid"));
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----")
        .expect("private key regex is valid")
});
static CARD_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9]{16,19}").expect("card number regex is valid"));

/// 落盘前脱敏：凭据赋值、`sk-` token、PEM 私钥块与 16–19 位 ASCII 数字串一律替换为 `***`。
pub fn redact_for_memory(text: &str) -> String {
    let assigned = SECRET_ASSIGNMENT.replace_all(text, |captures: &Captures<'_>| {
        let key = captures.get(1).map_or("", |matched| matched.as_str());
        format!("{key}=***")
    });
    let token = SK_TOKEN.replace_all(&assigned, "***");
    let private_key = PRIVATE_KEY.replace_all(&token, "***");
    let card = CARD_NUMBER.replace_all(&private_key, |captures: &Captures<'_>| {
        let Some(matched) = captures.get(0) else {
            return String::new();
        };
        // 等价 JS `\b\d{16,19}\b`：ASCII 词边界，避免数字与 ASCII 字母/下划线相邻或超过 19 位时误伤。
        let before = private_key[..matched.start()].chars().next_back();
        let after = private_key[matched.end()..].chars().next();
        if is_ascii_word(before) || is_ascii_word(after) {
            matched.as_str().to_owned()
        } else {
            "***".to_owned()
        }
    });
    card.into_owned()
}

fn is_ascii_word(character: Option<char>) -> bool {
    matches!(character, Some(value) if value.is_ascii_alphanumeric() || value == '_')
}

fn slugify(value: &str) -> String {
    let lowered = value.to_lowercase();
    let replaced = SLUG_SEPARATORS.replace_all(&lowered, "-");
    let slug: String = replaced.trim_matches('-').chars().take(48).collect();
    if slug.is_empty() {
        let generated = Uuid::new_v4().simple().to_string();
        format!("memory-{}", &generated[..8])
    } else {
        slug
    }
}

fn clip(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_owned()
    } else {
        let mut clipped: String = value.chars().take(max_chars.saturating_sub(1)).collect();
        clipped.push('…');
        clipped
    }
}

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

fn trim_js(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

fn render(entry: &MemoryEntry) -> String {
    let mut output = String::new();
    output.push_str("---\nid: ");
    output.push_str(&entry.id);
    output.push_str("\ntype: ");
    output.push_str(entry.memory_type.as_str());
    output.push_str("\nsummary: ");
    output.push_str(&entry.summary);
    output.push_str("\nupdated: ");
    output.push_str(&entry.updated_at);
    output.push_str("\n---\n\n# ");
    output.push_str(&entry.title);
    output.push_str("\n\n## Current\n");
    output.push_str(&entry.body);
    output.push_str("\n\n## History\n");
    for line in &entry.history {
        output.push_str("- ");
        output.push_str(line);
        output.push('\n');
    }
    output.push('\n');
    output.push_str("## Related\n");
    for line in &entry.related {
        output.push_str("- ");
        output.push_str(line);
        output.push('\n');
    }
    output
}

fn parse(content: &str, id: &str) -> Result<MemoryEntry, String> {
    let invalid = || format!("Invalid memory file: {id}");
    let lines: Vec<&str> = content.split('\n').collect();
    if lines.first().copied() != Some("---") {
        return Err(invalid());
    }
    let Some(end) = lines
        .iter()
        .skip(1)
        .position(|line| *line == "---")
        .map(|index| index + 1)
    else {
        return Err(invalid());
    };

    let mut front = HashMap::new();
    for line in &lines[1..end] {
        if let Some(at) = line.find(':')
            && at > 0
        {
            front.insert(trim_js(&line[..at]), trim_js(&line[at + 1..]));
        }
    }

    let rest = &lines[end + 1..];
    let title = rest
        .iter()
        .find(|line| line.starts_with("# "))
        .map_or_else(|| id.to_owned(), |line| trim_js(&line[2..]).to_owned());
    let section = |name: &str| -> Vec<String> {
        let header = format!("## {name}");
        let Some(start) = rest.iter().position(|line| *line == header.as_str()) else {
            return Vec::new();
        };
        let mut result = Vec::new();
        for line in &rest[start + 1..] {
            if line.starts_with("## ") {
                break;
            }
            if !trim_js(line).is_empty() {
                result.push(line.strip_prefix("- ").unwrap_or(line).to_owned());
            }
        }
        result
    };

    Ok(MemoryEntry {
        id: front.get("id").copied().unwrap_or(id).to_owned(),
        memory_type: front
            .get("type")
            .and_then(|value| MemoryType::from_name(value))
            .unwrap_or(MemoryType::Project),
        title,
        summary: front.get("summary").copied().unwrap_or("").to_owned(),
        body: section("Current").join("\n"),
        history: section("History"),
        related: section("Related"),
        updated_at: front
            .get("updated")
            .copied()
            .unwrap_or(EPOCH_UPDATED_AT)
            .to_owned(),
    })
}

fn iso8601_now() -> String {
    format_iso8601(SystemTime::now())
}

fn format_iso8601(now: SystemTime) -> String {
    let elapsed = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = elapsed.as_secs();
    let milliseconds = elapsed.subsec_millis();
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milliseconds:03}Z")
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

/// 文件系统长期记忆存储；每个实例绑定一个 home 目录，按项目根隔离数据。
#[derive(Debug, Clone)]
pub struct FileMemoryStore {
    home_dir: PathBuf,
}

impl FileMemoryStore {
    pub fn new(home_dir: impl Into<PathBuf>) -> Self {
        Self {
            home_dir: home_dir.into(),
        }
    }

    /// 项目记忆目录：`<home>/.moros/memory/<projectDirName>`。
    pub fn directory(&self, project_root: &str) -> PathBuf {
        self.home_dir
            .join(".moros")
            .join("memory")
            .join(project_dir_name(Path::new(project_root)))
    }

    fn topic_path(&self, project_root: &str, id: &str) -> Result<PathBuf, String> {
        if !MEMORY_ID.is_match(id) {
            return Err("Invalid memory id".to_owned());
        }
        Ok(self
            .directory(project_root)
            .join("topics")
            .join(format!("{id}.md")))
    }

    pub async fn list(&self, project_root: &str) -> Result<Vec<MemoryEntry>, String> {
        let directory = self.directory(project_root).join("topics");
        let mut read_dir = match fs::read_dir(&directory).await {
            Ok(read_dir) => read_dir,
            Err(error) if is_missing_path(&error) => return Ok(Vec::new()),
            Err(error) => return Err(error.to_string()),
        };
        let mut names = Vec::new();
        while let Some(entry) = read_dir
            .next_entry()
            .await
            .map_err(|error| error.to_string())?
        {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if name.ends_with(".md") {
                names.push(name.to_owned());
            }
        }
        names.sort();
        let mut entries = Vec::with_capacity(names.len());
        for name in names {
            let bytes = fs::read(directory.join(&name))
                .await
                .map_err(|error| error.to_string())?;
            let id = &name[..name.len() - 3];
            entries.push(parse(&String::from_utf8_lossy(&bytes), id)?);
        }
        Ok(entries)
    }

    pub async fn read(&self, project_root: &str, id: &str) -> Result<MemoryEntry, String> {
        let path = self.topic_path(project_root, id)?;
        let bytes = fs::read(&path).await.map_err(|error| error.to_string())?;
        parse(&String::from_utf8_lossy(&bytes), id)
    }

    pub async fn search(
        &self,
        project_root: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryEntry>, String> {
        let needle = trim_js(query).to_lowercase();
        let entries = self.list(project_root).await?;
        if needle.is_empty() {
            return Ok(entries.into_iter().take(limit).collect());
        }
        let mut scored: Vec<(u8, MemoryEntry)> = entries
            .into_iter()
            .filter_map(|entry| {
                let score = u8::from(entry.title.to_lowercase().contains(&needle)) * 5
                    + u8::from(entry.summary.to_lowercase().contains(&needle)) * 3
                    + u8::from(entry.body.to_lowercase().contains(&needle));
                (score > 0).then_some((score, entry))
            })
            .collect();
        scored.sort_by(|(score_a, entry_a), (score_b, entry_b)| {
            score_b
                .cmp(score_a)
                .then_with(|| entry_b.updated_at.cmp(&entry_a.updated_at))
        });
        Ok(scored
            .into_iter()
            .take(limit)
            .map(|(_, entry)| entry)
            .collect())
    }

    pub async fn write(
        &self,
        project_root: &str,
        input: MemoryWriteInput,
    ) -> Result<MemoryEntry, String> {
        let MemoryWriteInput {
            id: requested_id,
            memory_type,
            title,
            summary,
            body,
            related,
        } = input;
        let source = requested_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .unwrap_or(&title);
        let id = slugify(source);
        let path = self.topic_path(project_root, &id)?;
        if fs::try_exists(&path)
            .await
            .map_err(|error| error.to_string())?
        {
            return Err(format!("Memory {id} already exists; use update_memory"));
        }
        let entry = MemoryEntry {
            id,
            memory_type,
            title: clip(&redact_for_memory(&title), MAX_TITLE_CHARS),
            summary: clip(&redact_for_memory(&summary), MAX_SUMMARY_CHARS),
            body: clip(&redact_for_memory(&body), MAX_BODY_CHARS),
            history: Vec::new(),
            related: related
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .take(MAX_RELATED_ITEMS)
                .map(|item| clip(&redact_for_memory(item), MAX_SUMMARY_CHARS))
                .collect(),
            updated_at: iso8601_now(),
        };
        self.save(project_root, &entry).await?;
        Ok(entry)
    }

    pub async fn update(
        &self,
        project_root: &str,
        id: &str,
        input: MemoryUpdateInput,
    ) -> Result<MemoryEntry, String> {
        let current = self.read(project_root, id).await?;
        let previous = format!("{} ({})", current.summary, current.updated_at);
        let MemoryEntry {
            id: current_id,
            memory_type: current_type,
            title: current_title,
            summary: current_summary,
            body: current_body,
            history: current_history,
            related: current_related,
            updated_at: _,
        } = current;
        let mut history = Vec::with_capacity(MAX_HISTORY_LINES);
        history.push(previous);
        history.extend(current_history.into_iter().take(MAX_HISTORY_LINES - 1));
        let MemoryUpdateInput {
            memory_type,
            title,
            summary,
            body,
            related,
        } = input;
        let entry = MemoryEntry {
            id: current_id,
            memory_type: memory_type.unwrap_or(current_type),
            title: title.map_or(current_title, |value| {
                clip(&redact_for_memory(&value), MAX_TITLE_CHARS)
            }),
            summary: summary.map_or(current_summary, |value| {
                clip(&redact_for_memory(&value), MAX_SUMMARY_CHARS)
            }),
            body: body.map_or(current_body, |value| {
                clip(&redact_for_memory(&value), MAX_BODY_CHARS)
            }),
            history,
            related: related.map_or(current_related, |items| {
                items
                    .iter()
                    .take(MAX_RELATED_ITEMS)
                    .map(|item| clip(&redact_for_memory(item), MAX_SUMMARY_CHARS))
                    .collect()
            }),
            updated_at: iso8601_now(),
        };
        self.save(project_root, &entry).await?;
        Ok(entry)
    }

    pub async fn forget(&self, project_root: &str, id: &str) -> Result<(), String> {
        let source = self.topic_path(project_root, id)?;
        let trash = self.directory(project_root).join(".trash");
        fs::create_dir_all(&trash)
            .await
            .map_err(|error| error.to_string())?;
        let timestamp = iso8601_now().replace([':', '.'], "-");
        fs::rename(&source, trash.join(format!("{timestamp}-{id}.md")))
            .await
            .map_err(|error| error.to_string())?;
        let mut entries = self.list(project_root).await?;
        entries.retain(|entry| entry.id != id);
        self.write_index(project_root, &entries).await
    }

    pub async fn get_last_seq(&self, project_root: &str) -> Result<u64, String> {
        self.read_state(project_root).await
    }

    pub async fn set_last_seq(&self, project_root: &str, last_seq: u64) -> Result<(), String> {
        let directory = self.directory(project_root);
        fs::create_dir_all(&directory)
            .await
            .map_err(|error| error.to_string())?;
        let value = serde_json::json!({ "lastSeq": last_seq });
        let content = format!(
            "{}\n",
            serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
        );
        atomic_write_file(&directory.join("state.json"), content)
            .await
            .map_err(|error| error.to_string())
    }

    /// 生成注入系统提示词的记忆索引分节；无条目返回 `None`。
    pub fn format_section(entries: &[MemoryEntry], max_chars: usize) -> Option<String> {
        if entries.is_empty() {
            return None;
        }
        let mut lines = Vec::with_capacity(entries.len() + 2);
        lines.push(format!("## Memory Index ({})", entries.len()));
        lines.push("Use read_memory/search_memory for topic details.".to_owned());
        for entry in entries {
            lines.push(format!(
                "- [{}] {} — {} ({})",
                entry.memory_type.as_str(),
                entry.title,
                entry.summary,
                entry.id
            ));
        }
        let mut result = lines.join("\n");
        if lines.len() > MAX_INDEX_LINES {
            result = format!(
                "{}\n… index truncated; use search_memory.",
                lines[..MAX_INDEX_LINES].join("\n")
            );
        }
        if result.len() > max_chars {
            let cutoff = max_chars.saturating_sub(64).min(result.len());
            let prefix = String::from_utf8_lossy(&result.as_bytes()[..cutoff]);
            result = format!("{prefix}\n… index truncated.");
        }
        Some(result)
    }

    async fn read_state(&self, project_root: &str) -> Result<u64, String> {
        let path = self.directory(project_root).join("state.json");
        let bytes = match fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(error) if is_missing_path(&error) => return Ok(0),
            Err(error) => return Err(error.to_string()),
        };
        let value: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&bytes))
            .map_err(|error| error.to_string())?;
        Ok(value
            .get("lastSeq")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0))
    }

    async fn save(&self, project_root: &str, entry: &MemoryEntry) -> Result<(), String> {
        let directory = self.directory(project_root).join("topics");
        fs::create_dir_all(&directory)
            .await
            .map_err(|error| error.to_string())?;
        let path = self.topic_path(project_root, &entry.id)?;
        atomic_write_file(&path, render(entry))
            .await
            .map_err(|error| error.to_string())?;
        let entries = self.list(project_root).await?;
        self.write_index(project_root, &entries).await
    }

    async fn write_index(&self, project_root: &str, entries: &[MemoryEntry]) -> Result<(), String> {
        let directory = self.directory(project_root);
        fs::create_dir_all(&directory)
            .await
            .map_err(|error| error.to_string())?;
        let mut content = String::from("# Memory Index");
        for entry in entries {
            content.push_str(&format!(
                "\n- [{}] {} — {} ({})",
                entry.memory_type.as_str(),
                entry.title,
                entry.summary,
                entry.id
            ));
        }
        content.push('\n');
        atomic_write_file(&directory.join("MEMORY.md"), content)
            .await
            .map_err(|error| error.to_string())
    }
}

impl MemoryStore for FileMemoryStore {
    fn read<'a>(&'a self, project_root: &'a str, id: &'a str) -> MemoryFuture<'a, MemoryEntry> {
        Box::pin(FileMemoryStore::read(self, project_root, id))
    }

    fn search<'a>(
        &'a self,
        project_root: &'a str,
        query: &'a str,
        limit: usize,
    ) -> MemoryFuture<'a, Vec<MemoryEntry>> {
        Box::pin(FileMemoryStore::search(self, project_root, query, limit))
    }

    fn write<'a>(
        &'a self,
        project_root: &'a str,
        input: MemoryWriteInput,
    ) -> MemoryFuture<'a, MemoryEntry> {
        Box::pin(FileMemoryStore::write(self, project_root, input))
    }

    fn update<'a>(
        &'a self,
        project_root: &'a str,
        id: &'a str,
        input: MemoryUpdateInput,
    ) -> MemoryFuture<'a, MemoryEntry> {
        Box::pin(FileMemoryStore::update(self, project_root, id, input))
    }

    fn forget<'a>(&'a self, project_root: &'a str, id: &'a str) -> MemoryFuture<'a, ()> {
        Box::pin(FileMemoryStore::forget(self, project_root, id))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn sample_entry() -> MemoryEntry {
        MemoryEntry {
            id: "style".to_owned(),
            memory_type: MemoryType::User,
            title: "包管理器".to_owned(),
            summary: "偏好 pnpm".to_owned(),
            body: "始终使用 pnpm。".to_owned(),
            history: vec!["偏好 npm (2026-12-19T00:00:00.000Z)".to_owned()],
            related: vec!["reference".to_owned(), "team".to_owned()],
            updated_at: "2026-12-20T00:00:00.000Z".to_owned(),
        }
    }

    #[test]
    fn redacts_credentials_tokens_private_keys_and_card_numbers() {
        assert_eq!(
            redact_for_memory("API_KEY=secret123\nToken: abc\npassword = x\nsecret: y"),
            "API_KEY=***\nToken=***\npassword=***\nsecret=***"
        );
        assert_eq!(
            redact_for_memory("key sk-abcdefghijklmnop end"),
            "key *** end"
        );
        assert_eq!(redact_for_memory("sk-short"), "sk-short");
        assert_eq!(
            redact_for_memory(
                "before\n-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\nafter"
            ),
            "before\n***\nafter"
        );
        assert_eq!(
            redact_for_memory("卡号 6222021234567890 结束"),
            "卡号 *** 结束"
        );
        assert_eq!(redact_for_memory("12345678901234567后"), "***后");
        assert_eq!(redact_for_memory("123456789012345"), "123456789012345");
        assert_eq!(
            redact_for_memory("12345678901234567890"),
            "12345678901234567890"
        );
        assert_eq!(redact_for_memory("x1234567890123456"), "x1234567890123456");
        assert_eq!(redact_for_memory("token=1234567890123456"), "token=***");
        assert_eq!(redact_for_memory("my token value"), "my token value");
    }

    #[test]
    fn slugifies_ids_and_falls_back_to_generated_name() {
        assert_eq!(slugify("Hello, World!"), "hello-world");
        assert_eq!(slugify("  包管理器 / v2  "), "包管理器-v2");
        assert_eq!(slugify(&"a".repeat(60)).chars().count(), 48);

        let generated = slugify("---");
        assert!(generated.starts_with("memory-"));
        assert_eq!(generated.len(), 15);
        assert!(
            generated["memory-".len()..]
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        );
    }

    #[test]
    fn renders_and_parses_topic_files() {
        let entry = sample_entry();
        let rendered = render(&entry);
        assert_eq!(
            rendered,
            "---\nid: style\ntype: user\nsummary: 偏好 pnpm\nupdated: 2026-12-20T00:00:00.000Z\n---\n\n# 包管理器\n\n## Current\n始终使用 pnpm。\n\n## History\n- 偏好 npm (2026-12-19T00:00:00.000Z)\n\n## Related\n- reference\n- team\n"
        );
        assert_eq!(parse(&rendered, "style").unwrap(), entry);

        let mut empty_lists = sample_entry();
        empty_lists.history.clear();
        empty_lists.related.clear();
        let rendered = render(&empty_lists);
        assert!(rendered.ends_with("## History\n\n## Related\n"));
        assert_eq!(parse(&rendered, "style").unwrap(), empty_lists);
    }

    #[test]
    fn parses_external_files_with_fallbacks_and_rejects_malformed() {
        let content = "---\nid: custom\nsummary: sum\n---\n\n# Title\n\n## Current\nline 1\n\n- bullet\n## History\n- old\n## Related\n- rel\n";
        let entry = parse(content, "file-id").unwrap();
        assert_eq!(entry.id, "custom");
        assert_eq!(entry.memory_type, MemoryType::Project);
        assert_eq!(entry.title, "Title");
        assert_eq!(entry.summary, "sum");
        assert_eq!(entry.body, "line 1\nbullet");
        assert_eq!(entry.history, vec!["old".to_owned()]);
        assert_eq!(entry.related, vec!["rel".to_owned()]);
        assert_eq!(entry.updated_at, EPOCH_UPDATED_AT);

        let missing_title = parse("---\nsummary: s\n---\n", "file-id").unwrap();
        assert_eq!(missing_title.id, "file-id");
        assert_eq!(missing_title.title, "file-id");
        assert_eq!(missing_title.memory_type, MemoryType::Project);
        assert_eq!(missing_title.updated_at, EPOCH_UPDATED_AT);

        assert_eq!(
            parse("not frontmatter", "bad").unwrap_err(),
            "Invalid memory file: bad"
        );
        assert_eq!(
            parse("---\nid: x\n", "bad").unwrap_err(),
            "Invalid memory file: bad"
        );
    }

    #[test]
    fn formats_index_section_with_line_and_byte_budgets() {
        assert_eq!(FileMemoryStore::format_section(&[], MAX_INDEX_BYTES), None);
        let single = FileMemoryStore::format_section(&[sample_entry()], MAX_INDEX_BYTES).unwrap();
        assert_eq!(
            single,
            "## Memory Index (1)\nUse read_memory/search_memory for topic details.\n- [user] 包管理器 — 偏好 pnpm (style)"
        );

        let entries: Vec<MemoryEntry> = (0..199)
            .map(|index| {
                let mut entry = sample_entry();
                entry.id = format!("m{index:03}");
                entry.title = format!("title {index:03}");
                entry
            })
            .collect();
        let truncated_lines = FileMemoryStore::format_section(&entries, MAX_INDEX_BYTES).unwrap();
        assert!(truncated_lines.contains("(m197)"));
        assert!(!truncated_lines.contains("(m198)"));
        assert!(truncated_lines.ends_with("… index truncated; use search_memory."));

        let mut long = sample_entry();
        long.title = "非".repeat(100);
        long.summary = "摘要".repeat(100);
        let truncated_bytes = FileMemoryStore::format_section(&[long], 120).unwrap();
        assert!(truncated_bytes.ends_with("\n… index truncated."));
        assert!(truncated_bytes.len() <= 120);

        assert_eq!(
            FileMemoryStore::format_section(&[sample_entry()], 40),
            Some("\n… index truncated.".to_owned())
        );
    }

    #[test]
    fn formats_utc_iso8601_timestamps() {
        assert_eq!(format_iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_iso8601(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
            "2023-11-14T22:13:20.123Z"
        );
    }
}
