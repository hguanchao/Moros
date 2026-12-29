use super::*;
use crate::term::text::{display_width, wrap_words};

#[derive(Debug, Clone, Default)]
pub struct InputBuffer {
    pub text: String,
    /// 字符下标（不是字节下标）。
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    pub history_draft: String,
    pub undo: Vec<UndoSnapshot>,
    pub esc_clear_armed: bool,
    pub esc_clear_since: Option<Instant>,
}

impl InputBuffer {
    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    pub fn byte_index(&self) -> usize {
        self.text
            .char_indices()
            .nth(self.cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.text.len())
    }

    /// 非单字符编辑（粘贴、插图片、队列撤回等）各自成步，不参与连打合并。
    pub fn snapshot_with_images(&mut self, images: &[PendingImage]) {
        self.undo.push(UndoSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            images: images.to_vec(),
            at: Instant::now(),
            kind: UndoKind::Single,
        });
        if self.undo.len() > MAX_UNDO_ENTRIES {
            self.undo.remove(0);
        }
    }
    pub fn set_text_with_undo(&mut self, text: &str, cursor: usize, images: &[PendingImage]) {
        let before_text = self.text.clone();
        let before_cursor = self.cursor;
        self.text = text.to_owned();
        self.cursor = cursor.min(text.chars().count());
        self.record_edit(before_text, before_cursor, images, Instant::now());
    }

    pub fn insert(&mut self, text: &str, images: &[PendingImage]) {
        self.insert_at(text, images, Instant::now());
    }

    pub fn insert_at(&mut self, text: &str, images: &[PendingImage], now: Instant) {
        let before_text = self.text.clone();
        let before_cursor = self.cursor;
        let index = self.byte_index();
        self.text.insert_str(index, text);
        self.cursor += text.chars().count();
        self.history_index = None;
        self.esc_clear_armed = false;
        self.record_edit(before_text, before_cursor, images, now);
    }

    pub fn backspace(&mut self, images: &[PendingImage]) {
        self.backspace_at(images, Instant::now());
    }

    pub fn backspace_at(&mut self, images: &[PendingImage], now: Instant) {
        if self.cursor == 0 {
            return;
        }
        let before_text = self.text.clone();
        let before_cursor = self.cursor;
        let end = self.byte_index();
        let start = self
            .text
            .char_indices()
            .nth(self.cursor - 1)
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.text.replace_range(start..end, "");
        self.cursor -= 1;
        self.esc_clear_armed = false;
        self.record_edit(before_text, before_cursor, images, now);
    }

    pub fn delete(&mut self, images: &[PendingImage]) {
        self.delete_at(images, Instant::now());
    }

    pub fn delete_at(&mut self, images: &[PendingImage], now: Instant) {
        if self.cursor >= self.char_count() {
            return;
        }
        let before_text = self.text.clone();
        let before_cursor = self.cursor;
        let start = self.byte_index();
        let end = self
            .text
            .char_indices()
            .nth(self.cursor + 1)
            .map(|(index, _)| index)
            .unwrap_or(self.text.len());
        self.text.replace_range(start..end, "");
        self.esc_clear_armed = false;
        self.record_edit(before_text, before_cursor, images, now);
    }

    fn record_edit(
        &mut self,
        before_text: String,
        before_cursor: usize,
        images: &[PendingImage],
        now: Instant,
    ) {
        let kind = edit_kind(&before_text, &self.text, self.cursor);
        if kind != UndoKind::Single
            && let Some(last) = self.undo.last_mut()
            && last.kind == kind
            && now.saturating_duration_since(last.at) <= TYPE_RUN_WINDOW
        {
            last.at = now;
            return;
        }
        self.undo.push(UndoSnapshot {
            text: before_text,
            cursor: before_cursor,
            images: images.to_vec(),
            at: now,
            kind,
        });
        if self.undo.len() > MAX_UNDO_ENTRIES {
            self.undo.remove(0);
        }
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.char_count());
    }

    pub fn home(&mut self) {
        let index = self.byte_index();
        self.cursor = self.text[..index]
            .rfind('\n')
            .map(|pos| self.text[..=pos].chars().count())
            .unwrap_or(0);
    }

    pub fn end(&mut self) {
        let index = self.byte_index();
        self.cursor = self.text[index..]
            .find('\n')
            .map(|offset| self.text[..index + offset].chars().count())
            .unwrap_or_else(|| self.char_count());
    }

    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        self.cursor = 0;
        self.history_index = None;
        self.esc_clear_armed = false;
        text
    }

    pub fn clear(&mut self, images: &[PendingImage]) {
        if self.text.is_empty() && images.is_empty() {
            return;
        }
        let before_text = self.text.clone();
        let before_cursor = self.cursor;
        self.text.clear();
        self.cursor = 0;
        self.history_index = None;
        self.esc_clear_armed = false;
        self.esc_clear_since = None;
        self.record_edit(before_text, before_cursor, images, Instant::now());
    }

    pub fn undo(&mut self, pending_images: &mut Vec<PendingImage>) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        let UndoSnapshot {
            text,
            cursor,
            images,
            ..
        } = snapshot;
        // 只接回正文里还带着标记的图片：标记被改过时不留下悬空附件。
        let restored = images
            .into_iter()
            .filter(|item| text.contains(&item.token))
            .collect();
        self.text = text;
        self.cursor = cursor.min(self.char_count());
        *pending_images = restored;
        self.history_index = None;
        self.esc_clear_armed = false;
        self.esc_clear_since = None;
        true
    }

    pub fn reset_undo(&mut self) {
        self.undo.clear();
    }

    pub fn history_up(&mut self) -> bool {
        if self.history.is_empty() {
            return false;
        }
        match self.history_index {
            None => {
                self.history_draft = self.text.clone();
                self.history_index = Some(self.history.len() - 1);
            }
            Some(index) if index > 0 => self.history_index = Some(index - 1),
            _ => return false,
        }
        if let Some(index) = self.history_index {
            self.text = self.history[index].clone();
            self.cursor = self.char_count();
        }
        true
    }

    pub fn history_down(&mut self) -> bool {
        let Some(index) = self.history_index else {
            return false;
        };
        if index + 1 < self.history.len() {
            self.history_index = Some(index + 1);
            if let Some(text) = self.history.get(index + 1) {
                self.text = text.clone();
                self.cursor = self.char_count();
            }
        } else {
            self.history_index = None;
            self.text = std::mem::take(&mut self.history_draft);
            self.cursor = self.char_count();
        }
        true
    }

    pub fn record_history(&mut self, prompt: &str) {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(trimmed) {
            self.history.push(trimmed.to_owned());
            if self.history.len() > 200 {
                self.history.remove(0);
            }
        }
    }

    pub fn visual_rows(&self, prefix: &str, width: usize) -> Vec<String> {
        let width = width.max(1);
        let prefix_width = display_width(prefix);
        let budget = width.saturating_sub(prefix_width).max(1);
        let mut rows = Vec::new();
        for (line_index, line) in self.text.split('\n').enumerate() {
            let wrapped = if line.is_empty() {
                vec![String::new()]
            } else {
                wrap_words(line, budget)
            };
            for (row_index, row) in wrapped.into_iter().enumerate() {
                let shown_prefix = if line_index == 0 && row_index == 0 {
                    prefix.to_owned()
                } else {
                    " ".repeat(prefix_width)
                };
                rows.push(format!("{shown_prefix}{row}"));
            }
        }
        if rows.is_empty() {
            rows.push(prefix.to_owned());
        }
        rows
    }
}

/// 单字符末尾追加/删除归类；其余改动一律按独立撤销步处理。
pub(super) fn edit_kind(before: &str, after: &str, after_cursor: usize) -> UndoKind {
    let before_chars = before.chars().count();
    let after_chars = after.chars().count();
    let delta = after_chars as isize - before_chars as isize;
    if delta == 1 && after_cursor == after_chars && after.starts_with(before) {
        return UndoKind::Type;
    }
    if delta == -1 && after_cursor == after_chars && before.starts_with(after) {
        return UndoKind::Erase;
    }
    UndoKind::Single
}
