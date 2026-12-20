//! `subagent_task` 工具组与管理器的公开契约集成测试（纯内存异步 run 回调）。

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use moros_core::tools::{
    SubagentRunInput, SubagentRunResult, SubagentTaskFinished, SubagentTaskLogs,
    SubagentTaskManager, SubagentTaskManagerOptions, SubagentTaskStarted, SubagentTaskStatus,
    SubagentTaskSummary, Tool, ToolContext, ToolError, ToolResource, ToolResult,
    create_subagent_task_tools,
};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio_util::sync::CancellationToken;

const START_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"task":{"type":"string","minLength":1,"description":"Complete, self-contained instructions for the background subagent."}},"required":["task"],"additionalProperties":false}"#;
const TASK_ID_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"}},"required":["taskId"],"additionalProperties":false}"#;
const LOGS_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"taskId":{"type":"string","format":"uuid","pattern":"^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$"},"offset":{"default":0,"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["taskId","offset"],"additionalProperties":false}"#;
const LIST_SCHEMA_JSON: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{},"additionalProperties":false}"#;

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime")
        .block_on(future)
}

fn context(session_id: &str) -> ToolContext {
    ToolContext::new(session_id, PathBuf::from("."))
}

fn run_result(content: &str, ok: bool) -> SubagentRunResult {
    SubagentRunResult {
        content: content.to_owned(),
        is_error: !ok,
        changed_paths: Vec::new(),
        paused: false,
        images: Vec::new(),
        steps: 1,
        total_tokens: 10,
        duration_ms: 5,
        ok,
    }
}

fn json_args(value: Value) -> Map<String, Value> {
    value.as_object().expect("object args").clone()
}

async fn execute_tool(
    tool: &Arc<dyn Tool>,
    args: Value,
    context: &ToolContext,
) -> Result<ToolResult, ToolError> {
    tool.execute(json_args(args), context).await
}

