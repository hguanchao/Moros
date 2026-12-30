//! 全局配置写回（对应原 `config/writer.ts`）。
//!
//! 所有写入口都按行局部补写 `~/.moros/config.toml`，保留使用者手工维护的注释与排版：
//! 已有键在原位替换（统一写成 snake_case），缺失键插入到对应作用域末尾，`null`/删除
//! 语义删除目标行；最后统一规整结尾换行，并通过同目录临时文件 + rename 原子替换。

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use tokio::fs;

use crate::mcp::McpServerDraft;
use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::is_missing_path;

/// 写回全局配置时的错误。
#[derive(Debug)]
pub enum ConfigWriterError {
    CannotReadConfig {
        path: PathBuf,
        source: io::Error,
    },
    /// 配置键冲突等可直接展示的错误消息。
    Conflict(String),
    Write(io::Error),
}

impl fmt::Display for ConfigWriterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CannotReadConfig { path, .. } => {
                write!(
                    formatter,
                    "Cannot read configuration file {}",
                    path.display()
                )
            }
            Self::Conflict(message) => formatter.write_str(message),
            Self::Write(error) => error.fmt(formatter),
        }
    }
}

impl Error for ConfigWriterError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::CannotReadConfig { source, .. } => Some(source),
            Self::Conflict(_) => None,
            Self::Write(error) => Some(error),
        }
    }
}

/// 允许由产品写回全局 `config.toml` 的顶层键；其余键仍由使用者手工维护。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlobalConfigPatch {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
}

/// `[trusts]` 表的补丁：`set` 按顺序设置/更新，`remove` 删除命中的路径条目。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustsPatch {
    /// 归一化项目路径 → 决定；保留调用方顺序。
    pub set: Vec<(String, bool)>,
    /// 要删除的归一化项目路径。
    pub remove: Vec<String>,
}

/// `[mcp_servers]` 表的补丁：`set` 按顺序设置/更新 server，`remove` 删除命中的整段表。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpServersPatch {
    pub set: Vec<(String, McpServerDraft)>,
    pub remove: Vec<String>,
}

/// 设置项编辑动作：`Set` 写入，`Delete` 删除对应键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingEdit<T> {
    Delete,
    Set(T),
}

