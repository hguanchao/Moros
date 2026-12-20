//! `background_task` 工具组与管理器的公开契约集成测试（真实子进程）。

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moros_core::tools::{
    BackgroundTaskFinished, BackgroundTaskManager, BackgroundTaskManagerOptions,
    BackgroundTaskOptions, BackgroundTaskStarted, BackgroundTaskStatus, BackgroundTaskSummary,
    Tool, ToolContext, ToolFuture, ToolResource, ToolRisk, ToolRiskLevel,
    create_background_task_tools,
};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const VALID_ID: &str = "00000000-0000-4000-8000-000000000000";
const START_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"command":{"type":"string","minLength":1,"description":"Command to run in the background from the workspace root."},"timeout":{"description":"Optional timeout in seconds.","type":"number","exclusiveMinimum":0,"maximum":86400}},"required":["command"],"additionalProperties":false}"#;
const TASK_ID_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"}},"required":["taskId"],"additionalProperties":false}"#;
const LOGS_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"offset":{"default":0,"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["taskId","offset"],"additionalProperties":false}"#;
const INPUT_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"input":{"type":"string","maxLength":65536}},"required":["taskId","input"],"additionalProperties":false}"#;
const EMPTY_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{},"additionalProperties":false}"#;

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime")
        .block_on(future)
}

fn platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn shell_options() -> BackgroundTaskOptions {
    BackgroundTaskOptions {
        shell_path: Some(if cfg!(windows) {
            "cmd.exe".to_owned()
        } else {
            "/bin/sh".to_owned()
        }),
        platform: Some(platform().to_owned()),
        env: None,
    }
}

fn context(session_id: &str) -> ToolContext {
    ToolContext::new(session_id, std::env::temp_dir())
}

fn print_command(text: &str) -> String {
    format!("echo {text}")
}

fn exit_command(code: i32) -> String {
    if cfg!(windows) {
        format!("exit /b {code}")
    } else {
        format!("exit {code}")
    }
}

fn long_command() -> String {
    if cfg!(windows) {
        "ping -n 30 127.0.0.1 > nul".to_owned()
    } else {
        "sleep 30".to_owned()
    }
}

fn two_output_command() -> String {
    if cfg!(windows) {
        "echo first & ping -n 2 127.0.0.1 > nul & echo second".to_owned()
    } else {
        "echo first; sleep 1; echo second".to_owned()
    }
}

fn tools() -> Vec<Arc<dyn Tool>> {
    create_background_task_tools(Arc::new(BackgroundTaskManager::default()), shell_options())
}

fn schema_json(tool: &Arc<dyn Tool>) -> String {
    serde_json::to_string(&Value::Object(tool.parameters())).unwrap()
}

