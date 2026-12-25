//! 页脚渲染，逐行对应 `app/widget/footer.ts`。

use crate::kit::input::{
    InputLineView, input_metrics, input_row_spans, move_input_row as kit_move_input_row,
};
use crate::kit::statusbar::{StatusBarProps, StatusTone as BarTone, status_bar_line};
use crate::render::copy::queue_more;
use crate::render::format::{format_compact_tokens, format_duration};
use crate::render::markers::decorate_input_body;
use crate::term::text::{display_width, graphemes, truncate_to_width};
use crate::term::theme::{
    ACCENT, BORDER, ERROR, PATH, RESET, TEXT_SECONDARY, TEXT_SUBTLE, WARNING,
};

pub const QUEUE_MAX_VISIBLE: usize = 3;
pub const QUEUE_PREFIX: &str = " ↳ ";
const INFO_RIGHT_MARGIN: usize = 2;
const BADGE_INNER_GAP: usize = 2;
const BADGE_GAP: usize = 2;
/// 右对齐 chips 之外为左侧项目/模型信息保留的最小列宽（对齐 Grok `LOCATION_FLOOR`）。
const INFO_LEFT_FLOOR: usize = 24;
/// 悬停链接 chip 至少需要的列宽；不足时不显示。
const LINK_MIN_WIDTH: usize = 12;
const CHIP_SEPARATOR: &str = " │ ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeTone {
    Warning,
    Error,
    Notice,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub symbol: String,
    pub text: String,
    #[serde(default)]
    pub phase_ms: Option<f64>,
    #[serde(default)]
    pub elapsed_ms: Option<f64>,
    #[serde(default)]
    pub tokens: Option<f64>,
    #[serde(default)]
    pub sweep: Option<f64>,
    #[serde(default)]
    pub tone: Option<RuntimeTone>,
    /// 短提示（toast）右对齐显示，保持 2 列右边距；默认 false 保持旧 oracle 左对齐。
    #[serde(default, skip_serializing_if = "is_false")]
    pub right_align: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FooterChipKind {
    Link,
    Queue,
    Tasks,
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChipTone {
    #[default]
    Muted,
    Accent,
    Warning,
    Error,
    Link,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FooterChip {
    pub kind: FooterChipKind,
    pub text: String,
    #[serde(default)]
    pub tone: ChipTone,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FooterInfo {
    pub project: String,
    #[serde(default)]
    pub branch: Option<String>,
    pub model: String,
    pub effort: String,
    pub context_used: f64,
    #[serde(default)]
    pub context_window: Option<f64>,
    pub cache_hit_rate: f64,
    #[serde(default)]
    pub approval: Option<String>,
    #[serde(default)]
    pub plan_mode: bool,
    #[serde(default)]
    pub spec: Option<String>,
    /// 状态栏动态 chips；旧 oracle/fixture 不传时为 None，保持旧版 info 行布局输出不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chips: Option<Vec<FooterChip>>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FooterLayout {
    #[serde(default)]
    pub leading_gap: Option<bool>,
    #[serde(default)]
    pub show_status: Option<bool>,
    /// 独立 Turn 状态行（运行/Review 时显示）；None 时不占高度。
    #[serde(default)]
    pub turn_status: Option<String>,
    /// 输入框上方 Banner 行（模式切换 / ephemeral tip）；None 时不占高度。
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub cursor: Option<usize>,
    #[serde(default)]
    pub command_length: usize,
    #[serde(default)]
    pub queued: Vec<String>,
}

pub fn queue_height(count: usize) -> usize {
    if count == 0 {
        0
    } else {
        count.min(QUEUE_MAX_VISIBLE) + usize::from(count > QUEUE_MAX_VISIBLE)
    }
}

pub fn move_input_row(input: &str, cursor: usize, delta: isize, width: usize) -> Option<usize> {
    kit_move_input_row(input, cursor, delta, width)
}

pub fn input_view_lines(
    input: &str,
    width: usize,
    cursor: usize,
    command_length: usize,
) -> Vec<InputLineView> {
    input_metrics(input, cursor, width, command_length, None).lines
}

pub fn input_row_spans_of(input: &str, width: usize) -> Vec<crate::kit::input::InputRowSpan> {
    input_row_spans(input, width)
}

pub fn render_footer(
    width: usize,
    input: &str,
    focused: bool,
    status: Option<&RuntimeStatus>,
    info: Option<&FooterInfo>,
    layout: &FooterLayout,
) -> Vec<String> {
    let columns = width;
    let cursor = layout.cursor.unwrap_or_else(|| input.chars().count());
    let view = input_metrics(input, cursor, columns, layout.command_length, None);
    let mut lines = Vec::new();
    let frame = frame_color(focused, info.and_then(|i| i.approval.as_deref()));
    if layout.leading_gap != Some(false) {
        lines.push(String::new());
    }
    if layout.show_status != Some(false) {
        lines.push(status_line(columns, status));
        lines.extend(queue_lines(columns, &layout.queued));
    }
    if let Some(turn_status) = layout.turn_status.as_deref() {
        lines.push(turn_status.to_owned());
    }
    if let Some(banner) = layout.banner.as_deref() {
        lines.push(banner.to_owned());
    }
    lines.push(colored(&"─".repeat(columns), frame));
    for line in &view.lines {
        lines.push(format!(
            "{}{}",
            colored(&line.prefix, frame),
            command_text(line, frame)
        ));
    }
    lines.push(colored(&"─".repeat(columns), frame));
    lines.push(info_line(columns, info));
    lines
}

fn queue_lines(width: usize, queued: &[String]) -> Vec<String> {
    if queued.is_empty() {
        return Vec::new();
    }
    let prefix_width = display_width(QUEUE_PREFIX);
    let text_width = width.saturating_sub(prefix_width + 1).max(1);
    let mut lines: Vec<String> = queued
        .iter()
        .take(QUEUE_MAX_VISIBLE)
        .map(|text| {
            format!(
                "{TEXT_SUBTLE}{QUEUE_PREFIX}{}{RESET}",
                truncate_to_width(&one_line(text), text_width)
            )
        })
        .collect();
    let hidden = queued.len().saturating_sub(QUEUE_MAX_VISIBLE);
    if hidden > 0 {
        lines.push(format!(
            "{TEXT_SUBTLE}{}{}{RESET}",
            " ".repeat(prefix_width),
            queue_more(hidden)
        ));
    }
    lines
}

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out.trim().to_owned()
}

fn command_text(line: &InputLineView, color: &str) -> String {
    let end = line.command_end;
    if end == 0 {
        return decorated(&line.text);
    }
    let chars = graphemes(&line.text);
    if end >= chars.len() {
        return format!("{color}{}{RESET}", line.text);
    }
    let head = chars[..end].join("");
    let rest = chars[end..].join("");
    format!("{color}{head}{RESET}{}", decorated(&rest))
}

fn decorated(text: &str) -> String {
    decorate_input_body(text)
}

fn info_line(width: usize, info: Option<&FooterInfo>) -> String {
    let Some(info) = info else {
        return String::new();
    };
    match &info.chips {
        None => legacy_info_line(width, info),
        Some(chips) => info_line_with_chips(width, info, chips),
    }
}

fn info_badges(info: &FooterInfo) -> Vec<(String, &'static str)> {
    let mut badges: Vec<(String, &'static str)> = Vec::new();
    if info.plan_mode {
        badges.push(("PLAN".to_owned(), PATH));
    }
    if info.spec.is_some() {
        badges.push(("SPEC".to_owned(), PATH));
    }
    if let Some(approval) = &info.approval {
        let color = match approval.as_str() {
            "auto" => WARNING,
            "yolo" => ERROR,
            _ => ACCENT,
        };
        badges.push((approval.to_uppercase(), color));
    }
    badges
}

fn fit_badges(width: usize, info: &FooterInfo) -> (Vec<(String, &'static str)>, usize) {
    let mut shown = info_badges(info);
    let mut badge_width = badges_width(&shown);
    if badge_width > 0
        && (width as isize - INFO_RIGHT_MARGIN as isize - badge_width as isize) < 1
        && shown.len() > 1
    {
        shown.retain(|(text, _)| text == "PLAN" || text == "SPEC");
        badge_width = badges_width(&shown);
    }
    let show_badges = !shown.is_empty()
        && (width as isize - INFO_RIGHT_MARGIN as isize - badge_width as isize) >= 1;
    if !show_badges {
        shown.clear();
        return (shown, 0);
    }
    (shown, badge_width)
}

/// 旧版（未启用 chips）info 行：保持与 oracle fixture 完全一致的布局与输出。
fn legacy_info_line(width: usize, info: &FooterInfo) -> String {
    let (shown, badge_width) = fit_badges(width, info);
    let show_badges = !shown.is_empty();
    let badge_column =
        (width as isize - INFO_RIGHT_MARGIN as isize - badge_width as isize).max(0) as usize;
    let available = width.saturating_sub(
        INFO_RIGHT_MARGIN
            + if show_badges {
                badge_width + BADGE_GAP
            } else {
                0
            },
    );

    let location = match &info.branch {
        None => format!("📁 {}", info.project),
        Some(branch) => format!("📁 {} · 🌿 {branch}", info.project),
    };
    let model = format!("🤖 {} · 🧠 {}", info.model, info.effort);
    let context = format!(
        "📊 {}",
        format_context(info.context_used, info.context_window)
    );
    let cache = format!("⚡ {}%", js_round(info.cache_hit_rate * 100.0) as i64);

    let mut text = String::new();
    let groups: [&[&str]; 4] = [
        &[
            location.as_str(),
            model.as_str(),
            context.as_str(),
            cache.as_str(),
        ],
        &[model.as_str(), context.as_str(), cache.as_str()],
        &[context.as_str(), cache.as_str()],
        &[context.as_str()],
    ];
    for group in groups {
        let candidate = group.join(" | ");
        if display_width(&candidate) <= available {
            text = candidate;
            break;
        }
    }
    if text.is_empty() && available > 0 {
        text = truncate_to_width(&context, available).trim_end().to_owned();
    }

    let body = if text.is_empty() {
        String::new()
    } else {
        format!("{TEXT_SECONDARY}{text}{RESET}")
    };
    if !show_badges {
        return body;
    }
    let gap = badge_column.saturating_sub(display_width(&text)).max(1);
    let styled = shown
        .iter()
        .map(|(t, c)| format!("{c}{t}{RESET}"))
        .collect::<Vec<_>>()
        .join(&" ".repeat(BADGE_INNER_GAP));
    format!("{body}{}{styled}", " ".repeat(gap))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChipSlot {
    Link,
    Queue,
    Tasks,
    Mcp,
}

impl ChipSlot {
    fn display_rank(self) -> u8 {
        match self {
            Self::Link => 0,
            Self::Queue => 1,
            Self::Tasks => 2,
            Self::Mcp => 3,
        }
    }
}

#[derive(Debug, Clone)]
struct RenderChip {
    slot: ChipSlot,
    text: String,
    tone: ChipTone,
}

fn chip_color(tone: ChipTone) -> &'static str {
    match tone {
        ChipTone::Muted => TEXT_SECONDARY,
        ChipTone::Accent => ACCENT,
        ChipTone::Warning => WARNING,
        ChipTone::Error => ERROR,
        ChipTone::Link => PATH,
    }
}

fn context_chip_tone(used: f64, total: Option<f64>) -> ChipTone {
    let Some(total) = total.filter(|total| *total > 0.0) else {
        return ChipTone::Muted;
    };
    let percent = used / total * 100.0;
    if percent >= 95.0 {
        ChipTone::Error
    } else if percent >= 80.0 {
        ChipTone::Warning
    } else {
        ChipTone::Muted
    }
}

fn chips_plain_width(chips: &[RenderChip]) -> usize {
    let items: usize = chips.iter().map(|chip| display_width(&chip.text)).sum();
    let separators = chips.len().saturating_sub(1) * display_width(CHIP_SEPARATOR);
    items + separators
}

/// 启用 chips 后的 info 行：左侧项目/模型/上下文/缓存，右侧右对齐动态 chips + badges。
/// 上下文沿用旧版左侧信息组与降级顺序，不参与右侧 chips；右侧 chips 仅包含悬停链接、
/// 队列、后台任务与 MCP，之间用 ` │ ` 分隔。悬停链接按 Grok 规则以剩余预算前置并截断，
/// 为左侧信息保留 `INFO_LEFT_FLOOR`。
fn info_line_with_chips(width: usize, info: &FooterInfo, chips: &[FooterChip]) -> String {
    let (shown, badge_width) = fit_badges(width, info);
    let show_badges = !shown.is_empty();
    let right_edge = width.saturating_sub(INFO_RIGHT_MARGIN);
    let badge_column = right_edge.saturating_sub(badge_width);
    let right_before_badges = if show_badges {
        badge_column.saturating_sub(BADGE_GAP)
    } else {
        right_edge
    };
    let chip_budget = right_before_badges.saturating_sub(INFO_LEFT_FLOOR);
    let separator_width = display_width(CHIP_SEPARATOR);

    let context_text = format!(
        "📊 {}",
        format_context(info.context_used, info.context_window)
    );
    let context_tone = context_chip_tone(info.context_used, info.context_window);
    let context_color = chip_color(context_tone);
    let find_chip = |kind: FooterChipKind| chips.iter().find(|chip| chip.kind == kind);

    // 按优先级装填右侧 chips：queue > tasks > MCP。
    let mut candidates: Vec<RenderChip> = Vec::new();
    for (kind, slot) in [
        (FooterChipKind::Queue, ChipSlot::Queue),
        (FooterChipKind::Tasks, ChipSlot::Tasks),
        (FooterChipKind::Mcp, ChipSlot::Mcp),
    ] {
        if let Some(chip) = find_chip(kind) {
            candidates.push(RenderChip {
                slot,
                text: chip.text.clone(),
                tone: chip.tone,
            });
        }
    }

    let mut selected: Vec<RenderChip> = Vec::new();
    let mut selected_width = 0usize;
    for chip in candidates {
        let chip_width = display_width(&chip.text);
        let needed = if selected.is_empty() {
            chip_width
        } else {
            separator_width + chip_width
        };
        if selected_width + needed <= chip_budget {
            selected_width += needed;
            selected.push(chip);
        }
    }
    selected.sort_by_key(|chip| chip.slot.display_rank());

    // 与 Grok `push_front("link_url")` 对齐：先扣掉已有 chips 与分隔符，再扣左侧地板；
    // 低于 LINK_MIN_WIDTH 则不显示，显示时按最大宽度截断 URL。
    let mut all_chips: Vec<RenderChip> = Vec::new();
    if let Some(link) = find_chip(FooterChipKind::Link) {
        let base_separator = if selected.is_empty() {
            0
        } else {
            separator_width
        };
        let room_for_front = right_before_badges.saturating_sub(selected_width + base_separator);
        let max_len = room_for_front.saturating_sub(INFO_LEFT_FLOOR);
        if max_len >= LINK_MIN_WIDTH {
            let text = truncate_to_width(&link.text, max_len).trim_end().to_owned();
            if display_width(&text) >= LINK_MIN_WIDTH {
                all_chips.push(RenderChip {
                    slot: ChipSlot::Link,
                    text,
                    tone: link.tone,
                });
            }
        }
    }
    all_chips.extend(selected);

    let chips_width = chips_plain_width(&all_chips);
    let total_right_width = chips_width
        + if show_badges && chips_width > 0 {
            BADGE_GAP
        } else {
            0
        }
        + badge_width;
    let right_start = right_edge.saturating_sub(total_right_width);
    let left_budget = right_start.saturating_sub(if total_right_width > 0 { BADGE_GAP } else { 0 });

    let location = match &info.branch {
        None => format!("📁 {}", info.project),
        Some(branch) => format!("📁 {} · 🌿 {branch}", info.project),
    };
    let model = format!("🤖 {} · 🧠 {}", info.model, info.effort);
    let cache = format!("⚡ {}%", js_round(info.cache_hit_rate * 100.0) as i64);
    let context = context_text.as_str();

    let all = [location.as_str(), model.as_str(), context, cache.as_str()];
    let model_context_cache = [model.as_str(), context, cache.as_str()];
    let context_cache = [context, cache.as_str()];
    let context_only = [context];
    let groups: [&[&str]; 4] = [&all, &model_context_cache, &context_cache, &context_only];

    let mut out = String::new();
    let mut text_width = 0usize;
    let mut picked = None;
    for group in groups {
        if display_width(&group.join(" | ")) <= left_budget {
            picked = Some(group);
            break;
        }
    }
    if let Some(group) = picked {
        for (i, part) in group.iter().enumerate() {
            if i > 0 {
                out.push_str(&format!("{TEXT_SECONDARY} | {RESET}"));
            }
            let color = if *part == context {
                context_color
            } else {
                TEXT_SECONDARY
            };
            out.push_str(&format!("{color}{part}{RESET}"));
        }
        text_width = display_width(&group.join(" | "));
    } else if left_budget > 0 {
        let truncated = truncate_to_width(&context_text, left_budget)
            .trim_end()
            .to_owned();
        text_width = display_width(&truncated);
        out.push_str(&format!("{context_color}{truncated}{RESET}"));
    }

    if total_right_width == 0 {
        return out;
    }
    out.push_str(&" ".repeat(right_start.saturating_sub(text_width)));
    if chips_width > 0 {
        let separator = format!("{TEXT_SUBTLE}{CHIP_SEPARATOR}{RESET}");
        let styled = all_chips
            .iter()
            .map(|chip| format!("{}{}{RESET}", chip_color(chip.tone), chip.text))
            .collect::<Vec<_>>()
            .join(&separator);
        out.push_str(&styled);
    }
    if show_badges {
        if chips_width > 0 {
            out.push_str(&" ".repeat(BADGE_GAP));
        }
        let styled = shown
            .iter()
            .map(|(t, c)| format!("{c}{t}{RESET}"))
            .collect::<Vec<_>>()
            .join(&" ".repeat(BADGE_INNER_GAP));
        out.push_str(&styled);
    }
    out
}

fn badges_width(badges: &[(String, &str)]) -> usize {
    badges.iter().map(|(t, _)| display_width(t)).sum::<usize>()
        + if badges.is_empty() {
            0
        } else {
            (badges.len() - 1) * BADGE_INNER_GAP
        }
}

fn format_context(used: f64, total: Option<f64>) -> String {
    let current = format_compact_tokens(used);
    match total {
        None => current,
        Some(t) => format!("{current} / {}", format_compact_tokens(t)),
    }
}

fn status_line(width: usize, status: Option<&RuntimeStatus>) -> String {
    let Some(status) = status else {
        return String::new();
    };
    if status.right_align {
        return right_aligned_notice_line(width, status);
    }
    let tokens = status
        .tokens
        .map(|t| format!("⇣{}", format_compact_tokens(t)));
    let tone = match status.tone {
        None => None,
        Some(RuntimeTone::Warning) => Some(BarTone::Warning),
        Some(RuntimeTone::Error) => Some(BarTone::Error),
        Some(RuntimeTone::Notice) => Some(BarTone::Notice),
    };
    let props = StatusBarProps {
        symbol: status.symbol.clone(),
        text: status.text.clone(),
        phase: status.phase_ms.map(format_duration),
        elapsed: status.elapsed_ms.map(format_duration),
        tokens,
        tone,
        sweep: status.sweep,
    };
    status_bar_line(&props, width)
}

fn right_aligned_notice_line(width: usize, status: &RuntimeStatus) -> String {
    let status_width = width.saturating_sub(INFO_RIGHT_MARGIN);
    let trailing = width.saturating_sub(status_width);
    let text = truncate_to_width(&format!(" {} {}", status.symbol, status.text), status_width);
    let pad = status_width.saturating_sub(display_width(&text));
    let color = match status.tone {
        Some(RuntimeTone::Warning) => WARNING,
        Some(RuntimeTone::Error) => ERROR,
        _ => TEXT_SECONDARY,
    };
    format!(
        "{}{color}{text}{RESET}{}",
        " ".repeat(pad),
        " ".repeat(trailing)
    )
}

fn colored(text: &str, color: &str) -> String {
    format!("{color}{text}{RESET}")
}

fn frame_color(focused: bool, approval: Option<&str>) -> &'static str {
    if !focused {
        return BORDER;
    }
    match approval {
        Some("auto") => WARNING,
        Some("yolo") => ERROR,
        _ => ACCENT,
    }
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::transcript::selection::strip_terminal_styles;

    fn info(chips: Option<Vec<FooterChip>>) -> FooterInfo {
        FooterInfo {
            project: "Moros".to_owned(),
            branch: Some("main".to_owned()),
            model: "gpt-5".to_owned(),
            effort: "high".to_owned(),
            context_used: 12_000.0,
            context_window: Some(128_000.0),
            cache_hit_rate: 0.98,
            approval: Some("ask".to_owned()),
            plan_mode: false,
            spec: None,
            chips,
        }
    }

    fn chip(kind: FooterChipKind, text: &str, tone: ChipTone) -> FooterChip {
        FooterChip {
            kind,
            text: text.to_owned(),
            tone,
        }
    }

    fn plain_info_line(width: usize, info: &FooterInfo) -> String {
        strip_terminal_styles(&info_line(width, Some(info)))
    }

    #[test]
    fn right_aligned_status_keeps_right_margin_and_tone() {
        let status = RuntimeStatus {
            symbol: "·".to_owned(),
            text: "Copied!".to_owned(),
            phase_ms: None,
            elapsed_ms: None,
            tokens: None,
            sweep: None,
            tone: Some(RuntimeTone::Notice),
            right_align: true,
        };
        let line = status_line(40, Some(&status));
        let plain = strip_terminal_styles(&line);
        assert_eq!(display_width(&plain), 40);
        assert!(plain.ends_with("· Copied!  "), "{plain:?}");
        assert!(line.contains(TEXT_SECONDARY) && line.contains(RESET));

        let error = RuntimeStatus {
            tone: Some(RuntimeTone::Error),
            text: "x".repeat(80),
            ..status
        };
        let raw = status_line(20, Some(&error));
        let plain = strip_terminal_styles(&raw);
        assert_eq!(display_width(&plain), 20);
        assert!(raw.contains(ERROR));
    }

    #[test]
    fn chips_line_keeps_context_on_left_and_orders_status_before_badges() {
        let info = info(Some(vec![
            chip(FooterChipKind::Mcp, "MCP 2/3", ChipTone::Warning),
            chip(FooterChipKind::Queue, "2 queued", ChipTone::Accent),
            chip(FooterChipKind::Tasks, "◆ 1 task", ChipTone::Accent),
        ]));
        let line = plain_info_line(140, &info);
        assert!(line.contains("2 queued"));
        assert!(line.contains("◆ 1 task"));
        assert!(line.contains("MCP 2/3"));
        assert!(line.contains("📊 12K / 128K"));
        assert!(line.contains("📊 12K / 128K | ⚡ 98%"));
        assert!(line.contains(" │ "));
        let context = line.find("📊 12K / 128K").unwrap();
        let queue = line.find("2 queued").unwrap();
        let tasks = line.find("◆ 1 task").unwrap();
        let mcp = line.find("MCP 2/3").unwrap();
        let badge = line.find("ASK").unwrap();
        assert!(context < queue && queue < tasks && tasks < mcp && mcp < badge);
        assert!(line.ends_with("ASK"));
        assert!(display_width(&line) <= 140);
    }

    #[test]
    fn context_escalates_tone_at_thresholds() {
        let mut info = info(Some(Vec::new()));
        let raw = info_line(100, Some(&info));
        assert!(!raw.contains(WARNING) && !raw.contains(ERROR));

        info.context_used = 80.0;
        info.context_window = Some(100.0);
        let raw = info_line(100, Some(&info));
        assert!(raw.contains(WARNING));
        assert!(!raw.contains(ERROR));

        info.context_used = 95.0;
        let raw = info_line(100, Some(&info));
        assert!(raw.contains(ERROR));
    }

    #[test]
    fn link_chip_is_prepended_to_chips_and_truncated_with_floor() {
        let info = info(Some(vec![
            chip(
                FooterChipKind::Link,
                "↗ https://example.com/very/long/path/that/keeps/going/forever",
                ChipTone::Link,
            ),
            chip(FooterChipKind::Queue, "1 queued", ChipTone::Accent),
        ]));
        let line = plain_info_line(96, &info);
        assert!(line.contains("↗ https://"));
        assert!(line.contains("1 queued"));
        assert!(line.contains("📊 12K / 128K"));
        assert!(line.find('↗').unwrap() < line.find("1 queued").unwrap());
        assert!(display_width(&line) <= 96);

        let narrow = plain_info_line(48, &info);
        assert!(
            !narrow.contains('↗'),
            "link must drop below LINK_MIN: {narrow}"
        );
        assert!(display_width(&narrow) <= 48);
    }

    #[test]
    fn narrow_width_drops_lower_priority_chips_and_keeps_context_on_left() {
        let info = info(Some(vec![
            chip(FooterChipKind::Mcp, "MCP 2/3", ChipTone::Warning),
            chip(FooterChipKind::Queue, "2 queued", ChipTone::Accent),
            chip(FooterChipKind::Tasks, "◆ 1 task", ChipTone::Accent),
        ]));
        let line = plain_info_line(64, &info);
        let context = line.find("📊 12K / 128K").unwrap();
        let queue = line.find("2 queued").unwrap();
        assert!(
            context < queue,
            "context stays left of right-aligned chips: {line}"
        );
        assert!(display_width(&line) <= 64);

        let narrow = plain_info_line(40, &info);
        assert!(narrow.contains("📊 12K / 128K"));
        assert!(!narrow.contains("MCP 2/3"));
        assert!(!narrow.contains("◆ 1 task"));
        assert!(display_width(&narrow) <= 40);
    }

    #[test]
    fn legacy_none_chips_path_keeps_old_layout() {
        let mut info = info(None);
        let legacy = info_line(100, Some(&info));
        assert!(!legacy.contains(" │ "));
        assert!(strip_terminal_styles(&legacy).contains("📁 Moros · 🌿 main | 🤖 gpt-5 · 🧠 high"));
        info.chips = Some(Vec::new());
        let next = strip_terminal_styles(&info_line(100, Some(&info)));
        assert!(next.contains("📊 12K / 128K | ⚡ 98%"));
        assert_eq!(next.matches("📊").count(), 1);
        assert!(next.ends_with("ASK"));
    }

    #[test]
    fn chips_line_never_exceeds_width() {
        let mut info = info(Some(vec![
            chip(
                FooterChipKind::Link,
                "↗ https://example.com/a/very/long/link/path/for/testing/widths",
                ChipTone::Link,
            ),
            chip(FooterChipKind::Queue, "3 queued", ChipTone::Accent),
            chip(FooterChipKind::Tasks, "◆ 12 tasks", ChipTone::Accent),
            chip(FooterChipKind::Mcp, "MCP 9/10", ChipTone::Warning),
        ]));
        info.plan_mode = true;
        info.spec = Some("spec".to_owned());
        for width in 16..=140 {
            let line = info_line(width, Some(&info));
            let plain = strip_terminal_styles(&line);
            assert!(
                display_width(&plain) <= width,
                "width {width} overflowed: {plain:?} ({})",
                display_width(&plain)
            );
        }
    }
}