async fn wait_until(mut predicate: impl FnMut() -> bool) -> bool {
    for _ in 0..10_000 {
        if predicate() {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

async fn wait_finished(
    records: &Arc<Mutex<Vec<SubagentTaskFinished>>>,
    id: &str,
) -> SubagentTaskFinished {
    let found = wait_until(|| records.lock().unwrap().iter().any(|record| record.id == id)).await;
    assert!(found, "finished callback for {id} was not called");
    records
        .lock()
        .unwrap()
        .iter()
        .find(|record| record.id == id)
        .cloned()
        .unwrap()
}

fn extract_started_id(content: &str) -> String {
    content
        .strip_prefix("Background subagent ")
        .and_then(|rest| rest.strip_suffix(" started."))
        .expect("start tool content format")
        .to_owned()
}

#[test]
fn tool_group_metadata_and_execute_round_trip() {
    block_on(async {
        let run_inputs = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
        let finished = Arc::new(Mutex::new(Vec::<SubagentTaskFinished>::new()));
        let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
        let run_inputs_for_run = Arc::clone(&run_inputs);
        let finished_for_cb = Arc::clone(&finished);
        let manager = Arc::new(SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |input: SubagentRunInput| {
                let run_inputs = Arc::clone(&run_inputs_for_run);
                async move {
                    run_inputs.lock().unwrap().push((
                        input.id.clone(),
                        input.session_id.clone(),
                        input.task.clone(),
                    ));
                    Ok(run_result("ok", true))
                }
            })
            .with_on_finished(move |task: SubagentTaskFinished| {
                let finished = Arc::clone(&finished_for_cb);
                async move {
                    finished.lock().unwrap().push(task);
                    Ok(())
                }
            })
            .with_on_warning({
                let warnings = Arc::clone(&warnings);
                move |message| warnings.lock().unwrap().push(message)
            }),
        ));
        let tools = create_subagent_task_tools(Arc::clone(&manager));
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
        assert_eq!(tools.len(), 4);
        for (tool, (name, description, schema)) in tools.iter().zip(expected) {
            assert_eq!(tool.name(), name);
            assert_eq!(tool.description(), description);
            assert_eq!(serde_json::to_string(&tool.parameters()).unwrap(), schema);
            assert_eq!(tool.resource(), ToolResource::Read);
            assert!(tool.risk().is_none());
            assert!(tool.command(&Map::new()).is_none());
            assert!(!tool.is_concurrency_safe(&Map::new()));
            assert!(tool.paths(&Map::new()).is_empty());
        }

        let ctx = context("session-1");
        let start_result = execute_tool(
            &tools[0],
            json!({"task": "hello", "role": "reviewer"}),
            &ctx,
        )
        .await
        .unwrap();
        assert!(!start_result.is_error);
        let id = extract_started_id(&start_result.content);
        assert_eq!(id.len(), 36);
        let finished_event = wait_finished(&finished, &id).await;
        assert_eq!(finished_event.status, SubagentTaskStatus::Exited);
        assert_eq!(finished_event.result.content, "ok");
        assert!(finished_event.result.ok);
        assert_eq!(finished_event.session_id, "session-1");
        assert_eq!(
            *run_inputs.lock().unwrap(),
            vec![(id.clone(), "session-1".to_owned(), "hello".to_owned())],
            "start tool must strip role/unknown keys before invoking run"
        );
        assert!(warnings.lock().unwrap().is_empty());

        let list_result = execute_tool(&tools[1], json!({}), &ctx).await.unwrap();
        assert_eq!(list_result.content, format!("{id} exited"));
        let logs_result = execute_tool(&tools[2], json!({"taskId": id, "offset": 0}), &ctx)
            .await
            .unwrap();
        assert_eq!(logs_result.content, "nextOffset=3\nok\n");
        let logs_offset = execute_tool(&tools[2], json!({"taskId": id, "offset": 1}), &ctx)
            .await
            .unwrap();
        assert_eq!(logs_offset.content, "nextOffset=3\nk\n");
        let stop_result = execute_tool(&tools[3], json!({"taskId": id}), &ctx)
            .await
            .unwrap();
        assert_eq!(
            stop_result.content,
            format!("Background subagent {id} stopped.")
        );
        let missing = execute_tool(
            &tools[3],
            json!({"taskId": "00000000-0000-0000-0000-000000000000"}),
            &ctx,
        )
        .await
        .unwrap_err();
        assert_eq!(
            missing.message,
            "Unknown background subagent: 00000000-0000-0000-0000-000000000000"
        );

        manager.dispose().await;
        manager.dispose().await;
        assert!(manager.list("session-1").is_empty());
        assert_eq!(finished.lock().unwrap().len(), 1);
        assert!(warnings.lock().unwrap().is_empty());
    });
}

#[test]
fn start_returns_immediately_finished_once_and_logs_resume_by_offset() {
    block_on(async {
        let (release_tx, release_rx) = oneshot::channel::<SubagentRunResult>();
        let release_rx = Arc::new(AsyncMutex::new(Some(release_rx)));
        let started = Arc::new(Mutex::new(Vec::<SubagentTaskStarted>::new()));
        let finished = Arc::new(Mutex::new(Vec::<SubagentTaskFinished>::new()));
        let started_for_cb = Arc::clone(&started);
        let finished_for_cb = Arc::clone(&finished);
        let manager = SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |_input: SubagentRunInput| {
                let release_rx = Arc::clone(&release_rx);
                async move {
                    let receiver = release_rx
                        .lock()
                        .await
                        .take()
                        .expect("run callback called once");
                    Ok(receiver.await.expect("release result"))
                }
            })
            .with_on_started(move |task: SubagentTaskStarted| {
                let started = Arc::clone(&started_for_cb);
                async move {
                    started.lock().unwrap().push(task);
                    Ok(())
                }
            })
            .with_on_finished(move |task: SubagentTaskFinished| {
                let finished = Arc::clone(&finished_for_cb);
                async move {
                    finished.lock().unwrap().push(task);
                    Ok(())
                }
            }),
        );
        let ctx = context("session-1");
        let id = manager.start("brief", &ctx).await.unwrap();
        assert_eq!(started.lock().unwrap().len(), 1);
        let started_event = started.lock().unwrap()[0].clone();
        assert_eq!(started_event.id, id);
        assert_eq!(started_event.session_id, "session-1");
        assert_eq!(started_event.task, "brief");
        assert!(finished.lock().unwrap().is_empty());
        assert_eq!(
            manager.list("session-1"),
            vec![SubagentTaskSummary {
                id: id.clone(),
                status: SubagentTaskStatus::Running,
            }]
        );

        manager.append_log("session-1", &id, "hello").unwrap();
        assert_eq!(
            manager.logs("session-1", &id, 0).unwrap(),
            SubagentTaskLogs {
                text: "hello\n".to_owned(),
                next_offset: 6,
                truncated: false,
            }
        );

        release_tx
            .send(run_result("done", true))
            .expect("release receiver alive");
        let finished_event = wait_finished(&finished, &id).await;
        manager.stop("session-1", &id).await.unwrap();
        assert_eq!(finished_event.status, SubagentTaskStatus::Exited);
        assert_eq!(finished_event.id, id);
        assert_eq!(finished_event.session_id, "session-1");
        let result = &finished_event.result;
        assert_eq!(result.content, "done");
        assert_eq!(result.steps, 1);
        assert_eq!(result.total_tokens, 10);
        assert_eq!(result.duration_ms, 5);
        assert!(result.ok);
        assert!(!result.paused);
        assert!(!result.is_error);
        assert!(result.changed_paths.is_empty());
        assert!(result.images.is_empty());

        assert_eq!(
            manager.list("session-1"),
            vec![SubagentTaskSummary {
                id: id.clone(),
                status: SubagentTaskStatus::Exited,
            }]
        );
        assert_eq!(
            manager.logs("session-1", &id, 6).unwrap(),
            SubagentTaskLogs {
                text: "done\n".to_owned(),
                next_offset: 11,
                truncated: false,
            }
        );
        assert_eq!(
            manager.logs("session-1", &id, 0).unwrap(),
            SubagentTaskLogs {
                text: "hello\ndone\n".to_owned(),
                next_offset: 11,
                truncated: false,
            }
        );
        assert_eq!(started.lock().unwrap().len(), 1);
        assert_eq!(finished.lock().unwrap().len(), 1);
        manager.dispose().await;
        assert_eq!(finished.lock().unwrap().len(), 1);
        assert!(manager.list("session-1").is_empty());
    });
}