/// 设置页写回的标量与嵌套表补丁；字段为 `None` 表示不修改该项。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsPatch {
    pub provider: Option<SettingEdit<String>>,
    pub model: Option<SettingEdit<String>>,
    pub reasoning_effort: Option<SettingEdit<String>>,
    pub approval: Option<SettingEdit<String>>,
    pub client_identity: Option<SettingEdit<String>>,
    pub shell_path: Option<SettingEdit<String>>,
    pub proxy_mode: Option<SettingEdit<String>>,
    pub http_proxy: Option<SettingEdit<String>>,
    pub limits: Option<LimitsSettingsPatch>,
    pub retry: Option<RetrySettingsPatch>,
    pub memory: Option<MemorySettingsPatch>,
    pub lsp: Option<LspSettingsPatch>,
    pub compaction: Option<CompactionSettingsPatch>,
    pub ui: Option<UiSettingsPatch>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LimitsSettingsPatch {
    pub max_turns: Option<SettingEdit<u64>>,
    pub spill_threshold: Option<SettingEdit<u64>>,
    pub stream_idle_timeout_sec: Option<SettingEdit<f64>>,
    pub max_parallel_tool_calls: Option<SettingEdit<u64>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RetrySettingsPatch {
    pub max_retries: Option<SettingEdit<u64>>,
    pub max_delay_ms: Option<SettingEdit<u64>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemorySettingsPatch {
    pub enabled: Option<SettingEdit<bool>>,
    pub mode: Option<SettingEdit<String>>,
    pub window_messages: Option<SettingEdit<u64>>,
    pub max_inject_chars: Option<SettingEdit<u64>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LspSettingsPatch {
    pub enabled: Option<SettingEdit<bool>>,
    pub request_timeout_ms: Option<SettingEdit<u64>>,
    pub max_results: Option<SettingEdit<u64>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompactionSettingsPatch {
    pub compact_at: Option<SettingEdit<f64>>,
    pub keep_recent: Option<SettingEdit<f64>>,
    pub summary_timeout_sec: Option<SettingEdit<f64>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiSettingsPatch {
    pub theme: Option<SettingEdit<String>>,
    pub language: Option<SettingEdit<String>>,
    pub notify: Option<SettingEdit<String>>,
    pub font_size: Option<SettingEdit<u64>>,
    pub work_step_detail: Option<SettingEdit<String>>,
    pub collapse_timing: Option<SettingEdit<String>>,
    pub collapsed_replies: Option<SettingEdit<String>>,
    pub code_workspace: Option<SettingEdit<bool>>,
    pub code_theme_light: Option<SettingEdit<String>>,
    pub code_theme_dark: Option<SettingEdit<String>>,
    pub code_line_numbers: Option<SettingEdit<bool>>,
    pub code_wrap: Option<SettingEdit<bool>>,
    pub code_font_size: Option<SettingEdit<u64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobalKey {
    Provider,
    Model,
    ReasoningEffort,
}

impl GlobalKey {
    fn patch_name(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Model => "model",
            Self::ReasoningEffort => "reasoningEffort",
        }
    }

    fn spellings(self) -> &'static [&'static str] {
        match self {
            Self::Provider => &["provider"],
            Self::Model => &["model"],
            Self::ReasoningEffort => &["reasoning_effort", "reasoningEffort"],
        }
    }

    fn canonical(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Model => "model",
            Self::ReasoningEffort => "reasoning_effort",
        }
    }
}

/// 把补丁写回全局 `~/.moros/config.toml`（仅允许 provider/model/reasoningEffort）。
pub async fn update_global_config(
    patch: &GlobalConfigPatch,
    home_dir: &Path,
) -> Result<(), ConfigWriterError> {
    let mut entries: Vec<(GlobalKey, &str)> = Vec::new();
    if let Some(provider) = &patch.provider {
        entries.push((GlobalKey::Provider, provider.as_str()));
    }
    if let Some(model) = &patch.model {
        entries.push((GlobalKey::Model, model.as_str()));
    }
    if let Some(reasoning_effort) = &patch.reasoning_effort {
        entries.push((GlobalKey::ReasoningEffort, reasoning_effort.as_str()));
    }
    if entries.is_empty() {
        return Ok(());
    }

    let path = config_path(home_dir);
    let mut lines = read_config_lines(&path).await?;
    let mut replacements: Vec<(usize, String)> = Vec::new();
    let mut replaced_keys: Vec<GlobalKey> = Vec::new();
    let mut in_multiline = false;
    let mut first_table_header: Option<usize> = None;

    for (index, line) in lines.iter().enumerate() {
        if !in_multiline && is_any_header(line) && first_table_header.is_none() {
            first_table_header = Some(index);
        }
        let in_top_level =
            !in_multiline && first_table_header.is_none_or(|first_header| index < first_header);
        if in_top_level {
            for (key, value) in &entries {
                if match_assignment(line, key.spellings()).is_none() {
                    continue;
                }
                if replaced_keys.contains(key) {
                    return Err(ConfigWriterError::Conflict(format!(
                        "Conflicting config keys in {}: {} appears more than once",
                        path.display(),
                        key.patch_name()
                    )));
                }
                replaced_keys.push(*key);
                replacements.push((
                    index,
                    format!("{} = {}", key.canonical(), format_toml_string(value)),
                ));
            }
        }
        in_multiline = next_multiline_state(in_multiline, line);
    }

    for (index, replacement) in replacements {
        lines[index] = replacement;
    }
    let insertions: Vec<String> = entries
        .iter()
        .filter(|(key, _)| !replaced_keys.contains(key))
        .map(|(key, value)| format!("{} = {}", key.canonical(), format_toml_string(value)))
        .collect();
    if !insertions.is_empty() {
        let insert_at = first_table_header.unwrap_or(lines.len());
        lines.splice(insert_at..insert_at, insertions);
    }

    write_config_lines(&path, &lines).await
}

/// 把信任决定写回全局 `config.toml` 的 `[trusts]` 表。
pub async fn update_global_trusts(
    patch: &TrustsPatch,
    home_dir: &Path,
) -> Result<(), ConfigWriterError> {
    let mut remaining: Vec<(String, bool)> = Vec::new();
    for (key, value) in &patch.set {
        if let Some((_, existing_value)) = remaining
            .iter_mut()
            .find(|(existing_key, _)| existing_key == key)
        {
            *existing_value = *value;
        } else {
            remaining.push((key.clone(), *value));
        }
    }
    let removals: Vec<&str> = patch.remove.iter().map(String::as_str).collect();
    if remaining.is_empty() && removals.is_empty() {
        return Ok(());
    }

    let path = config_path(home_dir);
    let mut lines = read_config_lines(&path).await?;
    let section = locate_section(&lines, |line| is_table_header_for(line, "trusts"));
    if let Some((start, end)) = section {
        let mut kept: Vec<String> = Vec::new();
        for line in &lines[start + 1..end] {
            let Some((key, quoted)) = parse_trust_entry(line) else {
                kept.push(line.clone());
                continue;
            };
            if removals.contains(&key.as_str()) {
                continue;
            }
            if let Some(position) = remaining
                .iter()
                .position(|(entry_key, _)| entry_key == &key)
            {
                let (_, value) = remaining.remove(position);
                kept.push(format!("{quoted} = {}", format_bool(value)));
            } else {
                kept.push(line.clone());
            }
        }
        for (key, value) in &remaining {
            kept.push(format!(
                "{} = {}",
                quote_json_string(key),
                format_bool(*value)
            ));
        }
        lines.splice((start + 1)..end, kept);
    } else {
        let added: Vec<String> = remaining
            .iter()
            .map(|(key, value)| format!("{} = {}", quote_json_string(key), format_bool(*value)))
            .collect();
        if !added.is_empty() {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push("[trusts]".to_string());
            lines.extend(added);
        }
    }

    write_config_lines(&path, &lines).await
}

/// 把设置页的标量与嵌套表补丁写回全局 `config.toml`。
pub async fn update_global_settings(
    patch: &SettingsPatch,
    home_dir: &Path,
) -> Result<(), ConfigWriterError> {
    let path = config_path(home_dir);
    let mut lines = read_config_lines(&path).await?;
    let mut changed = false;

    if let Some(edit) = &patch.provider {
        changed |= apply_top_level_value(&mut lines, &["provider"], "provider", edit);
    }
    if let Some(edit) = &patch.model {
        changed |= apply_top_level_value(&mut lines, &["model"], "model", edit);
    }
    if let Some(edit) = &patch.reasoning_effort {
        changed |= apply_top_level_value(
            &mut lines,
            &["reasoning_effort", "reasoningEffort"],
            "reasoning_effort",
            edit,
        );
    }
    if let Some(edit) = &patch.approval {
        changed |= apply_top_level_value(&mut lines, &["approval"], "approval", edit);
    }
    if let Some(edit) = &patch.client_identity {
        changed |= apply_top_level_value(
            &mut lines,
            &["client_identity", "clientIdentity"],
            "client_identity",
            edit,
        );
    }
    if let Some(edit) = &patch.shell_path {
        changed |=
            apply_top_level_value(&mut lines, &["shell_path", "shellPath"], "shell_path", edit);
    }
    if let Some(edit) = &patch.proxy_mode {
        changed |=
            apply_top_level_value(&mut lines, &["proxy_mode", "proxyMode"], "proxy_mode", edit);
    }
    if let Some(edit) = &patch.http_proxy {
        changed |=
            apply_top_level_value(&mut lines, &["http_proxy", "httpProxy"], "http_proxy", edit);
    }

    if let Some(section) = &patch.limits {
        if let Some(edit) = &section.max_turns {
            changed |= apply_section_value(
                &mut lines,
                "limits",
                &["maxTurns", "max_turns"],
                "max_turns",
                edit,
            );
        }
        if let Some(edit) = &section.spill_threshold {
            changed |= apply_section_value(
                &mut lines,
                "limits",
                &["spillThreshold", "spill_threshold"],
                "spill_threshold",
                edit,
            );
        }
        if let Some(edit) = &section.stream_idle_timeout_sec {
            changed |= apply_section_value(
                &mut lines,
                "limits",
                &["streamIdleTimeoutSec", "stream_idle_timeout_sec"],
                "stream_idle_timeout_sec",
                edit,
            );
        }
        if let Some(edit) = &section.max_parallel_tool_calls {
            changed |= apply_section_value(
                &mut lines,
                "limits",
                &["maxParallelToolCalls", "max_parallel_tool_calls"],
                "max_parallel_tool_calls",
                edit,
            );
        }
    }
    if let Some(section) = &patch.retry {
        if let Some(edit) = &section.max_retries {
            changed |= apply_section_value(
                &mut lines,
                "retry",
                &["maxRetries", "max_retries"],
                "max_retries",
                edit,
            );
        }
        if let Some(edit) = &section.max_delay_ms {
            changed |= apply_section_value(
                &mut lines,
                "retry",
                &["maxDelayMs", "max_delay_ms"],
                "max_delay_ms",
                edit,
            );
        }
    }
    if let Some(section) = &patch.memory {
        if let Some(edit) = &section.enabled {
            changed |= apply_section_value(&mut lines, "memory", &["enabled"], "enabled", edit);
        }
        if let Some(edit) = &section.mode {
            changed |= apply_section_value(&mut lines, "memory", &["mode"], "mode", edit);
        }
        if let Some(edit) = &section.window_messages {
            changed |= apply_section_value(
                &mut lines,
                "memory",
                &["windowMessages", "window_messages"],
                "window_messages",
                edit,
            );
        }
        if let Some(edit) = &section.max_inject_chars {
            changed |= apply_section_value(
                &mut lines,
                "memory",
                &["maxInjectChars", "max_inject_chars"],
                "max_inject_chars",
                edit,
            );
        }
    }
    if let Some(section) = &patch.lsp {
        if let Some(edit) = &section.enabled {
            changed |= apply_section_value(&mut lines, "lsp", &["enabled"], "enabled", edit);
        }
        if let Some(edit) = &section.request_timeout_ms {
            changed |= apply_section_value(
                &mut lines,
                "lsp",
                &["requestTimeoutMs", "request_timeout_ms"],
                "request_timeout_ms",
                edit,
            );
        }
        if let Some(edit) = &section.max_results {
            changed |= apply_section_value(
                &mut lines,
                "lsp",
                &["maxResults", "max_results"],
                "max_results",
                edit,
            );
        }
    }
    if let Some(section) = &patch.compaction {
        if let Some(edit) = &section.compact_at {
            changed |= apply_section_value(
                &mut lines,
                "compaction",
                &["compactAt", "compact_at"],
                "compact_at",
                edit,
            );
        }
        if let Some(edit) = &section.keep_recent {
            changed |= apply_section_value(
                &mut lines,
                "compaction",
                &["keepRecent", "keep_recent"],
                "keep_recent",
                edit,
            );
        }
        if let Some(edit) = &section.summary_timeout_sec {
            changed |= apply_section_value(
                &mut lines,
                "compaction",
                &["summaryTimeoutSec", "summary_timeout_sec"],
                "summary_timeout_sec",
                edit,
            );
        }
    }
    if let Some(section) = &patch.ui {
        if let Some(edit) = &section.theme {
            changed |= apply_section_value(&mut lines, "ui", &["theme"], "theme", edit);
        }
        if let Some(edit) = &section.language {
            changed |= apply_section_value(&mut lines, "ui", &["language"], "language", edit);
        }
        if let Some(edit) = &section.notify {
            changed |= apply_section_value(&mut lines, "ui", &["notify"], "notify", edit);
        }
        if let Some(edit) = &section.font_size {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["fontSize", "font_size"],
                "font_size",
                edit,
            );
        }
        if let Some(edit) = &section.work_step_detail {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["workStepDetail", "work_step_detail"],
                "work_step_detail",
                edit,
            );
        }
        if let Some(edit) = &section.collapse_timing {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["collapseTiming", "collapse_timing"],
                "collapse_timing",
                edit,
            );
        }
        if let Some(edit) = &section.collapsed_replies {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["collapsedReplies", "collapsed_replies"],
                "collapsed_replies",
                edit,
            );
        }
        if let Some(edit) = &section.code_workspace {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["codeWorkspace", "code_workspace"],
                "code_workspace",
                edit,
            );
        }
        if let Some(edit) = &section.code_theme_light {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["codeThemeLight", "code_theme_light"],
                "code_theme_light",
                edit,
            );
        }
        if let Some(edit) = &section.code_theme_dark {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["codeThemeDark", "code_theme_dark"],
                "code_theme_dark",
                edit,
            );
        }
        if let Some(edit) = &section.code_line_numbers {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["codeLineNumbers", "code_line_numbers"],
                "code_line_numbers",
                edit,
            );
        }
        if let Some(edit) = &section.code_wrap {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["codeWrap", "code_wrap"],
                "code_wrap",
                edit,
            );
        }
        if let Some(edit) = &section.code_font_size {
            changed |= apply_section_value(
                &mut lines,
                "ui",
                &["codeFontSize", "code_font_size"],
                "code_font_size",
                edit,
            );
        }
    }

    if changed {
        write_config_lines(&path, &lines).await?;
    }
    Ok(())
}

