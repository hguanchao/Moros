//! 工具输出收集器：小输出留内存，大输出落盘并给模型头尾预览。
//!
//! 对应原 `tools/output-collector.ts`。图片外的工具输出会随每轮对话重发，
//! 超过内联预算后把完整原文保存到 spill 文件，只把路径、规模、头尾预览与
//! 续读方式交给模型，需要时由 read 工具按行回读。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::fs::{self, File, OpenOptions};
use tokio::io::AsyncWriteExt;

use super::tool_utils::{utf8_boundary_end, utf8_boundary_start};

/// 超过该字节数即落盘（对齐 Claude Code / Gemini CLI / OpenHands 的 30–40 KB 档）。
pub const DEFAULT_SPILL_THRESHOLD: usize = 32 * 1024;
/// 回读已落盘结果时的内联上限：回读不再落盘，靠这个上限防止一次读回撑爆上下文。
pub const SPILL_READBACK_MAX_BYTES: usize = 64 * 1024;
/// read 单次返回的字节上限：低于落盘阈值，读取自身不会触发落盘。
pub const READ_RESULT_MAX_BYTES: usize = 16 * 1024;

/// spill 预览的头部字节数：够看清结果开头的结构与标题。
const PREVIEW_HEAD_BYTES: usize = 2 * 1024;
/// spill 预览的尾部字节数：错误信息与结论通常落在末尾。
const PREVIEW_TAIL_BYTES: usize = 1024;
/// 未显式配置 `max_bytes` 时的内存/文件安全上限。
const DEFAULT_MAX_BYTES: usize = 16 * 1024 * 1024;

static SPILL_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `OutputCollector` 的构造选项。
#[derive(Debug, Clone)]
pub struct OutputCollectorOptions {
    /// 超过该字节数后落盘；`0` 表示禁用落盘，只按 `max_bytes` 截断。
    pub threshold: usize,
    /// spill 文件所在目录；未配置时永远不落盘。
    pub directory: Option<PathBuf>,
    /// 文件名前缀（会清洗非 `[A-Za-z0-9_-]` 字符）。
    pub name: String,
    /// 收集上限，默认 16 MiB。
    pub max_bytes: Option<usize>,
}

/// `finish` 返回的模型可见结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedOutput {
    /// 模型可见文本：完整输出、spill 通知或截断后的文本。
    pub text: String,
    /// 完整输出保存路径；未落盘时为 `None`。
    pub spill_path: Option<PathBuf>,
    /// 是否因 `max_bytes` 安全上限被截断。
    pub truncated: bool,
}

/// 低于阈值时在内存中收集输出，超过阈值后串行追加到 spill 文件。
pub struct OutputCollector {
    options: OutputCollectorOptions,
    max_bytes: usize,
    text: String,
    head: String,
    tail: String,
    byte_length: usize,
    line_breaks: usize,
    ends_with_newline: bool,
    spill_path: Option<PathBuf>,
    file: Option<File>,
    truncated: bool,
}

impl OutputCollector {
    pub fn new(options: OutputCollectorOptions) -> Self {
        let max_bytes = options.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        Self {
            options,
            max_bytes,
            text: String::new(),
            head: String::new(),
            tail: String::new(),
            byte_length: 0,
            line_breaks: 0,
            ends_with_newline: false,
            spill_path: None,
            file: None,
            truncated: false,
        }
    }

    /// 追加一个输出块，并按序写入已打开的 spill 文件。
    ///
    /// `&mut self` 在类型层保证写入串行，不需要内部队列；调用方若需并发回调，
    /// 应在管线层用锁或单任务 channel 串行化。
    pub async fn write(&mut self, chunk: &str) -> io::Result<()> {
        if chunk.is_empty() || self.truncated {
            return Ok(());
        }

        let bytes = chunk.as_bytes();
        let remaining = self.max_bytes.saturating_sub(self.byte_length);
        let hit_limit = bytes.len() > remaining;
        // 命中上限时回退到字符边界，避免把半个多字节字符写进结果与预览。
        let accepted_len = if hit_limit {
            utf8_boundary_end(bytes, remaining)
        } else {
            bytes.len()
        };
        let accepted = &bytes[..accepted_len];
        let value = &chunk[..accepted_len];

        self.byte_length += accepted.len();
        self.line_breaks += count_newlines(accepted);
        if accepted_len > 0 {
            self.ends_with_newline = accepted[accepted_len - 1] == b'\n';
        }
        self.append_head(value);
        self.append_tail(value);
        if hit_limit {
            self.truncated = true;
        }

        if self.file.is_none()
            && self.options.threshold > 0
            && self.byte_length > self.options.threshold
            && self.options.directory.is_some()
        {
            self.open_spill().await?;
        }

        if let Some(file) = self.file.as_mut() {
            file.write_all(accepted).await?;
        } else {
            self.text.push_str(value);
        }
        Ok(())
    }

