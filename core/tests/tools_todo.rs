use moros_core::tools::{TodoTool, Tool, ToolContext, ToolError, ToolResource, ToolResult};
use serde_json::{Map, Value, json};

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

async fn execute(tool: &TodoTool, arguments: Value) -> Result<ToolResult, ToolError> {
    let context = ToolContext::new("test-session", std::env::temp_dir());
    tool.execute(args(arguments), &context).await
}

#[test]
fn metadata_matches_ts_tool_contract() {
    let tool = TodoTool::new();
    assert_eq!(tool.name(), "todo");
    assert_eq!(tool.resource(), ToolResource::Read);
    assert_eq!(
        tool.description(),
        "Record and update the user-visible task list for multi-step work (3+ distinct steps). Skip it for trivial single-step or purely conversational requests. Send the complete list on every call — it replaces the previous list. Add one todo per concrete step before you start, keep exactly one item in_progress while working, and mark each completed as soon as it is done. Do not call it just to repeat an unchanged list, and do not restate the list in your reply — the harness already displays it. Use it for progress tracking, not for notes or results."
    );

    let schema = serde_json::to_string(&Value::Object(tool.parameters())).unwrap();
    assert_eq!(
        schema,
        r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"todos":{"type":"array","items":{"type":"object","properties":{"content":{"type":"string","minLength":1,"description":"Task description shown to the user."},"status":{"type":"string","enum":["pending","in_progress","completed","failed"],"description":"One of pending, in_progress, completed, or failed."},"explanation":{"description":"Optional short note for this task.","type":"string"}},"required":["content","status"],"additionalProperties":false},"description":"The full task list; each call replaces the previous list."},"explanation":{"description":"Optional note shown with the task list.","type":"string"}},"required":["todos"],"additionalProperties":false}"#
    );

    let original = args(json!({
        "todos": [{"content": "a", "status": "pending", "extra": true}],
        "extra": true
    }));
    assert!(tool.paths(&original).is_empty());
    assert!(!tool.is_concurrency_safe(&original));
    assert_eq!(
        tool.apply_resolved_paths(&original, &["/unused".to_owned()]),
        original
    );

    let parsed = tool.parse_arguments(&original).unwrap();
    assert_eq!(
        serde_json::to_string(&Value::Object(parsed)).unwrap(),
        r#"{"todos":[{"content":"a","status":"pending"}]}"#
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({}))).unwrap_err(),
        "todos: Invalid input: expected array, received undefined"
    );
}

#[tokio::test]
async fn execute_reports_task_count_with_correct_pluralization() {
    let tool = TodoTool;

    let empty = execute(&tool, json!({"todos": []})).await.unwrap();
    assert_eq!(empty.content, "Task list updated (0 tasks).");
    assert!(!empty.is_error);
    assert!(empty.changed_paths.is_empty());
    assert!(!empty.paused);
    assert!(empty.images.is_empty());

    let single = execute(
        &tool,
        json!({
            "todos": [{
                "content": "调研 todo 工具",
                "status": "in_progress",
                "explanation": "正在调研"
            }]
        }),
    )
    .await
    .unwrap();
    assert_eq!(single.content, "Task list updated (1 task).");
    assert!(!single.is_error);
    assert!(single.changed_paths.is_empty());

    let multiple = execute(
        &tool,
        json!({
            "explanation": "本批任务",
            "todos": [
                {"content": "a", "status": "pending"},
                {"content": "b", "status": "in_progress"},
                {"content": "c", "status": "completed"},
                {"content": "d", "status": "failed"}
            ]
        }),
    )
    .await
    .unwrap();
    assert_eq!(multiple.content, "Task list updated (4 tasks).");
    assert!(!multiple.is_error);
    assert!(multiple.changed_paths.is_empty());
}

#[tokio::test]
async fn execute_rejects_invalid_arguments_with_zod_messages() {
    let tool = TodoTool;
    let invalid_status = "todos[0].status: Invalid option: expected one of \"pending\"|\"in_progress\"|\"completed\"|\"failed\"";
    let cases = [
        (
            json!({}),
            "todos: Invalid input: expected array, received undefined",
        ),
        (
            json!({"todos": {}}),
            "todos: Invalid input: expected array, received object",
        ),
        (
            json!({"todos": [null]}),
            "todos[0]: Invalid input: expected object, received null",
        ),
        (
            json!({"todos": [{"content": "", "status": "pending"}]}),
            "todos[0].content: Too small: expected string to have >=1 characters",
        ),
        (
            json!({"todos": [{"content": 1, "status": "pending"}]}),
            "todos[0].content: Invalid input: expected string, received number",
        ),
        (json!({"todos": [{"content": "a"}]}), invalid_status),
        (
            json!({"todos": [{"content": "a", "status": "done"}]}),
            invalid_status,
        ),
        (
            json!({"todos": [{"content": "a", "status": 1}]}),
            invalid_status,
        ),
        (
            json!({"todos": [{"content": "a", "status": "pending", "explanation": null}]}),
            "todos[0].explanation: Invalid input: expected string, received null",
        ),
        (
            json!({"todos": [], "explanation": 1}),
            "explanation: Invalid input: expected string, received number",
        ),
    ];
    for (arguments, expected) in cases {
        let error = execute(&tool, arguments).await.unwrap_err();
        assert_eq!(error.message, expected);
    }
}
