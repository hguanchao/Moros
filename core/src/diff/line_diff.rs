//! 行级差异（对应原 `diff/line-diff.ts`）。
//!
//! 只做展示用途：超大输入降级为「整段删除 + 整段新增」，不抛错；二进制返回空 hunk 并标记
//! `binary`。结果按统一 diff 习惯切成带 3 行上下文的 hunk。

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};

/// 单次 diff 的矩阵单元格上限：约 2000×2000 行，超出后降级为整体替换。
const MAX_MATRIX_CELLS: usize = 4_000_000;
/// 上下文行数：与常见 unified diff 一致。
const CONTEXT_LINES: usize = 3;
/// 两侧文本的字节上限；更大的文件只按行数降级处理。
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// 判断二进制时嗅探的前缀字节数。
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffLineKind {
    Equal,
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: DiffLineKind,
    /// 旧文件行号（1 起）；新增行为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_line: Option<usize>,
    /// 新文件行号（1 起）；删除行为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    pub hunks: Vec<DiffHunk>,
    pub added: usize,
    pub removed: usize,
    /// 任一侧是二进制或超过文本上限时为 true。
    pub binary: bool,
    /// 行数过大而退化为整体替换。
    pub degraded: bool,
    pub before_bytes: usize,
    pub after_bytes: usize,
}

/// 二进制标记与字节数由调用方提供，用于展示；默认按文本长度计算字节数。
#[derive(Debug, Clone, Copy, Default)]
pub struct DiffOptions {
    pub binary: bool,
    pub before_bytes: Option<usize>,
    pub after_bytes: Option<usize>,
}

/// 单个文件的净变更输入（哈希来自 `file.changed` 事件 payload）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeEntry {
    pub path: String,
    /// 该路径首次变更前的快照哈希；新建文件为 `None`。
    pub before: Option<String>,
    /// 该路径末次变更后的快照哈希；删除文件为 `None`。
    pub after: Option<String>,
}

/// 会话级变更汇总：按文件去重的净增删行统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSummary {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

/// 把快照字节解码为 diff 文本；超限截断，二进制返回 `text: None`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedDiffText {
    pub text: Option<String>,
    pub binary: bool,
    pub bytes: usize,
}

#[derive(Debug, Clone)]
struct Operation {
    kind: DiffLineKind,
    old_line: Option<usize>,
    new_line: Option<usize>,
    text: String,
    degraded: bool,
}

/// 计算两份文本的行级差异（LCS，带前后缀裁剪）。
///
/// `before` 为旧文本（文件新建时为 `None`），`after` 为新文本（文件删除时为 `None`）。
pub fn diff_lines(before: Option<&str>, after: Option<&str>, options: DiffOptions) -> DiffResult {
    let before_text = before.unwrap_or("");
    let after_text = after.unwrap_or("");
    let before_bytes = options.before_bytes.unwrap_or(before_text.len());
    let after_bytes = options.after_bytes.unwrap_or(after_text.len());
    if options.binary {
        return DiffResult {
            hunks: Vec::new(),
            added: 0,
            removed: 0,
            binary: true,
            degraded: false,
            before_bytes,
            after_bytes,
        };
    }
    let before_lines = split_lines(before_text);
    let after_lines = split_lines(after_text);
    let ops = compute_ops(&before_lines, &after_lines);
    let added = ops.iter().filter(|op| op.kind == DiffLineKind::Add).count();
    let removed = ops
        .iter()
        .filter(|op| op.kind == DiffLineKind::Remove)
        .count();
    let degraded = ops.iter().any(|op| op.degraded);
    DiffResult {
        hunks: build_hunks(ops),
        added,
        removed,
        binary: false,
        degraded,
        before_bytes,
        after_bytes,
    }
}