/// 把 MCP server 写回全局 `config.toml` 的 `[mcp_servers]` 表。
pub async fn update_global_mcp_servers(
    patch: &McpServersPatch,
    home_dir: &Path,
) -> Result<(), ConfigWriterError> {
    let mut desired: Vec<(String, &McpServerDraft)> = Vec::new();
    for (name, draft) in &patch.set {
        if let Some((_, existing_draft)) = desired
            .iter_mut()
            .find(|(existing_name, _)| existing_name == name)
        {
            *existing_draft = draft;
        } else {
            desired.push((name.clone(), draft));
        }
    }
    let removals: Vec<&str> = patch.remove.iter().map(String::as_str).collect();
    if desired.is_empty() && removals.is_empty() {
        return Ok(());
    }

    let path = config_path(home_dir);
    let mut lines = read_config_lines(&path).await?;
    for name in &removals {
        if let Some((start, end)) = locate_mcp_section(&lines, name) {
            lines.drain(start..end);
        }
    }

    for (name, draft) in &desired {
        let rendered = mcp_draft_fields(draft);
        if let Some((start, end)) = locate_mcp_section(&lines, name) {
            let mut kept: Vec<String> = Vec::new();
            let mut seen: Vec<&'static str> = Vec::new();
            for line in &lines[start + 1..end] {
                if let Some(key) = parse_assignment_key(line)
                    && let Some((field, value)) = rendered.iter().find(|(field, _)| *field == key)
                {
                    seen.push(*field);
                    kept.push(format!("{key} = {value}"));
                    continue;
                }
                kept.push(line.clone());
            }
            for (field, value) in &rendered {
                if !seen.contains(field) {
                    kept.push(format!("{field} = {value}"));
                }
            }
            lines.splice((start + 1)..end, kept);
        } else {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[mcp_servers.{name}]"));
            for (field, value) in &rendered {
                lines.push(format!("{field} = {value}"));
            }
        }
    }

    write_config_lines(&path, &lines).await
}

