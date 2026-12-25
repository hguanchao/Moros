//! 任务卡绑定，逐行对应 `app/widget/todo-card.ts`。

use crate::kit::card::{self, CardItem, CardItemStatus, CardProps};
use crate::kit::sweep::AnimationFrame;
use crate::render::copy::{Counts, count_segments, more_items, task_label};
use crate::render::format::format_duration;

pub const TODO_HEADER_LABEL: &str = "Tasks";
pub const TODO_EXPAND_MAX_ITEMS: usize = 5;
pub const TODO_PANEL_MAX_ITEMS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptTodoStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

impl TranscriptTodoStatus {
    pub fn from_status_str(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn to_card_status(&self) -> CardItemStatus {
        match self {
            Self::Pending => CardItemStatus::Pending,
            Self::InProgress => CardItemStatus::InProgress,
            Self::Completed => CardItemStatus::Completed,
            Self::Failed => CardItemStatus::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TranscriptTodoItem {
    pub content: String,
    pub status: TranscriptTodoStatus,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptTodo {
    pub items: Vec<TranscriptTodoItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    pub running: bool,
    pub collapsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_started_at: Option<f64>,
}

pub fn todo_card_from_args(args: &serde_json::Value) -> Option<TranscriptTodo> {
    let todos = args.get("todos")?.as_array()?;
    let mut items = Vec::new();
    for entry in todos {
        let content = entry.get("content")?.as_str()?;
        if content.trim().is_empty() {
            return None;
        }
        let status = TranscriptTodoStatus::from_status_str(entry.get("status")?.as_str()?)?;
        items.push(TranscriptTodoItem {
            content: content.to_owned(),
            status,
        });
    }
    let explanation = match args.get("explanation") {
        None => None,
        Some(v) => {
            let s = v.as_str()?;
            if s.trim().is_empty() {
                None
            } else {
                Some(s.to_owned())
            }
        }
    };
    let collapsed = items.len() > TODO_EXPAND_MAX_ITEMS;
    Some(TranscriptTodo {
        items,
        explanation,
        running: false,
        collapsed,
        task_started_at: None,
    })
}

pub fn todo_card_finished(card: &TranscriptTodo) -> bool {
    let items: Vec<CardItem> = card
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| CardItem {
            label: task_label(i + 1),
            text: item.content.clone(),
            status: item.status.to_card_status(),
        })
        .collect();
    card::card_finished(&items)
}

fn todo_count_segments(card: &TranscriptTodo) -> String {
    let mut counts = Counts::default();
    for item in &card.items {
        match item.status {
            TranscriptTodoStatus::InProgress => counts.running += 1,
            TranscriptTodoStatus::Completed => counts.done += 1,
            TranscriptTodoStatus::Failed => counts.failed += 1,
            TranscriptTodoStatus::Pending => counts.pending += 1,
        }
    }
    count_segments(counts)
}

fn card_props_of(card: &TranscriptTodo, now_ms: f64) -> CardProps {
    let counts = todo_count_segments(card);
    let started = card.running && card.task_started_at.is_some();
    let elapsed = if started {
        Some(format!(
            "({})",
            format_duration(now_ms - card.task_started_at.unwrap_or(0.0))
        ))
    } else {
        None
    };
    CardProps {
        label: TODO_HEADER_LABEL.to_owned(),
        counts,
        elapsed,
        items: card
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| CardItem {
                label: task_label(i + 1),
                text: item.content.clone(),
                status: item.status.to_card_status(),
            })
            .collect(),
        running: card.running,
        collapsed: card.collapsed,
    }
}

pub fn todo_card_lines(card: &TranscriptTodo, width: usize, now_ms: f64) -> Vec<String> {
    card::card_lines(&card_props_of(card, now_ms), width)
}

pub fn todo_panel_lines(
    card: &TranscriptTodo,
    width: usize,
    frame: &AnimationFrame,
    now_ms: f64,
) -> Vec<String> {
    card::card_panel_lines(
        &card_props_of(card, now_ms),
        width,
        frame,
        TODO_PANEL_MAX_ITEMS,
        more_items,
    )
}