/// 汇总会话级净变更：按 path 去重（首个 before → 末个 after），逐文件计算增删行并累加。
///
/// 单个文件快照缺失/损坏时跳过，不影响整体；最终内容回到原样（before == after）的文件不计入。
pub async fn summarize_change_stats<'a, F>(entries: &'a [FileChangeEntry], get: F) -> ChangeSummary
where
    F: Fn(&'a str) -> Pin<Box<dyn Future<Output = io::Result<Vec<u8>>> + Send + 'a>>,
{
    let mut grouped: HashMap<&str, (Option<&str>, Option<&str>)> = HashMap::new();
    for entry in entries {
        grouped
            .entry(entry.path.as_str())
            .and_modify(|(_, after)| *after = entry.after.as_deref())
            .or_insert((entry.before.as_deref(), entry.after.as_deref()));
    }

    let mut summary = ChangeSummary {
        files: 0,
        added: 0,
        removed: 0,
    };
    for (before, after) in grouped.into_values() {
        if before == after {
            continue;
        }
        let before_buffer = match before {
            Some(hash) => match get(hash).await {
                Ok(bytes) => Some(bytes),
                Err(_) => continue,
            },
            None => None,
        };
        let after_buffer = match after {
            Some(hash) => match get(hash).await {
                Ok(bytes) => Some(bytes),
                Err(_) => continue,
            },
            None => None,
        };
        let before_text = decode_diff_text(before_buffer.as_deref(), None);
        let after_text = decode_diff_text(after_buffer.as_deref(), None);
        let diff = diff_lines(
            before_text.text.as_deref(),
            after_text.text.as_deref(),
            DiffOptions {
                binary: before_text.binary || after_text.binary,
                before_bytes: Some(before_text.bytes),
                after_bytes: Some(after_text.bytes),
            },
        );
        summary.files += 1;
        summary.added += diff.added;
        summary.removed += diff.removed;
    }
    summary
}

/// 生成编辑序列：先裁掉公共前后缀，再对中间段做 Myers diff（`similar`）。
/// 中间段矩阵超限时直接记为「全删 + 全增」。
fn compute_ops(before: &[String], after: &[String]) -> Vec<Operation> {
    let mut prefix = 0;
    while prefix < before.len() && prefix < after.len() && before[prefix] == after[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < before.len() - prefix
        && suffix < after.len() - prefix
        && before[before.len() - 1 - suffix] == after[after.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut ops = Vec::with_capacity(before.len() + after.len());
    for (index, line) in before.iter().enumerate().take(prefix) {
        ops.push(Operation {
            kind: DiffLineKind::Equal,
            old_line: Some(index + 1),
            new_line: Some(index + 1),
            text: line.clone(),
            degraded: false,
        });
    }

    let before_middle = &before[prefix..before.len() - suffix];
    let after_middle = &after[prefix..after.len() - suffix];
    let degraded = before_middle.len().saturating_mul(after_middle.len()) > MAX_MATRIX_CELLS;
    if degraded {
        for (offset, line) in before_middle.iter().enumerate() {
            ops.push(Operation {
                kind: DiffLineKind::Remove,
                old_line: Some(prefix + offset + 1),
                new_line: None,
                text: line.clone(),
                degraded: true,
            });
        }
        for (offset, line) in after_middle.iter().enumerate() {
            ops.push(Operation {
                kind: DiffLineKind::Add,
                old_line: None,
                new_line: Some(prefix + offset + 1),
                text: line.clone(),
                degraded: true,
            });
        }
    } else {
        ops.extend(middle_ops(before_middle, after_middle, prefix));
    }

    for (index, line) in before[before.len() - suffix..].iter().enumerate() {
        let old_index = before.len() - suffix + index;
        let new_index = after.len() - suffix + index;
        ops.push(Operation {
            kind: DiffLineKind::Equal,
            old_line: Some(old_index + 1),
            new_line: Some(new_index + 1),
            text: line.clone(),
            degraded: false,
        });
    }
    ops
}

/// 对裁剪后的中段做行级 diff；`offset` 是裁剪前缀长度，行号从 1 起。
fn middle_ops(before: &[String], after: &[String], offset: usize) -> Vec<Operation> {
    let before_slices: Vec<&str> = before.iter().map(String::as_str).collect();
    let after_slices: Vec<&str> = after.iter().map(String::as_str).collect();
    TextDiff::from_slices(&before_slices, &after_slices)
        .iter_all_changes()
        .map(|change| Operation {
            kind: match change.tag() {
                ChangeTag::Equal => DiffLineKind::Equal,
                ChangeTag::Delete => DiffLineKind::Remove,
                ChangeTag::Insert => DiffLineKind::Add,
            },
            old_line: change.old_index().map(|index| offset + index + 1),
            new_line: change.new_index().map(|index| offset + index + 1),
            text: change.value().to_owned(),
            degraded: false,
        })
        .collect()
}

/// 把操作序列切成带上下文的 hunk；无变化的片段直接省略。
fn build_hunks(ops: Vec<Operation>) -> Vec<DiffHunk> {
    let mut keep = vec![false; ops.len()];
    let mut any_changed = false;
    for (index, op) in ops.iter().enumerate() {
        if op.kind == DiffLineKind::Equal {
            continue;
        }
        any_changed = true;
        let start = index.saturating_sub(CONTEXT_LINES);
        let end = (index + CONTEXT_LINES).min(ops.len() - 1);
        for flag in &mut keep[start..=end] {
            *flag = true;
        }
    }
    if !any_changed {
        return Vec::new();
    }

    let mut hunks = Vec::new();
    let mut current = Vec::new();
    for (index, op) in ops.into_iter().enumerate() {
        if keep[index] {
            current.push(DiffLine {
                kind: op.kind,
                old_line: op.old_line,
                new_line: op.new_line,
                text: op.text,
            });
        } else if !current.is_empty() {
            hunks.push(make_hunk(std::mem::take(&mut current)));
        }
    }
    if !current.is_empty() {
        hunks.push(make_hunk(current));
    }
    hunks
}

fn make_hunk(lines: Vec<DiffLine>) -> DiffHunk {
    let old_start = lines.iter().find_map(|line| line.old_line).unwrap_or(0);
    let new_start = lines.iter().find_map(|line| line.new_line).unwrap_or(0);
    let old_count = lines.iter().filter(|line| line.old_line.is_some()).count();
    let new_count = lines.iter().filter(|line| line.new_line.is_some()).count();
    DiffHunk {
        old_start,
        old_count,
        new_start,
        new_count,
        lines,
    }
}

/// 按 LF 切行；CRLF 归一成 LF。空文本返回空数组。
fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let normalized = if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    let mut lines: Vec<String> = normalized.split('\n').map(str::to_owned).collect();
    // 末尾换行只是行终止符，不是额外的一行；只去掉这一个伪行，连续空行仍是真实内容。
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// 文本是否像二进制：前 8 KiB 含 NUL。
pub fn looks_binary(buffer: Option<&[u8]>) -> bool {
    buffer.is_some_and(|bytes| bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0))
}

/// 把字节解码为 diff 文本；超限截断，二进制返回 `text: None`，`bytes` 始终是完整长度。
pub fn decode_diff_text(buffer: Option<&[u8]>, max_bytes: Option<usize>) -> DecodedDiffText {
    let Some(buffer) = buffer else {
        return DecodedDiffText {
            text: None,
            binary: false,
            bytes: 0,
        };
    };
    let bytes = buffer.len();
    if looks_binary(Some(buffer)) {
        return DecodedDiffText {
            text: None,
            binary: true,
            bytes,
        };
    }
    let limit = max_bytes.unwrap_or(MAX_TEXT_BYTES).min(bytes);
    DecodedDiffText {
        text: Some(String::from_utf8_lossy(&buffer[..limit]).into_owned()),
        binary: false,
        bytes,
    }
}
