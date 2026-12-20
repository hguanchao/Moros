//! `memory` 工具组的公开契约集成测试。

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use moros_core::memory::{
    MemoryEntry, MemoryFuture, MemoryStore, MemoryType, MemoryUpdateInput, MemoryWriteInput,
};
use moros_core::tools::{Tool, ToolContext, ToolResource, create_memory_tools};

const READ_DESCRIPTION: &str = "Read one persistent memory topic from this project's memory store.";
const SEARCH_DESCRIPTION: &str =
    "Search persistent memories for durable facts relevant to the current task.";
const REMEMBER_DESCRIPTION: &str = "Save a durable user preference, feedback, project decision, or external reference for future sessions. Do not store secrets, raw commands, or tool logs.";
const UPDATE_DESCRIPTION: &str =
    "Update an existing persistent memory while keeping a short history entry.";
const FORGET_DESCRIPTION: &str =
    "Soft-delete a persistent memory by moving it to the trash directory.";

const ID_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"id":{"type":"string","minLength":1,"maxLength":80}},"required":["id"],"additionalProperties":false}"#;
const SEARCH_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"query":{"type":"string","minLength":1,"maxLength":200},"limit":{"default":8,"type":"integer","minimum":1,"maximum":20}},"required":["query","limit"],"additionalProperties":false}"#;
const REMEMBER_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"id":{"type":"string","minLength":1,"maxLength":80},"type":{"default":"project","type":"string","enum":["user","feedback","project","reference"]},"title":{"type":"string","minLength":1,"maxLength":120},"summary":{"type":"string","minLength":1,"maxLength":240},"body":{"type":"string","minLength":1,"maxLength":8192},"related":{"maxItems":20,"type":"array","items":{"type":"string","minLength":1,"maxLength":240}}},"required":["type","title","summary","body"],"additionalProperties":false}"#;
const UPDATE_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"id":{"type":"string","minLength":1,"maxLength":80},"type":{"type":"string","enum":["user","feedback","project","reference"]},"title":{"type":"string","minLength":1,"maxLength":120},"summary":{"type":"string","minLength":1,"maxLength":240},"body":{"type":"string","minLength":1,"maxLength":8192},"related":{"maxItems":20,"type":"array","items":{"type":"string","minLength":1,"maxLength":240}}},"required":["id"],"additionalProperties":false}"#;

const PROJECT_ROOT: &str = "/tmp/moros-memory-project";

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

fn tool_by_name<'a>(tools: &'a [Arc<dyn Tool>], name: &str) -> &'a dyn Tool {
    tools
        .iter()
        .find(|tool| tool.name() == name)
        .map(|tool| tool.as_ref())
        .expect("tool is registered")
}

#[derive(Default)]
struct FakeStore {
    entries: Mutex<Vec<MemoryEntry>>,
    search_results: Mutex<Vec<MemoryEntry>>,
    calls: Mutex<Vec<String>>,
    last_write: Mutex<Option<MemoryWriteInput>>,
    last_update: Mutex<Option<(String, MemoryUpdateInput)>>,
    fail_message: Mutex<Option<String>>,
}

impl FakeStore {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn record(&self, call: impl Into<String>) {
        self.calls.lock().unwrap().push(call.into());
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn fail_next(&self, message: &str) {
        *self.fail_message.lock().unwrap() = Some(message.to_owned());
    }

