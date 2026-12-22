use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moros_core::agent_loop::AgentLoopInput;
use moros_core::events::{
    AbortReason, BackgroundTaskStatus, BreakpointReason, Event, ImageMediaType, Mode,
    SubagentStatus, UserInputPayload,
};
use moros_core::llm::{CanonicalMessage, UserContent};
use moros_core::memory::{FileMemoryStore, MemoryType};
use moros_core::services::session::{
    REVIEW_INSTRUCTION, ReviewSessionOptions, ReviewStopReason, RunSessionOptions,
    ServiceWarningCallback, SessionService, SessionServiceError, SessionServiceOptions,
    SubagentProgress,
};
use moros_core::session::{CreateSessionOptions, NewEvent, SessionImageInput, SessionManager};
use moros_core::tools::ToolError;
use moros_core::tools::builtins::{QuestionRequest, QuestionResult, RequestUserInput};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;

fn make_service(data: &Path, home: &Path, options: SessionServiceOptions) -> SessionService {
    SessionService::with_options(
        SessionManager::new(data),
        SessionServiceOptions {
            home_dir: Some(home.to_path_buf()),
            ..options
        },
    )
}

fn create_options(id: &str) -> CreateSessionOptions {
    CreateSessionOptions {
        id: Some(id.to_owned()),
        title: Some("Run Session".to_owned()),
        ..Default::default()
    }
}

fn write_run_fixture(home: &Path, base_url: &str, model: &str) {
    let moros = home.join(".moros");
    fs::create_dir_all(&moros).unwrap();
    let providers = serde_json::json!({
        "providers": {
            "fake": {
                "api": "chat-completions",
                "baseUrl": base_url,
                "apiKey": "local-key",
                "headers": { "X-Fixture": "run" },
                "models": [
                    {
                        "id": "main-model",
                        "maxTokens": 1234,
                        "reasoning": true,
                        "input": ["text", "image"],
                        "contextWindow": 100000
                    },
                    {
                        "id": "text-only",
                        "maxTokens": 500,
                        "reasoning": false,
                        "input": ["text"],
                        "contextWindow": 100000
                    }
                ]
            }
        }
    });
    fs::write(
        moros.join("providers.json"),
        serde_json::to_string_pretty(&providers).unwrap(),
    )
    .unwrap();
    let config = format!(
        "provider = \"fake\"\nmodel = \"{model}\"\napproval = \"yolo\"\n\n[compaction]\ncompact_at = 0.9\nkeep_recent = 0.2\n"
    );
    fs::write(moros.join("config.toml"), config).unwrap();
}

fn summary_sse(text: &str) -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({
            "choices": [{
                "delta": { "content": text },
                "finish_reason": "stop"
            }]
        })
    )
}

fn summary_sse_with_usage(text: &str, input_tokens: u64, output_tokens: u64) -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({
            "choices": [{
                "delta": { "content": text },
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": input_tokens,
                "completion_tokens": output_tokens
            }
        })
    )
}

fn tool_call_sse(id: &str, name: &str, arguments: serde_json::Value) -> String {
    let arguments = arguments.to_string();
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": id,
                        "type": "function",
                        "function": { "name": name, "arguments": arguments }
                    }]
                }
            }]
        }),
        serde_json::json!({
            "choices": [{
                "delta": {},
                "finish_reason": "tool_calls"
            }]
        })
    )
}

fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut raw = Vec::new();
    let mut buffer = [0_u8; 1024];
    let header_end = loop {
        let read = stream.read(&mut buffer).unwrap_or(0);
        if read == 0 {
            break raw.len();
        }
        raw.extend_from_slice(&buffer[..read]);
        if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let headers = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() < header_end + content_length {
        let read = stream.read(&mut buffer).unwrap_or(0);
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
    }
    let request = String::from_utf8_lossy(&raw).to_string();
    (headers, request)
}

fn serve_http_once(body: &str) -> (String, std::thread::JoinHandle<String>) {
    serve_http_once_delayed(body, Duration::ZERO, None)
}

fn serve_http_once_delayed(
    body: &str,
    delay: Duration,
    ready: Option<tokio::sync::oneshot::Sender<()>>,
) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (headers, request) = read_http_request(&mut stream);
        assert!(headers.starts_with("POST /v1/chat/completions "));
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        request
    });
    (format!("http://{address}/v1"), handle)
}

fn serve_http_once_gated(
    body: &str,
) -> (
    String,
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<String>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_owned();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (headers, request) = read_http_request(&mut stream);
        assert!(headers.starts_with("POST /v1/chat/completions "));
        let _ = ready_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        request
    });
    (format!("http://{address}/v1"), ready_rx, release_tx, handle)
}

fn serve_http_sequence(
    responses: Vec<(Duration, String)>,
    mut ready: Option<tokio::sync::oneshot::Sender<()>>,
) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let mut requests = Vec::with_capacity(responses.len());
        for (delay, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let (headers, request) = read_http_request(&mut stream);
            assert!(headers.starts_with("POST /v1/chat/completions "));
            if let Some(ready) = ready.take() {
                let _ = ready.send(());
            }
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            requests.push(request);
        }
        requests
    });
    (format!("http://{address}/v1"), handle)
}

fn request_body(request: &str) -> serde_json::Value {
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap()
}

