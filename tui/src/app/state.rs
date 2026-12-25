//! TUI 状态与输入编辑：光标、撤销、历史、队列、面板与整屏页。

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use moros_core::harness::{ApprovalMode, ApprovalRequest};
use moros_core::session::SessionMeta;

use crate::app::menus::Menu;
use crate::app::paste::PendingImage;
use crate::app::question::QuestionPromptState;
use crate::app::transcript::{
    SpecStage, TranscriptHit, TranscriptLine, TranscriptPlan, TranscriptSpec, TranscriptTodo,
    TranscriptTurn,
};
use crate::term::text::{display_width, truncate_to_width, wrap_words};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Accent,
    Warning,
    Error,
    Notice,
}

/// 对应原 `runtime/constants.ts`：普通提示 1.5s、警告/错误 8s、撤销提示 4s。
pub const STATUS_CLEAR_MS: u64 = 1500;
pub const STATUS_ERROR_CLEAR_MS: u64 = 8000;
pub const UNDO_HINT_MS: u64 = 4000;

#[derive(Debug, Clone, Default)]
pub struct RuntimeStatus {
    pub text: String,
    pub tone: Option<StatusTone>,
    pub started: Option<Instant>,
    pub phase_started: Option<Instant>,
    pub notice_until: Option<Instant>,
    pub clearing_status: bool,
    pub status_tokens: u64,
    pub elapsed_ms: Option<u64>,
    /// 状态行右侧的短复制提示；与主状态文本各自计时。
    pub copy_notice: Option<String>,
    pub copy_notice_until: Option<Instant>,
}

impl RuntimeStatus {
    pub fn clear(&mut self) {
        self.text.clear();
        self.tone = None;
        self.started = None;
        self.phase_started = None;
        self.notice_until = None;
        self.clearing_status = false;
        self.status_tokens = 0;
        self.elapsed_ms = None;
        self.clear_copy_notice();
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

    /// 状态行右侧的复制提示：停掉主状态上一轮自动清除计时，使用独立 1.5s 截止。
    pub fn show_copy_notice(&mut self, label: impl Into<String>) {
        self.notice_until = None;
        self.copy_notice = Some(label.into());
        self.copy_notice_until = Some(Instant::now() + Duration::from_millis(STATUS_CLEAR_MS));
    }

    pub fn clear_copy_notice(&mut self) {
        self.copy_notice = None;
        self.copy_notice_until = None;
    }

    pub fn expire_copy_notice(&mut self) -> bool {
        if self
            .copy_notice_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.clear_copy_notice();
            return true;
        }
        false
    }

    pub fn set(&mut self, text: impl Into<String>, tone: Option<StatusTone>) {
        let raw = crate::term::text::strip_ansi(&text.into());
        let mut cleaned = String::with_capacity(raw.len());
        let mut in_ws = false;
        for ch in raw.chars() {
            if ch == '\r' || ch == '\n' || ch == '\t' {
                if !in_ws {
                    cleaned.push(' ');
                    in_ws = true;
                }
            } else {
                cleaned.push(ch);
                in_ws = false;
            }
        }
        self.phase_started = Some(Instant::now());
        self.text = cleaned.trim().to_string();
        self.tone = tone;
        self.started = None;
        self.status_tokens = 0;
        self.elapsed_ms = None;
        self.notice_until = None;
        self.clearing_status = false;
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.clear_copy_notice();
        self.set(text, Some(StatusTone::Notice));
        self.notice_until = Some(Instant::now() + Duration::from_millis(STATUS_CLEAR_MS));
    }

    pub fn notice_with_timeout(&mut self, text: impl Into<String>, delay: Duration) {
        self.clear_copy_notice();
        self.set(text, Some(StatusTone::Notice));
        self.notice_until = Some(Instant::now() + delay);
    }

