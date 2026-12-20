//! `spec` 工具的公开契约集成测试。

use serde_json::{Map, Value, json};

use moros_core::tools::{SpecStage, SpecTool, Tool, ToolContext, ToolResource};

const SPEC_DESCRIPTION: &str = "Submit one spec document for user review. Use it only in spec mode: pass the current stage (\"requirements\", \"design\", or \"tasks\") and the complete document in Markdown. The document is saved to the spec directory only after the user approves it. Produce one stage at a time, then end your turn and wait for review; never implement the spec here.";
const SPEC_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"stage":{"type":"string","enum":["requirements","design","tasks"],"description":"The stage this document belongs to: \"requirements\", \"design\", or \"tasks\"."},"content":{"type":"string","minLength":1,"description":"The complete document for the current stage, in Markdown."}},"required":["stage","content"],"additionalProperties":false}"#;
const STAGE_ERROR: &str =
    "stage: Invalid option: expected one of \"requirements\"|\"design\"|\"tasks\"";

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

#[test]
fn metadata_schema_and_parse_contract() {
    let tool = SpecTool::new("login-flow", SpecStage::Requirements);
    assert_eq!(tool.name(), "spec");
    assert_eq!(tool.description(), SPEC_DESCRIPTION);
    assert_eq!(tool.resource(), ToolResource::Read);
    assert_eq!(Value::Object(tool.parameters()).to_string(), SPEC_SCHEMA);
    let raw = args(json!({"stage": "design", "content": "# 设计\n", "extra": 1}));
    assert!(!tool.is_concurrency_safe(&raw));
    assert!(tool.paths(&raw).is_empty());
    assert!(tool.command(&raw).is_none());

    let normalized = tool.parse_arguments(&raw).expect("valid spec input");
    assert_eq!(normalized.len(), 2);
    assert_eq!(
        serde_json::to_string(&Value::Object(normalized)).unwrap(),
        r##"{"stage":"design","content":"# 设计\n"}"##
    );
    assert_eq!(SpecStage::Requirements.as_str(), "requirements");
    assert_eq!(SpecStage::Design.as_str(), "design");
    assert_eq!(SpecStage::Tasks.as_str(), "tasks");
    assert_eq!(
        tool.parse_arguments(&args(json!({"stage": "tasks", "content": " "})))
            .expect("whitespace passes min(1)"),
        args(json!({"stage": "tasks", "content": " "}))
    );

    assert_eq!(
        tool.parse_arguments(&args(json!({}))).unwrap_err(),
        STAGE_ERROR
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"stage": "requirements"})))
            .unwrap_err(),
        "content: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"stage": "requirements", "content": ""})))
            .unwrap_err(),
        "content: Too small: expected string to have >=1 characters"
    );
}

#[test]
fn execute_submits_current_stage_and_counts_utf16() {
    let context = ToolContext::new("session-1", "/tmp/project");
    for (stage, name, content, length) in [
        (SpecStage::Requirements, "requirements", "# 需求\n😀", 7),
        (SpecStage::Design, "design", "😀", 2),
        (SpecStage::Tasks, "tasks", "# 任务\r\n完成", 8),
    ] {
        let tool = SpecTool::new("demo", stage);
        let result = block_on(tool.execute(
            args(json!({"stage": name, "content": content, "extra": true})),
            &context,
        ))
        .expect("spec submission succeeds");
        assert_eq!(
            result.content,
            format!(
                "The {name} document was submitted for review ({length} characters). Waiting for the user's approval."
            )
        );
        assert!(!result.is_error);
        assert!(result.changed_paths.is_empty());
        assert!(!result.paused);
        assert!(result.images.is_empty());
    }
}

#[test]
fn execute_stage_mismatch_is_result_error_while_schema_errors_are_tool_errors() {
    let context = ToolContext::new("session-1", "/tmp/project");
    let tool = SpecTool::new("登录流程重构", SpecStage::Design);
    let result = block_on(tool.execute(
        args(json!({"stage": "tasks", "content": "# 任务"})),
        &context,
    ))
    .expect("stage mismatch is a tool result, not an execution error");
    assert!(result.is_error);
    assert_eq!(
        result.content,
        "Stage mismatch: the spec \"登录流程重构\" is at the \"design\" stage. Submit the \"design\" document now; later stages come after this one is approved."
    );
    assert!(result.changed_paths.is_empty());
    assert!(!result.paused);

    let schema_error =
        block_on(tool.execute(args(json!({"stage": "tasks", "content": ""})), &context))
            .expect_err("schema errors stay ToolError");
    assert_eq!(
        schema_error.message,
        "content: Too small: expected string to have >=1 characters"
    );

    let tasks_tool = SpecTool::new("登录流程重构", SpecStage::Tasks);
    let accepted = block_on(tasks_tool.execute(
        args(json!({"stage": "tasks", "content": "# 任务"})),
        &context,
    ))
    .expect("current stage accepts submission");
    assert!(!accepted.is_error);
    assert_eq!(
        accepted.content,
        "The tasks document was submitted for review (4 characters). Waiting for the user's approval."
    );
}