/// 父会话两次请求按顺序响应 `subagent_start` 工具调用与最终答复；子代理请求按子会话
/// 请求体识别并阻塞到 gate 释放，用于验证后台子代理运行期间保留父会话租约。
fn serve_http_with_gated_background_child() -> (
    String,
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<Vec<String>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let ready = Arc::new(Mutex::new(Some(ready_tx)));
    let release = Arc::new(Mutex::new(Some(release_rx)));
    let collected = Arc::new(Mutex::new(Vec::new()));
    let parent_requests = Arc::new(AtomicUsize::new(0));
    let handle = std::thread::spawn(move || {
        let mut workers = Vec::new();
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let collected = Arc::clone(&collected);
            let parent_requests = Arc::clone(&parent_requests);
            let ready = Arc::clone(&ready);
            let release = Arc::clone(&release);
            workers.push(std::thread::spawn(move || {
                let (headers, request) = read_http_request(&mut stream);
                assert!(headers.starts_with("POST /v1/chat/completions "));
                let body = request_body(&request);
                let is_parent = tool_names(&body)
                    .iter()
                    .any(|name| name == "subagent_start");
                let response = if is_parent {
                    match parent_requests.fetch_add(1, Ordering::SeqCst) {
                        0 => tool_call_sse(
                            "tc-background",
                            "subagent_start",
                            serde_json::json!({ "task": "background child work" }),
                        ),
                        _ => summary_sse("parent done"),
                    }
                } else {
                    if let Some(tx) = ready.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = release.lock().unwrap().take() {
                        let _ = rx.recv_timeout(Duration::from_secs(5));
                    }
                    summary_sse_with_usage("background child answer", 3, 4)
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                collected.lock().unwrap().push(request);
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }
        collected.lock().unwrap().clone()
    });
    (format!("http://{address}/v1"), ready_rx, release_tx, handle)
}

fn tool_names(body: &serde_json::Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap().to_owned())
        .collect()
}

fn last_assistant_text(messages: &[CanonicalMessage]) -> Option<&str> {
    messages.iter().rev().find_map(|message| match message {
        CanonicalMessage::Assistant { content, .. } => Some(content.as_str()),
        _ => None,
    })
}

fn deny_hook_command(scripts: &Path, reason: &str) -> String {
    fs::create_dir_all(scripts).unwrap();
    let payload = serde_json::json!({"decision": "deny", "reason": reason}).to_string();
    #[cfg(windows)]
    {
        let path = scripts.join("deny.cmd");
        let body = format!(
            "@echo off\r\nset \"HOOK_LINE=\"\r\nset /p HOOK_LINE=\r\necho {payload}\r\nexit /b 0\r\n"
        );
        fs::write(&path, body).unwrap();
        format!("\"{}\"", path.display())
    }
    #[cfg(unix)]
    {
        let path = scripts.join("deny.sh");
        let body = format!(
            "IFS= read -r line\nprintf '%s\\n' '{}'\n",
            payload.replace('\'', "'\\''")
        );
        fs::write(&path, body).unwrap();
        let escaped = path.to_string_lossy().replace('\'', "'\\''");
        format!("sh '{escaped}'")
    }
}

fn write_hooks(home: &Path, hooks: serde_json::Value) {
    let moros = home.join(".moros");
    fs::create_dir_all(&moros).unwrap();
    fs::write(
        moros.join("hooks.json"),
        serde_json::json!({"hooks": hooks}).to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn enqueue_session_input_routes_to_active_loop_and_rejects_when_idle() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_sequence(
        vec![
            (Duration::from_millis(150), summary_sse("first answer")),
            (Duration::ZERO, summary_sse("second answer")),
        ],
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut session = service
        .create_session(&project, create_options("run-enqueue"))
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    let queued = |id: &str, text: &str| AgentLoopInput {
        id: id.to_owned(),
        text: text.to_owned(),
        images: Vec::new(),
    };
    assert!(!service.enqueue_session_input(&session_id, queued("idle", "no loop")));
    assert!(!service.enqueue_session_input("missing-session", queued("missing", "no session")));

    let run_service = Arc::clone(&service);
    let task = tokio::spawn(async move {
        let result = run_service
            .run_session(&mut session, "hello", RunSessionOptions::default())
            .await;
        (session, result)
    });
    ready_rx.await.unwrap();
    assert!(service.enqueue_session_input(&session_id, queued("queued-1", "follow up")));

    let (session, result) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("run with queued input should finish")
        .unwrap();
    let result = result.unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("second answer"));
    assert!(result.messages.iter().any(|message| matches!(
        message,
        CanonicalMessage::User {
            content: UserContent::Text(text)
        } if text == "follow up"
    )));
    let requests = handle.join().unwrap();
    assert_eq!(requests.len(), 2);
    let first_body = request_body(&requests[0]);
    let second_body = request_body(&requests[1]);
    assert!(!first_body.to_string().contains("follow up"));
    assert!(second_body.to_string().contains("follow up"));
    assert!(second_body.to_string().contains("first answer"));
    let records = session.events().load().await.unwrap();
    let queued_inputs = records
        .iter()
        .filter(|record| {
            matches!(
                &record.event,
                Event::UserInput { payload } if payload.text == "follow up"
            )
        })
        .count();
    assert_eq!(queued_inputs, 1);
    assert!(!service.enqueue_session_input(&session_id, queued("after", "late")));
    service.dispose().await;
}

#[tokio::test]
async fn pause_session_rejects_idle_missing_and_breakpoint_disabled_loops() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_once_delayed(
        &summary_sse("finished"),
        Duration::from_millis(150),
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut options = create_options("run-pause-disabled");
    options.mode = Some(Mode::Standard);
    let mut session = service.create_session(&project, options).await.unwrap();
    let session_id = session.meta().id.clone();

    let idle = service.pause_session(&session_id).unwrap_err();
    assert!(matches!(idle, SessionServiceError::SessionControl(_)));
    assert_eq!(
        idle.to_string(),
        format!("Session {session_id} has no active loop")
    );
    let missing = service.pause_session("missing-session").unwrap_err();
    assert!(matches!(missing, SessionServiceError::SessionControl(_)));
    assert_eq!(
        missing.to_string(),
        "Session missing-session has no active loop"
    );

    let run_service = Arc::clone(&service);
    let task = tokio::spawn(async move {
        let result = run_service
            .run_session(&mut session, "hello", RunSessionOptions::default())
            .await;
        (session, result)
    });
    ready_rx.await.unwrap();
    let disabled = service.pause_session(&session_id).unwrap_err();
    assert!(matches!(disabled, SessionServiceError::SessionControl(_)));
    assert_eq!(
        disabled.to_string(),
        "Breakpoints are disabled by the active policy"
    );

    let (session, result) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("run should finish")
        .unwrap();
    let result = result.unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("finished"));
    assert_eq!(
        handle
            .join()
            .unwrap()
            .matches("POST /v1/chat/completions")
            .count(),
        1
    );
    let records = session.events().load().await.unwrap();
    assert!(!records.iter().any(|record| matches!(
        record.event,
        Event::BreakpointPaused { .. } | Event::BreakpointResumed { .. }
    )));
    service.dispose().await;
}

#[tokio::test]
async fn pause_session_stops_active_loop_at_next_checkpoint() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_sequence(
        vec![(
            Duration::from_millis(150),
            tool_call_sse("call-todo", "todo", serde_json::json!({ "todos": [] })),
        )],
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut session = service
        .create_session(&project, create_options("run-pause-active"))
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    let observer = session.clone();
    let signal = CancellationToken::new();
    let run_service = Arc::clone(&service);
    let run_signal = signal.clone();
    let task = tokio::spawn(async move {
        let result = run_service
            .run_session(
                &mut session,
                "pause me",
                RunSessionOptions {
                    signal: Some(run_signal),
                    ..Default::default()
                },
            )
            .await;
        (session, result)
    });
    ready_rx.await.unwrap();
    service.pause_session(&session_id).unwrap();

    let mut paused = false;
    for _ in 0..500 {
        let records = observer.events().load().await.unwrap();
        if records.iter().any(|record| {
            matches!(
                &record.event,
                Event::BreakpointPaused { payload } if payload.reason == BreakpointReason::User
            )
        }) {
            paused = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(paused, "pause should reach the next checkpoint");
    assert_eq!(handle.join().unwrap().len(), 1);

    signal.cancel();
    let (session, result) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("cancelled paused run should finish promptly")
        .unwrap();
    result.unwrap();
    let records = session.events().load().await.unwrap();
    assert!(records.iter().any(|record| matches!(
        &record.event,
        Event::RunAborted { payload }
            if payload.reason == Some(moros_core::events::AbortReason::External)
    )));
    assert!(
        !records
            .iter()
            .any(|record| matches!(record.event, Event::BreakpointResumed { .. }))
    );
    let idle = service.pause_session(&session_id).unwrap_err();
    assert_eq!(
        idle.to_string(),
        format!("Session {session_id} has no active loop")
    );
    service.dispose().await;
}

#[tokio::test]
async fn resume_session_rejects_idle_missing_and_breakpoint_disabled_loops() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_once_delayed(
        &summary_sse("finished"),
        Duration::from_millis(150),
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut options = create_options("run-resume-disabled");
    options.mode = Some(Mode::Standard);
    let mut session = service.create_session(&project, options).await.unwrap();
    let session_id = session.meta().id.clone();

    let idle = service.resume_session(&session_id).unwrap_err();
    assert!(matches!(idle, SessionServiceError::SessionControl(_)));
    assert_eq!(
        idle.to_string(),
        format!("Session {session_id} has no active loop")
    );
    let missing = service.resume_session("missing-session").unwrap_err();
    assert!(matches!(missing, SessionServiceError::SessionControl(_)));
    assert_eq!(
        missing.to_string(),
        "Session missing-session has no active loop"
    );

    let run_service = Arc::clone(&service);
    let task = tokio::spawn(async move {
        let result = run_service
            .run_session(&mut session, "hello", RunSessionOptions::default())
            .await;
        (session, result)
    });
    ready_rx.await.unwrap();
    let disabled = service.resume_session(&session_id).unwrap_err();
    assert!(matches!(disabled, SessionServiceError::SessionControl(_)));
    assert_eq!(
        disabled.to_string(),
        "Breakpoints are disabled by the active policy"
    );

    let (session, result) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("run should finish")
        .unwrap();
    let result = result.unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("finished"));
    assert_eq!(
        handle
            .join()
            .unwrap()
            .matches("POST /v1/chat/completions")
            .count(),
        1
    );
    let records = session.events().load().await.unwrap();
    assert!(!records.iter().any(|record| matches!(
        record.event,
        Event::BreakpointPaused { .. } | Event::BreakpointResumed { .. }
    )));
    service.dispose().await;
}

#[tokio::test]
async fn resume_session_wakes_paused_loop_and_continues_model_request() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_sequence(
        vec![
            (
                Duration::from_millis(150),
                tool_call_sse("call-todo", "todo", serde_json::json!({ "todos": [] })),
            ),
            (Duration::ZERO, summary_sse("after resume")),
        ],
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut session = service
        .create_session(&project, create_options("run-resume-active"))
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    let observer = session.clone();
    let run_service = Arc::clone(&service);
    let task = tokio::spawn(async move {
        let result = run_service
            .run_session(
                &mut session,
                "pause then resume",
                RunSessionOptions::default(),
            )
            .await;
        (session, result)
    });
    ready_rx.await.unwrap();
    service.pause_session(&session_id).unwrap();

    let mut paused = false;
    for _ in 0..500 {
        let records = observer.events().load().await.unwrap();
        if records.iter().any(|record| {
            matches!(
                &record.event,
                Event::BreakpointPaused { payload } if payload.reason == BreakpointReason::User
            )
        }) {
            paused = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(paused, "pause should reach the next checkpoint");

    service.resume_session(&session_id).unwrap();
    let (session, result) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("resumed run should finish promptly")
        .unwrap();
    let result = result.unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("after resume"));

    let requests = handle.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].contains("Task list updated (0 tasks)."));
    let records = session.events().load().await.unwrap();
    let breakpoints: Vec<_> = records
        .iter()
        .filter_map(|record| match &record.event {
            Event::BreakpointPaused { payload } if payload.reason == BreakpointReason::User => {
                Some("paused")
            }
            Event::BreakpointResumed { payload } if payload.reason == BreakpointReason::User => {
                Some("resumed")
            }
            _ => None,
        })
        .collect();
    assert_eq!(breakpoints, vec!["paused", "resumed"]);
    let idle = service.resume_session(&session_id).unwrap_err();
    assert_eq!(
        idle.to_string(),
        format!("Session {session_id} has no active loop")
    );
    service.dispose().await;
}

#[tokio::test]
async fn abort_session_rejects_idle_missing_and_aborts_request_with_default_reason() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_once_delayed(
        &summary_sse("should not arrive"),
        Duration::from_millis(250),
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut options = create_options("run-abort-disabled");
    options.mode = Some(Mode::Standard);
    let mut session = service.create_session(&project, options).await.unwrap();
    let session_id = session.meta().id.clone();

    let idle = service.abort_session(&session_id, None).unwrap_err();
    assert!(matches!(idle, SessionServiceError::SessionControl(_)));
    assert_eq!(
        idle.to_string(),
        format!("Session {session_id} has no active loop")
    );
    let missing = service
        .abort_session("missing-session", Some(AbortReason::User))
        .unwrap_err();
    assert!(matches!(missing, SessionServiceError::SessionControl(_)));
    assert_eq!(
        missing.to_string(),
        "Session missing-session has no active loop"
    );

    let run_service = Arc::clone(&service);
    let task = tokio::spawn(async move {
        let result = run_service
            .run_session(&mut session, "hello", RunSessionOptions::default())
            .await;
        (session, result)
    });
    ready_rx.await.unwrap();
    service.abort_session(&session_id, None).unwrap();

    let (session, result) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("aborted run should finish promptly")
        .unwrap();
    let result = result.unwrap();
    assert_eq!(last_assistant_text(&result.messages), None);
    assert_eq!(
        handle
            .join()
            .unwrap()
            .matches("POST /v1/chat/completions")
            .count(),
        1
    );
    let records = session.events().load().await.unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(
                &record.event,
                Event::RunAborted { payload } if payload.reason == Some(AbortReason::External)
            ))
            .count(),
        1
    );
    assert!(!records.iter().any(|record| matches!(
        record.event,
        Event::BreakpointPaused { .. } | Event::BreakpointResumed { .. }
    )));
    let idle = service.abort_session(&session_id, None).unwrap_err();
    assert_eq!(
        idle.to_string(),
        format!("Session {session_id} has no active loop")
    );
    service.dispose().await;
}