#[test]
fn stop_aborts_run_preserves_stopped_and_tools_format() {
    block_on(async {
        let finished = Arc::new(Mutex::new(Vec::<SubagentTaskFinished>::new()));
        let signals = Arc::new(Mutex::new(Vec::<CancellationToken>::new()));
        let finished_for_cb = Arc::clone(&finished);
        let signals_for_run = Arc::clone(&signals);
        let manager = Arc::new(SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |input: SubagentRunInput| {
                let signals = Arc::clone(&signals_for_run);
                async move {
                    signals.lock().unwrap().push(input.signal.clone());
                    input.log("progress".to_owned());
                    input.signal.cancelled().await;
                    Ok(run_result("cancelled", false))
                }
            })
            .with_on_finished(move |task: SubagentTaskFinished| {
                let finished = Arc::clone(&finished_for_cb);
                async move {
                    finished.lock().unwrap().push(task);
                    Ok(())
                }
            }),
        ));
        let tools = create_subagent_task_tools(Arc::clone(&manager));
        let ctx = context("session-1");
        let id = manager.start("long-running", &ctx).await.unwrap();
        assert!(
            wait_until(|| !signals.lock().unwrap().is_empty()).await,
            "run callback started"
        );
        let signal = signals.lock().unwrap()[0].clone();
        assert!(!signal.is_cancelled());
        assert!(
            wait_until(|| {
                manager
                    .logs("session-1", &id, 0)
                    .is_ok_and(|logs| logs.text == "progress\n")
            })
            .await
        );

        let list_result = execute_tool(&tools[1], json!({}), &ctx).await.unwrap();
        assert_eq!(list_result.content, format!("{id} running"));
        let logs_result = execute_tool(&tools[2], json!({"taskId": id, "offset": 0}), &ctx)
            .await
            .unwrap();
        assert_eq!(logs_result.content, "nextOffset=9\nprogress\n");

        let stop_result = execute_tool(&tools[3], json!({"taskId": id}), &ctx)
            .await
            .unwrap();
        assert_eq!(
            stop_result.content,
            format!("Background subagent {id} stopped.")
        );
        assert!(signal.is_cancelled());
        let events = finished.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, id);
        assert_eq!(events[0].status, SubagentTaskStatus::Stopped);
        assert_eq!(events[0].result.content, "cancelled");
        assert!(!events[0].result.ok);
        assert!(events[0].result.is_error);
        assert_eq!(
            manager.list("session-1"),
            vec![SubagentTaskSummary {
                id: id.clone(),
                status: SubagentTaskStatus::Stopped,
            }]
        );
        let list_after = execute_tool(&tools[1], json!({}), &ctx).await.unwrap();
        assert_eq!(list_after.content, format!("{id} stopped"));
        let logs_after = execute_tool(&tools[2], json!({"taskId": id, "offset": 0}), &ctx)
            .await
            .unwrap();
        assert_eq!(logs_after.content, "nextOffset=19\nprogress\ncancelled\n");
        assert!(!logs_after.content.contains("Subagent failed"));

        let stop_again = execute_tool(&tools[3], json!({"taskId": id}), &ctx)
            .await
            .unwrap();
        assert_eq!(
            stop_again.content,
            format!("Background subagent {id} stopped.")
        );
        assert_eq!(finished.lock().unwrap().len(), 1);
        manager.dispose().await;
        assert_eq!(finished.lock().unwrap().len(), 1);
    });
}

