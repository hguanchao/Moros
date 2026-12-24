//! 折叠粘贴与输入框图片附件：对应原 `app/paste.ts`、`app/image.ts` 与 `input/attachments.ts` 的纯逻辑。

use std::path::Path;
use std::sync::Arc;

use moros_core::llm::{MAX_IMAGE_BYTES, MAX_IMAGE_BYTES_PER_REQUEST, format_image_bytes};
use moros_core::session::SessionImageInput;

use super::copy;

pub const PASTE_CHIP_MIN_LINES: usize = 4;
pub const PASTE_CHIP_MIN_BYTES: usize = 10_000;

#[derive(Debug, Default)]
pub struct PasteStore {
    pub next_id: u32,
    pub entries: Vec<(u32, String)>,
}

impl PasteStore {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            entries: Vec::new(),
        }
    }

    fn marker_of(&self, id: u32, text: &str) -> String {
        let bytes = text.len();
        let label = if bytes > PASTE_CHIP_MIN_BYTES {
            copy::paste_chip_bytes(bytes)
        } else {
            copy::paste_chip_lines(paste_line_count(text))
        };
        copy::paste_marker(id, &label)
    }

    /// 返回要插入的文本与需要从光标前删掉的字符数。
    pub fn insertion(&mut self, text: &str, before: &str) -> (String, usize) {
        for (id, entry) in &self.entries {
            let marker = self.marker_of(*id, entry);
            if entry == text && before.ends_with(&marker) {
                return (text.to_owned(), marker.chars().count());
            }
        }
        if !should_collapse_paste(text) {
            return (text.to_owned(), 0);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push((id, text.to_owned()));
        (self.marker_of(id, text), 0)
    }

    pub fn expand(&self, text: &str) -> String {
        let mut output = text.to_owned();
        for (id, entry) in &self.entries {
            let marker = self.marker_of(*id, entry);
            if output.contains(&marker) {
                output = output.replace(&marker, entry);
            }
        }
        output
    }

    /// 把第一枚精确登记的标记换回原文，光标落在展开内容末尾；不删除登记。
    pub fn expand_paste(&self, input: &str, id: u32) -> Option<(String, usize)> {
        let (_, entry) = self.entries.iter().find(|(entry_id, _)| *entry_id == id)?;
        let marker = self.marker_of(id, entry);
        let at = input.find(&marker)?;
        let before = &input[..at];
        let after = &input[at + marker.len()..];
        let cursor = before.chars().count() + entry.chars().count();
        Some((format!("{before}{entry}{after}"), cursor))
    }
}

const MARKER_HEADER: &str = "[Pasted #";

fn parse_marker(line: &str, start: usize) -> Option<(u32, usize)> {
    let rest = line.get(start..)?.strip_prefix(MARKER_HEADER)?;
    let id_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if id_len == 0 {
        return None;
    }
    let id = rest[..id_len].parse::<u32>().ok()?;
    let after_id = rest[id_len..].strip_prefix(": ")?;
    let number_start = rest.len() - after_id.len();
    let number_len = after_id.bytes().take_while(u8::is_ascii_digit).count();
    if number_len == 0 {
        return None;
    }
    let mut number_end = number_len;
    let after_int = &after_id[number_len..];
    let after_number = if let Some(frac) = after_int.strip_prefix('.') {
        let frac_len = frac.bytes().take_while(u8::is_ascii_digit).count();
        if frac_len == 0 {
            return None;
        }
        number_end += 1 + frac_len;
        &frac[frac_len..]
    } else {
        after_int
    };
    let after_space = after_number.strip_prefix(' ')?;
    for suffix in ["lines]", "line]", "bytes]", "KB]", "MB]"] {
        if after_space.starts_with(suffix) {
            let end = start + MARKER_HEADER.len() + number_start + number_end + 1 + suffix.len();
            return Some((id, end));
        }
    }
    None
}

/// 从 `start` 开始的合法粘贴标记结束字节下标；双击命中与输入行着色共用。
pub fn paste_marker_end(line: &str, start: usize) -> Option<usize> {
    parse_marker(line, start).map(|(_, end)| end)
}

/// 这一显示列落在哪一枚粘贴标记上（column 为行内 0 基显示列）。
pub fn marker_at_column(line: &str, column: isize) -> Option<u32> {
    let column = usize::try_from(column).ok()?;
    let mut cursor = 0;
    while let Some(offset) = line[cursor..].find(MARKER_HEADER) {
        let start = cursor + offset;
        let Some((id, end)) = parse_marker(line, start) else {
            cursor = start + 1;
            continue;
        };
        let start_col = crate::term::text::display_width(&line[..start]);
        let end_col = start_col + crate::term::text::display_width(&line[start..end]);
        if column >= start_col && column < end_col {
            return Some(id);
        }
        cursor = end;
    }
    None
}