#[tokio::test]
async fn abort_session_unblocks_paused_loop_with_user_reason() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_sequence(
        vec![(
            Duration::from_millis(150),
            tool_call_sse("call-todo", "todo", serde_json::json!({ "todos": [] })),
        )],
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut session = service
        .create_session(&project, create_options("run-abort-paused"))
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    let observer = session.clone();
    let run_service = Arc::clone(&service);
    let task = tokio::spawn(async move {
        let result = run_service
            .run_session(&mut session, "abort me", RunSessionOptions::default())
            .await;
        (session, result)
    });
    ready_rx.await.unwrap();
    service.pause_session(&session_id).unwrap();

    let mut paused = false;
    for _ in 0..500 {
        let records = observer.events().load().await.unwrap();
        if records.iter().any(|record| {
            matches!(
                &record.event,
                Event::BreakpointPaused { payload } if payload.reason == BreakpointReason::User
            )
        }) {
            paused = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(paused, "pause should reach the next checkpoint");

    service
        .abort_session(&session_id, Some(AbortReason::User))
        .unwrap();
    let (session, result) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("aborted paused run should finish promptly")
        .unwrap();
    result.unwrap();
    assert_eq!(handle.join().unwrap().len(), 1);
    let records = session.events().load().await.unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(
                &record.event,
                Event::RunAborted { payload } if payload.reason == Some(AbortReason::User)
            ))
            .count(),
        1
    );
    assert!(
        !records
            .iter()
            .any(|record| matches!(record.event, Event::BreakpointResumed { .. }))
    );
    let idle = service.abort_session(&session_id, None).unwrap_err();
    assert_eq!(
        idle.to_string(),
        format!("Session {session_id} has no active loop")
    );
    service.dispose().await;
}

