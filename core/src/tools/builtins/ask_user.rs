//! `ask_user` 工具：向用户展示结构化问卷并等待宿主返回答案。
//!
//! 对应原 `packages/core/src/tools/builtins/ask-user.ts`；工具本身只做校验、
//! 调用 [`ToolContext::request_user_input`] 回调与结果映射，UI/超时由宿主负责。

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use crate::events::{
    Question as QuestionItem, QuestionAnswer, QuestionOption, QuestionOutcome,
};
use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const ASK_USER_DESCRIPTION: &str = concat!(
    "Ask the user a structured question when the decision must be theirs, not yours. ",
    "Use it when you cannot safely guess a preference, architecture choice, or approach, ",
    "or when several reasonable options lead to very different work. ",
    "Provide 1-4 questions, each with 2-4 concrete options and a short header. ",
    "The host appends a free-text Other option automatically — do not add it yourself. ",
    "The user's answer is returned to you as the tool result; continue the work from that answer. ",
    "Do not use it for trivial decisions or to ask permission for tool calls — that is the approval system."
);

/// 一次结构化提问请求，交给宿主 UI 渲染并等待回答。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRequest {
    pub id: String,
    pub tool_call_id: String,
    pub questions: Vec<QuestionItem>,
}

/// 宿主返回的问卷结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionResult {
    pub id: String,
    pub outcome: QuestionOutcome,
    pub answers: Vec<QuestionAnswer>,
}

type RequestUserInputCallback = Arc<
    dyn Fn(
            QuestionRequest,
            String,
            Option<CancellationToken>,
        ) -> ToolFuture<'static, Result<QuestionResult, ToolError>>
        + Send
        + Sync,
>;

/// 向宿主请求用户输入的异步回调（对应 TS `ToolContext.requestUserInput`）。
#[derive(Clone)]
pub struct RequestUserInput(RequestUserInputCallback);

impl RequestUserInput {
    pub fn new<F, Fut>(handler: F) -> Self
    where
        F: Fn(QuestionRequest, String, Option<CancellationToken>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<QuestionResult, ToolError>> + Send + 'static,
    {
        Self(Arc::new(move |request, session_id, signal| {
            Box::pin(handler(request, session_id, signal))
        }))
    }

    pub async fn request(
        &self,
        request: QuestionRequest,
        session_id: String,
        signal: Option<CancellationToken>,
    ) -> Result<QuestionResult, ToolError> {
        (self.0)(request, session_id, signal).await
    }
}

impl fmt::Debug for RequestUserInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RequestUserInput")
    }
}

/// `ask_user` 结构化提问工具。
#[derive(Debug, Clone, Copy, Default)]
pub struct AskUserTool;

impl AskUserTool {
    pub fn new() -> Self {
        Self
    }
}

impl Tool for AskUserTool {
    fn name(&self) -> &str {
        "ask_user"
    }