fn config_path(home_dir: &Path) -> PathBuf {
    home_dir.join(".moros").join("config.toml")
}

async fn read_config_lines(path: &Path) -> Result<Vec<String>, ConfigWriterError> {
    match fs::read_to_string(path).await {
        Ok(text) => Ok(split_lines(&text)),
        Err(error) if is_missing_path(&error) => Ok(Vec::new()),
        Err(error) => Err(ConfigWriterError::CannotReadConfig {
            path: path.to_path_buf(),
            source: error,
        }),
    }
}

/// 与 JS `text.split(/\r?\n/)` 一致：去掉 `\n` 以及紧邻其前的 `\r`，保留末尾空行。
fn split_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest = text;
    loop {
        match rest.find('\n') {
            Some(index) => {
                let line = &rest[..index];
                let line = line.strip_suffix('\r').unwrap_or(line);
                lines.push(line.to_string());
                rest = &rest[index + 1..];
            }
            None => {
                lines.push(rest.to_string());
                break;
            }
        }
    }
    lines
}

/// 与 TS 收尾一致：去掉末尾所有换行后补一个换行，再原子替换目标文件。
async fn write_config_lines(path: &Path, lines: &[String]) -> Result<(), ConfigWriterError> {
    let mut output = lines.join("\n");
    while output.ends_with('\n') {
        output.pop();
    }
    output.push('\n');
    atomic_write_file(path, output.as_bytes())
        .await
        .map_err(ConfigWriterError::Write)
}