#[tokio::test]
async fn run_session_assembles_tools_prompt_runs_loop_and_cleans_registry() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_once(&summary_sse("Hello from fake"));
    write_run_fixture(&home, &base_url, "main-model");
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service
        .create_session(&project, create_options("run-basic"))
        .await
        .unwrap();
    let streamed = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&streamed);
    let committed = Arc::new(Mutex::new(0_u32));
    let committed_sink = Arc::clone(&committed);
    let result = service
        .run_session(
            &mut session,
            "hi there",
            RunSessionOptions {
                on_text: Some(Arc::new(move |chunk| sink.lock().unwrap().push_str(chunk))),
                on_input_committed: Some(Arc::new(move || {
                    *committed_sink.lock().unwrap() += 1;
                })),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.turns, 1);
    assert!(!result.paused);
    assert_eq!(result.error, None);
    assert_eq!(
        last_assistant_text(&result.messages),
        Some("Hello from fake")
    );
    assert_eq!(streamed.lock().unwrap().as_str(), "Hello from fake");
    assert_eq!(*committed.lock().unwrap(), 1);

    let captured = handle.join().unwrap();
    assert!(captured.to_ascii_lowercase().contains("x-fixture: run"));
    let body = request_body(&captured);
    assert_eq!(body["model"], "main-model");
    assert_eq!(body["max_tokens"], 1234);
    assert_eq!(body["stream"], true);
    let names = tool_names(&body);
    let shell_tool = if cfg!(windows) { "powershell" } else { "bash" };
    for expected in [
        "read",
        "glob",
        "grep",
        "edit",
        "write",
        "todo",
        shell_tool,
        "web_fetch",
        "web_search",
    ] {
        assert!(names.contains(&expected.to_owned()), "missing {expected}");
    }
    assert!(!names.contains(&"ask_user".to_owned()));
    assert!(!names.contains(&"skill".to_owned()));
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert!(system.contains("You are Moros"));
    assert!(
        system.contains(&project.to_string_lossy().replace('\\', "/")),
        "system prompt should mention the workspace root: {system}"
    );
    let user_content = body["messages"][1]["content"].to_string();
    assert_eq!(body["messages"][1]["role"], "user");
    assert!(user_content.contains("hi there"));
    assert_eq!(
        body["messages"].as_array().unwrap().len(),
        2,
        "single-turn request should contain system + user"
    );

    let records = session.events().load().await.unwrap();
    assert!(
        records
            .iter()
            .any(|record| matches!(record.event, Event::UserInput { .. }))
    );
    assert!(
        records
            .iter()
            .any(|record| matches!(record.event, Event::LlmResponse { .. }))
    );
    assert!(
        !records
            .iter()
            .any(|record| matches!(record.event, Event::RunAborted { .. }))
    );

    // 运行结束后注册表清理干净：同一会话可以立即开始下一次运行并看到上一轮历史。
    let (second_url, second_handle) = serve_http_once(&summary_sse("Second answer"));
    write_run_fixture(&home, &second_url, "main-model");
    service.invalidate_config_cache();
    let second = service
        .run_session(&mut session, "again", RunSessionOptions::default())
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&second.messages), Some("Second answer"));
    let second_body = request_body(&second_handle.join().unwrap());
    let messages = second_body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert!(messages[1]["content"].to_string().contains("hi there"));
    assert!(
        messages[2]["content"]
            .as_str()
            .unwrap()
            .contains("Hello from fake")
    );
    assert!(messages[3]["content"].to_string().contains("again"));
    service.dispose().await;
}

