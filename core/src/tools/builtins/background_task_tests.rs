use super::*;

const VALID_ID: &str = "00000000-0000-4000-8000-000000000000";
const START_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"command":{"type":"string","minLength":1,"description":"Command to run in the background from the workspace root."},"timeout":{"description":"Optional timeout in seconds.","type":"number","exclusiveMinimum":0,"maximum":86400}},"required":["command"],"additionalProperties":false}"#;
const TASK_ID_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"}},"required":["taskId"],"additionalProperties":false}"#;
const LOGS_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"offset":{"default":0,"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["taskId","offset"],"additionalProperties":false}"#;
const INPUT_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"input":{"type":"string","maxLength":65536}},"required":["taskId","input"],"additionalProperties":false}"#;
const EMPTY_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{},"additionalProperties":false}"#;

fn tools() -> Vec<Arc<dyn Tool>> {
    create_background_task_tools(
        Arc::new(BackgroundTaskManager::default()),
        BackgroundTaskOptions::default(),
    )
}

fn schema_json(tool: &Arc<dyn Tool>) -> String {
    serde_json::to_string(&Value::Object(tool.parameters())).unwrap()
}

fn parse(tool: &Arc<dyn Tool>, value: Value) -> Result<Value, String> {
    tool.parse_arguments(value.as_object().unwrap())
        .map(Value::Object)
}

#[test]
fn schemas_descriptions_resources_and_risk_match_contract() {
    let tools = tools();
    let names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
    assert_eq!(
        names,
        [
            "background_start",
            "background_list",
            "background_logs",
            "background_send",
            "background_stop"
        ]
    );
    assert_eq!(
        tools[0].description(),
        "Start a long-running shell command in the background and return its task ID immediately. Use the same shell syntax as the shell tool. Completion is reported automatically, including on the next turn if this turn ends first. Use background_logs for output and background_stop to terminate it."
    );
    assert_eq!(
        tools[1].description(),
        "List background shell tasks belonging to this session, including their running or exit status."
    );
    assert_eq!(
        tools[2].description(),
        "Read buffered output from a background task. Pass nextOffset from the previous result to read only new output."
    );
    assert_eq!(
        tools[3].description(),
        "Send text to a running background task's standard input. Input can execute commands or confirm destructive actions and requires high-risk approval."
    );
    assert_eq!(
        tools[4].description(),
        "Stop a running background task by ID and terminate its process tree."
    );
    assert_eq!(schema_json(&tools[0]), START_SCHEMA_JSON);
    assert_eq!(schema_json(&tools[1]), EMPTY_SCHEMA_JSON);
    assert_eq!(schema_json(&tools[2]), LOGS_SCHEMA_JSON);
    assert_eq!(schema_json(&tools[3]), INPUT_SCHEMA_JSON);
    assert_eq!(schema_json(&tools[4]), TASK_ID_SCHEMA_JSON);
    assert_eq!(
        tools.iter().map(|tool| tool.resource()).collect::<Vec<_>>(),
        [
            ToolResource::Shell,
            ToolResource::Read,
            ToolResource::Read,
            ToolResource::Shell,
            ToolResource::Shell
        ]
    );
    assert_eq!(tools[0].risk(), None);
    assert_eq!(tools[1].risk(), None);
    assert_eq!(tools[2].risk(), None);
    assert_eq!(
        tools[3].risk(),
        Some(ToolRisk {
            level: ToolRiskLevel::High,
            rule: "background-stdin"
        })
    );
    assert_eq!(
        tools[4].risk(),
        Some(ToolRisk {
            level: ToolRiskLevel::High,
            rule: "background-stop"
        })
    );
    let start_args = json!({"command": "echo hi"}).as_object().unwrap().clone();
    let send_args = json!({"taskId": VALID_ID, "input": "yes\n"})
        .as_object()
        .unwrap()
        .clone();
    assert_eq!(tools[0].command(&start_args).as_deref(), Some("echo hi"));
    assert_eq!(tools[1].command(&start_args), None);
    assert_eq!(tools[2].command(&start_args), None);
    assert_eq!(tools[3].command(&send_args).as_deref(), Some("yes\n"));
    assert_eq!(tools[4].command(&start_args), None);
    assert_eq!(
        tools[0].command(&json!({"command": 1}).as_object().unwrap().clone()),
        None
    );
    for tool in &tools {
        assert!(!tool.is_concurrency_safe(&Map::new()));
        assert!(tool.paths(&Map::new()).is_empty());
    }
}

