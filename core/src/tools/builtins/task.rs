//! `task` 工具：把自包含子任务委派给一次性子代理。
//!
//! 对应原 `packages/core/src/tools/builtins/task.ts`；工具自身只做参数校验和
//! 调用注入的 [`TaskRunner`]，子会话创建、事件落盘、递归拦截由 Core 负责。

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const TASK_DESCRIPTION: &str = "Delegate a self-contained subtask to a one-shot subagent. Use it for isolated research, exploration, or batch work that does not need this conversation; do not delegate work you can finish directly. Write a complete brief: the subagent cannot see the chat, ask questions, or delegate further. Only its final answer returns.";

/// 子代理执行通道；Core 装配工具时注入，负责运行一次性子会话。
pub type TaskRunner = Arc<
    dyn Fn(String, ToolContext) -> ToolFuture<'static, Result<ToolResult, ToolError>> + Send + Sync,
>;

/// `task` 子代理委派工具。
#[derive(Clone)]
pub struct TaskTool {
    runner: TaskRunner,
}

impl fmt::Debug for TaskTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("TaskTool").finish_non_exhaustive()
    }
}

impl TaskTool {
    /// 用给定异步执行通道构造 `task` 工具。
    pub fn new<F, Fut>(runner: F) -> Self
    where
        F: Fn(String, ToolContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolResult, ToolError>> + Send + 'static,
    {
        let runner = Arc::new(runner);
        let callback: TaskRunner = Arc::new(move |task, context| {
            let runner = Arc::clone(&runner);
            Box::pin(async move { runner(task, context).await })
        });
        Self { runner: callback }
    }

    /// 用已封装好的执行通道构造 `task` 工具（供 `tools::builtin` 装配）。
    pub fn from_runner(runner: TaskRunner) -> Self {
        Self { runner }
    }
}

impl Tool for TaskTool {
    fn name(&self) -> &str {
        "task"
    }

    fn description(&self) -> &str {
        TASK_DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "task": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Complete, self-contained instructions; the subagent cannot see this conversation or ask questions."
                }
            },
            "required": ["task"],
            "additionalProperties": false
        })
        .as_object()
        .expect("task schema is a JSON object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let task = parse_task_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        normalized.insert("task".to_owned(), Value::String(task));
        Ok(normalized)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        let runner = Arc::clone(&self.runner);
        let context = context.clone();
        Box::pin(async move {
            let task = parse_task_arguments(arguments).map_err(ToolError::new)?;
            runner(task, context).await
        })
    }
}

fn parse_task_arguments(mut arguments: Map<String, Value>) -> Result<String, String> {
    let task = match arguments.remove("task") {
        Some(Value::String(task)) => task,
        Some(value) => {
            return Err(format!(
                "task: Invalid input: expected string, received {}",
                json_type_name(&value)
            ));
        }
        None => return Err("task: Invalid input: expected string, received undefined".to_owned()),
    };
    if task.is_empty() {
        return Err("task: Too small: expected string to have >=1 characters".to_owned());
    }
    Ok(task)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tokio_util::sync::CancellationToken;

    use super::*;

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
    fn schema_and_metadata_match_zod() {
        let tool = tool_returning(ToolResult::text("ok"));
        assert_eq!(tool.name(), "task");
        assert_eq!(tool.description(), TASK_DESCRIPTION);
        assert_eq!(tool.resource(), ToolResource::Read);
        assert_eq!(Value::Object(tool.parameters()).to_string(), TASK_SCHEMA);

        let raw = args(json!({"task": "# 调研\n读完 core", "extra": true}));
        let normalized = tool.parse_arguments(&raw).expect("valid task");
        assert_eq!(
            serde_json::to_string(&Value::Object(normalized)).unwrap(),
            r##"{"task":"# 调研\n读完 core"}"##
        );
        assert!(!tool.is_concurrency_safe(&raw));
        assert!(tool.paths(&raw).is_empty());
        assert!(tool.command(&raw).is_none());
        assert_eq!(tool.apply_resolved_paths(&raw, &["/tmp/a".to_owned()]), raw);

        assert_eq!(
            tool.parse_arguments(&args(json!({"task": " "})))
                .expect("whitespace is non-empty"),
            args(json!({"task": " "}))
        );
        assert_eq!(
            tool.parse_arguments(&args(json!({"task": "\n"})))
                .expect("newline is non-empty"),
            args(json!({"task": "\n"}))
        );
    }

    #[test]
    fn arguments_match_zod_errors() {
        let tool = tool_returning(ToolResult::text("ok"));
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
                json!({"task": ["x"]}),
                "task: Invalid input: expected string, received array",
            ),
            (
                json!({"task": true}),
                "task: Invalid input: expected string, received boolean",
            ),
            (
                json!({"task": {"a": 1}}),
                "task: Invalid input: expected string, received object",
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
    fn execute_forwards_task_and_full_context() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let expected_result = ToolResult {
            content: "subagent final answer".to_owned(),
            is_error: true,
            changed_paths: vec!["changed.txt".to_owned()],
            paused: true,
            images: Vec::new(),
        };
        let returned = expected_result.clone();
        let tool = TaskTool::new(move |task: String, context: ToolContext| {
            let recorded = Arc::clone(&recorded);
            let result = returned.clone();
            async move {
                recorded.lock().unwrap().push((task, context));
                Ok::<ToolResult, ToolError>(result)
            }
        });

        let mut context = ToolContext::new("session-1", "/tmp/project");
        context.tool_call_id = Some("call-1".to_owned());
        context.roots = Some(vec!["/tmp/project".into(), "/tmp/extra".into()]);
        let signal = CancellationToken::new();
        context.signal = Some(signal.clone());

        let result =
            block_on(tool.execute(args(json!({"task": "调研并总结", "extra": 1})), &context))
                .expect("task executes");
        assert_eq!(result, expected_result);

        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (task, forwarded) = &calls[0];
        assert_eq!(task, "调研并总结");
        assert_eq!(forwarded.tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(forwarded.session_id, "session-1");
        assert_eq!(
            forwarded.project_root,
            std::path::PathBuf::from("/tmp/project")
        );
        assert_eq!(
            forwarded.roots,
            Some(vec![
                std::path::PathBuf::from("/tmp/project"),
                std::path::PathBuf::from("/tmp/extra")
            ])
        );
        let forwarded_signal = forwarded.signal.as_ref().expect("signal forwarded");
        assert!(!forwarded_signal.is_cancelled());
        signal.cancel();
        assert!(forwarded_signal.is_cancelled());
    }

    #[test]
    fn execute_propagates_runner_errors_and_stays_stateless() {
        let calls = Arc::new(Mutex::new(0usize));
        let recorded = Arc::clone(&calls);
        let tool = TaskTool::new(move |task: String, _context: ToolContext| {
            let recorded = Arc::clone(&recorded);
            async move {
                *recorded.lock().unwrap() += 1;
                if task == "fail" {
                    Err(ToolError::new("runner failed"))
                } else {
                    Ok(ToolResult::text(format!("ran {task}")))
                }
            }
        });
        let context = ToolContext::new("session-1", ".");
        let first = block_on(tool.execute(args(json!({"task": "a"})), &context))
            .expect("first call succeeds");
        let second = block_on(tool.execute(args(json!({"task": "a"})), &context))
            .expect("second call succeeds");
        assert_eq!(first, second);
        assert_eq!(first.content, "ran a");
        let error = block_on(tool.execute(args(json!({"task": "fail"})), &context))
            .expect_err("runner error propagates");
        assert_eq!(error.message, "runner failed");
        assert_eq!(*calls.lock().unwrap(), 3);
    }
}