#[tokio::test]
async fn run_session_image_validation_and_storage_align_with_ts_contract() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    write_run_fixture(&home, "http://127.0.0.1:1/v1", "text-only");
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service
        .create_session(&project, create_options("run-images"))
        .await
        .unwrap();
    let image = |data: &str| SessionImageInput {
        media_type: ImageMediaType::Png,
        data: data.to_owned(),
        width: 1,
        height: 1,
        source_url: None,
    };
    let error = service
        .run_session(
            &mut session,
            "look",
            RunSessionOptions {
                images: vec![image("aGVsbG8=")],
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Model fake/text-only does not accept image input"
    );
    assert_eq!(session.events().load().await.unwrap().len(), 1);

    write_run_fixture(&home, "http://127.0.0.1:1/v1", "main-model");
    service.invalidate_config_cache();
    let error = service
        .run_session(
            &mut session,
            "look",
            RunSessionOptions {
                images: vec![image("aGVsbG8")],
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Image data must use canonical Base64 encoding"
    );
    let error = service
        .run_session(
            &mut session,
            "look",
            RunSessionOptions {
                images: (0..9).map(|_| image("aGVsbG8=")).collect(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Too many images: 9; the maximum per message is 8"
    );

    let (base_url, handle) = serve_http_once(&summary_sse("seen image"));
    write_run_fixture(&home, &base_url, "main-model");
    service.invalidate_config_cache();
    let result = service
        .run_session(
            &mut session,
            "look",
            RunSessionOptions {
                images: vec![image("aGVsbG8=")],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.turns, 1);
    let body = request_body(&handle.join().unwrap());
    let user_content = body["messages"][1]["content"].to_string();
    assert!(user_content.contains("data:image/png;base64,aGVsbG8="));
    let records = session.events().load().await.unwrap();
    let attached = records.iter().find_map(|record| match &record.event {
        Event::UserInput { payload } => payload.images.as_ref(),
        _ => None,
    });
    assert_eq!(attached.map(Vec::len), Some(1));
    assert_eq!(attached.unwrap()[0].bytes, 5);
    service.dispose().await;
}

#[tokio::test]
async fn run_session_replaces_input_and_honors_cancellation() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_once(&summary_sse("replacement answer"));
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let mut session = service
        .create_session(&project, create_options("run-replace"))
        .await
        .unwrap();
    let stale = session
        .append(NewEvent::new(Event::UserInput {
            payload: UserInputPayload {
                text: "stale prompt".to_owned(),
                images: None,
                replaces_input_seq: None,
            },
        }))
        .await
        .unwrap();
    let result = service
        .run_session(
            &mut session,
            "replacement prompt",
            RunSessionOptions {
                replaces_input_seq: Some(stale.seq),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.turns, 1);
    let body = request_body(&handle.join().unwrap());
    let messages = body["messages"].as_array().unwrap();
    let serialized = serde_json::Value::Array(messages.clone()).to_string();
    assert!(serialized.contains("replacement prompt"));
    assert!(!serialized.contains("stale prompt"));
    assert_eq!(messages.len(), 2);

    // 取消信号应中止进行中的请求并写入 run.aborted，随后同一会话仍可重新运行。
    let (delayed_url, delayed_handle) = serve_http_once_delayed(
        &summary_sse("should not arrive"),
        Duration::from_millis(250),
        None,
    );
    write_run_fixture(&home, &delayed_url, "main-model");
    service.invalidate_config_cache();
    let signal = CancellationToken::new();
    let task_service = Arc::clone(&service);
    let task_signal = signal.clone();
    let task = tokio::spawn(async move {
        let result = task_service
            .run_session(
                &mut session,
                "cancel me",
                RunSessionOptions {
                    signal: Some(task_signal),
                    ..Default::default()
                },
            )
            .await;
        (session, result)
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    signal.cancel();
    let (mut session, cancelled) = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("cancelled run should finish promptly")
        .unwrap();
    cancelled.unwrap();
    let records = session.events().load().await.unwrap();
    assert!(
        records
            .iter()
            .any(|record| matches!(record.event, Event::RunAborted { .. }))
    );
    let _ = delayed_handle.join();

    let (final_url, final_handle) = serve_http_once(&summary_sse("after cancel"));
    write_run_fixture(&home, &final_url, "main-model");
    service.invalidate_config_cache();
    let result = service
        .run_session(&mut session, "next", RunSessionOptions::default())
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("after cancel"));
    let body = request_body(&final_handle.join().unwrap());
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("You are Moros")
    );
    service.dispose().await;
}

#[tokio::test]
async fn run_session_prompt_hook_denies_before_events_and_stop_hook_denies_only_warns() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    let scripts = temp.path().join("scripts");
    fs::create_dir_all(&project).unwrap();
    write_run_fixture(&home, "http://127.0.0.1:1/v1", "main-model");
    write_hooks(
        &home,
        serde_json::json!({
            "UserPromptSubmit": [{"command": deny_hook_command(&scripts, "blocked by hook")}]
        }),
    );
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service
        .create_session(&project, create_options("run-hooks"))
        .await
        .unwrap();
    let error = service
        .run_session(&mut session, "hello", RunSessionOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "blocked by hook");
    assert_eq!(session.events().load().await.unwrap().len(), 1);
    service.dispose().await;

    let (base_url, handle) = serve_http_once(&summary_sse("final answer"));
    write_run_fixture(&home, &base_url, "main-model");
    write_hooks(
        &home,
        serde_json::json!({
            "Stop": [{"command": deny_hook_command(&scripts, "stop blocked")}]
        }),
    );
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service.open_session("run-hooks").await.unwrap();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let on_warning: ServiceWarningCallback = Arc::new(move |message| {
        sink.lock().unwrap().push(message.to_owned());
    });
    let result = service
        .run_session(
            &mut session,
            "hello again",
            RunSessionOptions {
                on_warning: Some(on_warning),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.turns, 1);
    assert_eq!(last_assistant_text(&result.messages), Some("final answer"));
    assert!(
        warnings
            .lock()
            .unwrap()
            .iter()
            .any(|message| message == "stop blocked")
    );
    let _ = handle.join();
    service.dispose().await;
}

#[tokio::test]
async fn run_session_assembles_ask_user_only_when_host_supplies_callback_and_not_for_subagent() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_once(&summary_sse("main reply"));
    write_run_fixture(&home, &base_url, "main-model");
    let request_input = RequestUserInput::new(
        |_request: QuestionRequest, _session_id: String, _signal: Option<CancellationToken>| async move {
            Err::<QuestionResult, ToolError>(ToolError::new("unused"))
        },
    );
    let service = make_service(
        &data,
        &home,
        SessionServiceOptions {
            request_user_input: Some(request_input),
            ..Default::default()
        },
    );
    let mut session = service
        .create_session(&project, create_options("run-ask-user"))
        .await
        .unwrap();
    let result = service
        .run_session(&mut session, "main", RunSessionOptions::default())
        .await
        .unwrap();
    assert_eq!(result.turns, 1);
    let body = request_body(&handle.join().unwrap());
    assert!(tool_names(&body).contains(&"ask_user".to_owned()));

    let (sub_url, sub_handle) = serve_http_once(&summary_sse("sub reply"));
    write_run_fixture(&home, &sub_url, "main-model");
    service.invalidate_config_cache();
    let mut sub_session = service
        .create_session(&project, create_options("run-subagent"))
        .await
        .unwrap();
    let result = service
        .run_session(
            &mut sub_session,
            "sub",
            RunSessionOptions {
                subagent: true,
                internal_workspace: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.turns, 1);
    let sub_body = request_body(&sub_handle.join().unwrap());
    assert!(!tool_names(&sub_body).contains(&"ask_user".to_owned()));
    let system = sub_body["messages"][0]["content"].as_str().unwrap();
    assert!(!system.contains(&project.to_string_lossy().replace('\\', "/")));
    service.dispose().await;
}

#[tokio::test]
async fn review_session_uses_one_shot_standard_session_and_cleans_up() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, ready_rx, release_tx, handle) =
        serve_http_once_gated(&summary_sse("Review report"));
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let streamed = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&streamed);
    let task_service = Arc::clone(&service);
    let task_project = project.clone();
    let task = tokio::spawn(async move {
        task_service
            .review_session(
                &task_project,
                "  check auth  ",
                ReviewSessionOptions {
                    on_text: Some(Arc::new(move |text: &str| {
                        sink.lock().unwrap().push_str(text);
                    })),
                    internal_workspace: true,
                    ..Default::default()
                },
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), ready_rx)
        .await
        .expect("request should arrive")
        .unwrap();
    let active = service.list_sessions(Some(project.as_path())).await;
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].title, "Code review");
    assert_eq!(active[0].mode, Mode::Standard);
    release_tx.send(()).unwrap();

    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("review should finish")
        .unwrap()
        .unwrap();
    assert_eq!(result.report, "Review report");
    assert_eq!(result.turns, 1);
    assert_eq!(result.stop_reason, ReviewStopReason::Done);
    assert_eq!(*streamed.lock().unwrap(), "Review report");

    let body = request_body(&handle.join().unwrap());
    let messages = body["messages"].as_array().unwrap();
    let user_text = messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .and_then(|message| message["content"].as_str())
        .unwrap();
    assert!(user_text.contains(REVIEW_INSTRUCTION));
    assert!(user_text.contains("Review scope:\ncheck auth"));
    assert!(
        service
            .list_sessions(Some(project.as_path()))
            .await
            .is_empty()
    );
    let store = FileMemoryStore::new(home.clone());
    assert_eq!(
        store
            .get_last_seq(&project.to_string_lossy())
            .await
            .unwrap(),
        0
    );
    service.dispose().await;
}