    fn description(&self) -> &str {
        ASK_USER_DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "questions": {
                    "minItems": 1,
                    "maxItems": 4,
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "header": {
                                "type": "string",
                                "minLength": 1,
                                "maxLength": 12,
                                "description": "Short label for the question, at most 12 characters."
                            },
                            "question": {
                                "type": "string",
                                "minLength": 1,
                                "description": "The question shown to the user."
                            },
                            "options": {
                                "minItems": 2,
                                "maxItems": 4,
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": {
                                            "type": "string",
                                            "minLength": 1,
                                            "description": "Option label."
                                        },
                                        "description": {
                                            "description": "Short explanation of this option.",
                                            "type": "string"
                                        }
                                    },
                                    "required": ["label"],
                                    "additionalProperties": false
                                },
                                "description": "Two to four concrete options. The host appends a free-text Other option."
                            },
                            "multiSelect": {
                                "default": false,
                                "description": "Allow more than one option to be selected. Defaults to false.",
                                "type": "boolean"
                            }
                        },
                        "required": ["header", "question", "options", "multiSelect"],
                        "additionalProperties": false
                    },
                    "description": "One to four questions shown together as a single form."
                }
            },
            "required": ["questions"],
            "additionalProperties": false
        })
        .as_object()
        .expect("ask_user schema is a JSON object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let questions = parse_question_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        normalized.insert(
            "questions".to_owned(),
            serde_json::to_value(questions).map_err(|error| error.to_string())?,
        );
        Ok(normalized)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let Some(request_user_input) = context.request_user_input.as_ref() else {
                return Ok(ToolResult::error("No user input channel is available"));
            };
            let questions = match parse_question_arguments(arguments) {
                Ok(questions) => questions,
                Err(message) => {
                    return Ok(ToolResult::error(format!("Invalid question: {message}")));
                }
            };
            let request = QuestionRequest {
                id: Uuid::new_v4().to_string(),
                tool_call_id: context.tool_call_id.clone().unwrap_or_default(),
                questions,
            };
            let result = request_user_input
                .request(request, context.session_id.clone(), context.signal.clone())
                .await?;
            if result.outcome != QuestionOutcome::Answered {
                return Ok(ToolResult::text(format!(
                    "User {} the question",
                    outcome_name(result.outcome)
                )));
            }
            let content = serde_json::to_string(&result.answers)
                .map_err(|error| ToolError::new(error.to_string()))?;
            Ok(ToolResult::text(content))
        })
    }
}

fn outcome_name(outcome: QuestionOutcome) -> &'static str {
    match outcome {
        QuestionOutcome::Answered => "answered",
        QuestionOutcome::Declined => "declined",
        QuestionOutcome::Timeout => "timeout",
        QuestionOutcome::NoUi => "no_ui",
    }
}

fn parse_question_arguments(
    mut arguments: Map<String, Value>,
) -> Result<Vec<QuestionItem>, String> {
    let raw_questions = match arguments.remove("questions") {
        Some(value) => value,
        None => {
            return Err("questions: Invalid input: expected array, received undefined".to_owned());
        }
    };
    let Value::Array(items) = raw_questions else {
        return Err(format!(
            "questions: Invalid input: expected array, received {}",
            json_type_name(&raw_questions)
        ));
    };
    if items.is_empty() {
        return Err("questions: Too small: expected array to have >=1 items".to_owned());
    }
    if items.len() > 4 {
        return Err("questions: Too big: expected array to have <=4 items".to_owned());
    }

    let mut questions = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let path = format!("questions[{index}]");
        let Value::Object(mut item) = item else {
            return Err(format!(
                "{path}: Invalid input: expected object, received {}",
                json_type_name(&item)
            ));
        };

        let header = required_string(item.remove("header"), &format!("{path}.header"))?;
        let header_units = header.encode_utf16().count();
        if header_units == 0 {
            return Err(format!(
                "{path}.header: Too small: expected string to have >=1 characters"
            ));
        }
        if header_units > 12 {
            return Err(format!(
                "{path}.header: Too big: expected string to have <=12 characters"
            ));
        }

        let question = required_string(item.remove("question"), &format!("{path}.question"))?;
        if question.is_empty() {
            return Err(format!(
                "{path}.question: Too small: expected string to have >=1 characters"
            ));
        }

        let raw_options = match item.remove("options") {
            Some(value) => value,
            None => {
                return Err(format!(
                    "{path}.options: Invalid input: expected array, received undefined"
                ));
            }
        };
        let Value::Array(option_items) = raw_options else {
            return Err(format!(
                "{path}.options: Invalid input: expected array, received {}",
                json_type_name(&raw_options)
            ));
        };
        if option_items.len() < 2 {
            return Err(format!(
                "{path}.options: Too small: expected array to have >=2 items"
            ));
        }
        if option_items.len() > 4 {
            return Err(format!(
                "{path}.options: Too big: expected array to have <=4 items"
            ));
        }
        let mut options = Vec::with_capacity(option_items.len());
        for (option_index, option) in option_items.into_iter().enumerate() {
            let option_path = format!("{path}.options[{option_index}]");
            let Value::Object(mut option) = option else {
                return Err(format!(
                    "{option_path}: Invalid input: expected object, received {}",
                    json_type_name(&option)
                ));
            };
            let label = required_string(option.remove("label"), &format!("{option_path}.label"))?;
            if label.is_empty() {
                return Err(format!(
                    "{option_path}.label: Too small: expected string to have >=1 characters"
                ));
            }
            let description = match option.remove("description") {
                Some(Value::String(description)) => Some(description),
                Some(value) => {
                    return Err(format!(
                        "{option_path}.description: Invalid input: expected string, received {}",
                        json_type_name(&value)
                    ));
                }
                None => None,
            };
            options.push(QuestionOption { label, description });
        }

        let multi_select = match item.remove("multiSelect") {
            Some(Value::Bool(value)) => value,
            Some(value) => {
                return Err(format!(
                    "{path}.multiSelect: Invalid input: expected boolean, received {}",
                    json_type_name(&value)
                ));
            }
            None => false,
        };

        questions.push(QuestionItem {
            header,
            question,
            options,
            multi_select,
        });
    }
    Ok(questions)
}

