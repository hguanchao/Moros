//! 工具详情色带排版，逐行对应 `app/transcript/detail.ts`。

use regex::Regex;
use std::sync::OnceLock;

use crate::kit::band::{
    BandGeometry, ColoredSegment, band_blank_line as kit_band_blank_line,
    banded_lines as kit_banded_lines, hanging_lines,
};
use crate::render::copy::hidden_lines;
use crate::render::markdown::{SyntaxSegment, diff_lines, highlight_code, syntax_color};
use crate::render::transcript::{
    DETAIL_BAND_LEFT, DETAIL_BAND_MAX_LINES, DETAIL_RIGHT_PADDING, MIN_DETAIL_CONTENT, TAB_STOP,
    TranscriptTool,
};
use crate::term::text::{character_width, display_width, graphemes, strip_ansi};
use crate::term::theme::{DETAIL_BG, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_SUBTLE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultDetailKind {
    Text,
    File,
    Diff,
}

pub fn detail_kind_as_str(kind: ResultDetailKind) -> &'static str {
    match kind {
        ResultDetailKind::Text => "text",
        ResultDetailKind::File => "file",
        ResultDetailKind::Diff => "diff",
    }
}

pub fn detail_kind_from_str(s: &str) -> ResultDetailKind {
    match s {
        "file" => ResultDetailKind::File,
        "diff" => ResultDetailKind::Diff,
        _ => ResultDetailKind::Text,
    }
}

pub fn detail_band(tool: &TranscriptTool, base_indent: &str, width: usize) -> Vec<String> {
    let band_start = display_width(base_indent) + DETAIL_BAND_LEFT;
    let kind = tool.detail_kind.unwrap_or(ResultDetailKind::Text);
    let full = tool.full_detail.as_deref().unwrap_or("");
    let raw_rows: Vec<&str> = full.split('\n').collect();
    let rows = strip_trailing_blank(&raw_rows);
    let visible: Vec<String> = rows
        .iter()
        .take(DETAIL_BAND_MAX_LINES)
        .map(|row| strip_line_controls(&expand_tabs(&strip_ansi(row))))
        .collect();
    let geometry = band_geometry(width, band_start);
    let syntax = if kind == ResultDetailKind::File {
        file_syntax(&visible, &tool.detail)
    } else {
        None
    };

    let body: Vec<String> = if kind == ResultDetailKind::Diff {
        diff_lines(&visible, &tool.detail, geometry)
    } else {
        let mut out = Vec::new();
        for (index, line) in visible.iter().enumerate() {
            let syn = syntax
                .as_ref()
                .and_then(|s| s.get(index))
                .and_then(|x| x.as_ref());
            out.extend(detail_body_lines(
                line,
                kind,
                geometry,
                detail_color(kind),
                syn,
            ));
        }
        out
    };
    let hidden = rows.len().saturating_sub(visible.len());
    let mut out = vec![band_blank_line(width, band_start)];
    out.extend(body);
    if hidden != 0 {
        out.extend(banded_wrapped_lines(
            &hidden_lines(hidden, Some("Ctrl+G")),
            width,
            TEXT_SUBTLE,
            band_start,
            DETAIL_RIGHT_PADDING,
        ));
    }
    out.push(band_blank_line(width, band_start));
    out
}

fn band_geometry(width: usize, band_start: usize) -> BandGeometry {
    BandGeometry {
        width,
        start: band_start,
        right_padding: DETAIL_RIGHT_PADDING,
        min_content: MIN_DETAIL_CONTENT,
    }
}

pub fn strip_trailing_blank<'a>(rows: &[&'a str]) -> Vec<&'a str> {
    let mut end = rows.len();
    while end > 0 && rows[end - 1].trim().is_empty() {
        end -= 1;
    }
    rows[..end].to_vec()
}

pub fn expand_tabs(text: &str) -> String {
    let mut column = 0usize;
    let mut output = String::new();
    for ch in graphemes(text) {
        if ch == "\t" {
            let width = TAB_STOP - (column % TAB_STOP);
            output.push_str(&" ".repeat(width));
            column += width;
            continue;
        }
        output.push_str(ch);
        column += character_width(ch);
    }
    output
}

pub fn strip_line_controls(text: &str) -> String {
    text.chars()
        .filter(|c| (*c as u32) > 0x1f && (*c as u32) != 0x7f)
        .collect()
}

fn file_row_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\s*\d+\s+)(.*)$").unwrap())
}

fn file_slot_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*\d+\s+(.*)$").unwrap())
}

fn detail_body_lines(
    line: &str,
    kind: ResultDetailKind,
    geometry: BandGeometry,
    color: &str,
    syntax: Option<&Vec<SyntaxSegment>>,
) -> Vec<String> {
    if kind == ResultDetailKind::File
        && let Some(m) = file_row_regex().captures(line)
    {
        let gutter = m.get(1).map(|x| x.as_str()).unwrap_or("");
        let rest = m.get(2).map(|x| x.as_str()).unwrap_or("");
        let segments: Vec<ColoredSegment> = match syntax {
            None => vec![ColoredSegment {
                text: rest.to_string(),
                color: color.to_string(),
            }],
            Some(segs) => segs
                .iter()
                .map(|s| ColoredSegment {
                    text: s.text.clone(),
                    color: if s.token.is_some() {
                        syntax_color(s.token).to_string()
                    } else {
                        color.to_string()
                    },
                })
                .collect(),
        };
        return hanging_lines(
            gutter,
            "",
            &segments,
            geometry,
            crate::kit::band::HangingOptions {
                background: DETAIL_BG,
                gutter_color: TEXT_SUBTLE,
                marker_color: color,
            },
        );
    }
    banded_wrapped_lines(
        line,
        geometry.width,
        color,
        geometry.start,
        geometry.right_padding,
    )
}

fn file_syntax(rows: &[String], file_name: &str) -> Option<Vec<Option<Vec<SyntaxSegment>>>> {
    let mut code: Vec<String> = Vec::new();
    let mut slots: Vec<Option<usize>> = Vec::new();
    for row in rows {
        match file_slot_regex().captures(row) {
            None => slots.push(None),
            Some(m) => {
                slots.push(Some(code.len()));
                code.push(m.get(1).map(|x| x.as_str()).unwrap_or("").to_string());
            }
        }
    }
    if code.is_empty() {
        return None;
    }
    let parsed = highlight_code(&code.join("\n"), file_name)?;
    Some(
        slots
            .into_iter()
            .map(|s| s.and_then(|idx| parsed.get(idx).cloned()))
            .collect(),
    )
}

pub fn band_blank_line(width: usize, band_start: usize) -> String {
    kit_band_blank_line(width, band_start)
}

pub fn banded_wrapped_lines(
    text: &str,
    width: usize,
    color: &str,
    band_start: usize,
    right_padding: usize,
) -> Vec<String> {
    kit_banded_lines(
        text,
        BandGeometry {
            width,
            start: band_start,
            right_padding,
            min_content: MIN_DETAIL_CONTENT,
        },
        color,
        DETAIL_BG,
    )
}

fn detail_color(kind: ResultDetailKind) -> &'static str {
    if kind == ResultDetailKind::File {
        TEXT_SECONDARY
    } else {
        TEXT_PRIMARY
    }
}