#[tokio::test]
async fn review_session_uses_default_scope_and_rejects_empty_report() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_once(&summary_sse("   "));
    write_run_fixture(&home, &base_url, "main-model");
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let error = service
        .review_session(&project, " \n\t ", ReviewSessionOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(error, SessionServiceError::Runtime(_)));
    assert_eq!(error.to_string(), "The review produced no report");

    let body = request_body(&handle.join().unwrap());
    let messages = body["messages"].as_array().unwrap();
    let user_text = messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .and_then(|message| message["content"].as_str())
        .unwrap();
    assert!(user_text.contains(REVIEW_INSTRUCTION));
    assert!(user_text.contains(
        "Review scope:\nReview the current workspace for correctness, security, and maintainability issues."
    ));
    assert!(
        service
            .list_sessions(Some(project.as_path()))
            .await
            .is_empty()
    );
    service.dispose().await;
}

#[tokio::test]
async fn review_session_reports_aborted_and_cleans_up_on_cancel() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (base_url, handle) = serve_http_once_delayed(
        &summary_sse("too late"),
        Duration::from_millis(250),
        Some(ready_tx),
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = Arc::new(make_service(&data, &home, SessionServiceOptions::default()));
    let signal = CancellationToken::new();
    let task_service = Arc::clone(&service);
    let task_project = project.clone();
    let task_signal = signal.clone();
    let task = tokio::spawn(async move {
        task_service
            .review_session(
                &task_project,
                "check cancellation",
                ReviewSessionOptions {
                    signal: Some(task_signal),
                    ..Default::default()
                },
            )
            .await
    });
    ready_rx.await.unwrap();
    signal.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("aborted review should finish promptly")
        .unwrap()
        .unwrap();
    assert_eq!(result.stop_reason, ReviewStopReason::Aborted);
    assert_eq!(result.report, "");
    assert!(
        handle
            .join()
            .unwrap()
            .starts_with("POST /v1/chat/completions")
    );
    assert!(
        service
            .list_sessions(Some(project.as_path()))
            .await
            .is_empty()
    );
    service.dispose().await;
}

#[tokio::test]
async fn task_tool_runs_one_shot_subagent_and_cleans_up() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_sequence(
        vec![
            (
                Duration::ZERO,
                tool_call_sse(
                    "tc-task",
                    "task",
                    serde_json::json!({ "task": "do child work" }),
                ),
            ),
            (
                Duration::from_millis(650),
                summary_sse_with_usage("child answer", 7, 5),
            ),
            (Duration::ZERO, summary_sse("parent answer")),
        ],
        None,
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service
        .create_session(&project, create_options("run-task"))
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    let progress = Arc::new(Mutex::new(Vec::<SubagentProgress>::new()));
    let progress_sink = Arc::clone(&progress);
    let result = service
        .run_session(
            &mut session,
            "delegate this",
            RunSessionOptions {
                on_subagent: Some(Arc::new(move |update| {
                    progress_sink.lock().unwrap().push(update);
                })),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("parent answer"));

    {
        let recorded = progress.lock().unwrap();
        assert!(
            !recorded.is_empty(),
            "timer should emit progress during child run"
        );
        let update = recorded.last().unwrap();
        assert_eq!(update.tool_call_id, "tc-task");
        assert_eq!(update.steps, 0);
        assert_eq!(update.total_tokens, 0);
        assert!(
            update.elapsed_ms >= 450,
            "elapsed_ms = {}",
            update.elapsed_ms
        );
    }

    let requests = handle.join().unwrap();
    assert_eq!(requests.len(), 3);
    let parent_first = request_body(&requests[0]);
    let child_request = request_body(&requests[1]);
    let parent_second = request_body(&requests[2]);
    let parent_tools = tool_names(&parent_first);
    for expected in [
        "task",
        "subagent_start",
        "subagent_list",
        "subagent_logs",
        "subagent_stop",
    ] {
        assert!(
            parent_tools.contains(&expected.to_owned()),
            "missing parent tool {expected}"
        );
    }
    let child_tools = tool_names(&child_request);
    for absent in ["task", "subagent_start", "ask_user"] {
        assert!(
            !child_tools.contains(&absent.to_owned()),
            "child must not expose {absent}"
        );
    }
    let parent_second_text = parent_second.to_string();
    assert!(parent_second_text.contains("[subagent] steps: 1 · tokens: 12"));
    assert!(parent_second_text.contains("child answer"));

    let events = session.events().load().await.unwrap();
    let started_index = events
        .iter()
        .position(|record| matches!(record.event, Event::SubagentStarted { .. }))
        .expect("subagent.started event");
    let finished_index = events
        .iter()
        .position(|record| matches!(record.event, Event::SubagentFinished { .. }))
        .expect("subagent.finished event");
    assert!(started_index < finished_index);
    let Event::SubagentStarted { payload: started } = &events[started_index].event else {
        unreachable!();
    };
    assert_eq!(started.tool_call_id, "tc-task");
    assert_eq!(started.task, "do child work");
    assert_eq!(started.task_id, None);
    let Event::SubagentFinished { payload: finished } = &events[finished_index].event else {
        unreachable!();
    };
    assert_eq!(finished.tool_call_id, "tc-task");
    assert_eq!(finished.steps, 1);
    assert_eq!(finished.total_tokens, 12);
    assert!(finished.ok);
    assert!(!finished.paused);
    assert_eq!(finished.preview, "child answer");
    assert_eq!(finished.task_id, None);
    assert_eq!(finished.status, None);

    let listed = service.list_sessions(Some(project.as_path())).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, session_id);
    service.dispose().await;
}