fn apply_top_level_value(
    lines: &mut Vec<String>,
    spellings: &[&str],
    canonical: &str,
    edit: &SettingEdit<String>,
) -> bool {
    let header_index = lines.iter().position(|line| is_any_header(line));
    let end = header_index.unwrap_or(lines.len());
    for index in 0..end {
        if match_assignment(&lines[index], spellings).is_none() {
            continue;
        }
        match edit {
            SettingEdit::Delete => {
                lines.remove(index);
            }
            SettingEdit::Set(value) => {
                lines[index] = format!("{canonical} = {}", format_toml_string(value));
            }
        }
        return true;
    }
    match edit {
        SettingEdit::Delete => false,
        SettingEdit::Set(value) => {
            let insert_at = header_index.unwrap_or(lines.len());
            lines.insert(
                insert_at,
                format!("{canonical} = {}", format_toml_string(value)),
            );
            true
        }
    }
}

fn apply_section_value<T: FormatSettingValue>(
    lines: &mut Vec<String>,
    section: &str,
    spellings: &[&str],
    canonical: &str,
    edit: &SettingEdit<T>,
) -> bool {
    if let Some((start, end)) = locate_section(lines, |line| is_table_header_for(line, section)) {
        for index in (start + 1)..end {
            if match_assignment(&lines[index], spellings).is_none() {
                continue;
            }
            match edit {
                SettingEdit::Delete => {
                    lines.remove(index);
                }
                SettingEdit::Set(value) => {
                    lines[index] = format!("{canonical} = {}", value.format_setting());
                }
            }
            return true;
        }
        return match edit {
            SettingEdit::Delete => false,
            SettingEdit::Set(value) => {
                lines.insert(end, format!("{canonical} = {}", value.format_setting()));
                true
            }
        };
    }
    match edit {
        SettingEdit::Delete => false,
        SettingEdit::Set(value) => {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.push(format!("{canonical} = {}", value.format_setting()));
            true
        }
    }
}

