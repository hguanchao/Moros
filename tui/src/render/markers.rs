//! 图片与粘贴标记、粘贴折叠存储，对应 `app/image.ts` 与 `app/paste.ts`。

use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::render::copy::{paste_chip_bytes, paste_chip_lines, paste_marker};
use crate::term::text::{display_width, strip_ansi};
use crate::term::theme::{ACCENT, IMAGE};

pub const PASTE_CHIP_MIN_LINES: usize = 4;
pub const PASTE_CHIP_MIN_BYTES: usize = 10_000;

static IMAGE_MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[image:[^\]\r\n]*\]").unwrap());
static PASTE_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[Pasted #(\d+): \d+(?:\.\d+)? (?:lines?|bytes|KB|MB)\]").unwrap()
});

pub fn is_image_path(path: &str) -> bool {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
}

pub fn image_marker(name: Option<&str>) -> String {
    let raw = name.unwrap_or("image");
    let clean: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = clean.trim();
    let final_name = if trimmed.is_empty() { "image" } else { trimmed };
    format!("[image: {final_name}]")
}

pub fn highlight_image_markers(text: &str, marker_color: &str, restore_color: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    for mat in IMAGE_MARKER_RE.find_iter(text) {
        out.push_str(&text[last..mat.start()]);
        out.push_str(marker_color);
        out.push_str(mat.as_str());
        out.push_str(restore_color);
        last = mat.end();
    }
    out.push_str(&text[last..]);
    out
}

pub fn highlight_paste_markers(text: &str, marker_color: &str, restore_color: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    for mat in PASTE_MARKER_RE.find_iter(text) {
        out.push_str(&text[last..mat.start()]);
        out.push_str(marker_color);
        out.push_str(mat.as_str());
        out.push_str(restore_color);
        last = mat.end();
    }
    out.push_str(&text[last..]);
    out
}

/// 输入框中的「图片蓝 + 粘贴折叠标记 accent」着色（默认前景恢复）。
pub fn decorate_input_body(text: &str) -> String {
    let with_images = highlight_image_markers(text, IMAGE, TEXT_RESTORE);
    highlight_paste_markers(&with_images, ACCENT, TEXT_RESTORE)
}

const TEXT_RESTORE: &str = crate::term::theme::RESET;

pub fn marker_at_column(line: &str, column: usize) -> Option<u64> {
    for captures in PASTE_MARKER_RE.captures_iter(line) {
        let mat = captures.get(0).unwrap();
        let start = display_width(&line[..mat.start()]);
        if column >= start && column < start + display_width(mat.as_str()) {
            return captures.get(1).and_then(|m| m.as_str().parse().ok());
        }
    }
    None
}

pub fn sanitize_paste_text(text: &str) -> String {
    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let stripped = strip_ansi(&normalized);
    stripped
        .chars()
        .filter(|ch| {
            let code = *ch as u32;
            !(code <= 0x08
                || code == 0x0b
                || code == 0x0c
                || (0x0e..=0x1f).contains(&code)
                || code == 0x7f)
        })
        .collect()
}

pub fn strip_image_markers(text: &str) -> String {
    IMAGE_MARKER_RE.replace_all(text, "").into_owned()
}

#[derive(Debug, Clone, Default)]
pub struct PasteStore {
    pub next_id: u64,
    pub entries: BTreeMap<u64, String>,
}

impl PasteStore {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            entries: BTreeMap::new(),
        }
    }

    pub fn paste_marker_of(&self, id: u64, text: &str) -> String {
        let bytes = text.len();
        let label = if bytes > PASTE_CHIP_MIN_BYTES {
            paste_chip_bytes(bytes as u64)
        } else {
            paste_chip_lines(paste_line_count(text))
        };
        paste_marker(id, &label)
    }

    pub fn paste_insertion(&mut self, text: &str, before: &str) -> (String, usize) {
        for (id, entry) in &self.entries {
            let marker = self.paste_marker_of(*id, entry);
            if entry == text && before.ends_with(&marker) {
                return (text.to_owned(), marker.chars().count());
            }
        }
        let should_collapse =
            paste_line_count(text) >= PASTE_CHIP_MIN_LINES || text.len() > PASTE_CHIP_MIN_BYTES;
        if !should_collapse {
            return (text.to_owned(), 0);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.entries.insert(id, text.to_owned());
        (self.paste_marker_of(id, text), 0)
    }

    pub fn expand_pastes(&self, text: &str) -> String {
        let mut output = text.to_owned();
        for (id, entry) in &self.entries {
            let marker = self.paste_marker_of(*id, entry);
            if output.contains(&marker) {
                output = output.replace(&marker, entry);
            }
        }
        output
    }

    pub fn expand_paste(&self, input: &str, id: u64) -> Option<(String, usize)> {
        let entry = self.entries.get(&id)?;
        let marker = self.paste_marker_of(id, entry);
        let at = input.find(&marker)?;
        let next = format!("{}{}{}", &input[..at], entry, &input[at + marker.len()..]);
        let cursor = input[..at].chars().count() + entry.chars().count();
        Some((next, cursor))
    }
}

fn paste_line_count(text: &str) -> usize {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        0
    } else {
        body.split('\n').count()
    }
}