#[tokio::test]
async fn background_subagent_start_retains_lease_and_writes_events() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, ready_rx, release_tx, handle) = serve_http_with_gated_background_child();
    write_run_fixture(&home, &base_url, "main-model");
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service
        .create_session(&project, create_options("run-background"))
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let result = service
        .run_session(
            &mut session,
            "start background child",
            RunSessionOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("parent done"));
    tokio::time::timeout(Duration::from_secs(5), ready_rx)
        .await
        .expect("child request should arrive")
        .unwrap();

    let events = session.events().load().await.unwrap();
    let started_events: Vec<_> = events
        .iter()
        .filter_map(|record| match &record.event {
            Event::SubagentStarted { payload } => Some(payload),
            _ => None,
        })
        .collect();
    assert_eq!(started_events.len(), 1);
    let started = started_events[0];
    let task_id = started.task_id.clone().expect("background task id");
    assert_eq!(started.tool_call_id, task_id);
    assert_eq!(started.task, "background child work");
    assert!(
        !events
            .iter()
            .any(|record| matches!(record.event, Event::SubagentFinished { .. })),
        "child is still running"
    );

    service.release_session_lease(&session_id).await;
    assert!(
        service.has_session_lease(&session_id),
        "background subagent should keep parent lease alive"
    );
    release_tx.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let finished = loop {
        let events = session.events().load().await.unwrap();
        if let Some(payload) = events.iter().find_map(|record| match &record.event {
            Event::SubagentFinished { payload } => Some(payload.clone()),
            _ => None,
        }) {
            break payload;
        }
        assert!(Instant::now() < deadline, "subagent.finished event timeout");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    while service.has_session_lease(&session_id) {
        assert!(Instant::now() < deadline, "deferred lease release timeout");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(finished.tool_call_id, task_id);
    assert_eq!(finished.task_id.as_deref(), Some(task_id.as_str()));
    assert_eq!(finished.status, Some(SubagentStatus::Exited));
    assert_eq!(finished.steps, 1);
    assert_eq!(finished.total_tokens, 7);
    assert!(finished.ok);
    assert!(!finished.paused);
    assert!(
        finished
            .preview
            .starts_with("[subagent] steps: 1 · tokens: 7 · ")
    );
    assert!(finished.preview.ends_with("\n\nbackground child answer"));

    let events = session.events().load().await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|record| matches!(record.event, Event::SubagentStarted { .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|record| matches!(record.event, Event::SubagentFinished { .. }))
            .count(),
        1
    );

    let requests = handle.join().unwrap();
    assert_eq!(requests.len(), 3);
    let child_request = requests
        .iter()
        .map(|request| request_body(request))
        .find(|body| !tool_names(body).contains(&"subagent_start".to_owned()))
        .expect("child request");
    let child_tools = tool_names(&child_request);
    assert!(!child_tools.contains(&"task".to_owned()));
    assert!(!child_tools.contains(&"subagent_start".to_owned()));
    assert!(!child_tools.contains(&"ask_user".to_owned()));

    let listed = service.list_sessions(Some(project.as_path())).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, session_id);
    service.dispose().await;
}

