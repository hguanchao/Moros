//! `task` 工具的公开契约集成测试。

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use moros_core::tools::{TaskTool, Tool, ToolContext, ToolError, ToolResource, ToolResult};

const TASK_DESCRIPTION: &str = "Delegate a self-contained subtask to a one-shot subagent. Use it for isolated research, exploration, or batch work that does not need this conversation; do not delegate work you can finish directly. Write a complete brief: the subagent cannot see the chat, ask questions, or delegate further. Only its final answer returns.";
const TASK_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"task":{"type":"string","minLength":1,"description":"Complete, self-contained instructions; the subagent cannot see this conversation or ask questions."}},"required":["task"],"additionalProperties":false}"#;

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

fn tool_returning(result: ToolResult) -> TaskTool {
    TaskTool::new(move |_task, _context| {
        let result = result.clone();
        async move { Ok(result) }
    })
}

#[test]
fn metadata_schema_and_parse_contract() {
    let tool = tool_returning(ToolResult::text("ok"));
    assert_eq!(tool.name(), "task");
    assert_eq!(tool.description(), TASK_DESCRIPTION);
    assert_eq!(tool.resource(), ToolResource::Read);
    assert_eq!(Value::Object(tool.parameters()).to_string(), TASK_SCHEMA);
    assert!(!tool.is_concurrency_safe(&args(json!({"task": "x"}))));
    assert!(tool.paths(&args(json!({"task": "x"}))).is_empty());
    assert!(tool.command(&args(json!({"task": "x"}))).is_none());

    let normalized = tool
        .parse_arguments(&args(json!({"task": "  调研任务\n", "extra": 7})))
        .expect("valid task");
    assert_eq!(normalized.len(), 1);
    assert_eq!(normalized["task"], json!("  调研任务\n"));
    assert_eq!(
        tool.parse_arguments(&args(json!({"task": " "})))
            .expect("space passes"),
        args(json!({"task": " "}))
    );

    let cases = [
        (
            json!({}),
            "task: Invalid input: expected string, received undefined",
        ),
        (
            json!({"task": null}),
            "task: Invalid input: expected string, received null",
        ),
        (
            json!({"task": 5}),
            "task: Invalid input: expected string, received number",
        ),
        (
            json!({"task": ""}),
            "task: Too small: expected string to have >=1 characters",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(tool.parse_arguments(&args(input)).unwrap_err(), expected);
    }
}

#[test]
fn execute_forwards_task_and_context_and_passes_result_through() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);
    let expected = ToolResult {
        content: "final answer".to_owned(),
        is_error: true,
        changed_paths: vec!["a.txt".to_owned()],
        paused: true,
        images: Vec::new(),
    };
    let returned = expected.clone();
    let tool = TaskTool::new(move |task: String, context: ToolContext| {
        let recorded = Arc::clone(&recorded);
        let result = returned.clone();
        async move {
            recorded.lock().unwrap().push((task, context));
            Ok::<ToolResult, ToolError>(result)
        }
    });

    let mut context = ToolContext::new("session-1", "/tmp/project");
    context.tool_call_id = Some("call-9".to_owned());
    context.roots = Some(vec!["/tmp/project".into(), "/tmp/second".into()]);
    let signal = CancellationToken::new();
    context.signal = Some(signal.clone());

    let result = block_on(tool.execute(
        args(json!({"task": " 完整任务说明 ", "extra": true})),
        &context,
    ))
    .expect("task succeeds");
    assert_eq!(result, expected);

    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let (task, forwarded) = &calls[0];
    assert_eq!(task, " 完整任务说明 ");
    assert_eq!(forwarded.tool_call_id.as_deref(), Some("call-9"));
    assert_eq!(forwarded.session_id, "session-1");
    assert_eq!(
        forwarded.project_root,
        std::path::PathBuf::from("/tmp/project")
    );
    assert_eq!(
        forwarded.roots,
        Some(vec![
            std::path::PathBuf::from("/tmp/project"),
            std::path::PathBuf::from("/tmp/second")
        ])
    );
    let forwarded_signal = forwarded.signal.as_ref().expect("signal forwarded");
    assert!(!forwarded_signal.is_cancelled());
    signal.cancel();
    assert!(forwarded_signal.is_cancelled());
}

#[test]
fn execute_propagates_runner_errors_and_handles_async_and_repeated_calls() {
    let calls = Arc::new(Mutex::new(0usize));
    let recorded = Arc::clone(&calls);
    let tool = TaskTool::new(move |task: String, context: ToolContext| {
        let recorded = Arc::clone(&recorded);
        async move {
            tokio::task::yield_now().await;
            *recorded.lock().unwrap() += 1;
            if task == "fail" {
                Err(ToolError::new("subagent runner failed"))
            } else {
                Ok(ToolResult::text(format!("{}:{task}", context.session_id)))
            }
        }
    });

    let first_context = ToolContext::new("session-a", ".");
    let second_context = ToolContext::new("session-b", ".");
    let first = block_on(tool.execute(args(json!({"task": "read"})), &first_context))
        .expect("first call succeeds");
    let second = block_on(tool.execute(args(json!({"task": "read"})), &second_context))
        .expect("second call succeeds");
    assert_eq!(first.content, "session-a:read");
    assert_eq!(second.content, "session-b:read");

    let error = block_on(tool.execute(args(json!({"task": "fail"})), &first_context))
        .expect_err("runner error propagates");
    assert_eq!(error.message, "subagent runner failed");
    assert_eq!(*calls.lock().unwrap(), 3);
}
