//! 横向色带排版，逐行对应 `kit/band.ts`。

use crate::term::text::{character_width, display_width, graphemes, truncate_to_width, wrap_text};
use crate::term::theme::{DETAIL_BG, RESET};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColoredSegment {
    pub text: String,
    pub color: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BandGeometry {
    pub width: usize,
    pub start: usize,
    pub right_padding: usize,
    pub min_content: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct HangingOptions<'a> {
    pub background: &'a str,
    pub gutter_color: &'a str,
    pub marker_color: &'a str,
}

pub fn band_blank_line(width: usize, start: usize) -> String {
    let left = start.min(width);
    format!(
        "{}{}{}",
        " ".repeat(left),
        DETAIL_BG,
        " ".repeat(width - left)
    ) + RESET
}

pub fn banded_lines(
    text: &str,
    geometry: BandGeometry,
    color: &str,
    background: &str,
) -> Vec<String> {
    let BandGeometry {
        width,
        start,
        right_padding,
        min_content,
    } = geometry;
    let left = start.min(width);
    let content_end = (width.saturating_sub(right_padding)).max(left);
    let lead = " ".repeat(left);
    let inner_width = content_end.saturating_sub(left);
    let inside_width = usize::from(inner_width > min_content);
    let inside = " ".repeat(inside_width);
    let lines = wrap_text(text, inner_width.saturating_sub(inside_width));

    lines
        .into_iter()
        .map(|line| {
            let content = format!("{inside}{line}");
            let visible = truncate_to_width(&content, inner_width);
            let paint = if visible.trim().is_empty() { "" } else { color };
            let padding = " ".repeat(width.saturating_sub(left + display_width(&visible)));
            format!("{lead}{background}{paint}{visible}{padding}{RESET}")
        })
        .collect()
}

pub fn hanging_lines(
    gutter: &str,
    marker: &str,
    segments: &[ColoredSegment],
    geometry: BandGeometry,
    options: HangingOptions<'_>,
) -> Vec<String> {
    let BandGeometry {
        width,
        start,
        right_padding,
        min_content,
    } = geometry;
    let left = start.min(width);
    let content_end = (width.saturating_sub(right_padding)).max(left);
    let lead = " ".repeat(left);
    let inner_width = content_end.saturating_sub(left);

    let min_body = min_content.min(inner_width);
    let mut head = String::new();
    let mut head_width = 0usize;
    let mut append = |text: &str, color: Option<&str>| {
        if text.is_empty() {
            return;
        }
        let room = inner_width.saturating_sub(min_body + head_width);
        if room == 0 {
            return;
        }
        let visible = truncate_to_width(text, room);
        if visible.is_empty() {
            return;
        }
        match color {
            Some(c) => {
                head.push_str(c);
                head.push_str(&visible);
            }
            None => head.push_str(&visible),
        }
        head_width += display_width(&visible);
    };
    append(" ", None);
    append(gutter, Some(options.gutter_color));
    append(marker, Some(options.marker_color));

    let available = inner_width.saturating_sub(head_width).max(1);
    let wrapped = wrap_segments(segments, available);
    let continuation = " ".repeat(head_width);

    wrapped
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let prefix = if index == 0 {
                head.as_str()
            } else {
                continuation.as_str()
            };
            let (body_text, body_width) = paint_segments(prefix, head_width, &line, inner_width);
            let padding = " ".repeat(width.saturating_sub(left + body_width));
            format!("{lead}{}{}{padding}{RESET}", options.background, body_text)
        })
        .collect()
}

pub fn wrap_segments(segments: &[ColoredSegment], limit: usize) -> Vec<Vec<ColoredSegment>> {
    if limit == 0 {
        return vec![Vec::new()];
    }
    let mut lines: Vec<Vec<ColoredSegment>> = vec![Vec::new()];
    let mut used = 0usize;
    for segment in segments {
        for g in graphemes(&segment.text) {
            let w = character_width(g);
            if used + w > limit && used > 0 {
                lines.push(Vec::new());
                used = 0;
            }
            append_colored(lines.last_mut().unwrap(), g, &segment.color);
            used += w;
        }
    }
    lines
}

fn append_colored(line: &mut Vec<ColoredSegment>, text: &str, color: &str) {
    if let Some(last) = line.last_mut()
        && last.color == color
    {
        last.text.push_str(text);
        return;
    }
    line.push(ColoredSegment {
        text: text.to_owned(),
        color: color.to_owned(),
    });
}

pub fn paint_segments(
    prefix: &str,
    prefix_width: usize,
    segments: &[ColoredSegment],
    limit: usize,
) -> (String, usize) {
    let mut remaining = limit.saturating_sub(prefix_width);
    let mut out = String::from(prefix);
    let mut width = prefix_width;
    for segment in segments {
        if remaining == 0 {
            break;
        }
        let visible = truncate_to_width(&segment.text, remaining);
        if visible.is_empty() {
            continue;
        }
        let w = display_width(&visible);
        out.push_str(&segment.color);
        out.push_str(&visible);
        width += w;
        remaining = remaining.saturating_sub(w);
    }
    (out, width)
}