fn mcp_draft_fields(draft: &McpServerDraft) -> Vec<(&'static str, String)> {
    let mut fields = Vec::new();
    if let Some(server_type) = draft.server_type {
        fields.push(("type", format_toml_string(&server_type.to_string())));
    }
    if let Some(command) = &draft.command {
        fields.push(("command", format_toml_string(command)));
    }
    if let Some(args) = &draft.args {
        fields.push(("args", format_string_array(args)));
    }
    if let Some(url) = &draft.url {
        fields.push(("url", format_toml_string(url)));
    }
    if let Some(headers) = &draft.headers {
        fields.push(("headers", format_inline_table(headers)));
    }
    if let Some(env) = &draft.env {
        fields.push(("env", format_inline_table(env)));
    }
    if let Some(timeout) = draft.timeout {
        fields.push(("timeout", timeout.to_string()));
    }
    if let Some(disabled) = draft.disabled {
        fields.push(("disabled", format_bool(disabled).to_string()));
    }
    fields
}

fn format_string_array(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let rendered: Vec<String> = items.iter().map(|item| format_toml_string(item)).collect();
    format!("[ {} ]", rendered.join(", "))
}

fn format_inline_table(map: &BTreeMap<String, String>) -> String {
    if map.is_empty() {
        return "{}".to_string();
    }
    let rendered: Vec<String> = map
        .iter()
        .map(|(key, value)| format!("{key} = {}", format_toml_string(value)))
        .collect();
    format!("{{ {} }}", rendered.join(", "))
}

fn format_bool(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

/// 与 smol-toml 的 TOML 基本字符串输出对齐（控制字符与 DEL 用 `\u00xx`，其余 Unicode 原样保留）。
fn format_toml_string(value: &str) -> String {
    let mut formatted = String::with_capacity(value.len() + 2);
    formatted.push('"');
    for character in value.chars() {
        match character {
            '\\' => formatted.push_str("\\\\"),
            '"' => formatted.push_str("\\\""),
            '\u{08}' => formatted.push_str("\\b"),
            '\t' => formatted.push_str("\\t"),
            '\n' => formatted.push_str("\\n"),
            '\u{0c}' => formatted.push_str("\\f"),
            '\r' => formatted.push_str("\\r"),
            character if (character as u32) <= 0x1f || character == '\u{7f}' => {
                formatted.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => formatted.push(character),
        }
    }
    formatted.push('"');
    formatted
}

fn quote_json_string(value: &str) -> String {
    serde_json::to_string(value).expect("serializing a string cannot fail")
}

trait FormatSettingValue {
    fn format_setting(&self) -> String;
}

impl FormatSettingValue for u64 {
    fn format_setting(&self) -> String {
        self.to_string()
    }
}

impl FormatSettingValue for f64 {
    fn format_setting(&self) -> String {
        self.to_string()
    }
}

impl FormatSettingValue for bool {
    fn format_setting(&self) -> String {
        format_bool(*self).to_string()
    }
}

impl FormatSettingValue for String {
    fn format_setting(&self) -> String {
        format_toml_string(self)
    }
}

/// 识别一行是否为指定键的「键 = 值」赋值行；返回匹配到的原始键名。
fn match_assignment<'a>(line: &'a str, spellings: &[&str]) -> Option<&'a str> {
    let key = parse_assignment_key(line)?;
    spellings.contains(&key).then_some(key)
}