fn required_string(value: Option<Value>, field: &str) -> Result<String, String> {
    match value {
        Some(Value::String(value)) => Ok(value),
        Some(value) => Err(format!(
            "{field}: Invalid input: expected string, received {}",
            json_type_name(&value)
        )),
        None => Err(format!(
            "{field}: Invalid input: expected string, received undefined"
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const ASK_USER_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"questions":{"minItems":1,"maxItems":4,"type":"array","items":{"type":"object","properties":{"header":{"type":"string","minLength":1,"maxLength":12,"description":"Short label for the question, at most 12 characters."},"question":{"type":"string","minLength":1,"description":"The question shown to the user."},"options":{"minItems":2,"maxItems":4,"type":"array","items":{"type":"object","properties":{"label":{"type":"string","minLength":1,"description":"Option label."},"description":{"description":"Short explanation of this option.","type":"string"}},"required":["label"],"additionalProperties":false},"description":"Two to four concrete options. The host appends a free-text Other option."},"multiSelect":{"default":false,"description":"Allow more than one option to be selected. Defaults to false.","type":"boolean"}},"required":["header","question","options","multiSelect"],"additionalProperties":false},"description":"One to four questions shown together as a single form."}},"required":["questions"],"additionalProperties":false}"#;

    fn args(value: Value) -> Map<String, Value> {
        value
            .as_object()
            .expect("test arguments are objects")
            .clone()
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("test runtime")
            .block_on(future)
    }

    fn valid_args() -> Value {
        json!({
            "questions": [{
                "header": "方案",
                "question": "用哪种方案？",
                "options": [
                    {"label": "A", "description": "简洁"},
                    {"label": "B"}
                ],
                "multiSelect": false
            }]
        })
    }

    #[test]
    fn metadata_and_schema_match_ts() {
        let tool = AskUserTool::new();
        assert_eq!(tool.name(), "ask_user");
        assert_eq!(tool.description(), ASK_USER_DESCRIPTION);
        assert_eq!(tool.resource(), ToolResource::Read);
        assert_eq!(
            Value::Object(tool.parameters()).to_string(),
            ASK_USER_SCHEMA
        );
        let raw = args(json!({}));
        assert!(!tool.is_concurrency_safe(&raw));
        assert!(tool.paths(&raw).is_empty());
        assert!(tool.command(&raw).is_none());
        assert!(tool.apply_resolved_paths(&raw, &[]).is_empty());
    }

    #[test]
    fn parse_arguments_normalizes_and_checks_utf16_header_limit() {
        let raw = args(json!({
            "extra": true,
            "questions": [{
                "extra": 1,
                "multiSelect": true,
                "header": "h",
                "question": "q",
                "options": [
                    {"label": "a", "extra": 2},
                    {"label": "b", "description": ""}
                ]
            }]
        }));
        let parsed = AskUserTool
            .parse_arguments(&raw)
            .expect("arguments parse and normalize");
        assert_eq!(
            serde_json::to_string(&Value::Object(parsed)).unwrap(),
            r#"{"questions":[{"header":"h","question":"q","options":[{"label":"a"},{"label":"b","description":""}],"multiSelect":true}]}"#
        );

        let defaulted = AskUserTool
            .parse_arguments(&args(valid_args()))
            .expect("default validation");
        assert_eq!(
            serde_json::to_string(&Value::Object(defaulted)).unwrap(),
            r#"{"questions":[{"header":"方案","question":"用哪种方案？","options":[{"label":"A","description":"简洁"},{"label":"B"}],"multiSelect":false}]}"#
        );
        let default_missing_ms = AskUserTool
            .parse_arguments(&args(json!({
                "questions": [{
                    "header": "h",
                    "question": "q",
                    "options": [{"label": "a"}, {"label": "b"}]
                }]
            })))
            .expect("multiSelect defaults to false");
        assert_eq!(
            serde_json::to_string(&Value::Object(default_missing_ms)).unwrap(),
            r#"{"questions":[{"header":"h","question":"q","options":[{"label":"a"},{"label":"b"}],"multiSelect":false}]}"#
        );

        let twelve_ascii = "123456789012";
        assert!(
            AskUserTool
                .parse_arguments(&args(json!({
                    "questions": [{
                        "header": twelve_ascii,
                        "question": "q",
                        "options": [{"label": "a"}, {"label": "b"}]
                    }]
                })))
                .is_ok()
        );
        let thirteen_ascii = "1234567890123";
        assert_eq!(
            AskUserTool
                .parse_arguments(&args(json!({
                    "questions": [{
                        "header": thirteen_ascii,
                        "question": "q",
                        "options": [{"label": "a"}, {"label": "b"}]
                    }]
                })))
                .unwrap_err(),
            "questions[0].header: Too big: expected string to have <=12 characters"
        );
        let six_emoji = "😀".repeat(6);
        assert!(
            AskUserTool
                .parse_arguments(&args(json!({
                    "questions": [{
                        "header": six_emoji,
                        "question": "q",
                        "options": [{"label": "a"}, {"label": "b"}]
                    }]
                })))
                .is_ok()
        );
        let seven_emoji = "😀".repeat(7);
        assert_eq!(
            AskUserTool
                .parse_arguments(&args(json!({
                    "questions": [{
                        "header": seven_emoji,
                        "question": "q",
                        "options": [{"label": "a"}, {"label": "b"}]
                    }]
                })))
                .unwrap_err(),
            "questions[0].header: Too big: expected string to have <=12 characters"
        );
    }

    #[test]
    fn parse_arguments_matches_zod_errors_in_field_order() {
        let cases = [
            (
                json!({}),
                "questions: Invalid input: expected array, received undefined",
            ),
            (
                json!({"questions": null}),
                "questions: Invalid input: expected array, received null",
            ),
            (
                json!({"questions": []}),
                "questions: Too small: expected array to have >=1 items",
            ),
            (
                json!({"questions": [
                    {"header":"h","question":"q","options":[{"label":"a"},{"label":"b"}]},
                    {"header":"h","question":"q","options":[{"label":"a"},{"label":"b"}]},
                    {"header":"h","question":"q","options":[{"label":"a"},{"label":"b"}]},
                    {"header":"h","question":"q","options":[{"label":"a"},{"label":"b"}]},
                    {"header":"h","question":"q","options":[{"label":"a"},{"label":"b"}]}
                ]}),
                "questions: Too big: expected array to have <=4 items",
            ),
            (
                json!({"questions": ["x"]}),
                "questions[0]: Invalid input: expected object, received string",
            ),
            (
                json!({"questions": [{}]}),
                "questions[0].header: Invalid input: expected string, received undefined",
            ),
            (
                json!({"questions": [{"header": "", "question":"q", "options":[{"label":"a"},{"label":"b"}]}]}),
                "questions[0].header: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"questions": [{"header": "h", "question": 3, "options":[{"label":"a"},{"label":"b"}]}]}),
                "questions[0].question: Invalid input: expected string, received number",
            ),
            (
                json!({"questions": [{"header": "h", "question": "", "options":[{"label":"a"},{"label":"b"}]}]}),
                "questions[0].question: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q"}]}),
                "questions[0].options: Invalid input: expected array, received undefined",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q", "options": "x"}]}),
                "questions[0].options: Invalid input: expected array, received string",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q", "options": [{"label":"a"}]}]}),
                "questions[0].options: Too small: expected array to have >=2 items",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q", "options": [
                    {"label":"a"},{"label":"b"},{"label":"c"},{"label":"d"},{"label":"e"}
                ]}]}),
                "questions[0].options: Too big: expected array to have <=4 items",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q", "options": [1, {"label":"b"}]}]}),
                "questions[0].options[0]: Invalid input: expected object, received number",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q", "options": [{"description":"d"}, {"label":"b"}]}]}),
                "questions[0].options[0].label: Invalid input: expected string, received undefined",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q", "options": [{"label":""}, {"label":"b"}]}]}),
                "questions[0].options[0].label: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"questions": [{"header": "h", "question": "q", "options": [{"label":"a", "description": null}, {"label":"b"}]}]}),
                "questions[0].options[0].description: Invalid input: expected string, received null",
            ),
            (
                json!({"questions": [{
                    "header": "h", "question": "q",
                    "options": [{"label":"a"}, {"label":"b"}],
                    "multiSelect": "x"
                }]}),
                "questions[0].multiSelect: Invalid input: expected boolean, received string",
            ),
            (
                json!({"questions": [
                    {"header": "h", "question": "q", "options": [{"label":"a"}, {"label":"b"}]},
                    {"header": "h", "question": "q", "options": [{"label": 7}, {"label":"b"}]}
                ]}),
                "questions[1].options[0].label: Invalid input: expected string, received number",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                AskUserTool.parse_arguments(&args(input)).unwrap_err(),
                expected
            );
        }
    }

    #[test]
    fn missing_channel_and_invalid_question_do_not_call_callback() {
        let context = ToolContext::new("s1", "/tmp");
        let result = block_on(AskUserTool.execute(args(json!({})), &context))
            .expect("missing channel is a tool result");
        assert!(result.is_error);
        assert_eq!(result.content, "No user input channel is available");

        let calls = Arc::new(Mutex::new(0usize));
        let recorded = Arc::clone(&calls);
        let mut context = ToolContext::new("s1", "/tmp");
        context.request_user_input = Some(RequestUserInput::new(move |request, _, _| {
            let recorded = Arc::clone(&recorded);
            async move {
                *recorded.lock().unwrap() += 1;
                Ok(QuestionResult {
                    id: request.id,
                    outcome: QuestionOutcome::Answered,
                    answers: Vec::new(),
                })
            }
        }));
        let invalid = block_on(AskUserTool.execute(
            args(json!({"questions": [{
                "header": "方案",
                "question": "用哪种方案？",
                "options": [{"label":"A"}]
            }]})),
            &context,
        ))
        .expect("invalid question is a tool result");
        assert!(invalid.is_error);
        assert_eq!(
            invalid.content,
            "Invalid question: questions[0].options: Too small: expected array to have >=2 items"
        );
        assert_eq!(*calls.lock().unwrap(), 0);
    }

    #[test]
    fn answered_returns_json_and_passes_request_context() {
        let seen: Arc<Mutex<Vec<(QuestionRequest, String, bool)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let mut context = ToolContext::new("s1", "/tmp");
        context.tool_call_id = Some("call-1".to_owned());
        let token = CancellationToken::new();
        token.cancel();
        context.signal = Some(token);
        context.request_user_input =
            Some(RequestUserInput::new(move |request, session_id, signal| {
                let recorded = Arc::clone(&recorded);
                async move {
                    tokio::task::yield_now().await;
                    let seen_signal = signal.as_ref().is_some_and(CancellationToken::is_cancelled);
                    recorded
                        .lock()
                        .unwrap()
                        .push((request.clone(), session_id, seen_signal));
                    Ok(QuestionResult {
                        id: request.id,
                        outcome: QuestionOutcome::Answered,
                        answers: vec![QuestionAnswer {
                            question: "用哪种方案？".to_owned(),
                            selected: vec!["A".to_owned()],
                            custom: Some("或者 C".to_owned()),
                        }],
                    })
                }
            }));

        let result = block_on(AskUserTool.execute(
            args(json!({
                "extra": 1,
                "questions": [{
                    "multiSelect": false,
                    "header": "方案",
                    "question": "用哪种方案？",
                    "options": [{"label": "A", "description": "简洁"}, {"label": "B"}],
                    "extra": 2
                }]
            })),
            &context,
        ))
        .expect("answered result");
        assert!(!result.is_error);
        assert_eq!(
            result.content,
            r#"[{"question":"用哪种方案？","selected":["A"],"custom":"或者 C"}]"#
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (request, session_id, signal_was_cancelled) = &seen[0];
        let parsed_id = Uuid::parse_str(&request.id).expect("request id is UUID");
        assert_eq!(parsed_id.get_version_num(), 4);
        assert_eq!(request.tool_call_id, "call-1");
        assert_eq!(session_id, "s1");
        assert!(*signal_was_cancelled);
        assert_eq!(
            request.questions,
            vec![QuestionItem {
                header: "方案".to_owned(),
                question: "用哪种方案？".to_owned(),
                options: vec![
                    QuestionOption {
                        label: "A".to_owned(),
                        description: Some("简洁".to_owned()),
                    },
                    QuestionOption {
                        label: "B".to_owned(),
                        description: None,
                    },
                ],
                multi_select: false,
            }]
        );
    }

    #[test]
    fn non_answered_outcomes_are_not_errors_and_callback_errors_propagate() {
        for (outcome, expected) in [
            (QuestionOutcome::Declined, "User declined the question"),
            (QuestionOutcome::Timeout, "User timeout the question"),
            (QuestionOutcome::NoUi, "User no_ui the question"),
        ] {
            let mut context = ToolContext::new("s1", "/tmp");
            context.request_user_input =
                Some(RequestUserInput::new(move |request, _, _| async move {
                    Ok(QuestionResult {
                        id: request.id,
                        outcome,
                        answers: vec![QuestionAnswer {
                            question: "q".to_owned(),
                            selected: vec!["A".to_owned()],
                            custom: None,
                        }],
                    })
                }));
            let result = block_on(AskUserTool.execute(args(valid_args()), &context))
                .expect("non-answered is a normal result");
            assert!(!result.is_error);
            assert_eq!(result.content, expected);
            assert!(!result.content.contains("\"selected\""));
        }

        let seen_call_id = Arc::new(Mutex::new(String::new()));
        let recorded = Arc::clone(&seen_call_id);
        let mut context = ToolContext::new("s1", "/tmp");
        context.request_user_input = Some(RequestUserInput::new(move |request, _, _| {
            let recorded = Arc::clone(&recorded);
            async move {
                *recorded.lock().unwrap() = request.tool_call_id;
                Err::<QuestionResult, ToolError>(ToolError::new("Channel closed"))
            }
        }));
        let error = block_on(AskUserTool.execute(args(valid_args()), &context))
            .expect_err("callback error propagates");
        assert_eq!(error.message, "Channel closed");
        assert_eq!(*seen_call_id.lock().unwrap(), "");
    }
}