fn args(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

async fn wait_until<F>(mut predicate: F)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if predicate() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition was not met within 10 seconds"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_for_logs(
    manager: &BackgroundTaskManager,
    session_id: &str,
    task_id: &str,
    needle: &str,
) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(logs) = manager.logs(session_id, task_id, 0)
            && logs.text.contains(needle)
        {
            return logs.text;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "log {needle:?} was not observed within 10 seconds"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_for_summary<F>(
    manager: &BackgroundTaskManager,
    session_id: &str,
    task_id: &str,
    mut predicate: F,
) -> BackgroundTaskSummary
where
    F: FnMut(&BackgroundTaskSummary) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(summary) = manager
            .list(session_id)
            .into_iter()
            .find(|task| task.id == task_id && predicate(task))
        {
            return summary;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "task {task_id} did not reach the expected state within 10 seconds"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[test]
fn metadata_schemas_parse_and_risk_contract() {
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
    assert!(!tools[0].is_concurrency_safe(&Map::new()));
    assert_eq!(
        tools[0]
            .command(&args(json!({"command": "echo hi"})))
            .as_deref(),
        Some("echo hi")
    );
    assert_eq!(
        tools[3]
            .command(&args(json!({"taskId": VALID_ID, "input": "yes\n"})))
            .as_deref(),
        Some("yes\n")
    );
    assert_eq!(
        tools[2]
            .parse_arguments(&args(json!({"taskId": VALID_ID})))
            .unwrap(),
        args(json!({"taskId": VALID_ID, "offset": 0}))
    );
    assert_eq!(
        tools[0]
            .parse_arguments(&args(
                json!({"command": "echo hi", "timeout": 1.5, "extra": 1})
            ))
            .unwrap(),
        args(json!({"command": "echo hi", "timeout": 1.5}))
    );
    assert_eq!(
        tools[0]
            .parse_arguments(&args(json!({"command": "x", "timeout": 0})))
            .unwrap_err(),
        "timeout: Too small: expected number to be >0"
    );
    assert_eq!(
        tools[2]
            .parse_arguments(&args(json!({"taskId": "bad"})))
            .unwrap_err(),
        "taskId: Invalid UUID"
    );
    assert_eq!(
        tools[3]
            .parse_arguments(&args(
                json!({"taskId": VALID_ID, "input": "a".repeat(65_537)})
            ))
            .unwrap_err(),
        "input: Too big: expected string to have <=65536 characters"
    );
}

#[test]
fn start_list_logs_write_stop_and_session_isolation() {
    block_on(async {
        let manager = Arc::new(BackgroundTaskManager::default());
        let options = shell_options();
        let first = context("first");
        assert!(manager.list("first").is_empty());

        let id = manager
            .start(&two_output_command(), &first, &options, None)
            .await
            .unwrap();
        assert!(uuid::Uuid::parse_str(&id).is_ok());
        let running_page = wait_for_logs(&manager, "first", &id, "first").await;
        assert!(!running_page.contains("second"));
        let first_page = manager.logs("first", &id, 0).unwrap();
        assert!(!first_page.truncated);
        let offset = first_page.next_offset;
        let finished = wait_for_summary(&manager, "first", &id, |task| {
            task.status == BackgroundTaskStatus::Exited
        })
        .await;
        assert_eq!(finished.exit_code, Some(0));
        let next = manager.logs("first", &id, offset).unwrap();
        assert!(next.text.contains("second"));
        assert!(next.next_offset > offset);
        assert!(!next.truncated);
        let same = manager.logs("first", &id, offset).unwrap();
        assert_eq!(same, next);
        let tail = manager.logs("first", &id, next.next_offset - 1).unwrap();
        assert!(!tail.truncated);
        assert_eq!(tail.text, next.text.chars().last().unwrap().to_string());
        let beyond = manager.logs("first", &id, next.next_offset + 5).unwrap();
        assert!(beyond.text.is_empty());
        assert!(!beyond.truncated);
        assert_eq!(beyond.next_offset, next.next_offset);

        assert!(manager.list("other").is_empty());
        let unknown = format!("Unknown background task: {id}");
        assert_eq!(manager.logs("other", &id, 0).unwrap_err(), unknown);
        assert_eq!(manager.write("other", &id, "x").await.unwrap_err(), unknown);
        assert_eq!(manager.stop("other", &id).await.unwrap_err(), unknown);

        let nonzero = manager
            .start(&exit_command(4), &first, &options, None)
            .await
            .unwrap();
        let exited = wait_for_summary(&manager, "first", &nonzero, |task| {
            task.status == BackgroundTaskStatus::Exited
        })
        .await;
        assert_eq!(exited.exit_code, Some(4));
        assert_eq!(
            manager.write("first", &nonzero, "x").await.unwrap_err(),
            format!("Background task {nonzero} is not running")
        );

        let long_id = manager
            .start(&long_command(), &first, &options, None)
            .await
            .unwrap();
        assert!(manager.has_running("first"));
        manager.write("first", &long_id, "yes\n").await.unwrap();
        manager.stop("first", &long_id).await.unwrap();
        manager.stop("first", &long_id).await.unwrap();
        let stopped = manager
            .list("first")
            .into_iter()
            .find(|task| task.id == long_id)
            .unwrap();
        assert_eq!(stopped.status, BackgroundTaskStatus::Stopped);
        assert!(!manager.has_running("first"));

        let running_id = manager
            .start(&long_command(), &first, &options, None)
            .await
            .unwrap();
        manager.forget_session("first");
        let remaining: Vec<String> = manager
            .list("first")
            .into_iter()
            .map(|task| task.id)
            .collect();
        assert!(remaining.contains(&running_id));
        assert!(!remaining.contains(&nonzero));
        assert!(!remaining.contains(&long_id));
        assert!(!remaining.contains(&id));

        manager.dispose().await;
    });
}

#[test]
fn callbacks_wait_for_started_and_fire_finished_once() {
    block_on(async {
        let gate = Arc::new(Notify::new());
        let started = Arc::new(Mutex::new(Vec::new()));
        let finished = Arc::new(Mutex::new(Vec::new()));
        let options = {
            let gate = gate.clone();
            let started_log = started.clone();
            let finished_log = finished.clone();
            BackgroundTaskManagerOptions {
                now: Some(Arc::new(|| 42)),
                on_started: Some(Arc::new(
                    move |task: BackgroundTaskStarted| -> ToolFuture<'static, Result<(), String>> {
                        let gate = gate.clone();
                        let started_log = started_log.clone();
                        Box::pin(async move {
                            started_log.lock().unwrap().push(task);
                            gate.notified().await;
                            Ok(())
                        })
                    },
                )),
                on_finished: Some(Arc::new(
                    move |task: BackgroundTaskFinished| -> ToolFuture<'static, Result<(), String>> {
                        let finished_log = finished_log.clone();
                        Box::pin(async move {
                            finished_log.lock().unwrap().push(task);
                            Ok(())
                        })
                    },
                )),
                on_warning: None,
            }
        };
        let manager = Arc::new(BackgroundTaskManager::new(options));
        let start = {
            let manager = manager.clone();
            let command = print_command("fast");
            let context = context("first");
            let shell = shell_options();
            tokio::spawn(async move { manager.start(&command, &context, &shell, None).await })
        };
        wait_until(|| !started.lock().unwrap().is_empty()).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            finished.lock().unwrap().is_empty(),
            "on_finished must wait until on_started resolves"
        );
        gate.notify_one();
        let id = start.await.unwrap().unwrap();
        wait_until(|| finished.lock().unwrap().len() == 1).await;
        assert_eq!(
            started.lock().unwrap().as_slice(),
            &[BackgroundTaskStarted {
                id: id.clone(),
                session_id: "first".to_owned()
            }]
        );
        assert_eq!(
            finished.lock().unwrap().as_slice(),
            &[BackgroundTaskFinished {
                id: id.clone(),
                session_id: "first".to_owned(),
                status: BackgroundTaskStatus::Exited,
                exit_code: 0
            }]
        );
        let summary = manager
            .list("first")
            .into_iter()
            .find(|task| task.id == id)
            .unwrap();
        assert_eq!(summary.started_at, 42);
        manager.stop("first", &id).await.unwrap();
        manager.dispose().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(finished.lock().unwrap().len(), 1);
        assert_eq!(started.lock().unwrap().len(), 1);
    });
}