    fn take_failure(&self) -> Result<(), String> {
        match self.fail_message.lock().unwrap().take() {
            Some(message) => Err(message),
            None => Ok(()),
        }
    }
}

impl MemoryStore for FakeStore {
    fn read<'a>(&'a self, project_root: &'a str, id: &'a str) -> MemoryFuture<'a, MemoryEntry> {
        Box::pin(async move {
            self.record(format!("read|{project_root}|{id}"));
            tokio::task::yield_now().await;
            self.take_failure()?;
            self.entries
                .lock()
                .unwrap()
                .iter()
                .find(|entry| entry.id == id)
                .cloned()
                .ok_or_else(|| format!("Memory {id} not found"))
        })
    }

    fn search<'a>(
        &'a self,
        project_root: &'a str,
        query: &'a str,
        limit: usize,
    ) -> MemoryFuture<'a, Vec<MemoryEntry>> {
        Box::pin(async move {
            self.record(format!("search|{project_root}|{query}|{limit}"));
            tokio::task::yield_now().await;
            self.take_failure()?;
            Ok(self.search_results.lock().unwrap().clone())
        })
    }

    fn write<'a>(
        &'a self,
        project_root: &'a str,
        input: MemoryWriteInput,
    ) -> MemoryFuture<'a, MemoryEntry> {
        Box::pin(async move {
            let id = input.id.clone().unwrap_or_else(|| "derived-id".to_owned());
            self.record(format!("write|{project_root}|{id}"));
            *self.last_write.lock().unwrap() = Some(input.clone());
            tokio::task::yield_now().await;
            self.take_failure()?;
            let entry = MemoryEntry {
                id,
                memory_type: input.memory_type,
                title: input.title,
                summary: input.summary,
                body: input.body,
                history: Vec::new(),
                related: input.related.unwrap_or_default(),
                updated_at: "2026-12-20T00:00:00.000Z".to_owned(),
            };
            self.entries.lock().unwrap().push(entry.clone());
            Ok(entry)
        })
    }

    fn update<'a>(
        &'a self,
        project_root: &'a str,
        id: &'a str,
        input: MemoryUpdateInput,
    ) -> MemoryFuture<'a, MemoryEntry> {
        Box::pin(async move {
            self.record(format!("update|{project_root}|{id}"));
            *self.last_update.lock().unwrap() = Some((id.to_owned(), input.clone()));
            tokio::task::yield_now().await;
            self.take_failure()?;
            Ok(MemoryEntry {
                id: id.to_owned(),
                memory_type: input.memory_type.unwrap_or(MemoryType::Project),
                title: input.title.unwrap_or_default(),
                summary: input.summary.unwrap_or_default(),
                body: input.body.unwrap_or_default(),
                history: Vec::new(),
                related: input.related.unwrap_or_default(),
                updated_at: "2026-12-20T00:00:00.000Z".to_owned(),
            })
        })
    }

    fn forget<'a>(&'a self, project_root: &'a str, id: &'a str) -> MemoryFuture<'a, ()> {
        Box::pin(async move {
            self.record(format!("forget|{project_root}|{id}"));
            tokio::task::yield_now().await;
            self.take_failure()?;
            self.entries.lock().unwrap().retain(|entry| entry.id != id);
            Ok(())
        })
    }
}

fn create_tools(store: &Arc<FakeStore>) -> Vec<Arc<dyn Tool>> {
    let store: Arc<dyn MemoryStore> = store.clone();
    create_memory_tools(store, PROJECT_ROOT)
}

fn sample_entry(id: &str, memory_type: MemoryType) -> MemoryEntry {
    MemoryEntry {
        id: id.to_owned(),
        memory_type,
        title: "包管理器".to_owned(),
        summary: "偏好 pnpm".to_owned(),
        body: "始终使用 pnpm。".to_owned(),
        history: vec!["旧摘要 (2026-12-19T00:00:00.000Z)".to_owned()],
        related: vec!["reference".to_owned()],
        updated_at: "2026-12-20T00:00:00.000Z".to_owned(),
    }
}