/// 清理粘贴正文：统一换行、铺开制表符、剥掉终端控制序列。
pub fn sanitize_paste_text(text: &str) -> String {
    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let mut output = String::with_capacity(normalized.len());
    let mut chars = normalized.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) && !next.is_ascii_digit() {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        let code = ch as u32;
        let forbidden = (code <= 0x08)
            || code == 0x0b
            || code == 0x0c
            || (0x0e..=0x1f).contains(&code)
            || code == 0x7f;
        if !forbidden {
            output.push(ch);
        }
    }
    output
}

fn paste_line_count(text: &str) -> usize {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        0
    } else {
        body.split('\n').count()
    }
}

fn should_collapse_paste(text: &str) -> bool {
    paste_line_count(text) >= PASTE_CHIP_MIN_LINES || text.len() > PASTE_CHIP_MIN_BYTES
}

#[derive(Debug, Clone)]
pub struct PendingImage {
    pub token: String,
    pub name: String,
    /// 图片负载用 Arc 共享：撤销快照、队列和附件筛选只拷贝句柄，不复制 base64。
    pub image: Arc<SessionImageInput>,
    pub bytes: usize,
}

fn base64_byte_length(data: &str) -> usize {
    let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
    data.len() / 4 * 3 - padding.min(2)
}