#[tokio::test]
async fn derived_title_renames_untitled_session_and_manual_title_wins() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_sequence(
        vec![
            (Duration::ZERO, summary_sse("first done")),
            (Duration::ZERO, summary_sse("second done")),
        ],
        None,
    );
    write_run_fixture(&home, &base_url, "main-model");
    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let service = make_service(
        &data,
        &home,
        SessionServiceOptions {
            on_warning: Some(Arc::new(move |message: &str| {
                sink.lock().unwrap().push(message.to_owned());
            })),
            ..Default::default()
        },
    );
    let mut session = service
        .create_session(
            &project,
            CreateSessionOptions {
                id: Some("auto-title".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(session.meta().title, "New session");
    let result = service
        .run_session(
            &mut session,
            "Fix login flow\nmore details",
            RunSessionOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("first done"));

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut opened = loop {
        let candidate = service.open_session("auto-title").await.unwrap();
        let events = candidate.events().load().await.unwrap();
        if events.iter().any(|record| {
            matches!(
                &record.event,
                Event::SessionRenamed { payload } if payload.title == "Fix login flow"
            )
        }) {
            break candidate;
        }
        assert!(Instant::now() < deadline, "derived title timeout");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let events = opened.events().load().await.unwrap();
    let renamed: Vec<String> = events
        .iter()
        .filter_map(|record| match &record.event {
            Event::SessionRenamed { payload } => Some(payload.title.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(renamed, vec!["Fix login flow".to_owned()]);

    service
        .rename_session(&mut opened, "Manual title")
        .await
        .unwrap();
    let second = service
        .run_session(
            &mut opened,
            "Second topic that must not replace manual title",
            RunSessionOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&second.messages), Some("second done"));
    let requests = handle.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        service.list_sessions(Some(project.as_path())).await[0].title,
        "Manual title"
    );
    service.dispose().await;
    let reopened = service.open_session("auto-title").await.unwrap();
    assert_eq!(reopened.meta().title, "Manual title");
    let events = reopened.events().load().await.unwrap();
    let renamed: Vec<String> = events
        .iter()
        .filter_map(|record| match &record.event {
            Event::SessionRenamed { payload } => Some(payload.title.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        renamed,
        vec!["Fix login flow".to_owned(), "Manual title".to_owned()]
    );
    assert!(warnings.lock().unwrap().is_empty());
}

#[tokio::test]
async fn explicit_memory_extraction_runs_in_background_and_updates_store() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let memory_json = r#"```json
[{"title":"Prefers Rust","type":"user","summary":"Prefers Rust","body":"User prefers Rust."}]
```"#;
    let (base_url, handle) = serve_http_sequence(
        vec![
            (Duration::ZERO, summary_sse("Got it")),
            (Duration::ZERO, summary_sse(memory_json)),
        ],
        None,
    );
    write_run_fixture(&home, &base_url, "main-model");
    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let service = make_service(
        &data,
        &home,
        SessionServiceOptions {
            on_warning: Some(Arc::new(move |message: &str| {
                sink.lock().unwrap().push(message.to_owned());
            })),
            ..Default::default()
        },
    );
    let mut session = service
        .create_session(&project, create_options("memory-auto"))
        .await
        .unwrap();
    let result = service
        .run_session(
            &mut session,
            "Please remember that I prefer Rust.",
            RunSessionOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("Got it"));

    let requests = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || handle.join().unwrap()),
    )
    .await
    .expect("memory extraction request timeout")
    .unwrap();
    assert_eq!(requests.len(), 2);
    let extraction = request_body(&requests[1]);
    assert_eq!(extraction["max_tokens"], 1024);
    let messages = extraction["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert!(
        messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("Extract durable memories")
    );
    let transcript = messages[1]["content"].as_str().unwrap();
    assert!(transcript.contains("User: Please remember that I prefer Rust."));
    assert!(transcript.contains("Assistant: Got it"));

    service.dispose().await;
    let project_root = session.meta().project_root.clone();
    let store = FileMemoryStore::new(home.clone());
    let memories = store.list(&project_root).await.unwrap();
    assert_eq!(memories.len(), 1);
    assert_eq!(memories[0].title, "Prefers Rust");
    assert_eq!(memories[0].memory_type, MemoryType::User);
    assert_eq!(memories[0].summary, "Prefers Rust");
    assert_eq!(memories[0].body, "User prefers Rust.");
    let events = session.events().load().await.unwrap();
    assert_eq!(
        store.get_last_seq(&project_root).await.unwrap(),
        events.last().unwrap().seq
    );
    assert!(warnings.lock().unwrap().is_empty());
}

#[tokio::test]
async fn default_background_manager_writes_events_and_retains_deferred_lease() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let command = if cfg!(windows) {
        "Start-Sleep -Milliseconds 1800; Write-Output done"
    } else {
        "sleep 1.8; echo done"
    };
    let (base_url, handle) = serve_http_sequence(
        vec![
            (
                Duration::ZERO,
                tool_call_sse(
                    "tc-bg",
                    "background_start",
                    serde_json::json!({ "command": command }),
                ),
            ),
            (Duration::ZERO, summary_sse("parent done")),
        ],
        None,
    );
    write_run_fixture(&home, &base_url, "main-model");
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service
        .create_session(&project, create_options("background-default"))
        .await
        .unwrap();
    let session_id = session.meta().id.clone();
    service
        .acquire_session_lease(&session, false)
        .await
        .unwrap();
    let result = service
        .run_session(
            &mut session,
            "start background shell",
            RunSessionOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("parent done"));
    service.release_session_lease(&session_id).await;
    assert!(
        service.has_session_lease(&session_id),
        "background shell should keep parent lease alive"
    );

    let requests = handle.join().unwrap();
    assert_eq!(requests.len(), 2);
    let tools = tool_names(&request_body(&requests[0]));
    for expected in [
        "background_start",
        "background_list",
        "background_logs",
        "background_stop",
        "subagent_start",
    ] {
        assert!(
            tools.contains(&expected.to_owned()),
            "missing tool {expected}"
        );
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    let finished = loop {
        let events = session.events().load().await.unwrap();
        if let Some(payload) = events.iter().find_map(|record| match &record.event {
            Event::BackgroundTaskFinished { payload } => Some(payload.clone()),
            _ => None,
        }) {
            break payload;
        }
        assert!(
            Instant::now() < deadline,
            "background-task.finished event timeout"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    while service.has_session_lease(&session_id) {
        assert!(Instant::now() < deadline, "deferred lease release timeout");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let events = session.events().load().await.unwrap();
    let started: Vec<_> = events
        .iter()
        .filter_map(|record| match &record.event {
            Event::BackgroundTaskStarted { payload } => Some((record.seq, payload)),
            _ => None,
        })
        .collect();
    let finished_events: Vec<_> = events
        .iter()
        .filter_map(|record| match &record.event {
            Event::BackgroundTaskFinished { payload } => Some((record.seq, payload)),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 1);
    assert_eq!(finished_events.len(), 1);
    assert!(started[0].0 < finished_events[0].0);
    assert_eq!(started[0].1.task_id, finished.task_id);
    assert_eq!(finished.status, BackgroundTaskStatus::Exited);
    assert_eq!(finished.exit_code, 0);

    let reopened = service.open_session(&session_id).await.unwrap();
    let durable = reopened.events().load().await.unwrap();
    assert_eq!(
        durable
            .iter()
            .filter(|record| matches!(record.event, Event::BackgroundTaskFinished { .. }))
            .count(),
        1
    );
    service.dispose().await;
}

#[tokio::test]
async fn non_explicit_memory_turn_only_aligns_cursor_without_model_call() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let (base_url, handle) = serve_http_once(&summary_sse("done"));
    write_run_fixture(&home, &base_url, "main-model");
    let service = make_service(&data, &home, SessionServiceOptions::default());
    let mut session = service
        .create_session(&project, create_options("memory-cursor"))
        .await
        .unwrap();
    let result = service
        .run_session(&mut session, "hello there", RunSessionOptions::default())
        .await
        .unwrap();
    assert_eq!(last_assistant_text(&result.messages), Some("done"));
    let requests = handle.join().unwrap();
    assert!(
        !request_body(&requests)["messages"]
            .to_string()
            .contains("Extract durable memories")
    );
    service.dispose().await;
    let project_root = session.meta().project_root.clone();
    let store = FileMemoryStore::new(home.clone());
    let events = session.events().load().await.unwrap();
    assert_eq!(
        store.get_last_seq(&project_root).await.unwrap(),
        events.last().unwrap().seq
    );
    assert!(store.list(&project_root).await.unwrap().is_empty());
}
