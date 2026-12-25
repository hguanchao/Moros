//! 结构化提问面板与答案构造（对齐原 `question-panel` / `buildQuestionAnswers` 语义）。

use moros_core::events::QuestionAnswer;
use serde_json::Value;

use crate::term::text::{clip, wrap_text};

pub const OTHER_ANSWER_LABEL: &str = "Other";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionItem {
    pub header: String,
    pub question: String,
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionRequest {
    pub id: String,
    pub tool_call_id: String,
    pub questions: Vec<QuestionItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestionDraft {
    pub selected: Vec<String>,
    pub custom: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionPromptState {
    pub id: String,
    pub request: QuestionRequest,
    pub index: usize,
    pub selection: usize,
    pub editing: bool,
    pub drafts: Vec<QuestionDraft>,
}

impl QuestionPromptState {
    pub fn new(request: QuestionRequest) -> Self {
        let drafts = vec![QuestionDraft::default(); request.questions.len()];
        Self {
            id: request.id.clone(),
            request,
            index: 0,
            selection: 0,
            editing: false,
            drafts,
        }
    }

    pub fn question(&self) -> Option<&QuestionItem> {
        self.request.questions.get(self.index)
    }

    pub fn draft(&self) -> Option<&QuestionDraft> {
        self.drafts.get(self.index)
    }

    pub fn draft_mut(&mut self) -> Option<&mut QuestionDraft> {
        self.drafts.get_mut(self.index)
    }

    pub fn answered(&self, index: usize) -> bool {
        self.drafts
            .get(index)
            .is_some_and(|draft| !draft.selected.is_empty() || !draft.custom.trim().is_empty())
    }

    pub fn any_answered(&self) -> bool {
        (0..self.request.questions.len()).any(|index| self.answered(index))
    }

    pub fn set_custom(&mut self, value: String) {
        if let Some(draft) = self.draft_mut() {
            draft.custom = value;
        }
    }

    pub fn toggle_selection(&mut self, label: &str) {
        if let Some(draft) = self.draft_mut() {
            if let Some(position) = draft.selected.iter().position(|item| item == label) {
                draft.selected.remove(position);
            } else {
                draft.selected.push(label.to_owned());
            }
        }
    }

    pub fn to_request_value(&self) -> Value {
        serde_json::json!({
            "id": self.request.id,
            "toolCallId": self.request.tool_call_id,
            "questions": self.request.questions.iter().map(|item| serde_json::json!({
                "header": item.header,
                "question": item.question,
                "multiSelect": item.multi_select,
                "options": item.options.iter().map(|option| {
                    let mut value = serde_json::json!({ "label": option.label });
                    if let Some(description) = &option.description {
                        value["description"] = Value::String(description.clone());
                    }
                    value
                }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }
}

fn pad_to_width(line: &str, width: usize) -> String {
    let clipped = clip(line, width as isize);
    let padding = width.saturating_sub(crate::term::text::display_width(&clipped));
    format!("{clipped}{}", " ".repeat(padding))
}

/// 渲染提问面板；每一行都不超过终端宽度。
pub fn render_question_lines(width: usize, state: &QuestionPromptState) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let total = state.request.questions.len().max(1);
    let Some(item) = state.question() else {
        return vec![pad_to_width("No question", width)];
    };
    let title = format!("Question {}/{} · {}", state.index + 1, total, item.header);
    for line in wrap_text(&title, width.max(1)) {
        lines.push(line);
    }
    for line in wrap_text(&item.question, width.max(1)) {
        lines.push(String::new());
        lines.push(line);
    }
    lines.push(String::new());
    let draft = state.draft().cloned().unwrap_or_default();
    for (index, option) in item.options.iter().enumerate() {
        let position = index + 1;
        let checked = draft.selected.iter().any(|label| label == &option.label);
        let line = format!(
            "[{}] {}. {}",
            if checked { "x" } else { " " },
            position,
            option.label
        );
        lines.push(line);
        if let Some(description) = &option.description {
            lines.push(format!("    {description}"));
        }
    }
    let other_checked = !draft.custom.trim().is_empty();
    let other_line = if state.editing {
        format!("[ ] {}. Other: {}▏", item.options.len() + 1, draft.custom)
    } else if other_checked {
        format!("[x] {}. Other: {}", item.options.len() + 1, draft.custom)
    } else {
        format!("[ ] {}. Other", item.options.len() + 1)
    };
    lines.push(other_line);

    lines.push(String::new());
    if state.editing {
        lines.push("Enter done · Esc cancel".to_owned());
    } else if state.index + 1 == total {
        if state.any_answered() {
            lines.push("Tab submit · Enter done".to_owned());
        } else {
            lines.push("Select an option first".to_owned());
        }
    } else if state.answered(state.index) {
        lines.push("Enter next".to_owned());
    } else {
        lines.push("Select an option first".to_owned());
    }

    lines
        .into_iter()
        .flat_map(|line| wrap_text(&line, width.max(1)))
        .map(|line: String| pad_to_width(line.as_str(), width))
        .collect()
}

/// 只提交作答过的题；Other 文本同时写入 selected 占位与 custom。
pub fn build_question_answers(
    request: &QuestionRequest,
    drafts: &[QuestionDraft],
) -> Vec<QuestionAnswer> {
    let mut answers = Vec::new();
    for (index, item) in request.questions.iter().enumerate() {
        let Some(draft) = drafts.get(index) else {
            continue;
        };
        let custom = draft.custom.trim();
        if draft.selected.is_empty() && custom.is_empty() {
            continue;
        }
        if custom.is_empty() {
            answers.push(QuestionAnswer {
                question: item.question.clone(),
                selected: draft.selected.clone(),
                custom: None,
            });
        } else {
            let mut selected = draft.selected.clone();
            if !selected.iter().any(|label| label == OTHER_ANSWER_LABEL) {
                selected.push(OTHER_ANSWER_LABEL.to_owned());
            }
            answers.push(QuestionAnswer {
                question: item.question.clone(),
                selected,
                custom: Some(custom.to_owned()),
            });
        }
    }
    answers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> QuestionRequest {
        QuestionRequest {
            id: "q-1".to_owned(),
            tool_call_id: "call-1".to_owned(),
            questions: vec![
                QuestionItem {
                    header: "Database".to_owned(),
                    question: "Which database should we use?".to_owned(),
                    options: vec![
                        QuestionOption {
                            label: "PostgreSQL".to_owned(),
                            description: Some("Relational".to_owned()),
                        },
                        QuestionOption {
                            label: "SQLite".to_owned(),
                            description: Some("Embedded".to_owned()),
                        },
                    ],
                    multi_select: false,
                },
                QuestionItem {
                    header: "Features".to_owned(),
                    question: "Which features do you need?".to_owned(),
                    options: vec![
                        QuestionOption {
                            label: "Cache".to_owned(),
                            description: None,
                        },
                        QuestionOption {
                            label: "Queue".to_owned(),
                            description: None,
                        },
                    ],
                    multi_select: true,
                },
            ],
        }
    }

    fn state() -> QuestionPromptState {
        QuestionPromptState::new(request())
    }

    #[test]
    fn renders_title_question_options_and_other() {
        let text = render_question_lines(80, &state()).join("\n");
        assert!(text.contains("Question 1/2 · Database"));
        assert!(text.contains("Which database should we use?"));
        assert!(text.contains("1. PostgreSQL"));
        assert!(text.contains("Relational"));
        assert!(text.contains("2. SQLite"));
        assert!(text.contains("3. Other"));
    }

    #[test]
    fn checked_markers_and_other_custom() {
        let mut prompt = state();
        prompt
            .draft_mut()
            .unwrap()
            .selected
            .push("SQLite".to_owned());
        prompt.draft_mut().unwrap().custom = "DuckDB".to_owned();
        let text = render_question_lines(80, &prompt).join("\n");
        assert!(text.contains("[ ] 1. PostgreSQL"));
        assert!(text.contains("[x] 2. SQLite"));
        assert!(text.contains("[x] 3. Other: DuckDB"));
    }

    #[test]
    fn editing_other_shows_cursor_and_hint() {
        let mut prompt = state();
        prompt.selection = 2;
        prompt.editing = true;
        prompt.draft_mut().unwrap().custom = "DuckDB".to_owned();
        let text = render_question_lines(80, &prompt).join("\n");
        assert!(text.contains("Other: DuckDB▏"));
        assert!(text.contains("Enter done"));
    }

    #[test]
    fn last_question_hints() {
        let empty = render_question_lines(
            80,
            &QuestionPromptState {
                index: 1,
                ..state()
            },
        )
        .join("\n");
        assert!(empty.contains("Select an option first"));
        assert!(!empty.contains("Tab submit"));
        let mut answered = QuestionPromptState {
            index: 1,
            ..state()
        };
        answered.drafts[1].selected.push("Cache".to_owned());
        assert!(
            render_question_lines(80, &answered)
                .join("\n")
                .contains("Tab submit")
        );
        let mut earlier = QuestionPromptState {
            index: 1,
            ..state()
        };
        earlier.drafts[0].selected.push("PostgreSQL".to_owned());
        let text = render_question_lines(80, &earlier).join("\n");
        assert!(text.contains("Tab submit"));
        assert!(!text.contains("Select an option first"));
    }

    #[test]
    fn long_text_never_overflows_width() {
        let mut prompt = state();
        prompt.request.questions[0] = QuestionItem {
            header: "很长很长很长的标题".to_owned(),
            question: "这是一段特别长的中文问题".repeat(10),
            options: vec![QuestionOption {
                label: "选项".repeat(40),
                description: Some("说明".repeat(40)),
            }],
            multi_select: false,
        };
        for line in render_question_lines(24, &prompt) {
            assert!(crate::term::text::display_width(&line) <= 24);
        }
    }

    #[test]
    fn build_answers_skips_unanswered_and_marks_other() {
        let req = request();
        let drafts = vec![
            QuestionDraft {
                selected: vec!["PostgreSQL".to_owned()],
                custom: String::new(),
            },
            QuestionDraft {
                selected: vec!["Cache".to_owned()],
                custom: "  Pub/Sub  ".to_owned(),
            },
        ];
        let answers = build_question_answers(&req, &drafts);
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].selected, vec!["PostgreSQL"]);
        assert!(answers[0].custom.is_none());
        assert_eq!(answers[1].selected, vec!["Cache", OTHER_ANSWER_LABEL]);
        assert_eq!(answers[1].custom.as_deref(), Some("Pub/Sub"));

        assert!(build_question_answers(&req, &[]).is_empty());
        let sparse = vec![
            QuestionDraft {
                selected: vec!["SQLite".to_owned()],
                custom: String::new(),
            },
            QuestionDraft::default(),
        ];
        let answers = build_question_answers(&req, &sparse);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].selected, vec!["SQLite"]);
    }
}