#[test]
fn failed_run_and_ok_false_result_map_to_error_status() {
    block_on(async {
        let finished = Arc::new(Mutex::new(Vec::<SubagentTaskFinished>::new()));
        let finished_for_cb = Arc::clone(&finished);
        let manager = SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |input: SubagentRunInput| async move {
                if input.task == "boom" {
                    Err("boom".to_owned())
                } else {
                    Ok(run_result("nope", false))
                }
            })
            .with_on_finished(move |task: SubagentTaskFinished| {
                let finished = Arc::clone(&finished_for_cb);
                async move {
                    finished.lock().unwrap().push(task);
                    Ok(())
                }
            }),
        );
        let ctx = context("session-1");
        let failed_id = manager.start("boom", &ctx).await.unwrap();
        let failed_event = wait_finished(&finished, &failed_id).await;
        manager.stop("session-1", &failed_id).await.unwrap();
        assert_eq!(failed_event.status, SubagentTaskStatus::Error);
        let result = &failed_event.result;
        assert_eq!(result.content, "Subagent failed: boom");
        assert!(result.is_error);
        assert!(!result.ok);
        assert!(!result.paused);
        assert_eq!(result.steps, 0);
        assert_eq!(result.total_tokens, 0);
        assert!(result.changed_paths.is_empty());
        assert!(result.images.is_empty());
        let failed_logs = manager.logs("session-1", &failed_id, 0).unwrap();
        assert_eq!(failed_logs.text, "Subagent failed: boom\n");
        assert_eq!(
            failed_logs.next_offset,
            "Subagent failed: boom\n".len() as u64
        );
        assert!(!failed_logs.truncated);

        let not_ok_id = manager.start("nope", &ctx).await.unwrap();
        let not_ok_event = wait_finished(&finished, &not_ok_id).await;
        manager.stop("session-1", &not_ok_id).await.unwrap();
        assert_eq!(not_ok_event.status, SubagentTaskStatus::Error);
        assert_eq!(not_ok_event.result.content, "nope");
        assert!(not_ok_event.result.is_error);
        assert!(!not_ok_event.result.ok);
        assert_eq!(not_ok_event.result.steps, 1);
        assert_eq!(not_ok_event.result.total_tokens, 10);
        assert_eq!(not_ok_event.result.duration_ms, 5);
        let not_ok_logs = manager.logs("session-1", &not_ok_id, 0).unwrap();
        assert_eq!(not_ok_logs.text, "nope\n");
        assert_eq!(
            manager.list("session-1"),
            vec![
                SubagentTaskSummary {
                    id: failed_id,
                    status: SubagentTaskStatus::Error,
                },
                SubagentTaskSummary {
                    id: not_ok_id,
                    status: SubagentTaskStatus::Error,
                },
            ]
        );
        manager.dispose().await;
        assert_eq!(finished.lock().unwrap().len(), 2);
    });
}