#[test]
fn metadata_schemas_and_parse_contract() {
    let store = FakeStore::new();
    let tools = create_tools(&store);
    assert_eq!(
        tools
            .iter()
            .map(|tool| (tool.name(), tool.resource()))
            .collect::<Vec<_>>(),
        vec![
            ("read_memory", ToolResource::Read),
            ("search_memory", ToolResource::Read),
            ("remember", ToolResource::Write),
            ("update_memory", ToolResource::Write),
            ("forget_memory", ToolResource::Write),
        ]
    );

    let read = tool_by_name(&tools, "read_memory");
    let search = tool_by_name(&tools, "search_memory");
    let remember = tool_by_name(&tools, "remember");
    let update = tool_by_name(&tools, "update_memory");
    let forget = tool_by_name(&tools, "forget_memory");

    assert_eq!(read.description(), READ_DESCRIPTION);
    assert_eq!(search.description(), SEARCH_DESCRIPTION);
    assert_eq!(remember.description(), REMEMBER_DESCRIPTION);
    assert_eq!(update.description(), UPDATE_DESCRIPTION);
    assert_eq!(forget.description(), FORGET_DESCRIPTION);

    assert_eq!(Value::Object(read.parameters()).to_string(), ID_SCHEMA);
    assert_eq!(
        Value::Object(search.parameters()).to_string(),
        SEARCH_SCHEMA
    );
    assert_eq!(
        Value::Object(remember.parameters()).to_string(),
        REMEMBER_SCHEMA
    );
    assert_eq!(
        Value::Object(update.parameters()).to_string(),
        UPDATE_SCHEMA
    );
    assert_eq!(Value::Object(forget.parameters()).to_string(), ID_SCHEMA);

    let raw = args(json!({"id": "style"}));
    for tool in &tools {
        assert!(!tool.is_concurrency_safe(&raw));
        assert!(tool.paths(&raw).is_empty());
        assert!(tool.command(&raw).is_none());
    }

    assert_eq!(
        Value::Object(
            read.parse_arguments(&args(json!({"id": "style", "extra": 1})))
                .unwrap()
        )
        .to_string(),
        r#"{"id":"style"}"#
    );
    assert_eq!(
        read.parse_arguments(&args(json!({}))).unwrap_err(),
        "id: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        read.parse_arguments(&args(json!({"id": ""}))).unwrap_err(),
        "id: Too small: expected string to have >=1 characters"
    );
    assert_eq!(
        read.parse_arguments(&args(json!({"id": "a".repeat(81)})))
            .unwrap_err(),
        "id: Too big: expected string to have <=80 characters"
    );

    assert_eq!(
        Value::Object(
            search
                .parse_arguments(&args(json!({"query": " pnpm ", "extra": true})))
                .unwrap()
        )
        .to_string(),
        r#"{"query":" pnpm ","limit":8}"#
    );
    assert_eq!(
        Value::Object(
            search
                .parse_arguments(&args(json!({"query": "q", "limit": 20})))
                .unwrap()
        )
        .to_string(),
        r#"{"query":"q","limit":20}"#
    );
    assert_eq!(
        search.parse_arguments(&args(json!({}))).unwrap_err(),
        "query: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        search
            .parse_arguments(&args(json!({"query": "q", "limit": 0})))
            .unwrap_err(),
        "limit: Too small: expected number to be >=1"
    );
    assert_eq!(
        search
            .parse_arguments(&args(json!({"query": "q", "limit": 21})))
            .unwrap_err(),
        "limit: Too big: expected number to be <=20"
    );
    assert_eq!(
        search
            .parse_arguments(&args(json!({"query": "q", "limit": 1.5})))
            .unwrap_err(),
        "limit: Invalid input: expected int, received number"
    );
    assert_eq!(
        search
            .parse_arguments(&args(json!({"query": "q", "limit": "8"})))
            .unwrap_err(),
        "limit: Invalid input: expected number, received string"
    );

    assert_eq!(
        Value::Object(
            remember
                .parse_arguments(&args(json!({
                    "title": "t",
                    "summary": "s",
                    "body": "b",
                    "extra": 1
                })))
                .unwrap()
        )
        .to_string(),
        r#"{"type":"project","title":"t","summary":"s","body":"b"}"#
    );
    assert_eq!(
        Value::Object(
            remember
                .parse_arguments(&args(json!({
                    "id": "style",
                    "type": "feedback",
                    "title": "t",
                    "summary": "s",
                    "body": "b",
                    "related": ["a", "b"],
                    "extra": 1
                })))
                .unwrap()
        )
        .to_string(),
        r#"{"id":"style","type":"feedback","title":"t","summary":"s","body":"b","related":["a","b"]}"#
    );
    assert_eq!(
        remember
            .parse_arguments(&args(json!({
                "type": "other",
                "title": "t",
                "summary": "s",
                "body": "b"
            })))
            .unwrap_err(),
        "type: Invalid option: expected one of \"user\"|\"feedback\"|\"project\"|\"reference\""
    );
    assert_eq!(
        remember
            .parse_arguments(&args(json!({"title": "t", "summary": "s"})))
            .unwrap_err(),
        "body: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        remember
            .parse_arguments(&args(json!({
                "title": "t",
                "summary": "s",
                "body": "b",
                "related": [""]
            })))
            .unwrap_err(),
        "related[0]: Too small: expected string to have >=1 characters"
    );

    assert_eq!(
        Value::Object(
            update
                .parse_arguments(&args(json!({"id": "style", "extra": 1})))
                .unwrap()
        )
        .to_string(),
        r#"{"id":"style"}"#
    );
    assert_eq!(
        Value::Object(
            update
                .parse_arguments(&args(json!({
                    "id": "style",
                    "type": "project",
                    "title": "t",
                    "summary": "s",
                    "body": "b",
                    "related": ["a"]
                })))
                .unwrap()
        )
        .to_string(),
        r#"{"id":"style","type":"project","title":"t","summary":"s","body":"b","related":["a"]}"#
    );
    assert_eq!(
        update.parse_arguments(&args(json!({}))).unwrap_err(),
        "id: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        update
            .parse_arguments(&args(json!({"id": "style", "title": null})))
            .unwrap_err(),
        "title: Invalid input: expected string, received null"
    );

    assert_eq!(
        Value::Object(
            forget
                .parse_arguments(&args(json!({"id": "style", "extra": 1})))
                .unwrap()
        )
        .to_string(),
        r#"{"id":"style"}"#
    );
    assert_eq!(
        forget.parse_arguments(&args(json!({}))).unwrap_err(),
        "id: Invalid input: expected string, received undefined"
    );
}