fn sanitize_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|ch| {
            let code = ch as u32;
            if code <= 0x1f || code == 0x7f {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        "image".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn unique_image_name(name: &str, used: &[String]) -> String {
    let base = sanitize_name(name);
    if !used.iter().any(|item| item == &base) {
        return base;
    }
    let dot = base.rfind('.');
    let (stem, extension) = match dot {
        Some(index) if index > 0 => (&base[..index], &base[index..]),
        _ => (base.as_str(), ""),
    };
    let mut index = 2;
    loop {
        let candidate = format!("{stem}-{index}{extension}");
        if !used.iter().any(|item| item == &candidate) {
            return candidate;
        }
        index += 1;
    }
}

pub fn image_marker(name: &str) -> String {
    format!("[image: {}]", sanitize_name(name))
}

pub fn image_limit_error(existing: &[PendingImage], next_bytes: usize) -> Option<String> {
    let count = existing.len() + 1;
    if count > copy::MAX_IMAGE_COUNT {
        return Some(copy::too_many_images(copy::MAX_IMAGE_COUNT));
    }
    if next_bytes > MAX_IMAGE_BYTES {
        return Some(copy::image_too_large(
            "image",
            &format_image_bytes(next_bytes),
            &format_image_bytes(MAX_IMAGE_BYTES),
        ));
    }
    let total: usize = existing.iter().map(|item| item.bytes).sum::<usize>() + next_bytes;
    if total > MAX_IMAGE_BYTES_PER_REQUEST {
        return Some(copy::images_too_large(
            &format_image_bytes(total),
            &format_image_bytes(MAX_IMAGE_BYTES_PER_REQUEST),
        ));
    }
    None
}

pub fn pending_image(name: &str, image: SessionImageInput) -> PendingImage {
    let bytes = base64_byte_length(&image.data);
    let name = sanitize_name(name);
    PendingImage {
        token: image_marker(&name),
        name,
        image: Arc::new(image),
        bytes,
    }
}

/// 按正文里仍存在的标记挑出要发送的附件，顺序按首次出现位置，重复只送一次。
pub fn pending_images_in_prompt(text: &str, pending: &[PendingImage]) -> Vec<PendingImage> {
    let mut found: Vec<(usize, &PendingImage)> = pending
        .iter()
        .filter_map(|item| text.find(&item.token).map(|index| (index, item)))
        .collect();
    found.sort_by_key(|(index, _)| *index);
    let mut seen = Vec::new();
    let mut images = Vec::new();
    for (_, item) in found {
        if seen.contains(&item.token) {
            continue;
        }
        seen.push(item.token.clone());
        images.push(item.clone());
    }
    images
}

pub fn is_image_path(value: &str) -> bool {
    let path = Path::new(value);
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp")
    )
}

pub fn is_image_url(value: &str) -> bool {
    let candidate = value.trim();
    if candidate.is_empty() || candidate.len() > 4096 {
        return false;
    }
    if candidate
        .chars()
        .any(|ch| ch.is_whitespace() || (ch as u32) < 0x20)
    {
        return false;
    }
    let lower = candidate.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
    {
        let path_part = rest.split(['?', '#']).next().unwrap_or(rest);
        if [".png", ".jpg", ".jpeg", ".webp", ".gif"]
            .iter()
            .any(|extension| path_part.ends_with(extension))
        {
            return true;
        }
        if let Some(query) = rest.split('?').nth(1) {
            let query = query.split('#').next().unwrap_or(query);
            if query.split('&').any(|pair| {
                matches!(
                    pair.to_ascii_lowercase().as_str(),
                    "format=png" | "format=jpg" | "format=jpeg" | "format=webp" | "format=gif"
                )
            }) {
                return true;
            }
        }
    }
    false
}

/// 整段粘贴内容是否就是一个图片来源；返回 ("file"/"url", value)。
pub fn pasted_image(chunk: &str, project_root: &Path) -> Option<(&'static str, String)> {
    let trimmed = chunk.trim();
    let candidate = if trimmed.starts_with("\u{1b}[200~") {
        trimmed
            .strip_prefix("\u{1b}[200~")
            .and_then(|rest| rest.strip_suffix("\u{1b}[201~"))?
    } else {
        trimmed
    };
    if candidate.is_empty() || candidate.len() > 4096 {
        return None;
    }
    if candidate
        .chars()
        .any(|ch| ch == '\r' || ch == '\n' || ch == '\u{1b}')
    {
        return None;
    }
    if is_image_url(candidate) {
        return Some(("url", candidate.to_owned()));
    }
    if is_image_path(candidate) {
        let path = Path::new(candidate);
        if path.is_file() {
            return Some(("file", candidate.to_owned()));
        }
        let joined = project_root.join(path);
        if joined.is_file() {
            return Some(("file", joined.to_string_lossy().into_owned()));
        }
    }
    None
}

pub fn strip_image_markers(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[image:") {
        let after = &rest[start + 7..];
        let Some(end) = after.find(']') else {
            break;
        };
        if after[..end].contains(['\r', '\n']) {
            break;
        }
        output.push_str(&rest[..start]);
        rest = &after[end + 1..];
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paste_collapses_and_expands() {
        let mut store = PasteStore::new();
        let text = "a\nb\nc\nd\n";
        let (inserted, _) = store.insertion(text, "");
        assert_eq!(inserted, "[Pasted #1: 4 lines]");
        assert_eq!(
            store.expand(&format!("x {inserted} y")),
            format!("x {text} y")
        );
    }

    #[test]
    fn short_paste_stays_plain() {
        let mut store = PasteStore::new();
        assert_eq!(store.insertion("hello", ""), ("hello".to_owned(), 0));
    }

    #[test]
    fn same_paste_after_marker_expands() {
        let mut store = PasteStore::new();
        let text = "1\n2\n3\n4";
        let (marker, _) = store.insertion(text, "");
        let (inserted, remove) = store.insertion(text, &marker);
        assert_eq!(inserted, text);
        assert_eq!(remove, marker.chars().count());
    }

    #[test]
    fn marker_at_column_matches_display_columns_and_rejects_fragments() {
        let line = "中 a [Pasted #3: 12.5 KB] b [Pasted #4: 4 lines]";
        let first = crate::term::text::display_width("中 a ");
        assert_eq!(marker_at_column(line, first as isize - 1), None);
        assert_eq!(marker_at_column(line, first as isize), Some(3));
        assert_eq!(
            marker_at_column(line, (first + "[Pasted #3: 12.5 KB]".len()) as isize - 1),
            Some(3)
        );
        assert_eq!(
            marker_at_column(line, (first + "[Pasted #3: 12.5 KB]".len()) as isize),
            None
        );
        let second = crate::term::text::display_width("中 a [Pasted #3: 12.5 KB] b ");
        assert_eq!(marker_at_column(line, second as isize), Some(4));
        assert_eq!(marker_at_column("[Pasted #x: 2 lines]", 2), None);
        assert_eq!(marker_at_column("[Pasted #1: 2 weeks]", 2), None);
        assert_eq!(marker_at_column("[Pasted #1: 2. lines]", 2), None);
    }

    #[test]
    fn expand_paste_replaces_first_marker_and_keeps_entry_for_undo() {
        let mut store = PasteStore::new();
        let text = "一\n二\n三\n四";
        let (marker, _) = store.insertion(text, "");
        let input = format!("x {marker} {marker} y");
        let (expanded, cursor) = store.expand_paste(&input, 1).expect("registered marker");
        assert_eq!(expanded, format!("x {text} {marker} y"));
        let expected_cursor = "x ".chars().count() + text.chars().count();
        assert_eq!(cursor, expected_cursor);
        assert!(store.expand_paste(&expanded, 1).is_some());
        assert!(store.expand_paste("[Pasted #1: 4 lines]", 1).is_some());
        assert!(store.expand_paste(&input, 2).is_none());
        assert!(store.expand_paste("no marker", 1).is_none());
    }

    #[test]
    fn recognizes_image_urls() {
        assert!(is_image_url("https://example.com/a.png"));
        assert!(is_image_url("https://cdn.example.com/img?id=1&format=webp"));
        assert!(!is_image_url("https://example.com/page"));
    }
}
