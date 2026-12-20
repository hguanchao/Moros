//! 后台任务共用的 16KB 有界行日志环（绝对字节偏移续读、UTF-8 边界对齐）。

use crate::tools::tool_utils::utf8_boundary_start;

/// 单个任务保留的最大日志字节数（尾页）。
pub(crate) const LOG_PAGE_BYTES: usize = 16 * 1024;

/// 一次日志读取结果：文本、下一偏移与是否因环形淘汰而截断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogPage {
    pub text: String,
    pub next_offset: u64,
    pub truncated: bool,
}

/// 固定容量字节环，只保留最近 `LOG_PAGE_BYTES` 字节，偏移按累计写入字节计。
pub(crate) struct LogRing {
    buf: Vec<u8>,
    end: u64,
}

impl LogRing {
    pub(crate) fn new() -> Self {
        Self {
            buf: vec![0; LOG_PAGE_BYTES],
            end: 0,
        }
    }

    pub(crate) fn append(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bytes = text.as_bytes();
        self.end += bytes.len() as u64;
        let tail = if bytes.len() > LOG_PAGE_BYTES {
            &bytes[bytes.len() - LOG_PAGE_BYTES..]
        } else {
            bytes
        };
        let index = ((self.end - tail.len() as u64) % LOG_PAGE_BYTES as u64) as usize;
        let first = (LOG_PAGE_BYTES - index).min(tail.len());
        self.buf[index..index + first].copy_from_slice(&tail[..first]);
        if first < tail.len() {
            self.buf[..tail.len() - first].copy_from_slice(&tail[first..]);
        }
    }

    pub(crate) fn read(&self, offset: u64) -> LogPage {
        let end = self.end;
        let start = end.min(offset.max(end.saturating_sub(LOG_PAGE_BYTES as u64)));
        let index = (start % LOG_PAGE_BYTES as u64) as usize;
        let length = (end - start) as usize;
        let first = (LOG_PAGE_BYTES - index).min(length);
        let mut bytes = Vec::with_capacity(length);
        bytes.extend_from_slice(&self.buf[index..index + first]);
        if first < length {
            bytes.extend_from_slice(&self.buf[..length - first]);
        }
        let boundary = utf8_boundary_start(&bytes, 0);
        let truncated = start + boundary as u64 > offset;
        let text = String::from_utf8_lossy(&bytes[boundary..]).into_owned();
        LogPage {
            text,
            next_offset: end,
            truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_ring_keeps_bounded_tail_and_utf8_boundary() {
        let mut ring = LogRing::new();
        let text = "中文".repeat(100_000);
        ring.append(&text);
        assert_eq!(ring.end, text.len() as u64);
        let page = ring.read(0);
        assert!(page.truncated);
        assert_eq!(page.next_offset, text.len() as u64);
        assert!(!page.text.contains('\u{FFFD}'));
        assert!(page.text.len() <= LOG_PAGE_BYTES);
        assert!(page.text.ends_with("中文"));
        assert_eq!(page.text.len() % "中".len(), 0);
        ring.append("tail");
        let next = ring.read(page.next_offset);
        assert_eq!(next.text, "tail");
        assert!(!next.truncated);
        assert_eq!(next.next_offset, text.len() as u64 + 4);
        let truncated = ring.read(page.next_offset - 1);
        assert_eq!(truncated.text, "tail");
        assert!(truncated.truncated);
        assert_eq!(truncated.next_offset, next.next_offset);
        // 超出尾部的 offset 返回空页且不标记截断。
        let beyond = ring.read(next.next_offset + 100);
        assert!(beyond.text.is_empty());
        assert!(!beyond.truncated);
        assert_eq!(beyond.next_offset, next.next_offset);
        // 多次小块写入环绕后仍只保留尾部一页。
        let mut wrapped = LogRing::new();
        for chunk in ["ab", "cd", "ef"] {
            wrapped.append(chunk);
        }
        let page = wrapped.read(0);
        assert_eq!(
            (page.text.as_str(), page.next_offset, page.truncated),
            ("abcdef", 6, false)
        );
        let tail = wrapped.read(5);
        assert_eq!((tail.text.as_str(), tail.truncated), ("f", false));
        let mut utf8_ring = LogRing::new();
        utf8_ring.append("中");
        let partial = utf8_ring.read(1);
        assert_eq!(
            (
                partial.text.as_str(),
                partial.truncated,
                partial.next_offset
            ),
            ("", true, 3)
        );
    }
}