#[test]
fn execute_reads_searches_and_propagates_errors() {
    let store = FakeStore::new();
    let first = sample_entry("style", MemoryType::User);
    let mut second = sample_entry("deploy", MemoryType::Project);
    second.title = "部署".to_owned();
    second.summary = "灰度发布".to_owned();
    second.body = "先发 10% 流量。".to_owned();
    second.related.clear();
    *store.entries.lock().unwrap() = vec![first.clone(), second.clone()];
    *store.search_results.lock().unwrap() = vec![first.clone(), second.clone()];
    let tools = create_tools(&store);
    let read = tool_by_name(&tools, "read_memory");
    let search = tool_by_name(&tools, "search_memory");
    let context = ToolContext::new("session-1", "/tmp/other-project");

    let result = block_on(read.execute(args(json!({"id": "style", "extra": 1})), &context))
        .expect("read succeeds");
    assert_eq!(
        result.content,
        "style [user] 包管理器\n偏好 pnpm\n\n始终使用 pnpm。\n- reference"
    );
    assert!(!result.is_error);
    assert!(result.changed_paths.is_empty());
    assert!(!result.paused);
    assert!(result.images.is_empty());

    let result = block_on(search.execute(
        args(json!({"query": "pnpm", "limit": 3, "extra": 1})),
        &context,
    ))
    .expect("search succeeds");
    assert_eq!(
        result.content,
        "style [user] 包管理器\n偏好 pnpm\n\n始终使用 pnpm。\n- reference\n\n---\n\ndeploy [project] 部署\n灰度发布\n\n先发 10% 流量。"
    );
    assert!(!result.is_error);

    let result = block_on(search.execute(args(json!({"query": "pnpm"})), &context))
        .expect("default search succeeds");
    assert_eq!(
        result.content,
        "style [user] 包管理器\n偏好 pnpm\n\n始终使用 pnpm。\n- reference\n\n---\n\ndeploy [project] 部署\n灰度发布\n\n先发 10% 流量。"
    );
    assert_eq!(
        store.calls(),
        vec![
            format!("read|{PROJECT_ROOT}|style"),
            format!("search|{PROJECT_ROOT}|pnpm|3"),
            format!("search|{PROJECT_ROOT}|pnpm|8"),
        ]
    );

    *store.search_results.lock().unwrap() = Vec::new();
    let empty = block_on(search.execute(args(json!({"query": "missing"})), &context))
        .expect("empty search succeeds");
    assert_eq!(empty.content, "No matching memories.");
    assert!(!empty.is_error);

    let error = block_on(read.execute(args(json!({"id": "missing"})), &context))
        .expect_err("missing memory is an error");
    assert_eq!(error.message, "Memory missing not found");

    let calls_before_invalid = store.calls().len();
    let error = block_on(search.execute(args(json!({"query": "q", "limit": 0})), &context))
        .expect_err("invalid limit is rejected");
    assert_eq!(error.message, "limit: Too small: expected number to be >=1");
    assert_eq!(store.calls().len(), calls_before_invalid);
}