    pub fn warning(&mut self, text: impl Into<String>) {
        self.clear_copy_notice();
        self.set(text, Some(StatusTone::Warning));
        self.notice_until = Some(Instant::now() + Duration::from_millis(STATUS_ERROR_CLEAR_MS));
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.clear_copy_notice();
        self.set(text, Some(StatusTone::Error));
        self.notice_until = Some(Instant::now() + Duration::from_millis(STATUS_ERROR_CLEAR_MS));
    }
}

#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
    pub request: ApprovalRequest,
    /// 本会话放行作用域（已清洗）；None 时只提供允许/拒绝两个动作。
    pub save_short: Option<String>,
    pub selection: usize,
    pub expanded: bool,
    pub scroll: usize,
}

impl ApprovalPrompt {
    pub fn new(request: ApprovalRequest) -> Self {
        let scope = crate::app::transcript::sanitize_line(
            &moros_core::harness::approval_scope(&request.tool, &request.args).label,
        )
        .trim()
        .to_owned();
        Self {
            request,
            save_short: (!scope.is_empty()).then_some(scope),
            selection: 0,
            expanded: false,
            scroll: 0,
        }
    }

    pub fn save_short_scope(&self) -> Option<&str> {
        self.save_short.as_deref()
    }

    pub fn can_always(&self) -> bool {
        self.save_short_scope().is_some()
    }

    pub fn action_count(&self) -> usize {
        if self.can_always() { 3 } else { 2 }
    }