#[test]
fn on_started_failure_notifies_finished_and_cleans_up() {
    block_on(async {
        let run_calls = Arc::new(AtomicUsize::new(0));
        let finished = Arc::new(Mutex::new(Vec::<SubagentTaskFinished>::new()));
        let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
        let run_calls_for_run = Arc::clone(&run_calls);
        let finished_for_cb = Arc::clone(&finished);
        let manager = SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |_input: SubagentRunInput| {
                let run_calls = Arc::clone(&run_calls_for_run);
                async move {
                    run_calls.fetch_add(1, Ordering::SeqCst);
                    Ok(run_result("unused", true))
                }
            })
            .with_on_started(|_task: SubagentTaskStarted| async { Err("lease failed".to_owned()) })
            .with_on_finished(move |task: SubagentTaskFinished| {
                let finished = Arc::clone(&finished_for_cb);
                async move {
                    finished.lock().unwrap().push(task);
                    Ok(())
                }
            })
            .with_on_warning({
                let warnings = Arc::clone(&warnings);
                move |message| warnings.lock().unwrap().push(message)
            }),
        );
        let ctx = context("session-1");
        let error = manager.start("brief", &ctx).await.unwrap_err();
        assert_eq!(error, "lease failed");
        assert_eq!(run_calls.load(Ordering::SeqCst), 0);
        let events = finished.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].status, SubagentTaskStatus::Error);
        assert_eq!(events[0].result.content, "Subagent failed: lease failed");
        assert!(events[0].result.is_error);
        assert!(!events[0].result.ok);
        assert_eq!(events[0].result.steps, 0);
        assert_eq!(events[0].result.total_tokens, 0);
        assert!(!events[0].result.paused);
        assert!(manager.list("session-1").is_empty());
        assert!(!manager.has_running("session-1"));
        let unknown = events[0].id.clone();
        assert_eq!(
            manager.logs("session-1", &unknown, 0).unwrap_err(),
            format!("Unknown background subagent: {unknown}")
        );
        assert!(warnings.lock().unwrap().is_empty());
        manager.dispose().await;
        assert_eq!(finished.lock().unwrap().len(), 1);
    });
}

#[test]
fn on_finished_failure_only_warns_without_mutating_status_or_repeating() {
    block_on(async {
        let finished_calls = Arc::new(AtomicUsize::new(0));
        let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
        let finished_calls_for_cb = Arc::clone(&finished_calls);
        let manager = SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |input: SubagentRunInput| async move {
                if input.task == "ok" {
                    Ok(run_result("done", true))
                } else {
                    Err("boom".to_owned())
                }
            })
            .with_on_finished(move |_task: SubagentTaskFinished| {
                let finished_calls = Arc::clone(&finished_calls_for_cb);
                async move {
                    finished_calls.fetch_add(1, Ordering::SeqCst);
                    Err("notify failed".to_owned())
                }
            })
            .with_on_warning({
                let warnings = Arc::clone(&warnings);
                move |message| warnings.lock().unwrap().push(message)
            }),
        );
        let ctx = context("session-1");
        let ok_id = manager.start("ok", &ctx).await.unwrap();
        assert!(
            wait_until(|| warnings.lock().unwrap().len() == 1).await,
            "warning for finished failure"
        );
        manager.stop("session-1", &ok_id).await.unwrap();
        assert_eq!(
            warnings.lock().unwrap().as_slice(),
            ["Background subagent notification failed: notify failed"]
        );
        assert_eq!(
            manager.list("session-1"),
            vec![SubagentTaskSummary {
                id: ok_id.clone(),
                status: SubagentTaskStatus::Exited,
            }]
        );
        assert_eq!(manager.logs("session-1", &ok_id, 0).unwrap().text, "done\n");
        assert_eq!(finished_calls.load(Ordering::SeqCst), 1);

        let fail_id = manager.start("fail", &ctx).await.unwrap();
        assert!(
            wait_until(|| warnings.lock().unwrap().len() == 2).await,
            "warning for finished failure on failed run"
        );
        manager.stop("session-1", &fail_id).await.unwrap();
        assert_eq!(
            manager.list("session-1"),
            vec![
                SubagentTaskSummary {
                    id: ok_id.clone(),
                    status: SubagentTaskStatus::Exited,
                },
                SubagentTaskSummary {
                    id: fail_id.clone(),
                    status: SubagentTaskStatus::Error,
                },
            ]
        );
        assert_eq!(
            manager.logs("session-1", &fail_id, 0).unwrap().text,
            "Subagent failed: boom\n"
        );
        assert_eq!(finished_calls.load(Ordering::SeqCst), 2);
        let warnings = warnings.lock().unwrap().clone();
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings
                .iter()
                .all(|message| message == "Background subagent notification failed: notify failed")
        );
        manager.dispose().await;
        assert_eq!(finished_calls.load(Ordering::SeqCst), 2);
    });
}

