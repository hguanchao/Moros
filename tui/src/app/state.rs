//! TUI 状态与输入编辑：光标、撤销、历史、队列、面板与整屏页。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use moros_core::harness::{ApprovalMode, ApprovalRequest};
use moros_core::session::SessionMeta;

use crate::app::menus::Menu;
use crate::app::question::QuestionPromptState;
use crate::app::transcript::{
    SpecStage, TranscriptLine, TranscriptPlan, TranscriptSpec, TranscriptTodo, TranscriptTurn,
};
use crate::term::text::{display_width, truncate_to_width, wrap_words};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Accent,
    Warning,
    Error,
    Notice,
}

#[derive(Debug, Clone, Default)]
pub struct RuntimeStatus {
    pub text: String,
    pub tone: Option<StatusTone>,
    pub started: Option<Instant>,
    pub phase_started: Option<Instant>,
    pub notice_until: Option<Instant>,
    pub clearing_status: bool,
}

impl RuntimeStatus {
    pub fn clear(&mut self) {
        self.text.clear();
        self.tone = None;
        self.started = None;
        self.phase_started = None;
        self.notice_until = None;
        self.clearing_status = false;
    }

    /// 一次性提示到点自动消失；仍在提示期内返回 false。
    pub fn expire_notice(&mut self) -> bool {
        if self
            .notice_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.clear();
            return true;
        }
        false
    }

    pub fn set(&mut self, text: impl Into<String>, tone: Option<StatusTone>) {
        let text = text.into();
        if self.text != text {
            self.phase_started = Some(Instant::now());
        }
        self.text = text;
        self.tone = tone;
        self.started = None;
        self.notice_until = None;
        self.clearing_status = false;
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.set(text, Some(StatusTone::Notice));
        self.notice_until = Some(Instant::now() + Duration::from_millis(2600));
    }

    pub fn warning(&mut self, text: impl Into<String>) {
        self.set(text, Some(StatusTone::Warning));
        self.notice_until = Some(Instant::now() + Duration::from_millis(2600));
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.set(text, Some(StatusTone::Error));
        self.notice_until = Some(Instant::now() + Duration::from_millis(2600));
    }
}

#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
    pub request: ApprovalRequest,
    pub selection: usize,
    pub expanded: bool,
    pub scroll: usize,
}

impl ApprovalPrompt {
    pub fn new(request: ApprovalRequest) -> Self {
        Self {
            request,
            selection: 0,
            expanded: false,
            scroll: 0,
        }
    }

    pub fn can_always(&self) -> bool {
        true
    }

    pub fn action_count(&self) -> usize {
        if self.can_always() { 3 } else { 2 }
    }
}

#[derive(Debug, Clone)]
pub struct PlanReview {
    pub plan: TranscriptPlan,
    pub scroll: usize,
}

