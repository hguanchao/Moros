use super::*;
use std::path::PathBuf;

const START_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"task":{"type":"string","minLength":1,"description":"Complete, self-contained instructions for the background subagent."}},"required":["task"],"additionalProperties":false}"#;
const TASK_ID_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"}},"required":["taskId"],"additionalProperties":false}"#;
const LOGS_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"offset":{"default":0,"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["taskId","offset"],"additionalProperties":false}"#;
const LIST_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{},"additionalProperties":false}"#;

fn test_manager(options: SubagentTaskManagerOptions) -> SubagentTaskManager {
    SubagentTaskManager::new(options)
}

fn unused_options() -> SubagentTaskManagerOptions {
    SubagentTaskManagerOptions::new(|_| async { Err("unused".to_owned()) })
}

fn synthetic_record(
    id: &str,
    session_id: &str,
    status: SubagentTaskStatus,
    settled: bool,
) -> Arc<TaskRecord> {
    let (started_tx, _) = watch::channel(StartSignal::Pending);
    let (closed_tx, _) = watch::channel(false);
    Arc::new(TaskRecord {
        id: id.to_owned(),
        session_id: session_id.to_owned(),
        task: "task".to_owned(),
        controller: CancellationToken::new(),
        started_at: 0,
        state: Mutex::new(TaskState { status, settled }),
        output: Mutex::new(LogRing::new()),
        started_tx,
        closed_tx,
    })
}

#[test]
fn tool_metadata_schemas_and_resources() {
    let manager = Arc::new(test_manager(unused_options()));
    let tools = create_subagent_task_tools(manager);
    let expected = [
        (
            "subagent_start",
            "Start a self-contained subagent in the background and return its task ID immediately. Use subagent_list, subagent_logs, and subagent_stop to manage it.",
            START_SCHEMA_JSON,
        ),
        (
            "subagent_list",
            "List background subagents belonging to this session.",
            LIST_SCHEMA_JSON,
        ),
        (
            "subagent_logs",
            "Read buffered progress and output from a background subagent.",
            LOGS_SCHEMA_JSON,
        ),
        (
            "subagent_stop",
            "Stop a running background subagent by ID.",
            TASK_ID_SCHEMA_JSON,
        ),
    ];
    assert_eq!(tools.len(), expected.len());
    for (tool, (name, description, schema)) in tools.iter().zip(expected) {
        assert_eq!(tool.name(), name);
        assert_eq!(tool.description(), description);
        assert_eq!(serde_json::to_string(&tool.parameters()).unwrap(), schema);
        assert_eq!(tool.resource(), ToolResource::Read);
        assert_eq!(tool.risk(), None);
        assert!(tool.command(&Map::new()).is_none());
        assert!(!tool.is_concurrency_safe(&Map::new()));
        assert!(tool.paths(&Map::new()).is_empty());
    }
}

#[test]
fn parse_arguments_normalizes_and_matches_zod_errors() {
    let manager = Arc::new(test_manager(unused_options()));
    let tools = create_subagent_task_tools(manager);
    let start = &tools[0];
    let list = &tools[1];
    let logs = &tools[2];
    let stop = &tools[3];

    let parsed = start
        .parse_arguments(
            &json!({"task": "inspect", "role": "reviewer", "extra": 1})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed["task"], json!("inspect"));
    assert_eq!(
        start.parse_arguments(&Map::new()).unwrap_err(),
        "task: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        start
            .parse_arguments(&json!({"task": ""}).as_object().unwrap().clone())
            .unwrap_err(),
        "task: Too small: expected string to have >=1 characters"
    );
    assert_eq!(
        start
            .parse_arguments(&json!({"task": 42}).as_object().unwrap().clone())
            .unwrap_err(),
        "task: Invalid input: expected string, received number"
    );

    assert!(
        list.parse_arguments(&json!({"unknown": true}).as_object().unwrap().clone())
            .unwrap()
            .is_empty()
    );

    let uuid = "00000000-0000-0000-0000-000000000000";
    let parsed = logs
        .parse_arguments(&json!({"taskId": uuid}).as_object().unwrap().clone())
        .unwrap();
    assert_eq!(parsed["taskId"], json!(uuid));
    assert_eq!(parsed["offset"], json!(0));
    let parsed = logs
        .parse_arguments(
            &json!({"taskId": uuid, "offset": 1.0, "extra": "x"})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
    assert_eq!(parsed["offset"], json!(1));
    assert_eq!(parsed.len(), 2);

    assert_eq!(
        logs.parse_arguments(&json!({}).as_object().unwrap().clone())
            .unwrap_err(),
        "taskId: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        logs.parse_arguments(&json!({"taskId": "bad"}).as_object().unwrap().clone())
            .unwrap_err(),
        "taskId: Invalid UUID"
    );
    for (offset, expected) in [
        (json!(-1), "offset: Too small: expected number to be >=0"),
        (
            json!(1.5),
            "offset: Invalid input: expected int, received number",
        ),
        (
            json!(9_007_199_254_740_992_i64),
            "offset: Too big: expected int to be <=9007199254740991",
        ),
        (
            json!("x"),
            "offset: Invalid input: expected number, received string",
        ),
    ] {
        assert_eq!(
            logs.parse_arguments(
                &json!({"taskId": uuid, "offset": offset})
                    .as_object()
                    .unwrap()
                    .clone()
            )
            .unwrap_err(),
            expected
        );
    }

    let parsed = stop
        .parse_arguments(
            &json!({"taskId": uuid, "extra": 1})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed["taskId"], json!(uuid));
    assert_eq!(
        stop.parse_arguments(&Map::new()).unwrap_err(),
        "taskId: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        stop.parse_arguments(
            &json!({"taskId": "ffffffff-ffff-ffff-ffff-ffffffffffff"})
                .as_object()
                .unwrap()
                .clone()
        )
        .unwrap()
        .len(),
        1
    );
    assert_eq!(
        stop.parse_arguments(
            &json!({"taskId": "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"})
                .as_object()
                .unwrap()
                .clone()
        )
        .unwrap_err(),
        "taskId: Invalid UUID"
    );
}