#[test]
fn session_isolation_active_limit_abort_and_dispose() {
    block_on(async {
        let finished = Arc::new(Mutex::new(Vec::<SubagentTaskFinished>::new()));
        let signals = Arc::new(Mutex::new(Vec::<CancellationToken>::new()));
        let finished_for_cb = Arc::clone(&finished);
        let signals_for_run = Arc::clone(&signals);
        let manager = Arc::new(SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |input: SubagentRunInput| {
                let signals = Arc::clone(&signals_for_run);
                async move {
                    signals.lock().unwrap().push(input.signal.clone());
                    input.signal.cancelled().await;
                    Ok(run_result("cancelled", false))
                }
            })
            .with_on_finished(move |task: SubagentTaskFinished| {
                let finished = Arc::clone(&finished_for_cb);
                async move {
                    finished.lock().unwrap().push(task);
                    Ok(())
                }
            }),
        ));
        let ctx = context("session-1");
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let mut pre_cancelled = context("session-1");
        pre_cancelled.signal = Some(cancelled);
        assert_eq!(
            manager.start("never", &pre_cancelled).await.unwrap_err(),
            "Background subagent start aborted"
        );
        assert!(manager.list("session-1").is_empty());
        assert!(!manager.has_running("session-1"));

        let mut ids = Vec::new();
        for index in 0..8 {
            ids.push(manager.start(&format!("task-{index}"), &ctx).await.unwrap());
        }
        assert_eq!(manager.list("session-1").len(), 8);
        assert!(manager.has_running("session-1"));
        assert_eq!(
            manager.start("overflow", &ctx).await.unwrap_err(),
            "Too many background subagents are running (maximum 8)"
        );
        assert_eq!(manager.list("session-1").len(), 8);

        assert!(manager.list("other").is_empty());
        assert!(!manager.has_running("other"));
        assert_eq!(
            manager.logs("other", &ids[0], 0).unwrap_err(),
            format!("Unknown background subagent: {}", ids[0])
        );
        assert_eq!(
            manager.stop("other", &ids[0]).await.unwrap_err(),
            format!("Unknown background subagent: {}", ids[0])
        );
        let other_tools = create_subagent_task_tools(Arc::clone(&manager));
        let other_ctx = context("other");
        let list_result = execute_tool(&other_tools[1], json!({}), &other_ctx)
            .await
            .unwrap();
        assert_eq!(list_result.content, "No background subagents.");

        manager.dispose().await;
        assert_eq!(finished.lock().unwrap().len(), 8);
        assert!(
            finished
                .lock()
                .unwrap()
                .iter()
                .all(|event| event.status == SubagentTaskStatus::Stopped
                    && event.result.content == "cancelled")
        );
        assert!(
            signals
                .lock()
                .unwrap()
                .iter()
                .all(CancellationToken::is_cancelled)
        );
        assert!(manager.list("session-1").is_empty());
        assert!(!manager.has_running("session-1"));
        manager.dispose().await;
        assert_eq!(finished.lock().unwrap().len(), 8);
        assert_eq!(
            manager.start("after-dispose", &ctx).await.unwrap_err(),
            "Subagent task manager is disposed"
        );
        assert!(manager.list("session-1").is_empty());
    });
}