#[test]
fn failed_started_cleans_up_without_finished() {
    block_on(async {
        let finished = Arc::new(Mutex::new(Vec::new()));
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let options =
            {
                let finished = finished.clone();
                let warnings = warnings.clone();
                BackgroundTaskManagerOptions {
                on_started: Some(Arc::new(|_| {
                    Box::pin(async { Err("write failed".to_owned()) })
                })),
                on_finished: Some(Arc::new(
                    move |task: BackgroundTaskFinished| -> ToolFuture<'static, Result<(), String>> {
                        let finished = finished.clone();
                        Box::pin(async move {
                            finished.lock().unwrap().push(task);
                            Ok(())
                        })
                    },
                )),
                on_warning: Some(Arc::new(move |message| warnings.lock().unwrap().push(message))),
                ..Default::default()
            }
            };
        let manager = Arc::new(BackgroundTaskManager::new(options));
        let error = manager
            .start(&long_command(), &context("first"), &shell_options(), None)
            .await
            .unwrap_err();
        assert_eq!(error, "write failed");
        assert!(manager.list("first").is_empty());
        assert!(finished.lock().unwrap().is_empty());
        assert!(warnings.lock().unwrap().is_empty());
        manager.dispose().await;
    });
}

#[test]
fn timeout_stop_and_dispose_each_finish_once() {
    block_on(async {
        let finished = Arc::new(Mutex::new(Vec::new()));
        let options = {
            let finished = finished.clone();
            BackgroundTaskManagerOptions {
                on_finished: Some(Arc::new(
                    move |task: BackgroundTaskFinished| -> ToolFuture<'static, Result<(), String>> {
                        let finished = finished.clone();
                        Box::pin(async move {
                            finished.lock().unwrap().push(task);
                            Ok(())
                        })
                    },
                )),
                ..Default::default()
            }
        };
        let manager = Arc::new(BackgroundTaskManager::new(options));
        let context = context("first");
        let shell = shell_options();
        let timeout_id = manager
            .start(&long_command(), &context, &shell, Some(0.2))
            .await
            .unwrap();
        let stop_id = manager
            .start(&long_command(), &context, &shell, Some(30.0))
            .await
            .unwrap();
        let dispose_id = manager
            .start(&long_command(), &context, &shell, None)
            .await
            .unwrap();

        wait_until(|| {
            finished
                .lock()
                .unwrap()
                .iter()
                .any(|task| task.id == timeout_id && task.status == BackgroundTaskStatus::Timeout)
        })
        .await;
        let timeout_summary = manager
            .list("first")
            .into_iter()
            .find(|task| task.id == timeout_id)
            .unwrap();
        assert_eq!(timeout_summary.status, BackgroundTaskStatus::Timeout);
        assert!(timeout_summary.exit_code.is_some());

        manager.stop("first", &stop_id).await.unwrap();
        manager.stop("first", &stop_id).await.unwrap();
        manager.stop("first", &timeout_id).await.unwrap();
        manager.dispose().await;
        manager.dispose().await;
        wait_until(|| finished.lock().unwrap().len() == 3).await;

        let mut statuses: Vec<(String, BackgroundTaskStatus)> = finished
            .lock()
            .unwrap()
            .iter()
            .map(|task| (task.id.clone(), task.status))
            .collect();
        statuses.sort_by(|left, right| left.0.cmp(&right.0));
        let mut expected = vec![
            (timeout_id.clone(), BackgroundTaskStatus::Timeout),
            (stop_id.clone(), BackgroundTaskStatus::Stopped),
            (dispose_id.clone(), BackgroundTaskStatus::Stopped),
        ];
        expected.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(statuses, expected);
        assert!(manager.list("first").is_empty());
        assert_eq!(
            manager
                .start(&print_command("x"), &context, &shell, None)
                .await
                .unwrap_err(),
            "Background task manager is disposed"
        );
        assert_eq!(
            manager.stop("first", &stop_id).await.unwrap_err(),
            format!("Unknown background task: {stop_id}")
        );
    });
}