    /// 当前可用动作下标对应的审批结论，与 action 行从宽到窄的布局一致。
    pub fn decision_for_selection(
        &self,
        selection: usize,
    ) -> moros_core::harness::ApprovalDecision {
        use moros_core::harness::ApprovalDecision::{Allow, AllowSession, Deny};
        if self.can_always() {
            match selection {
                0 => Allow,
                1 => AllowSession,
                _ => Deny,
            }
        } else if selection == 0 {
            Allow
        } else {
            Deny
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlanReview {
    pub plan: TranscriptPlan,
}

#[derive(Debug, Clone)]
pub struct SpecReview {
    pub spec: TranscriptSpec,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerRow {
    pub name: String,
    pub description: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpStatusTone {
    Notice,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub enum PageState {
    Help,
    Skills {
        user: Vec<String>,
        project: Vec<String>,
    },
    Mcps {
        servers: Vec<McpServerRow>,
        status: Option<String>,
        status_tone: Option<McpStatusTone>,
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
}

#[derive(Debug, Clone)]
pub struct SpecActive {
    pub slug: String,
    pub stage: SpecStage,
}

const MAX_UNDO_ENTRIES: usize = 100;
const TYPE_RUN_WINDOW: Duration = Duration::from_millis(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoKind {
    Type,
    Erase,
    Single,
}

/// 一次输入改动前的完整快照：正文、光标与附件一起撤销，标记和数据不脱节。
#[derive(Debug, Clone)]
pub struct UndoSnapshot {
    pub text: String,
    pub cursor: usize,
    pub images: Vec<PendingImage>,
    pub at: Instant,
    pub kind: UndoKind,
}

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
fn edit_kind(before: &str, after: &str, after_cursor: usize) -> UndoKind {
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
    /// 队列中的完整附件记录：保留 name/token，撤回时可原样接回输入框。
    pub images: Vec<crate::app::paste::PendingImage>,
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
    /// 每个视觉行对应的可展开命中目标，与对话流视觉行一一对应。
    pub transcript_hits: Vec<Option<TranscriptHit>>,
    /// 菜单可见项：屏幕行号、项目下标。
    pub menu_rows: Vec<(u16, usize)>,
    /// 审批动作行屏幕行号与各动作列范围（起、止、动作下标）。
    pub approval_action_row: Option<u16>,
    pub approval_actions: Vec<(usize, usize, usize)>,
    /// 滚动条所在列与滑块起始行、长度。
    pub scrollbar: Option<(u16, u16, u16)>,
    /// 置底按钮矩形（x、y、宽）。
    pub scroll_button: Option<(u16, u16, u16)>,
    /// 输入框正文首行屏幕行号（0 基）与输入正文行数；无页脚时为 None。
    pub input_top: Option<u16>,
    pub input_lines: usize,
    /// 当前可见输入行的正文纯文本（不含前缀），供粘贴标记双击命中。
    pub input_rows: Vec<String>,
}

/// 拖选贴边自动滚动状态（对应原版 `selection-scroll.ts` 的 dragScroll）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragScrollState {
    pub direction: isize,
    pub speed: usize,
    pub row: usize,
    pub column: usize,
}

/// 启动期 MCP 握手的临时快照：固定分母与初始问题，记录上次轮询时间。
#[derive(Debug, Clone)]
pub struct McpStartup {
    pub total: usize,
    pub problems: Vec<String>,
    pub last_poll: Instant,
}

pub struct App {
    pub session_id: String,
    pub project_root: PathBuf,
    pub meta: SessionMeta,
    pub turns: Vec<TranscriptTurn>,
    pub input: InputBuffer,
    pub queued: Vec<QueuedMessage>,
    /// Esc 中止并要求立即发送队首；回合收尾读取一次后复位。
    pub send_queued_after_abort: bool,
    pub status: RuntimeStatus,
    pub running: bool,
    pub paused: bool,
    pub tokens_used: u64,
    pub current_todo: Option<TranscriptTodo>,
    pub pending_plan: Option<TranscriptPlan>,
    pub latest_plan: Option<TranscriptPlan>,
    pub pending_spec: Option<TranscriptSpec>,
    pub latest_spec: Option<TranscriptSpec>,
    /// 本回合正常完成并产出待审批计划/规格；即使因草稿未自动开页，也暂停队列续发。
    pub review_completed: bool,
    pub approval: Option<ApprovalPrompt>,
    pub question: Option<QuestionPromptState>,
    pub menu: Option<Menu>,
    pub command_menu_dismissed: bool,
    pub file_menu_dismissed: bool,
    pub skill_menu_dismissed: bool,
    pub page: Option<PageState>,
    pub page_scroll: usize,
    pub trust: Option<TrustPrompt>,
    pub spec_active: Option<SpecActive>,
    pub plan_mode: bool,
    pub approval_mode: ApprovalMode,
    pub effort: String,
    pub model_label: String,
    pub model_accepts_images: bool,
    pub info: FooterInfo,
    pub scroll_top: usize,
    pub follow: bool,
    pub page_height: usize,
    pub transcript_width: usize,
    pub workspace_files: Vec<String>,
    pub file_menu_scan_start: Option<usize>,
    pub skills: Vec<crate::app::menus::SkillItem>,
    pub mcp_cursor: usize,
    pub exit_armed_until: Option<Instant>,
    pub delete_armed_until: Option<Instant>,
    pub paste_until: Option<Instant>,
    pub pending_approval_resolution: Option<moros_core::harness::ApprovalDecision>,
    pub pending_question_resolution: Option<moros_core::events::QuestionOutcome>,
    pub pending_question: Option<QuestionPromptState>,
    pub streamed_text: bool,
    pub active_text_index: Option<usize>,
    pub active_thinking_index: Option<usize>,
    pub button_hovered: bool,
    pub pin_prompt_once: bool,
    pub spinner_frame: usize,
    pub sweep_phase: f64,
    pub has_input: bool,
    pub transcript_max_scroll: usize,
    pub layout_overflow: bool,
    pub drag_scroll: Option<DragScrollState>,
    pub pending_copy_text: Option<String>,
    pub review_running: bool,
    pub review_cancel: Option<tokio_util::sync::CancellationToken>,
    pub config_home: PathBuf,
    /// 本次 TUI 进程新建的会话 ID；退出或切走时仅清理其中仍为空的会话。
    pub created_session_ids: HashSet<String>,
    pub last_frame_tick: Instant,
    pub events_sender: Option<std::sync::mpsc::Sender<crate::app::runtime::RuntimeEvent>>,
    /// 选区复制请求序号与当前生效请求；用于丢弃迟到的旧结果。
    pub copy_request_seq: u64,
    pub active_copy_request: Option<u64>,
    pub pending_prompt: Option<String>,
    pub pending_compact: bool,
    pub pending_turn_images: Vec<moros_core::session::SessionImageInput>,
    pub exit_requested: bool,
    pub cancel: Option<tokio_util::sync::CancellationToken>,
    pub paste_store: crate::app::paste::PasteStore,
    pub pending_images: Vec<crate::app::paste::PendingImage>,
    pub image_loading: bool,
    pub attachment_epoch: u64,
    pub window_focused: bool,
    pub notify_mode: moros_core::config::UiNotify,
    /// 配置与模型目录是否可用；不可用时界面照常显示但拦截提交与需要配置的命令。
    pub config_ready: bool,
    pub configuration_error: Option<String>,
    /// 启动期累积的告警（配置跳过项、会话恢复降级等），进入对话流顶部持久 notice 区。
    pub launch_warnings: Vec<String>,
    /// 启动握手落定后的顶部问题文本（`Warning:`/`Error:` 汇总）；None 时回退原始 `launch_warnings`。
    pub startup_problems: Option<String>,
    /// 启动期 MCP 握手进度状态；落定后清空。
    pub mcp_startup: Option<McpStartup>,
    /// 运行期 Core 诊断告警，同样进入顶部 notice 区。
    pub runtime_warnings: Vec<String>,
    /// 输入框焦点，独立于终端窗口焦点：点击对话流失焦，编辑动作重新聚焦。
    pub focused: bool,
    pub layout: std::cell::RefCell<RenderLayout>,
    pub selection: Option<Selection>,
    pub viewer_tool: Option<String>,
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
            model: crate::app::copy::NO_MODEL_CONFIGURED.to_owned(),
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
            send_queued_after_abort: false,
            status: RuntimeStatus::default(),
            running: false,
            paused: false,
            tokens_used: 0,
            current_todo: None,
            pending_plan: None,
            latest_plan: None,
            pending_spec: None,
            latest_spec: None,
            review_completed: false,
            approval: None,
            question: None,
            menu: None,
            command_menu_dismissed: false,
            file_menu_dismissed: false,
            skill_menu_dismissed: false,
            page: None,
            page_scroll: 0,
            trust: None,
            spec_active: None,
            plan_mode: false,
            approval_mode: ApprovalMode::Ask,
            effort: "medium".to_owned(),
            model_label: String::new(),
            model_accepts_images: false,
            info,
            scroll_top: 0,
            follow: true,
            page_height: 24,
            transcript_width: 80,
            workspace_files: Vec::new(),
            file_menu_scan_start: None,
            skills: Vec::new(),
            mcp_cursor: 0,
            exit_armed_until: None,
            delete_armed_until: None,
            paste_until: None,
            pending_approval_resolution: None,
            pending_question_resolution: None,
            pending_question: None,
            streamed_text: false,
            active_text_index: None,
            active_thinking_index: None,
            button_hovered: false,
            pin_prompt_once: false,
            spinner_frame: 0,
            sweep_phase: 0.0,
            has_input: false,
            transcript_max_scroll: 0,
            layout_overflow: false,
            drag_scroll: None,
            pending_copy_text: None,
            review_running: false,
            review_cancel: None,
            config_home,
            created_session_ids: HashSet::new(),
            last_frame_tick: Instant::now(),
            events_sender: None,
            copy_request_seq: 0,
            active_copy_request: None,
            pending_prompt: None,
            pending_compact: false,
            pending_turn_images: Vec::new(),
            exit_requested: false,
            cancel: None,
            paste_store: crate::app::paste::PasteStore::new(),
            pending_images: Vec::new(),
            image_loading: false,
            attachment_epoch: 0,
            window_focused: true,
            notify_mode: moros_core::config::UiNotify::Auto,
            config_ready: true,
            configuration_error: None,
            launch_warnings: Vec::new(),
            startup_problems: None,
            mcp_startup: None,
            runtime_warnings: Vec::new(),
            focused: true,
            layout: std::cell::RefCell::new(RenderLayout::default()),
            selection: None,
            viewer_tool: None,
            last_click: None,
            dragging_scrollbar: false,
            drag_mouse_row: None,
            drag_mouse_col: None,
        }
    }

    /// 取队首作为下一轮待发送提示；已有待发提示或队列为空时不动作。
    pub fn start_next_queued(&mut self) -> bool {
        if self.pending_prompt.is_some() || self.queued.is_empty() {
            return false;
        }
        let next = self.queued.remove(0);
        self.pending_prompt = Some(next.text);
        self.pending_turn_images = next
            .images
            .iter()
            .map(|item| (*item.image).clone())
            .collect();
        true
    }

    pub fn clear_attachments(&mut self) {
        self.pending_images.clear();
        self.attachment_epoch += 1;
        self.image_loading = false;
    }

    pub fn snapshot_input(&mut self) {
        let Self {
            input,
            pending_images,
            ..
        } = self;
        input.snapshot_with_images(pending_images);
    }

    /// 与原版 `setInput` 一致：只有正文变化才压入带附件的撤销快照，光标夹紧到字符数。
    pub fn set_input(&mut self, text: impl Into<String>, cursor: usize) {
        let text = text.into();
        if text != self.input.text {
            let images = self.pending_images.clone();
            self.input.set_text_with_undo(&text, cursor, &images);
        } else {
            self.input.cursor = cursor.min(self.input.char_count());
        }
    }

    /// 原版编辑正文变化后：清除命令菜单 dismiss 标记，并关闭被编辑打断的模态菜单。
    pub fn note_input_edited(&mut self) {
        self.command_menu_dismissed = false;
        self.file_menu_dismissed = false;
        self.skill_menu_dismissed = false;
        self.input.history_index = None;
        self.input.esc_clear_since = None;
        self.input.esc_clear_armed = false;
        if self.status.text == crate::app::copy::CLEARED {
            self.status.clear();
        }
        if matches!(
            self.menu,
            Some(Menu::Model { .. } | Menu::Effort { .. } | Menu::Session { .. })
        ) {
            self.menu = None;
        }
    }

    /// 修订计划/规格时只在草稿为空时预填前缀，不覆盖用户已输入的正文。
    pub fn prefill_input_if_empty(&mut self, prefix: String) {
        if self.input.text.is_empty() {
            self.set_input(prefix, usize::MAX);
        }
    }

    /// 审批通过后发出下一轮提示前清空正文：对齐旧 TS `host.setInput("")`，保留撤销快照与待发送附件表。
    pub fn queue_approval_prompt(&mut self, prompt: String) {
        self.set_input("", 0);
        self.pending_prompt = Some(prompt);
    }

    pub fn clear_input(&mut self) {
        let Self {
            input,
            pending_images,
            ..
        } = self;
        input.clear(pending_images);
    }

    /// Esc 两次 / Ctrl+C 共用的整段草稿清空：正文和附件一起进撤销快照，再清掉待发送附件。
    pub fn clear_draft(&mut self) {
        self.clear_input();
        self.clear_attachments();
    }

    pub fn undo_input(&mut self) -> bool {
        let Self {
            input,
            pending_images,
            ..
        } = self;
        input.undo(pending_images)
    }

    pub fn input_insert(&mut self, text: &str) {
        let Self {
            input,
            pending_images,
            ..
        } = self;
        input.insert(text, pending_images);
    }

    pub fn input_backspace(&mut self) {
        let Self {
            input,
            pending_images,
            ..
        } = self;
        input.backspace(pending_images);
    }

    pub fn input_delete(&mut self) {
        let Self {
            input,
            pending_images,
            ..
        } = self;
        input.delete(pending_images);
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
        self.snapshot_input();
        self.input.text.replace_range(start_byte..index, &insert);
        self.input.cursor = start_char + insert.chars().count();
        self.input.history_index = None;
        self.input.esc_clear_armed = false;
        self.input.esc_clear_since = None;
    }

    /// 把一张已读取的图片插成正文标记；超限时返回提示文案。
    pub fn insert_image_marker(
        &mut self,
        name: &str,
        image: moros_core::session::SessionImageInput,
    ) -> Result<(), String> {
        let at = self.input.cursor;
        self.insert_image_marker_at(name, image, at)
    }

    /// 在读取开始时固定的字符位置插入图片标记，读完前移动光标不影响落点。
    pub fn insert_image_marker_at(
        &mut self,
        name: &str,
        image: moros_core::session::SessionImageInput,
        at: usize,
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
        let position = at.min(self.input.char_count());
        let byte_index = self
            .input
            .text
            .char_indices()
            .nth(position)
            .map(|(index, _)| index)
            .unwrap_or(self.input.text.len());
        let before = &self.input.text[..byte_index];
        let after = &self.input.text[byte_index..];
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
        self.snapshot_input();
        self.input.text.insert_str(byte_index, &insertion);
        self.input.cursor = position + insertion.chars().count();
        self.input.history_index = None;
        self.pending_images.push(stored);
        self.menu = None;
        if !self.model_accepts_images {
            self.status
                .warning(crate::app::copy::attached_without_vision(&unique));
        }
        Ok(())
    }

    pub fn attachments_for_prompt(&self, text: &str) -> Vec<crate::app::paste::PendingImage> {
        crate::app::paste::pending_images_in_prompt(text, &self.pending_images)
    }

    /// 回合外收到迟到事件时的兜底：按原版 `activeTurn` 不存在时忽略文本之外的安全落点建临时回合。
    pub fn push_turn_fallback(&mut self) {
        if self.turns.is_empty() {
            self.push_turn(String::new());
        }
    }

    pub fn active_turn_mut(&mut self) -> Option<&mut TranscriptTurn> {
        self.turns
            .last_mut()
            .filter(|turn| turn.outcome == crate::app::transcript::TurnOutcome::Running)
    }

    pub fn start_turn(&mut self, prompt: String) -> &mut TranscriptTurn {
        self.input.record_history(&prompt);
        self.push_turn(prompt)
    }

    /// `/compact` 等命令回合：输入历史已由提交流程记录，不再重复追加命令文本。
    pub fn start_turn_without_history(&mut self, prompt: String) -> &mut TranscriptTurn {
        self.push_turn(prompt)
    }

    fn push_turn(&mut self, prompt: String) -> &mut TranscriptTurn {
        self.streamed_text = false;
        self.active_text_index = None;
        self.active_thinking_index = None;
        self.pin_prompt_once = true;
        self.has_input = true;
        self.review_completed = false;
        self.turns.push(TranscriptTurn {
            prompt,
            response: Vec::new(),
            started_at: Instant::now(),
            tokens_used: 0,
            outcome: crate::app::transcript::TurnOutcome::Running,
        });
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
        self.has_input = true;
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

    /// 标记配置不可用：界面照常启动，原因静默保存到首次真正需要配置的操作。
    pub fn record_config_problem(&mut self, reason: impl Into<String>) {
        self.config_ready = false;
        self.configuration_error = Some(reason.into());
    }

    pub fn configuration_reason(&self) -> String {
        self.configuration_error
            .as_deref()
            .filter(|reason| !reason.is_empty())
            .unwrap_or(crate::app::copy::CONFIGURATION_FALLBACK_REASON)
            .to_owned()
    }

    /// 启动告警与运行期 Core 诊断合成顶部持久 notice 文本；段落之间空一行。
    pub fn notice_text(&self) -> Option<String> {
        let startup = self.startup_problems.clone().or_else(|| {
            (!self.launch_warnings.is_empty()).then(|| self.launch_warnings.join("\n"))
        });
        let runtime = (!self.runtime_warnings.is_empty()).then(|| self.runtime_warnings.join("\n"));
        let parts: Vec<&str> = [startup.as_deref(), runtime.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// 运行期 Core 非致命诊断：完整文本进入顶部 notice，状态行给短提示并自动清除。
    pub fn push_runtime_warning(&mut self, message: &str) {
        self.runtime_warnings.push(format!("Warning: {message}"));
        self.status
            .warning(crate::app::transcript::sanitize_line(message));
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
        self.has_input = true;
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
                    TranscriptLine::Plain(text) => output.push(text.clone()),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> App {
        App::new(
            "s".to_owned(),
            PathBuf::from("."),
            moros_core::session::SessionMeta {
                id: "s".to_owned(),
                title: String::new(),
                project_root: ".".to_owned(),
                workspace_root: None,
                roots: None,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
                mode: moros_core::events::Mode::Creator,
                archived: false,
                forked_from: None,
            },
            PathBuf::from("."),
        )
    }

    #[test]
    fn notice_text_combines_launch_and_runtime_warnings_with_blank_line() {
        let mut app = test_app();
        assert_eq!(app.notice_text(), None);
        app.launch_warnings
            .push("Skipped invalid config entry at providers.x: bad".to_owned());
        assert_eq!(
            app.notice_text().as_deref(),
            Some("Skipped invalid config entry at providers.x: bad")
        );
        app.push_runtime_warning("Session lease heartbeat failed");
        assert_eq!(
            app.notice_text().as_deref(),
            Some(
                "Skipped invalid config entry at providers.x: bad\n\nWarning: Session lease heartbeat failed"
            )
        );
        assert_eq!(app.status.text, "Session lease heartbeat failed");
        assert_eq!(app.runtime_warnings.len(), 1);
    }

    #[test]
    fn notice_text_prefers_settled_startup_problems_over_raw_launch_warnings() {
        let mut app = test_app();
        app.launch_warnings
            .push("Skipped invalid config entry at providers.x: bad".to_owned());
        app.startup_problems = Some(
            "Warning: Skipped invalid config entry at providers.x: bad\nMCP server docs: spawn failed"
                .to_owned(),
        );
        app.push_runtime_warning("Session lease heartbeat failed");
        assert_eq!(
            app.notice_text().as_deref(),
            Some(
                "Warning: Skipped invalid config entry at providers.x: bad\nMCP server docs: spawn failed\n\nWarning: Session lease heartbeat failed"
            )
        );
    }

    #[test]
    fn configuration_reason_prefers_recorded_error_and_falls_back() {
        let mut app = test_app();
        assert!(app.config_ready);
        assert_eq!(
            app.configuration_reason(),
            crate::app::copy::CONFIGURATION_FALLBACK_REASON
        );
        app.record_config_problem("bad providers.json");
        assert!(!app.config_ready);
        assert_eq!(app.configuration_reason(), "bad providers.json");
    }

    #[test]
    fn copy_notice_uses_independent_timer_and_respects_status_writes() {
        let mut status = RuntimeStatus::default();
        status.set("Thinking…", None);
        status.notice_until = Some(Instant::now() + Duration::from_secs(10));
        status.show_copy_notice(crate::app::copy::COPYING);
        assert_eq!(
            status.copy_notice.as_deref(),
            Some(crate::app::copy::COPYING)
        );
        assert!(status.copy_notice_until.is_some());
        assert!(status.notice_until.is_none());

        status.set("Running tool…", None);
        assert_eq!(
            status.copy_notice.as_deref(),
            Some(crate::app::copy::COPYING)
        );

        status.notice("Saved");
        assert!(status.copy_notice.is_none());
        assert!(status.copy_notice_until.is_none());

        status.show_copy_notice(crate::app::copy::COPIED);
        status.copy_notice_until = Some(Instant::now() - Duration::from_millis(1));
        assert!(status.expire_copy_notice());
        assert!(status.copy_notice.is_none());
        assert_eq!(status.text, "Saved");

        status.warning("Copy failed");
        status.show_copy_notice(crate::app::copy::COPYING);
        status.clear();
        assert!(status.copy_notice.is_none());
        assert!(status.copy_notice_until.is_none());
    }

    #[test]
    fn start_next_queued_moves_head_with_images_and_guards_pending_prompt() {
        let mut app = test_app();
        let image = crate::app::paste::pending_image(
            "queued.png",
            moros_core::session::SessionImageInput {
                media_type: moros_core::events::ImageMediaType::Png,
                data: "QkJCQg==".to_owned(),
                width: 2,
                height: 2,
                source_url: None,
            },
        );
        app.queued.push(QueuedMessage {
            text: "first".to_owned(),
            images: vec![image],
        });
        app.queued.push(QueuedMessage {
            text: "second".to_owned(),
            images: Vec::new(),
        });
        assert!(app.start_next_queued());
        assert_eq!(app.pending_prompt.as_deref(), Some("first"));
        assert_eq!(app.pending_turn_images.len(), 1);
        assert_eq!(app.pending_turn_images[0].data, "QkJCQg==");
        assert_eq!(app.queued.len(), 1);
        assert_eq!(app.queued[0].text, "second");

        assert!(!app.start_next_queued());
        assert_eq!(app.pending_prompt.as_deref(), Some("first"));
        assert_eq!(app.queued.len(), 1);

        let mut empty = test_app();
        assert!(!empty.start_next_queued());
        assert!(empty.pending_prompt.is_none());
    }

    #[test]
    fn queue_approval_prompt_clears_draft_and_keeps_undo_snapshot() {
        let mut app = test_app();
        app.set_input("draft before approval", 7);
        app.queue_approval_prompt("implement the approved plan".to_owned());
        assert_eq!(app.input.text, "");
        assert_eq!(app.input.cursor, 0);
        assert_eq!(
            app.pending_prompt.as_deref(),
            Some("implement the approved plan")
        );
        assert!(app.undo_input());
        assert_eq!(app.input.text, "draft before approval");
        assert_eq!(app.input.cursor, 7);
    }

    #[test]
    fn start_turn_without_history_skips_history_while_start_turn_records() {
        let mut app = test_app();
        app.input.record_history("/plan fix tests");
        let before = app.input.history.clone();
        app.start_turn_without_history("fix tests".to_owned());
        assert!(app.has_input);
        assert_eq!(app.input.history, before);
        assert_eq!(
            app.turns.last().map(|turn| turn.prompt.as_str()),
            Some("fix tests")
        );
        assert_eq!(
            app.turns.last().map(|turn| turn.outcome),
            Some(crate::app::transcript::TurnOutcome::Running)
        );

        let mut typed = test_app();
        typed.start_turn("typed prompt".to_owned());
        assert_eq!(
            typed.input.history.last().map(String::as_str),
            Some("typed prompt")
        );
    }

    #[test]
    fn command_turns_and_notes_keep_transcript_visible_with_empty_input() {
        let mut app = test_app();
        app.append_command_turn("/model", vec![TranscriptLine::Plain("m".to_owned())]);
        assert!(
            app.has_input,
            "command reply must not disappear with empty input"
        );
        assert!(app.input.text.is_empty());

        let mut noted = test_app();
        noted.push_note(
            "Undid previous step",
            crate::app::transcript::NoteKind::Info,
        );
        assert!(
            noted.has_input,
            "standalone note turn must keep transcript shown"
        );
    }
}