#[test]
fn parent_signal_propagates_forget_session_keeps_running_and_has_running_tracks_settled() {
    block_on(async {
        let finished = Arc::new(Mutex::new(Vec::<SubagentTaskFinished>::new()));
        let signals = Arc::new(Mutex::new(Vec::<CancellationToken>::new()));
        let finished_for_cb = Arc::clone(&finished);
        let signals_for_run = Arc::clone(&signals);
        let manager = SubagentTaskManager::new(
            SubagentTaskManagerOptions::new(move |input: SubagentRunInput| {
                let signals = Arc::clone(&signals_for_run);
                async move {
                    signals.lock().unwrap().push(input.signal.clone());
                    match input.task.as_str() {
                        "quick" => {
                            input.log("step=1".to_owned());
                            Ok(run_result("quick done", true))
                        }
                        "long" => {
                            input.log("running".to_owned());
                            input.signal.cancelled().await;
                            Ok(run_result("long cancelled", false))
                        }
                        _ => {
                            input.signal.cancelled().await;
                            Ok(run_result("parent cancelled", false))
                        }
                    }
                }
            })
            .with_on_finished(move |task: SubagentTaskFinished| {
                let finished = Arc::clone(&finished_for_cb);
                async move {
                    finished.lock().unwrap().push(task);
                    Ok(())
                }
            }),
        );
        let ctx = context("session-1");
        let quick_id = manager.start("quick", &ctx).await.unwrap();
        let quick_event = wait_finished(&finished, &quick_id).await;
        assert_eq!(quick_event.status, SubagentTaskStatus::Exited);
        manager.stop("session-1", &quick_id).await.unwrap();
        assert!(!manager.has_running("session-1"));

        let long_id = manager.start("long", &ctx).await.unwrap();
        assert!(
            wait_until(|| signals.lock().unwrap().len() >= 2).await,
            "long run started"
        );
        assert!(manager.has_running("session-1"));
        assert_eq!(manager.list("session-1").len(), 2);
        manager.forget_session("session-1");
        assert_eq!(
            manager.list("session-1"),
            vec![SubagentTaskSummary {
                id: long_id.clone(),
                status: SubagentTaskStatus::Running,
            }]
        );
        assert_eq!(
            manager.logs("session-1", &quick_id, 0).unwrap_err(),
            format!("Unknown background subagent: {quick_id}")
        );
        assert!(
            wait_until(|| {
                manager
                    .logs("session-1", &long_id, 0)
                    .is_ok_and(|logs| logs.text == "running\n")
            })
            .await
        );

        let parent_token = CancellationToken::new();
        let mut parent_ctx = context("session-2");
        parent_ctx.signal = Some(parent_token.clone());
        let parent_id = manager.start("parent", &parent_ctx).await.unwrap();
        let parent_signal_index = signals.lock().unwrap().len() - 1;
        assert!(!signals.lock().unwrap()[parent_signal_index].is_cancelled());
        parent_token.cancel();
        let parent_event = wait_finished(&finished, &parent_id).await;
        assert!(signals.lock().unwrap()[parent_signal_index].is_cancelled());
        manager.stop("session-2", &parent_id).await.unwrap();
        assert_eq!(parent_event.status, SubagentTaskStatus::Error);
        assert_eq!(parent_event.result.content, "parent cancelled");
        assert!(parent_event.result.is_error);
        assert!(!parent_event.result.ok);
        assert_eq!(
            manager.list("session-2"),
            vec![SubagentTaskSummary {
                id: parent_id,
                status: SubagentTaskStatus::Error,
            }]
        );

        manager.stop("session-1", &long_id).await.unwrap();
        let long_event = wait_finished(&finished, &long_id).await;
        assert_eq!(long_event.status, SubagentTaskStatus::Stopped);
        assert_eq!(long_event.result.content, "long cancelled");
        assert!(!manager.has_running("session-1"));
        assert_eq!(finished.lock().unwrap().len(), 3);
        manager.forget_session("session-1");
        assert!(manager.list("session-1").is_empty());
        assert_eq!(manager.list("session-2").len(), 1);
        manager.dispose().await;
        assert_eq!(finished.lock().unwrap().len(), 3);
        assert!(manager.list("session-2").is_empty());
    });
}