#[derive(Debug, Clone)]
pub struct SpecReview {
    pub spec: TranscriptSpec,
    pub scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustAnswer {
    Trust,
    Session,
    Skip,
}

impl TrustAnswer {
    pub fn moved(self, delta: isize) -> Self {
        let order = [Self::Trust, Self::Session, Self::Skip];
        let index = order.iter().position(|item| *item == self).unwrap_or(0) as isize;
        order[((index + delta).rem_euclid(order.len() as isize)) as usize]
    }
}

#[derive(Debug, Clone)]
pub struct TrustPrompt {
    pub files: Vec<String>,
    pub skills: Vec<String>,
    pub selection: TrustAnswer,
    pub scroll: usize,
    pub pending: bool,
}

impl TrustPrompt {
    pub fn new(files: Vec<String>, skills: Vec<String>) -> Self {
        Self {
            files,
            skills,
            selection: TrustAnswer::Trust,
            scroll: 0,
            pending: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Viewer {
    pub title: String,
    pub text: String,
    pub scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    Help,
    Skills,
    Mcps,
    Trust,
    Plan,
    Spec,
    Viewer,
    Sessions,
}

#[derive(Debug, Clone)]
pub enum PageState {
    Help,
    Skills {
        user: Vec<String>,
        project: Vec<String>,
    },
    Mcps {
        entries: Vec<String>,
        cursor: usize,
    },
    Trust(TrustPrompt),
    Plan(PlanReview),
    Spec(SpecReview),
    Viewer(Viewer),
    Sessions,
}

impl PageState {
    pub fn kind(&self) -> PageKind {
        match self {
            Self::Help => PageKind::Help,
            Self::Skills { .. } => PageKind::Skills,
            Self::Mcps { .. } => PageKind::Mcps,
            Self::Trust(_) => PageKind::Trust,
            Self::Plan(_) => PageKind::Plan,
            Self::Spec(_) => PageKind::Spec,
            Self::Viewer(_) => PageKind::Viewer,
            Self::Sessions => PageKind::Sessions,
        }
    }

    pub fn scroll_mut(&mut self) -> Option<&mut usize> {
        match self {
            Self::Plan(review) => Some(&mut review.scroll),
            Self::Spec(review) => Some(&mut review.scroll),
            Self::Viewer(viewer) => Some(&mut viewer.scroll),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SpecActive {
    pub slug: String,
    pub stage: SpecStage,
}

#[derive(Debug, Clone, Default)]
pub struct InputBuffer {
    pub text: String,
    /// 字符下标（不是字节下标）。
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    pub history_draft: String,
    pub undo: Vec<String>,
    pub cleared_draft: Option<String>,
    pub esc_clear_armed: bool,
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

    pub fn snapshot(&mut self) {
        if self.undo.last().map(String::as_str) != Some(self.text.as_str()) {
            self.undo.push(self.text.clone());
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.cleared_draft = None;
    }

    pub fn insert(&mut self, text: &str) {
        self.snapshot();
        let index = self.byte_index();
        self.text.insert_str(index, text);
        self.cursor += text.chars().count();
        self.history_index = None;
        self.esc_clear_armed = false;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.snapshot();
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
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.char_count() {
            return;
        }
        self.snapshot();
        let start = self.byte_index();
        let end = self
            .text
            .char_indices()
            .nth(self.cursor + 1)
            .map(|(index, _)| index)
            .unwrap_or(self.text.len());
        self.text.replace_range(start..end, "");
        self.esc_clear_armed = false;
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

    pub fn clear(&mut self) {
        if self.text.is_empty() {
            return;
        }
        self.snapshot();
        self.cleared_draft = Some(std::mem::take(&mut self.text));
        self.cursor = 0;
        self.history_index = None;
        self.esc_clear_armed = false;
    }

    pub fn restore_cleared(&mut self) -> bool {
        if let Some(draft) = self.cleared_draft.take() {
            self.snapshot();
            self.cursor = draft.chars().count();
            self.text = draft;
            return true;
        }
        false
    }

    pub fn undo(&mut self) -> bool {
        if let Some(previous) = self.undo.pop() {
            self.text = previous;
            self.cursor = self.char_count();
            self.history_index = None;
            self.esc_clear_armed = false;
            return true;
        }
        false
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

#[derive(Debug, Clone, Default)]
pub struct FooterInfo {
    pub project: String,
    pub branch: Option<String>,
    pub model: String,
    pub effort: String,
    pub context_used: u64,
    pub context_window: Option<u64>,
    pub cache_hit_rate: f64,
    pub approval: Option<ApprovalMode>,
    pub plan_mode: bool,
    pub spec: Option<SpecActive>,
}

#[derive(Debug, Clone)]
pub struct QueuedMessage {
    pub text: String,
    pub images: Vec<moros_core::session::SessionImageInput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextPoint {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct Selection {
    pub anchor: TextPoint,
    pub focus: TextPoint,
    pub dragging: bool,
}

/// 最近一帧的屏幕布局快照，供鼠标命中测试使用。
#[derive(Debug, Clone, Default)]
pub struct RenderLayout {
    pub width: usize,
    pub height: usize,
    pub main_height: usize,
    pub main_width: usize,
    pub scroll: usize,
    pub transcript_total: usize,
    /// 菜单可见项：屏幕行号、项目下标。
    pub menu_rows: Vec<(u16, usize)>,
    /// 审批动作行屏幕行号与各动作列范围（起、止、动作下标）。
    pub approval_action_row: Option<u16>,
    pub approval_actions: Vec<(usize, usize, usize)>,
    /// 滚动条所在列与滑块起始行、长度。
    pub scrollbar: Option<(u16, u16, u16)>,
    /// 置底按钮矩形（x、y、宽）。
    pub scroll_button: Option<(u16, u16, u16)>,
}

pub struct App {
    pub session_id: String,
    pub project_root: PathBuf,
    pub meta: SessionMeta,
    pub turns: Vec<TranscriptTurn>,
    pub input: InputBuffer,
    pub queued: Vec<QueuedMessage>,
    pub status: RuntimeStatus,
    pub running: bool,
    pub paused: bool,
    pub tokens_used: u64,
    pub current_todo: Option<TranscriptTodo>,
    pub pending_plan: Option<TranscriptPlan>,
    pub latest_plan: Option<TranscriptPlan>,
    pub pending_spec: Option<TranscriptSpec>,
    pub latest_spec: Option<TranscriptSpec>,
    pub approval: Option<ApprovalPrompt>,
    pub question: Option<QuestionPromptState>,
    pub menu: Option<Menu>,
    pub page: Option<PageState>,
    pub trust: Option<TrustPrompt>,
    pub spec_active: Option<SpecActive>,
    pub plan_mode: bool,
    pub approval_mode: ApprovalMode,
    pub effort: String,
    pub model_label: String,
    pub info: FooterInfo,
    pub scroll_top: usize,
    pub follow: bool,
    pub page_height: usize,
    pub transcript_width: usize,
    pub workspace_files: Vec<String>,
    pub skills: Vec<crate::app::menus::SkillItem>,
    pub mcp_entries: Vec<String>,
    pub exit_armed_until: Option<Instant>,
    pub delete_armed_until: Option<Instant>,
    pub paste_until: Option<Instant>,
    pub pending_approval_resolution: Option<moros_core::harness::ApprovalDecision>,
    pub pending_question_resolution: Option<moros_core::events::QuestionOutcome>,
    pub pending_question: Option<QuestionPromptState>,
    pub streamed_text: bool,
    pub review_running: bool,
    pub review_cancel: Option<tokio_util::sync::CancellationToken>,
    pub config_home: PathBuf,
    pub last_frame_tick: Instant,
    pub events_sender: Option<std::sync::mpsc::Sender<crate::app::runtime::RuntimeEvent>>,
    pub pending_prompt: Option<String>,
    pub pending_turn_images: Vec<moros_core::session::SessionImageInput>,
    pub exit_requested: bool,
    pub cancel: Option<tokio_util::sync::CancellationToken>,
    pub paste_store: crate::app::paste::PasteStore,
    pub pending_images: Vec<crate::app::paste::PendingImage>,
    pub image_loading: bool,
    pub attachment_epoch: u64,
    pub window_focused: bool,
    pub layout: std::cell::RefCell<RenderLayout>,
    pub selection: Option<Selection>,
    pub last_click: Option<(Instant, u16, u16)>,
    pub dragging_scrollbar: bool,
    pub drag_mouse_row: Option<u16>,
    pub drag_mouse_col: Option<u16>,
}

impl App {
    pub fn new(
        session_id: String,
        project_root: PathBuf,
        meta: SessionMeta,
        config_home: PathBuf,
    ) -> Self {
        let info = FooterInfo {
            project: project_root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| project_root.display().to_string()),
            model: String::new(),
            effort: "medium".to_owned(),
            ..Default::default()
        };
        Self {
            session_id,
            project_root,
            meta,
            turns: Vec::new(),
            input: InputBuffer::default(),
            queued: Vec::new(),
            status: RuntimeStatus::default(),
            running: false,
            paused: false,
            tokens_used: 0,
            current_todo: None,
            pending_plan: None,
            latest_plan: None,
            pending_spec: None,
            latest_spec: None,
            approval: None,
            question: None,
            menu: None,
            page: None,
            trust: None,
            spec_active: None,
            plan_mode: false,
            approval_mode: ApprovalMode::Ask,
            effort: "medium".to_owned(),
            model_label: String::new(),
            info,
            scroll_top: 0,
            follow: true,
            page_height: 24,
            transcript_width: 80,
            workspace_files: Vec::new(),
            skills: Vec::new(),
            mcp_entries: Vec::new(),
            exit_armed_until: None,
            delete_armed_until: None,
            paste_until: None,
            pending_approval_resolution: None,
            pending_question_resolution: None,
            pending_question: None,
            streamed_text: false,
            review_running: false,
            review_cancel: None,
            config_home,
            last_frame_tick: Instant::now(),
            events_sender: None,
            pending_prompt: None,
            pending_turn_images: Vec::new(),
            exit_requested: false,
            cancel: None,
            paste_store: crate::app::paste::PasteStore::new(),
            pending_images: Vec::new(),
            image_loading: false,
            attachment_epoch: 0,
            window_focused: true,
            layout: std::cell::RefCell::new(RenderLayout::default()),
            selection: None,
            last_click: None,
            dragging_scrollbar: false,
            drag_mouse_row: None,
            drag_mouse_col: None,
        }
    }

    pub fn clear_attachments(&mut self) {
        self.pending_images.clear();
        self.attachment_epoch += 1;
        self.image_loading = false;
    }

    /// 以粘贴语义向输入框插入文本：清理控制字符，大段内容折叠成标记。
    pub fn insert_paste_text(&mut self, raw: &str) {
        let text = crate::app::paste::sanitize_paste_text(raw);
        let index = self.input.byte_index();
        let before = self.input.text[..index].to_owned();
        let (insert, remove_chars) = self.paste_store.insertion(&text, &before);
        let start_char = self.input.cursor.saturating_sub(remove_chars);
        let start_byte = self
            .input
            .text
            .char_indices()
            .nth(start_char)
            .map(|(offset, _)| offset)
            .unwrap_or(self.input.text.len());
        self.input.snapshot();
        self.input.text.replace_range(start_byte..index, &insert);
        self.input.cursor = start_char + insert.chars().count();
        self.input.history_index = None;
        self.input.esc_clear_armed = false;
    }

    /// 把一张已读取的图片插成正文标记；超限时返回提示文案。
    pub fn insert_image_marker(
        &mut self,
        name: &str,
        image: moros_core::session::SessionImageInput,
    ) -> Result<(), String> {
        self.pending_images
            .retain(|item| self.input.text.contains(&item.token));
        let bytes = {
            let data = &image.data;
            let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
            data.len() / 4 * 3 - padding.min(2)
        };
        if let Some(error) = crate::app::paste::image_limit_error(&self.pending_images, bytes) {
            return Err(error);
        }
        let used: Vec<String> = self
            .pending_images
            .iter()
            .map(|item| item.name.clone())
            .collect();
        let unique = crate::app::paste::unique_image_name(name, &used);
        let stored = crate::app::paste::pending_image(&unique, image);
        let token = stored.token.clone();
        let index = self.input.byte_index();
        let before = &self.input.text[..index];
        let after = &self.input.text[index..];
        let lead = if !before.is_empty() && !before.chars().last().is_some_and(char::is_whitespace)
        {
            " "
        } else {
            ""
        };
        let trail = if after.is_empty() || !after.chars().next().is_some_and(char::is_whitespace) {
            " "
        } else {
            ""
        };
        let insertion = format!("{lead}{token}{trail}");
        self.input.snapshot();
        let byte_index = self.input.byte_index();
        self.input.text.insert_str(byte_index, &insertion);
        self.input.cursor += insertion.chars().count();
        self.input.history_index = None;
        self.pending_images.push(stored);
        self.menu = None;
        Ok(())
    }

    pub fn images_for_prompt(&self, text: &str) -> Vec<moros_core::session::SessionImageInput> {
        crate::app::paste::images_in_prompt(text, &self.pending_images)
    }

    pub fn active_turn_mut(&mut self) -> Option<&mut TranscriptTurn> {
        self.turns
            .last_mut()
            .filter(|turn| turn.outcome == crate::app::transcript::TurnOutcome::Running)
    }

    pub fn start_turn(&mut self, prompt: String) -> &mut TranscriptTurn {
        self.streamed_text = false;
        self.turns.push(TranscriptTurn {
            prompt: prompt.clone(),
            response: Vec::new(),
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Running,
        });
        self.input.record_history(&prompt);
        self.follow = true;
        self.turns.last_mut().expect("just pushed")
    }

    pub fn append_line(&mut self, line: TranscriptLine) {
        if let Some(turn) = self.turns.last_mut() {
            turn.response.push(line);
        }
    }

    /// 斜杠命令自己的对话记录：没有模型回合，回复作为一条独立 turn 留在对话流。
    pub fn append_command_turn(&mut self, prompt: impl Into<String>, lines: Vec<TranscriptLine>) {
        self.turns.push(TranscriptTurn {
            prompt: prompt.into(),
            response: lines,
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Done,
        });
        self.follow = true;
    }

    pub fn command_note(
        &mut self,
        prompt: impl Into<String>,
        text: impl Into<String>,
        kind: crate::app::transcript::NoteKind,
    ) {
        self.append_command_turn(
            prompt,
            vec![TranscriptLine::Note {
                text: text.into(),
                kind,
            }],
        );
    }

    pub fn approval_badge(&self) -> &'static str {
        match self.approval_mode {
            ApprovalMode::Ask => "ASK",
            ApprovalMode::Auto => "AUTO",
            ApprovalMode::Yolo => "YOLO",
        }
    }

    pub fn cycle_approval(&mut self) -> ApprovalMode {
        self.approval_mode = match self.approval_mode {
            ApprovalMode::Ask => ApprovalMode::Auto,
            ApprovalMode::Auto => ApprovalMode::Yolo,
            ApprovalMode::Yolo => ApprovalMode::Ask,
        };
        self.info.approval = Some(self.approval_mode);
        self.approval_mode
    }

    pub fn push_note(&mut self, text: impl Into<String>, kind: crate::app::transcript::NoteKind) {
        let text = text.into();
        if let Some(turn) = self.turns.last_mut() {
            if turn.outcome != crate::app::transcript::TurnOutcome::Running {
                turn.outcome = crate::app::transcript::TurnOutcome::Done;
            }
            turn.response.push(TranscriptLine::Note { text, kind });
        } else {
            self.turns.push(TranscriptTurn {
                prompt: String::new(),
                response: vec![TranscriptLine::Note { text, kind }],
                started_at: Instant::now(),
                tokens_used: 0,
                outcome: crate::app::transcript::TurnOutcome::Done,
            });
        }
    }

    pub fn effective_status_text(&self) -> String {
        self.status.text.clone()
    }

    pub fn input_prefix(&self) -> &'static str {
        " ❯ "
    }

    pub fn transcript_visible_text(&self, width: usize) -> Vec<String> {
        let mut output = Vec::new();
        for turn in &self.turns {
            if !turn.prompt.is_empty() {
                let line = truncate_to_width(&turn.prompt.replace('\n', " "), width);
                output.push(format!("❯ {line}"));
            }
            for line in &turn.response {
                match line {
                    TranscriptLine::Note { text, .. } => output.push(text.clone()),
                    TranscriptLine::Plan(plan) => {
                        output.push(format!("Plan · {} lines", plan.text.lines().count()))
                    }
                    TranscriptLine::Spec(spec) => {
                        output.push(format!("Spec · {}", spec.stage.title()))
                    }
                    _ => {}
                }
            }
        }
        output
    }
}