#[test]
fn append_log_adds_newlines_ignores_empty_and_validates_owner() {
    let manager = test_manager(unused_options());
    let id = "00000000-0000-0000-0000-000000000001";
    manager
        .inner
        .state
        .lock()
        .unwrap()
        .tasks
        .push(synthetic_record(
            id,
            "s1",
            SubagentTaskStatus::Running,
            false,
        ));

    manager.append_log("s1", id, "hello").unwrap();
    manager.append_log("s1", id, "").unwrap();
    let page = manager.logs("s1", id, 0).unwrap();
    assert_eq!(
        page,
        SubagentTaskLogs {
            text: "hello\n".to_owned(),
            next_offset: 6,
            truncated: false,
        }
    );
    assert_eq!(
        manager.append_log("other", id, "x").unwrap_err(),
        format!("Unknown background subagent: {id}")
    );
    assert_eq!(
        manager.logs("other", id, 0).unwrap_err(),
        format!("Unknown background subagent: {id}")
    );
    assert_eq!(
        manager
            .logs("s1", "00000000-0000-0000-0000-000000000002", 0)
            .unwrap_err(),
        "Unknown background subagent: 00000000-0000-0000-0000-000000000002"
    );

    let big = "x".repeat(300);
    for _ in 0..100 {
        manager.append_log("s1", id, &big).unwrap();
    }
    let page = manager.logs("s1", id, 0).unwrap();
    assert!(page.truncated);
    assert_eq!(page.next_offset, 6 + 100 * 301);
    assert!(page.text.len() <= 16 * 1024);
    assert!(page.text.starts_with('x'));
    assert!(page.text.ends_with(&format!("{big}\n")));
    let next = manager.logs("s1", id, page.next_offset).unwrap();
    assert!(next.text.is_empty());
    assert!(!next.truncated);
    assert_eq!(next.next_offset, page.next_offset);
}

#[test]
fn prune_retains_latest_fifty_settled_per_session() {
    let manager = test_manager(unused_options());
    {
        let mut state = manager.inner.state.lock().unwrap();
        state.tasks.push(synthetic_record(
            "running-s1",
            "s1",
            SubagentTaskStatus::Running,
            false,
        ));
        for index in 0..53 {
            state.tasks.push(synthetic_record(
                &format!("t-{index:02}"),
                "s1",
                SubagentTaskStatus::Exited,
                true,
            ));
        }
        for index in 0..2 {
            state.tasks.push(synthetic_record(
                &format!("other-{index}"),
                "s2",
                SubagentTaskStatus::Exited,
                true,
            ));
        }
    }
    manager.inner.prune("s1");
    let state = manager.inner.state.lock().unwrap();
    let ids: Vec<&str> = state
        .tasks
        .iter()
        .filter(|task| task.session_id == "s1")
        .map(|task| task.id.as_str())
        .collect();
    assert_eq!(ids.len(), 51);
    assert_eq!(ids[0], "running-s1");
    assert!(!ids.contains(&"t-00"));
    assert!(!ids.contains(&"t-01"));
    assert!(!ids.contains(&"t-02"));
    assert!(ids.contains(&"t-03"));
    assert!(ids.contains(&"t-52"));
    assert_eq!(
        state
            .tasks
            .iter()
            .filter(|task| task.session_id == "s2")
            .count(),
        2
    );
}

#[test]
fn execute_empty_list_and_error_messages_match_contract() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let manager = Arc::new(test_manager(unused_options()));
        let tools = create_subagent_task_tools(Arc::clone(&manager));
        let context = ToolContext::new("session-1", PathBuf::from("."));
        let list_result = tools[1].execute(Map::new(), &context).await.unwrap();
        assert_eq!(list_result.content, "No background subagents.");
        assert!(!list_result.is_error);

        let uuid = "00000000-0000-0000-0000-000000000000";
        let error = tools[2]
            .execute(
                json!({"taskId": uuid, "offset": 0})
                    .as_object()
                    .unwrap()
                    .clone(),
                &context,
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.message,
            format!("Unknown background subagent: {uuid}")
        );
        let error = tools[3]
            .execute(
                json!({"taskId": uuid}).as_object().unwrap().clone(),
                &context,
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.message,
            format!("Unknown background subagent: {uuid}")
        );
        let error = tools[0].execute(Map::new(), &context).await.unwrap_err();
        assert_eq!(
            error.message,
            "task: Invalid input: expected string, received undefined"
        );
        assert!(manager.list("session-1").is_empty());

        let result = SubagentRunResult {
            content: "done".to_owned(),
            is_error: false,
            changed_paths: vec!["a.txt".to_owned()],
            paused: false,
            images: Vec::new(),
            steps: 3,
            total_tokens: 30,
            duration_ms: 12,
            ok: true,
        };
        let tool_result = result.clone().into_tool_result();
        assert_eq!(
            tool_result,
            ToolResult {
                content: "done".to_owned(),
                is_error: false,
                changed_paths: vec!["a.txt".to_owned()],
                paused: false,
                images: Vec::new(),
            }
        );
        assert_eq!(
            SubagentRunResult::from_tool_result(tool_result, 3, 30, 12, true),
            result
        );
    });
}
