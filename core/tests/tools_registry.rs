use std::sync::{Arc, Mutex};

use moros_core::tools::{
    DuplicateToolError, Tool, ToolContext, ToolError, ToolFuture, ToolRegistry, ToolResource,
    ToolResult, WriteOutput,
};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

fn arguments(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

struct EchoTool {
    name: &'static str,
    description: &'static str,
    concurrency_safe: bool,
}

impl Tool for EchoTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        self.description
    }

    fn parameters(&self) -> Map<String, Value> {
        arguments(json!({
            "type": "object",
            "properties": {
                "text": {"type": "string"},
                "repeat": {"type": "integer", "minimum": 1, "default": 1}
            },
            "required": ["text"]
        }))
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Shell
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        if arguments.get("text").and_then(Value::as_str).is_none() {
            return Err("text is required".to_owned());
        }
        let mut parsed = arguments.clone();
        parsed.entry("repeat").or_insert_with(|| json!(1));
        Ok(parsed)
    }

    fn paths(&self, arguments: &Map<String, Value>) -> Vec<String> {
        arguments
            .get("path")
            .and_then(Value::as_str)
            .map(|path| vec![path.to_owned()])
            .unwrap_or_default()
    }

    fn apply_resolved_paths(
        &self,
        arguments: &Map<String, Value>,
        resolved_paths: &[String],
    ) -> Map<String, Value> {
        let mut updated = arguments.clone();
        if let Some(path) = resolved_paths.first() {
            updated.insert("path".into(), Value::String(path.clone()));
        }
        updated
    }

    fn command(&self, arguments: &Map<String, Value>) -> Option<String> {
        arguments
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn is_concurrency_safe(&self, _arguments: &Map<String, Value>) -> bool {
        self.concurrency_safe
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            if context
                .signal
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                return Err(ToolError::new("Tool call was cancelled"));
            }
            let text = arguments.get("text").and_then(Value::as_str).unwrap_or("");
            let repeat = arguments
                .get("repeat")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .max(1);
            let content = std::iter::repeat_n(text, repeat as usize).collect::<String>();
            if let Some(write_output) = &context.write_output {
                write_output.write(format!("stream:{content}")).await;
            }
            Ok(ToolResult {
                content,
                changed_paths: arguments
                    .get("path")
                    .and_then(Value::as_str)
                    .map(|path| vec![path.to_owned()])
                    .unwrap_or_default(),
                ..ToolResult::default()
            })
        })
    }
}

struct BareTool;

impl Tool for BareTool {
    fn name(&self) -> &str {
        "bare"
    }

    fn description(&self) -> &str {
        "Uses only required trait methods"
    }

    fn parameters(&self) -> Map<String, Value> {
        arguments(json!({"type": "object"}))
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn execute<'a>(
        &'a self,
        _arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async { Ok(ToolResult::text("bare")) })
    }
}

#[tokio::test]
async fn registry_dispatches_registered_tools_through_public_api() {
    let mut registry = ToolRegistry::new();
    registry
        .register(Arc::new(EchoTool {
            name: "echo",
            description: "Echoes text",
            concurrency_safe: true,
        }))
        .unwrap();
    registry.register(Arc::new(BareTool)).unwrap();

    let names: Vec<&str> = registry.iter().map(Tool::name).collect();
    assert_eq!(names, ["echo", "bare"]);
    assert_eq!(registry.len(), 2);
    assert!(registry.get("missing").is_none());

    let tool = registry.get("echo").unwrap();
    let parsed = tool
        .parse_arguments(&arguments(json!({"text": "hi"})))
        .unwrap();
    assert_eq!(parsed.get("repeat"), Some(&json!(1)));
    let args = arguments(json!({"path": "notes/a.txt", "command": "cat"}));
    assert_eq!(tool.paths(&args), ["notes/a.txt"]);
    assert_eq!(tool.command(&args).as_deref(), Some("cat"));
    assert_eq!(
        tool.apply_resolved_paths(&args, &["/abs/notes/a.txt".to_owned()])
            .get("path"),
        Some(&json!("/abs/notes/a.txt"))
    );
    assert!(tool.is_concurrency_safe(&args));
    assert_eq!(tool.resource(), ToolResource::Shell);
    assert_eq!(tool.parameters()["type"], json!("object"));

    let chunks = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&chunks);
    let mut context = ToolContext::new("session-1", "E:/work");
    context.tool_call_id = Some("call-1".to_owned());
    context.roots = Some(vec![
        std::path::PathBuf::from("E:/work"),
        std::path::PathBuf::from("E:/shared"),
    ]);
    context.signal = Some(CancellationToken::new());
    context.write_output = Some(WriteOutput::new(move |chunk| {
        let captured = Arc::clone(&captured);
        async move {
            captured.lock().unwrap().push(chunk);
        }
    }));

    let result = tool
        .execute(arguments(json!({"text": "hi", "repeat": 2})), &context)
        .await
        .unwrap();
    assert_eq!(result.content, "hihi");
    assert!(!result.is_error);
    assert_eq!(*chunks.lock().unwrap(), ["stream:hihi"]);

    // ToolContext 与 Arc<dyn Tool> 必须可跨任务发送，工具 future 保持 Send。
    let registry = Arc::new(registry);
    let task = {
        let registry = Arc::clone(&registry);
        let context = context.clone();
        tokio::spawn(async move {
            let tool = registry.get("echo").expect("echo tool");
            tool.execute(arguments(json!({"text": "spawned"})), &context)
                .await
        })
    };
    let spawned = task.await.unwrap().unwrap();
    assert_eq!(spawned.content, "spawned");
    assert_eq!(*chunks.lock().unwrap(), ["stream:hihi", "stream:spawned"]);
}

#[test]
fn duplicate_registration_is_rejected_without_overwriting() {
    let mut registry = ToolRegistry::new();
    registry
        .register(Arc::new(EchoTool {
            name: "echo",
            description: "First registration",
            concurrency_safe: true,
        }))
        .unwrap();

    let error = registry
        .register(Arc::new(EchoTool {
            name: "echo",
            description: "Second registration",
            concurrency_safe: false,
        }))
        .unwrap_err();
    assert_eq!(
        error,
        DuplicateToolError {
            name: "echo".to_owned()
        }
    );
    assert_eq!(error.to_string(), "Tool already registered: echo");
    assert_eq!(registry.len(), 1);

    let original = registry.get("echo").unwrap();
    assert_eq!(original.description(), "First registration");
    assert!(original.is_concurrency_safe(&Map::new()));
}

#[tokio::test]
async fn bare_tool_uses_default_trait_methods() {
    let tool = BareTool;
    let args = arguments(json!({"path": "a.txt"}));
    assert_eq!(tool.parse_arguments(&args).unwrap(), args);
    assert!(tool.paths(&args).is_empty());
    assert_eq!(
        tool.apply_resolved_paths(&args, &["/abs/a.txt".to_owned()]),
        args
    );
    assert_eq!(tool.command(&args), None);
    assert!(!tool.is_concurrency_safe(&args));
    assert_eq!(
        tool.execute(args, &ToolContext::new("s", "/w"))
            .await
            .unwrap(),
        ToolResult::text("bare")
    );
}