#[test]
fn execute_remember_update_and_forget_delegate_to_store() {
    let store = FakeStore::new();
    let tools = create_tools(&store);
    let remember = tool_by_name(&tools, "remember");
    let update = tool_by_name(&tools, "update_memory");
    let forget = tool_by_name(&tools, "forget_memory");
    let context = ToolContext::new("session-1", "/tmp/other-project");

    let result = block_on(remember.execute(
        args(json!({
            "title": "Deploy Notes",
            "summary": "s",
            "body": "b",
            "extra": 1
        })),
        &context,
    ))
    .expect("remember succeeds");
    assert_eq!(result.content, "Saved memory derived-id.");
    assert!(!result.is_error);
    assert_eq!(
        store.last_write.lock().unwrap().clone(),
        Some(MemoryWriteInput {
            id: None,
            memory_type: MemoryType::Project,
            title: "Deploy Notes".to_owned(),
            summary: "s".to_owned(),
            body: "b".to_owned(),
            related: None,
        })
    );

    let result = block_on(remember.execute(
        args(json!({
            "id": "style",
            "type": "user",
            "title": "包管理器",
            "summary": "偏好 pnpm",
            "body": "始终使用 pnpm。",
            "related": ["reference"]
        })),
        &context,
    ))
    .expect("remember with id succeeds");
    assert_eq!(result.content, "Saved memory style.");
    assert_eq!(
        store.last_write.lock().unwrap().clone(),
        Some(MemoryWriteInput {
            id: Some("style".to_owned()),
            memory_type: MemoryType::User,
            title: "包管理器".to_owned(),
            summary: "偏好 pnpm".to_owned(),
            body: "始终使用 pnpm。".to_owned(),
            related: Some(vec!["reference".to_owned()]),
        })
    );

    let result = block_on(remember.execute(
        args(json!({
            "title": "Empty Related",
            "summary": "s",
            "body": "b",
            "related": []
        })),
        &context,
    ))
    .expect("remember with empty related succeeds");
    assert_eq!(result.content, "Saved memory derived-id.");
    assert_eq!(
        store.last_write.lock().unwrap().as_ref().unwrap().related,
        Some(Vec::new())
    );

    let result = block_on(update.execute(
        args(json!({
            "id": "style",
            "summary": "仅用 pnpm",
            "related": ["team"]
        })),
        &context,
    ))
    .expect("update succeeds");
    assert_eq!(result.content, "Updated memory style.");
    assert_eq!(
        store.last_update.lock().unwrap().clone(),
        Some((
            "style".to_owned(),
            MemoryUpdateInput {
                memory_type: None,
                title: None,
                summary: Some("仅用 pnpm".to_owned()),
                body: None,
                related: Some(vec!["team".to_owned()]),
            }
        ))
    );

    let result =
        block_on(forget.execute(args(json!({"id": "style"})), &context)).expect("forget succeeds");
    assert_eq!(result.content, "Forgot memory style.");
    assert!(
        !store
            .entries
            .lock()
            .unwrap()
            .iter()
            .any(|entry| entry.id == "style")
    );
    assert_eq!(
        store.calls(),
        vec![
            format!("write|{PROJECT_ROOT}|derived-id"),
            format!("write|{PROJECT_ROOT}|style"),
            format!("write|{PROJECT_ROOT}|derived-id"),
            format!("update|{PROJECT_ROOT}|style"),
            format!("forget|{PROJECT_ROOT}|style"),
        ]
    );

    store.fail_next("disk full");
    let error = block_on(remember.execute(
        args(json!({"title": "t", "summary": "s", "body": "b"})),
        &context,
    ))
    .expect_err("store failure propagates");
    assert_eq!(error.message, "disk full");

    let calls_before_invalid = store.calls().len();
    let error = block_on(remember.execute(args(json!({"title": "t", "summary": "s"})), &context))
        .expect_err("invalid arguments are rejected");
    assert_eq!(
        error.message,
        "body: Invalid input: expected string, received undefined"
    );
    assert_eq!(store.calls().len(), calls_before_invalid);
}