#[test]
fn parse_arguments_normalizes_and_strips_unknown_keys() {
    let tools = tools();
    assert_eq!(
        serde_json::to_string(
            &parse(&tools[0], json!({"command": "echo hi", "extra": true})).unwrap()
        )
        .unwrap(),
        r#"{"command":"echo hi"}"#
    );
    assert_eq!(
        serde_json::to_string(
            &parse(
                &tools[0],
                json!({"command": "echo hi", "timeout": 1.5, "extra": 1})
            )
            .unwrap()
        )
        .unwrap(),
        r#"{"command":"echo hi","timeout":1.5}"#
    );
    assert_eq!(
        serde_json::to_string(&parse(&tools[0], json!({"command": "x", "timeout": 1})).unwrap())
            .unwrap(),
        r#"{"command":"x","timeout":1}"#
    );
    assert_eq!(
        parse(&tools[1], json!({"unexpected": 1})).unwrap(),
        json!({})
    );
    assert_eq!(
        serde_json::to_string(&parse(&tools[2], json!({"taskId": VALID_ID, "extra": 1})).unwrap())
            .unwrap(),
        format!(r#"{{"taskId":"{VALID_ID}","offset":0}}"#)
    );
    assert_eq!(
        serde_json::to_string(
            &parse(&tools[2], json!({"taskId": VALID_ID, "offset": 1.0})).unwrap()
        )
        .unwrap(),
        format!(r#"{{"taskId":"{VALID_ID}","offset":1}}"#)
    );
    assert_eq!(
        parse(
            &tools[2],
            json!({"taskId": VALID_ID, "offset": 9007199254740991_u64})
        )
        .unwrap(),
        json!({"taskId": VALID_ID, "offset": 9007199254740991_u64})
    );
    assert_eq!(
        serde_json::to_string(&parse(&tools[3], json!({"taskId": VALID_ID, "input": ""})).unwrap())
            .unwrap(),
        format!(r#"{{"taskId":"{VALID_ID}","input":""}}"#)
    );
    assert_eq!(
        serde_json::to_string(&parse(&tools[4], json!({"taskId": VALID_ID, "x": 1})).unwrap())
            .unwrap(),
        format!(r#"{{"taskId":"{VALID_ID}"}}"#)
    );
    // 65,536 个 UTF-16 码元合法（32,768 个 emoji）。
    let max_emoji = "😀".repeat(32_768);
    assert!(parse(&tools[3], json!({"taskId": VALID_ID, "input": max_emoji})).is_ok());
}

#[test]
fn uuid_validation_matches_zod_pattern() {
    for valid in [
        "00000000-0000-4000-8000-000000000000",
        "ffffffff-ffff-4fff-bfff-ffffffffffff",
        "12345678-1234-1234-9234-123456789ABC",
        "00000000-0000-0000-0000-000000000000",
        "ffffffff-ffff-ffff-ffff-ffffffffffff",
    ] {
        assert!(is_zod_uuid(valid), "{valid} should be valid");
    }
    for invalid in [
        "",
        "not-a-uuid",
        "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF",
        "00000000-0000-0000-8000-000000000000",
        "00000000-0000-9000-8000-000000000000",
        "00000000-0000-4000-7000-000000000000",
        "00000000000040008000000000000000",
        "00000000-0000-4000-8000-00000000000",
        "00000000-0000-4000-8000-0000000000000",
    ] {
        assert!(!is_zod_uuid(invalid), "{invalid} should be invalid");
    }
}

#[test]
fn parse_errors_match_zod_style_messages() {
    let tools = tools();
    let cases: Vec<(usize, Value, &str)> = vec![
        (
            0,
            json!({}),
            "command: Invalid input: expected string, received undefined",
        ),
        (
            0,
            json!({"command": ""}),
            "command: Too small: expected string to have >=1 characters",
        ),
        (
            0,
            json!({"command": 1}),
            "command: Invalid input: expected string, received number",
        ),
        (
            0,
            json!({"command": "x", "timeout": 0}),
            "timeout: Too small: expected number to be >0",
        ),
        (
            0,
            json!({"command": "x", "timeout": -1}),
            "timeout: Too small: expected number to be >0",
        ),
        (
            0,
            json!({"command": "x", "timeout": 86_401}),
            "timeout: Too big: expected number to be <=86400",
        ),
        (
            0,
            json!({"command": "x", "timeout": "1"}),
            "timeout: Invalid input: expected number, received string",
        ),
        (
            0,
            json!({"command": "x", "timeout": null}),
            "timeout: Invalid input: expected number, received null",
        ),
        (
            2,
            json!({}),
            "taskId: Invalid input: expected string, received undefined",
        ),
        (
            2,
            json!({"taskId": null}),
            "taskId: Invalid input: expected string, received null",
        ),
        (2, json!({"taskId": "bad"}), "taskId: Invalid UUID"),
        (
            2,
            json!({"taskId": VALID_ID, "offset": "1"}),
            "offset: Invalid input: expected number, received string",
        ),
        (
            2,
            json!({"taskId": VALID_ID, "offset": null}),
            "offset: Invalid input: expected number, received null",
        ),
        (
            2,
            json!({"taskId": VALID_ID, "offset": 1.5}),
            "offset: Invalid input: expected int, received number",
        ),
        (
            2,
            json!({"taskId": VALID_ID, "offset": -1.5}),
            "offset: Invalid input: expected int, received number",
        ),
        (
            2,
            json!({"taskId": VALID_ID, "offset": -1}),
            "offset: Too small: expected number to be >=0",
        ),
        (
            2,
            json!({"taskId": VALID_ID, "offset": 9_007_199_254_740_992_u64}),
            "offset: Too big: expected int to be <=9007199254740991",
        ),
        (
            3,
            json!({"taskId": VALID_ID}),
            "input: Invalid input: expected string, received undefined",
        ),
        (
            3,
            json!({"taskId": VALID_ID, "input": 1}),
            "input: Invalid input: expected string, received number",
        ),
        (
            3,
            json!({"taskId": VALID_ID, "input": "a".repeat(65_537)}),
            "input: Too big: expected string to have <=65536 characters",
        ),
        (
            3,
            json!({"taskId": VALID_ID, "input": "😀".repeat(32_769)}),
            "input: Too big: expected string to have <=65536 characters",
        ),
        (4, json!({"taskId": "bad"}), "taskId: Invalid UUID"),
    ];
    for (index, value, expected) in cases {
        assert_eq!(
            parse(&tools[index], value).unwrap_err(),
            expected,
            "tool {}",
            tools[index].name()
        );
    }
}

#[test]
fn decoder_handles_split_multibyte_sequences_independently() {
    let mut decoder = Utf8StreamDecoder::default();
    let bytes = "中".as_bytes();
    assert_eq!(decoder.write(&bytes[..1]), "");
    assert_eq!(decoder.write(&bytes[1..]), "中");
    assert_eq!(decoder.write(&bytes[..2]), "");
    assert_eq!(decoder.end(), "\u{FFFD}");
    assert_eq!(decoder.end(), "");
}

#[test]
fn execute_rejects_invalid_arguments_and_reports_empty_list_before_state_lookup() {
    let tools = tools();
    let context = ToolContext::new("session", ".");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let list = tools[1].execute(Map::new(), &context).await.unwrap();
        assert_eq!(list, ToolResult::text("No background tasks."));
        let logs_error = tools[2]
            .execute(
                json!({"taskId": VALID_ID, "offset": -1})
                    .as_object()
                    .unwrap()
                    .clone(),
                &context,
            )
            .await
            .unwrap_err();
        assert_eq!(
            logs_error.message,
            "offset: Too small: expected number to be >=0"
        );
        let send_error = tools[3]
            .execute(
                json!({"taskId": VALID_ID}).as_object().unwrap().clone(),
                &context,
            )
            .await
            .unwrap_err();
        assert_eq!(
            send_error.message,
            "input: Invalid input: expected string, received undefined"
        );
        let stop_error = tools[4]
            .execute(
                json!({"taskId": VALID_ID}).as_object().unwrap().clone(),
                &context,
            )
            .await
            .unwrap_err();
        assert_eq!(
            stop_error.message,
            format!("Unknown background task: {VALID_ID}")
        );
    });
}

#[test]
fn prune_keeps_the_latest_retained_tasks_per_session() {
    let manager = BackgroundTaskManager::default();
    {
        let mut state = lock(&manager.inner.state);
        for index in 0..(MAX_RETAINED_TASKS + 3) {
            let (started_tx, _) = watch::channel(StartSignal::Ready);
            let (closed_tx, _) = watch::channel(true);
            state.tasks.push(Arc::new(TaskEntry {
                id: format!("task-{index}"),
                session_id: "session-a".to_owned(),
                started_at: index as u64,
                pid: None,
                state: Mutex::new(TaskState {
                    status: BackgroundTaskStatus::Exited,
                    exit_code: Some(0),
                    settled: true,
                }),
                output: Mutex::new(LogRing::new()),
                stdin: AsyncMutex::new(None),
                fallback_kill: Mutex::new(None),
                started_tx,
                closed_tx,
            }));
        }
        // 其他会话不受影响。
        let (started_tx, _) = watch::channel(StartSignal::Ready);
        let (closed_tx, _) = watch::channel(true);
        state.tasks.push(Arc::new(TaskEntry {
            id: "other".to_owned(),
            session_id: "session-b".to_owned(),
            started_at: 0,
            pid: None,
            state: Mutex::new(TaskState {
                status: BackgroundTaskStatus::Exited,
                exit_code: Some(0),
                settled: true,
            }),
            output: Mutex::new(LogRing::new()),
            stdin: AsyncMutex::new(None),
            fallback_kill: Mutex::new(None),
            started_tx,
            closed_tx,
        }));
    }
    prune_tasks(&manager.inner, "session-a");
    let state = lock(&manager.inner.state);
    let a: Vec<&str> = state
        .tasks
        .iter()
        .filter(|task| task.session_id == "session-a")
        .map(|task| task.id.as_str())
        .collect();
    assert_eq!(a.len(), MAX_RETAINED_TASKS);
    assert_eq!(a.first().copied(), Some("task-3"));
    let last_id = format!("task-{}", MAX_RETAINED_TASKS + 2);
    assert_eq!(a.last().copied(), Some(last_id.as_str()));
    assert!(state.tasks.iter().any(|task| task.id == "other"));
}