fn parse_assignment_key(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(char::is_whitespace);
    let bytes = rest.as_bytes();
    let mut index = 0;
    while index < bytes.len()
        && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'-' || bytes[index] == b'_')
    {
        index += 1;
    }
    if index == 0 {
        return None;
    }
    let key = &rest[..index];
    let tail = rest[index..].trim_start_matches(char::is_whitespace);
    tail.starts_with('=').then_some(key)
}

/// 逐行推进三引号多行字符串状态；处于字符串内部时不做键识别。
fn next_multiline_state(mut in_multiline: bool, line: &str) -> bool {
    for delimiter in ["\"\"\"", "'''"] {
        if line.matches(delimiter).count() % 2 == 1 {
            in_multiline = !in_multiline;
        }
    }
    in_multiline
}

fn is_any_header(line: &str) -> bool {
    line.trim_start_matches(char::is_whitespace)
        .starts_with('[')
}

fn is_table_header_for(line: &str, table: &str) -> bool {
    let Some(rest) = line
        .trim_start_matches(char::is_whitespace)
        .strip_prefix('[')
    else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(table) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(']') else {
        return false;
    };
    let rest = rest.trim_start_matches(char::is_whitespace);
    rest.is_empty() || rest.starts_with('#')
}

fn locate_section(lines: &[String], is_header: impl Fn(&str) -> bool) -> Option<(usize, usize)> {
    for (index, line) in lines.iter().enumerate() {
        if !is_header(line) {
            continue;
        }
        let end = lines[index + 1..]
            .iter()
            .position(|candidate| is_any_header(candidate))
            .map_or(lines.len(), |offset| index + 1 + offset);
        return Some((index, end));
    }
    None
}

fn locate_mcp_section(lines: &[String], name: &str) -> Option<(usize, usize)> {
    let table = format!("mcp_servers.{name}");
    locate_section(lines, |line| is_table_header_for(line, &table))
}

fn parse_trust_entry(line: &str) -> Option<(String, &str)> {
    let rest = line.trim_start_matches(char::is_whitespace);
    let (key, quoted, tail) = if rest.starts_with('"') {
        let bytes = rest.as_bytes();
        let mut index = 1;
        let mut closed = None;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => {
                    if index + 1 >= bytes.len() {
                        return None;
                    }
                    index += 2;
                }
                b'"' => {
                    closed = Some(index);
                    break;
                }
                _ => index += 1,
            }
        }
        let close = closed?;
        let raw = &rest[..=close];
        let decoded: String = serde_json::from_str(raw).ok()?;
        (decoded, raw, &rest[close + 1..])
    } else {
        let bytes = rest.as_bytes();
        let mut index = 0;
        while index < bytes.len()
            && (bytes[index].is_ascii_alphanumeric()
                || bytes[index] == b'-'
                || bytes[index] == b'_')
        {
            index += 1;
        }
        if index == 0 {
            return None;
        }
        let raw = &rest[..index];
        (raw.to_string(), raw, &rest[index..])
    };

    let tail = tail.trim_start_matches(char::is_whitespace);
    let tail = tail.strip_prefix('=')?;
    let tail = tail.trim_start_matches(char::is_whitespace);
    let after_value = if let Some(rest) = tail.strip_prefix("true") {
        rest
    } else {
        tail.strip_prefix("false")?
    };
    let trailing = after_value.trim_start_matches(char::is_whitespace);
    if !trailing.is_empty() && !trailing.starts_with('#') {
        return None;
    }
    Some((key, quoted))
}
