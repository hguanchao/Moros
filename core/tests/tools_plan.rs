//! `plan` 工具的公开契约集成测试。

use serde_json::{Map, Value, json};

use moros_core::tools::{PlanTool, Tool, ToolContext, ToolResource};

const PLAN_DESCRIPTION: &str = "Submit the complete implementation plan for user approval. Use it only in plan mode, after inspecting the workspace; include the goal, steps, files, risks, and verification. Do not use it for ordinary answers.";
const PLAN_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"plan":{"type":"string","minLength":1,"description":"Complete implementation plan in Markdown."}},"required":["plan"],"additionalProperties":false}"#;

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
fn metadata_and_schema_match_typescript_contract() {
    let tool = PlanTool;
    assert_eq!(tool.name(), "plan");
    assert_eq!(tool.description(), PLAN_DESCRIPTION);
    assert_eq!(tool.resource(), ToolResource::Read);
    assert_eq!(Value::Object(tool.parameters()).to_string(), PLAN_SCHEMA);
    assert!(!tool.is_concurrency_safe(&args(json!({"plan": "# Plan"}))));
    assert!(tool.paths(&args(json!({"plan": "# Plan"}))).is_empty());
    assert!(tool.command(&args(json!({"plan": "# Plan"}))).is_none());
}

#[test]
fn parse_arguments_validates_and_strips_unknown_keys() {
    let tool = PlanTool;
    let normalized = tool
        .parse_arguments(&args(json!({"plan": "  # 计划\n\n- 步骤", "extra": 1})))
        .expect("valid plan");
    assert_eq!(normalized.len(), 1);
    assert_eq!(normalized["plan"], json!("  # 计划\n\n- 步骤"));

    assert_eq!(
        tool.parse_arguments(&args(json!({"plan": " "})))
            .expect("space passes min(1)"),
        args(json!({"plan": " "}))
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({}))).unwrap_err(),
        "plan: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"plan": 5}))).unwrap_err(),
        "plan: Invalid input: expected string, received number"
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"plan": ""})))
            .unwrap_err(),
        "plan: Too small: expected string to have >=1 characters"
    );
}

#[test]
fn execute_returns_utf16_length_and_ignores_context_and_unknown_keys() {
    let tool = PlanTool;
    let first_root = ToolContext::new("session-a", ".");
    let second_root = ToolContext::new("session-b", "E:/elsewhere");

    let first = block_on(tool.execute(
        args(json!({"plan": "# 计划\n😀", "extra": true})),
        &first_root,
    ))
    .expect("plan succeeds");
    let second = block_on(tool.execute(args(json!({"plan": "# 计划\n😀"})), &second_root))
        .expect("plan succeeds");
    assert_eq!(first, second);
    assert_eq!(first.content, "Plan submitted for approval (7 characters).");
    assert!(!first.is_error);
    assert!(first.changed_paths.is_empty());
    assert!(!first.paused);
    assert!(first.images.is_empty());

    let emoji = block_on(tool.execute(args(json!({"plan": "😀"})), &first_root))
        .expect("emoji plan succeeds");
    assert_eq!(emoji.content, "Plan submitted for approval (2 characters).");

    let error = block_on(tool.execute(args(json!({"plan": ""})), &first_root))
        .expect_err("empty plan fails");
    assert_eq!(
        error.message,
        "plan: Too small: expected string to have >=1 characters"
    );
}