#[test]
fn cancellation_and_active_limit_apply_before_spawn() {
    block_on(async {
        let manager = Arc::new(BackgroundTaskManager::default());
        let shell = shell_options();
        let mut cancelled = context("first");
        let token = CancellationToken::new();
        token.cancel();
        cancelled.signal = Some(token);
        assert_eq!(
            manager
                .start(&long_command(), &cancelled, &shell, None)
                .await
                .unwrap_err(),
            "Background task start aborted"
        );
        assert!(manager.list("first").is_empty());

        let context = context("first");
        for _ in 0..16 {
            manager
                .start(&long_command(), &context, &shell, None)
                .await
                .unwrap();
        }
        assert_eq!(manager.list("first").len(), 16);
        assert_eq!(
            manager
                .start(&long_command(), &context, &shell, None)
                .await
                .unwrap_err(),
            "Too many background tasks are running (maximum 16)"
        );
        assert_eq!(manager.list("first").len(), 16);
        manager.dispose().await;
        assert!(manager.list("first").is_empty());
    });
}

#[test]
fn finished_failure_reports_warning_and_still_settles() {
    block_on(async {
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let options = {
            let warnings = warnings.clone();
            BackgroundTaskManagerOptions {
                on_finished: Some(Arc::new(|_| {
                    Box::pin(async { Err("notify failed".to_owned()) })
                })),
                on_warning: Some(Arc::new(move |message| {
                    warnings.lock().unwrap().push(message)
                })),
                ..Default::default()
            }
        };
        let manager = Arc::new(BackgroundTaskManager::new(options));
        let id = manager
            .start(
                &print_command("x"),
                &context("first"),
                &shell_options(),
                None,
            )
            .await
            .unwrap();
        wait_until(|| !warnings.lock().unwrap().is_empty()).await;
        assert_eq!(
            warnings.lock().unwrap().as_slice(),
            &["Background task notification failed: notify failed".to_owned()]
        );
        manager.stop("first", &id).await.unwrap();
        assert_eq!(warnings.lock().unwrap().len(), 1);
        manager.dispose().await;
    });
}