    /// 完成输出收集并返回模型可见文本。
    pub async fn finish(&mut self) -> io::Result<CollectedOutput> {
        if let Some(file) = self.file.as_mut() {
            file.sync_all().await?;
        }
        if self.file.is_some() {
            self.file = None;
            return Ok(CollectedOutput {
                text: self.spill_notice(),
                spill_path: self.spill_path.clone(),
                truncated: self.truncated,
            });
        }
        let text = if self.truncated {
            format!(
                "{}\n[Output truncated at the configured safety limit.]",
                self.text
            )
        } else {
            self.text.clone()
        };
        Ok(CollectedOutput {
            text,
            spill_path: None,
            truncated: self.truncated,
        })
    }

    async fn open_spill(&mut self) -> io::Result<()> {
        let directory = self
            .options
            .directory
            .as_ref()
            .expect("open_spill requires a configured directory");
        let path = unique_spill_path(directory, &self.options.name);
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).await?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await?;
        file.write_all(self.text.as_bytes()).await?;
        self.text.clear();
        self.spill_path = Some(path);
        self.file = Some(file);
        Ok(())
    }

    fn append_head(&mut self, value: &str) {
        let current = self.head.len();
        if current >= PREVIEW_HEAD_BYTES || value.is_empty() {
            return;
        }
        let budget = PREVIEW_HEAD_BYTES - current;
        let bytes = value.as_bytes();
        if bytes.len() <= budget {
            self.head.push_str(value);
        } else {
            let end = utf8_boundary_end(bytes, budget);
            self.head.push_str(&value[..end]);
        }
    }

    fn append_tail(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        let value_len = value.len();
        // 新块本身不短于尾部预算：结果只取决于新块末尾。
        if value_len >= PREVIEW_TAIL_BYTES {
            let start = utf8_boundary_start(value.as_bytes(), value_len - PREVIEW_TAIL_BYTES);
            self.tail.clear();
            self.tail.push_str(&value[start..]);
            return;
        }
        let combined_len = self.tail.len() + value_len;
        if combined_len <= PREVIEW_TAIL_BYTES {
            self.tail.push_str(value);
            return;
        }
        let drop_bytes = combined_len - PREVIEW_TAIL_BYTES;
        if drop_bytes <= self.tail.len() {
            let start = utf8_boundary_start(self.tail.as_bytes(), drop_bytes);
            self.tail.drain(..start);
            self.tail.push_str(value);
        } else {
            let start = utf8_boundary_start(value.as_bytes(), drop_bytes - self.tail.len());
            let kept = &value[start..];
            self.tail.clear();
            self.tail.push_str(kept);
        }
    }

    /// 落盘后的模型可见文本：路径、规模、头尾预览与续读方式。
    fn spill_notice(&self) -> String {
        let lines = if self.byte_length == 0 {
            0
        } else {
            self.line_breaks + usize::from(!self.ends_with_newline)
        };
        let preview = if self.tail.is_empty() {
            self.head.clone()
        } else {
            format!("{}\n...\n{}", self.head, self.tail)
        };
        let limit = if self.truncated {
            "\n[Output truncated at the configured safety limit.]"
        } else {
            ""
        };
        let read_kib = (READ_RESULT_MAX_BYTES + 512) / 1024;
        let path = self
            .spill_path
            .as_ref()
            .map_or_else(String::new, |path| path.display().to_string());
        format!(
            "Full output saved to {path} ({} lines, {} bytes)\n\
Preview (first 2 KB, then last 1 KB):\n\
{preview}{limit}\n\
[Read the file with the read tool when the preview is not enough; offset is a line number and one read returns at most {read_kib} KiB.]",
            lines, self.byte_length
        )
    }
}

/// 统计字节里的换行数；不解码，避免在多字节字符边界上出错。
fn count_newlines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte == b'\n').count()
}

/// 按 JS 正则 `[^A-Za-z0-9_-]` 的语义清洗文件名：按 UTF-16 code unit 替换为 `_`。
fn sanitize_spill_name(name: &str) -> String {
    let mut sanitized = String::with_capacity(name.len());
    for unit in name.encode_utf16() {
        let ch = match unit {
            0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a | 0x5f | 0x2d => char::from(unit as u8),
            _ => '_',
        };
        sanitized.push(ch);
    }
    sanitized
}

/// 免 uuid 依赖的唯一 spill 文件名：进程号 + 进程内自增计数 + 纳秒时间戳。
fn unique_spill_path(directory: &Path, name: &str) -> PathBuf {
    let safe_name = sanitize_spill_name(name);
    let counter = SPILL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    directory.join(format!(
        "{safe_name}-{}-{counter}-{nanos}.log",
        std::process::id()
    ))
}
