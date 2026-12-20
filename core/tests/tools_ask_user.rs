//! `ask_user` 工具的公开契约集成测试。

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use moros_core::tools::{
    AskUserTool, QuestionAnswer, QuestionItem, QuestionOption, QuestionOutcome, QuestionRequest,
    QuestionResult, RequestUserInput, Tool, ToolContext, ToolError, ToolResource,
};

const ASK_USER_DESCRIPTION: &str = concat!(
    "Ask the user a structured question when the decision must be theirs, not yours. ",
    "Use it when you cannot safely guess a preference, architecture choice, or approach, ",
    "or when several reasonable options lead to very different work. ",
    "Provide 1-4 questions, each with 2-4 concrete options and a short header. ",
    "The host appends a free-text Other option automatically — do not add it yourself. ",
    "The user's answer is returned to you as the tool result; continue the work from that answer. ",
    "Do not use it for trivial decisions or to ask permission for tool calls — that is the approval system."
);
const ASK_USER_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"questions":{"minItems":1,"maxItems":4,"type":"array","items":{"type":"object","properties":{"header":{"type":"string","minLength":1,"maxLength":12,"description":"Short label for the question, at most 12 characters."},"question":{"type":"string","minLength":1,"description":"The question shown to the user."},"options":{"minItems":2,"maxItems":4,"type":"array","items":{"type":"object","properties":{"label":{"type":"string","minLength":1,"description":"Option label."},"description":{"description":"Short explanation of this option.","type":"string"}},"required":["label"],"additionalProperties":false},"description":"Two to four concrete options. The host appends a free-text Other option."},"multiSelect":{"default":false,"description":"Allow more than one option to be selected. Defaults to false.","type":"boolean"}},"required":["header","question","options","multiSelect"],"additionalProperties":false},"description":"One to four questions shown together as a single form."}},"required":["questions"],"additionalProperties":false}"#;

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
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
fn metadata_schema_and_parse_contract() {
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

    let normalized = tool
        .parse_arguments(&args(json!({
            "extra": true,
            "questions": [{
                "extra": 1,
                "header": "h",
                "question": "q",
                "options": [{"label": "a"}, {"label": "b", "description": "说明"}]
            }]
        })))
        .expect("valid arguments");
    assert_eq!(
        serde_json::to_string(&Value::Object(normalized)).unwrap(),
        r#"{"questions":[{"header":"h","question":"q","options":[{"label":"a"},{"label":"b","description":"说明"}],"multiSelect":false}]}"#
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({
            "questions": [{
                "header": "h", "question": "q",
                "options": [{"label": "a"}]
            }]
        })))
        .unwrap_err(),
        "questions[0].options: Too small: expected array to have >=2 items"
    );
}

#[test]
fn missing_channel_and_invalid_question_do_not_invoke_host() {
    let context = ToolContext::new("s1", "/tmp");
    let result = block_on(AskUserTool.execute(args(json!({})), &context))
        .expect("missing channel returns tool result");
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
    let result = block_on(AskUserTool.execute(
        args(json!({"questions": [{
            "header": "方案",
            "question": "用哪种方案？",
            "options": [{"label": "A"}]
        }]})),
        &context,
    ))
    .expect("invalid question returns tool result");
    assert!(result.is_error);
    assert_eq!(
        result.content,
        "Invalid question: questions[0].options: Too small: expected array to have >=2 items"
    );
    assert_eq!(*calls.lock().unwrap(), 0);
}

#[test]
fn execute_round_trips_answers_outcomes_and_callback_errors() {
    let seen: Arc<Mutex<Vec<(QuestionRequest, String, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let mut context = ToolContext::new("s1", "/tmp");
    context.tool_call_id = Some("call-1".to_owned());
    let token = CancellationToken::new();
    token.cancel();
    context.signal = Some(token);
    context.request_user_input = Some(RequestUserInput::new(move |request, session_id, signal| {
        let recorded = Arc::clone(&recorded);
        async move {
            tokio::task::yield_now().await;
            let signal_cancelled = signal.as_ref().is_some_and(CancellationToken::is_cancelled);
            recorded
                .lock()
                .unwrap()
                .push((request.clone(), session_id, signal_cancelled));
            let outcome = if request.questions[0].header == "decline" {
                QuestionOutcome::Declined
            } else if request.questions[0].header == "timeout" {
                QuestionOutcome::Timeout
            } else {
                QuestionOutcome::Answered
            };
            Ok(QuestionResult {
                id: request.id,
                outcome,
                answers: vec![QuestionAnswer {
                    question: "用哪种方案？".to_owned(),
                    selected: vec!["A".to_owned()],
                    custom: Some("或者 C".to_owned()),
                }],
            })
        }
    }));

    let answered = block_on(AskUserTool.execute(
        args(json!({
            "questions": [{
                "header": "方案",
                "question": "用哪种方案？",
                "options": [{"label": "A", "description": "简洁"}, {"label": "B"}]
            }]
        })),
        &context,
    ))
    .expect("answered result");
    assert!(!answered.is_error);
    assert_eq!(
        answered.content,
        r#"[{"question":"用哪种方案？","selected":["A"],"custom":"或者 C"}]"#
    );
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (request, session_id, signal_cancelled) = &seen[0];
        assert_eq!(Uuid::parse_str(&request.id).unwrap().get_version_num(), 4);
        assert_eq!(request.tool_call_id, "call-1");
        assert_eq!(session_id, "s1");
        assert!(*signal_cancelled);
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

    let declined = block_on(AskUserTool.execute(
        args(json!({"questions": [{
            "header": "decline", "question": "q",
            "options": [{"label": "A"}, {"label": "B"}]
        }]})),
        &context,
    ))
    .expect("declined result");
    assert!(!declined.is_error);
    assert_eq!(declined.content, "User declined the question");

    let timeout = block_on(AskUserTool.execute(
        args(json!({"questions": [{
            "header": "timeout", "question": "q",
            "options": [{"label": "A"}, {"label": "B"}]
        }]})),
        &context,
    ))
    .expect("timeout result");
    assert!(!timeout.is_error);
    assert_eq!(timeout.content, "User timeout the question");

    let mut failing_context = ToolContext::new("s1", "/tmp");
    failing_context.request_user_input =
        Some(RequestUserInput::new(move |_request, _, _| async move {
            Err::<QuestionResult, ToolError>(ToolError::new("Channel closed"))
        }));
    let error = block_on(AskUserTool.execute(args(valid_args()), &failing_context))
        .expect_err("callback error propagates");
    assert_eq!(error.message, "Channel closed");
}
