//! 整屏页原语，逐行对应 `kit/page.ts`。

use regex::Regex;
use std::sync::LazyLock;

use crate::kit::fit::fit_line;
use crate::term::text::{display_width, fit_to_width, truncate_to_width, wrap_words};
use crate::term::theme::{
    ACCENT, BORDER, ERROR, RESET, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_SUBTLE, WARNING,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageEntry {
    pub name: String,
    pub description: String,
    pub note: Option<String>,
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLayoutKind {
    Table,
    Card,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageSection {
    pub title: String,
    pub entries: Vec<PageEntry>,
    pub empty: Option<String>,
    pub layout: Option<PageLayoutKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageStatusTone {
    Notice,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageStatus {
    pub text: String,
    pub tone: Option<PageStatusTone>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageProps {
    pub title: String,
    pub status: Option<PageStatus>,
    pub sections: Vec<PageSection>,
    pub footnotes: Vec<String>,
    pub actions: Vec<(String, String)>,
    pub scroll_top: usize,
}

#[derive(Clone, Copy)]
enum Tone {
    Title,
    Section,
    Name,
    Selected,
    Description,
    Note,
    Notice,
    Error,
    Warning,
}

type Piece = (String, Option<Tone>);

const NAME_COLUMN_MAX: usize = 14;
const MIN_INLINE_DESCRIPTION: usize = 8;
const ENTRY_INDENT: &str = "  ";
const ENTRY_GAP: &str = "  ";
const CARD_INDENT: &str = "  ";
const CARD_BODY_INDENT: &str = "    ";
const NOTE_GAP: usize = 2;
const ACTION_HEIGHT: usize = 2;

pub fn page_height(props: &PageProps, width: usize) -> usize {
    let content = page_content(props, width).len();
    content
        + if props.actions.is_empty() {
            0
        } else {
            ACTION_HEIGHT
        }
}

pub fn page_lines(props: &PageProps, width: usize, height: usize) -> Vec<String> {
    let columns = width;
    let rows = height;
    let content = page_content(props, width);
    let actions_height = if props.actions.is_empty() {
        0
    } else {
        ACTION_HEIGHT
    };
    let viewport = rows.saturating_sub(actions_height);
    let max_scroll = content.len().saturating_sub(viewport);
    let top = props.scroll_top.min(max_scroll);

    let mut painted = Vec::new();
    for row in 0..viewport {
        let line = content
            .get(top + row)
            .map(|pieces| render_pieces(pieces))
            .unwrap_or_default();
        painted.push(fit_line(&line, columns));
    }
    if actions_height > 0 {
        painted.push(format!("{BORDER}{}{RESET}", "─".repeat(columns)));
        painted.push(action_row(&props.actions, columns));
    }
    while painted.len() < rows {
        painted.push(" ".repeat(columns));
    }
    painted.truncate(rows);
    painted
}

fn page_content(props: &PageProps, width: usize) -> Vec<Vec<Piece>> {
    let mut lines: Vec<Vec<Piece>> =
        vec![vec![(fit_to_width(&props.title, width), Some(Tone::Title))]];
    if let Some(status) = &props.status {
        let tone = match status.tone {
            None => Tone::Description,
            Some(PageStatusTone::Notice) => Tone::Notice,
            Some(PageStatusTone::Warning) => Tone::Warning,
            Some(PageStatusTone::Error) => Tone::Error,
        };
        lines.push(vec![(fit_to_width(&status.text, width), Some(tone))]);
    }
    for section in &props.sections {
        lines.extend(section_lines(section, width));
    }
    if !props.footnotes.is_empty() {
        lines.push(Vec::new());
        for footnote in &props.footnotes {
            for line in wrap_words(footnote, width) {
                lines.push(vec![(line, Some(Tone::Description))]);
            }
        }
    }
    lines
}

pub fn page_content_lines(props: &PageProps, width: usize) -> Vec<String> {
    page_content(props, width)
        .into_iter()
        .map(|line| render_pieces(&line))
        .collect()
}

fn section_lines(section: &PageSection, width: usize) -> Vec<Vec<Piece>> {
    let mut lines = vec![
        Vec::new(),
        vec![(fit_to_width(&section.title, width), Some(Tone::Section))],
    ];
    if section.entries.is_empty() {
        if let Some(empty) = &section.empty {
            for line in wrap_words(empty, width) {
                lines.push(vec![(line, Some(Tone::Description))]);
            }
        }
        return lines;
    }

    let widest = section
        .entries
        .iter()
        .map(|entry| display_width(&entry.name))
        .max()
        .unwrap_or(1)
        .max(1);
    let name_width = NAME_COLUMN_MAX.min(widest).min(
        width
            .saturating_sub(display_width(ENTRY_INDENT) + display_width(ENTRY_GAP))
            .max(1),
    );
    if section.layout == Some(PageLayoutKind::Card) {
        for (index, entry) in section.entries.iter().enumerate() {
            if index > 0 {
                lines.push(Vec::new());
            }
            lines.extend(card_lines(entry, width));
        }
        return lines;
    }
    for entry in &section.entries {
        lines.extend(entry_lines(entry, name_width, width));
    }
    lines
}

fn card_lines(entry: &PageEntry, width: usize) -> Vec<Vec<Piece>> {
    let indent_full = if entry.selected { "› " } else { CARD_INDENT };
    let indent: String = indent_full.chars().take(width).collect();
    let body_indent: String = CARD_BODY_INDENT.chars().take(width).collect();
    let body_width = width.saturating_sub(display_width(&body_indent)).max(1);
    let name_width = width.saturating_sub(display_width(&indent)).max(1);
    let name_tone = if entry.selected {
        Tone::Selected
    } else {
        Tone::Name
    };

    let note = entry.note.as_deref().unwrap_or("");
    let inline_note = !note.is_empty()
        && display_width(&entry.name) + NOTE_GAP + display_width(note) <= name_width;
    let mut lines = Vec::new();
    if note.is_empty() {
        lines.push(vec![
            (indent, None),
            (fit_to_width(&entry.name, name_width), Some(name_tone)),
        ]);
    } else if inline_note {
        let gap = name_width
            .saturating_sub(display_width(&entry.name) + display_width(note))
            .max(1);
        lines.push(vec![
            (indent, None),
            (
                fit_to_width(
                    &entry.name,
                    name_width.saturating_sub(display_width(note) + NOTE_GAP),
                ),
                Some(name_tone),
            ),
            (" ".repeat(gap), None),
            (fit_to_width(note, name_width), Some(Tone::Note)),
        ]);
    } else {
        lines.push(vec![
            (indent, None),
            (fit_to_width(&entry.name, name_width), Some(name_tone)),
        ]);
        for line in wrap_words(note, body_width) {
            lines.push(vec![(body_indent.clone(), None), (line, Some(Tone::Note))]);
        }
    }

    if !entry.description.is_empty() {
        let (lead, rest) = split_first_sentence(&entry.description);
        for line in wrap_words(&lead, body_width) {
            lines.push(vec![(body_indent.clone(), None), (line, Some(name_tone))]);
        }
        let remainder = rest.join(" ");
        if !remainder.is_empty() {
            for line in wrap_words(&remainder, body_width) {
                lines.push(vec![
                    (body_indent.clone(), None),
                    (line, Some(Tone::Description)),
                ]);
            }
        }
    }
    lines
}

fn split_first_sentence(text: &str) -> (String, Vec<String>) {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([^.!？?。]*[.!？?。])(.*)$").unwrap());
    if let Some(caps) = RE.captures(text) {
        let lead = caps[1].to_owned();
        let rest = caps[2].trim();
        return (
            lead,
            if rest.is_empty() {
                Vec::new()
            } else {
                vec![rest.to_owned()]
            },
        );
    }
    (text.to_owned(), Vec::new())
}

fn entry_lines(entry: &PageEntry, name_width: usize, width: usize) -> Vec<Vec<Piece>> {
    let available = width
        .saturating_sub(display_width(ENTRY_INDENT) + display_width(ENTRY_GAP))
        .max(1);
    let label = if display_width(&entry.name) > name_width {
        fit_to_width(&entry.name, available)
    } else {
        pad_end(&entry.name, name_width)
    };
    let indent_text = if entry.selected { "› " } else { ENTRY_INDENT };
    let tone = if entry.selected {
        Tone::Selected
    } else {
        Tone::Name
    };
    let head = format!("{indent_text}{label}{ENTRY_GAP}");
    let head_width = display_width(&head);

    let mut note_lines: Vec<Vec<Piece>> = Vec::new();
    if let Some(note) = &entry.note {
        for line in wrap_words(
            note,
            width.saturating_sub(display_width(ENTRY_INDENT)).max(1),
        ) {
            note_lines.push(vec![
                (ENTRY_INDENT.to_owned(), None),
                (line, Some(Tone::Note)),
            ]);
        }
    }

    if width.saturating_sub(head_width) < MIN_INLINE_DESCRIPTION {
        let mut out = vec![vec![(head, Some(tone))]];
        for line in wrap_words(
            &entry.description,
            width.saturating_sub(display_width(ENTRY_INDENT)).max(1),
        ) {
            out.push(vec![
                (ENTRY_INDENT.to_owned(), None),
                (line, Some(Tone::Description)),
            ]);
        }
        out.extend(note_lines);
        return out;
    }

    let indent = " ".repeat(head_width);
    let mut out = Vec::new();
    for (index, line) in wrap_words(&entry.description, width.saturating_sub(head_width))
        .into_iter()
        .enumerate()
    {
        if index == 0 {
            out.push(vec![
                (head.clone(), Some(tone)),
                (line, Some(Tone::Description)),
            ]);
        } else {
            out.push(vec![
                (indent.clone(), None),
                (line, Some(Tone::Description)),
            ]);
        }
    }
    out.extend(note_lines);
    out
}

fn action_row(actions: &[(String, String)], width: usize) -> String {
    let plain = actions
        .iter()
        .map(|(key, label)| format!("{key} {label}"))
        .collect::<Vec<_>>()
        .join("  ");
    if display_width(&plain) > width {
        return fit_line(&truncate_to_width(&plain, width), width);
    }
    let styled = actions
        .iter()
        .map(|(key, label)| format!("{TEXT_SUBTLE}{key}{RESET} {TEXT_SECONDARY}{label}{RESET}"))
        .collect::<Vec<_>>()
        .join("  ");
    fit_line(&styled, width)
}

fn render_pieces(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for (text, tone) in pieces {
        if text.is_empty() {
            continue;
        }
        match tone {
            None => out.push_str(text),
            Some(t) => {
                out.push_str(match t {
                    Tone::Title | Tone::Selected => ACCENT,
                    Tone::Section | Tone::Note => TEXT_SUBTLE,
                    Tone::Name => TEXT_PRIMARY,
                    Tone::Description | Tone::Notice => TEXT_SECONDARY,
                    Tone::Error => ERROR,
                    Tone::Warning => WARNING,
                });
                out.push_str(text);
                out.push_str(RESET);
            }
        }
    }
    out
}

fn pad_end(text: &str, width: usize) -> String {
    let visible = truncate_to_width(text, width);
    format!(
        "{visible}{}",
        " ".repeat(width.saturating_sub(display_width(&visible)))
    )
}
