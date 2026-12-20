//! `plan` 工具：计划模式下提交完整实施计划，等待用户批准。
//!
//! 对应原 `packages/core/src/tools/builtins/plan.ts`；工具本身无状态、不落盘，
//! 仅校验参数并返回固定确认文本，计划内容由界面从工具调用参数渲染。

use serde_json::{Map, Value, json};

use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const PLAN_DESCRIPTION: &str = "Submit the complete implementation plan for user approval. Use it only in plan mode, after inspecting the workspace; include the goal, steps, files, risks, and verification. Do not use it for ordinary answers.";

/// `plan` 计划提交工具。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PlanTool;

impl Tool for PlanTool {
    fn name(&self) -> &str {
        "plan"
    }

    fn description(&self) -> &str {
        PLAN_DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "plan": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Complete implementation plan in Markdown."
                }
            },
            "required": ["plan"],
            "additionalProperties": false
        })
        .as_object()
        .expect("plan schema is a JSON object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let plan = parse_plan_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        normalized.insert("plan".to_owned(), Value::String(plan));
        Ok(normalized)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let plan = parse_plan_arguments(arguments).map_err(ToolError::new)?;
            let length = plan.encode_utf16().count();
            Ok(ToolResult::text(format!(
                "Plan submitted for approval ({length} characters)."
            )))
        })
    }
}

fn parse_plan_arguments(mut arguments: Map<String, Value>) -> Result<String, String> {
    let plan = match arguments.remove("plan") {
        Some(Value::String(plan)) => plan,
        Some(value) => {
            return Err(format!(
                "plan: Invalid input: expected string, received {}",
                json_type_name(&value)
            ));
        }
        None => return Err("plan: Invalid input: expected string, received undefined".to_owned()),
    };
    if plan.is_empty() {
        return Err("plan: Too small: expected string to have >=1 characters".to_owned());
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"plan":{"type":"string","minLength":1,"description":"Complete implementation plan in Markdown."}},"required":["plan"],"additionalProperties":false}"#;

    fn args(value: Value) -> Map<String, Value> {
        value
            .as_object()
            .expect("test arguments are objects")
            .clone()
    }

    #[test]
    fn schema_and_metadata_match_zod() {
        let tool = PlanTool;
        assert_eq!(tool.name(), "plan");
        assert_eq!(tool.description(), PLAN_DESCRIPTION);
        assert_eq!(tool.resource(), ToolResource::Read);
        assert_eq!(Value::Object(tool.parameters()).to_string(), PLAN_SCHEMA);

        let raw = args(json!({"plan": "# Plan\n\n1. Do it", "extra": true}));
        let normalized = tool.parse_arguments(&raw).expect("valid arguments");
        assert_eq!(
            serde_json::to_string(&Value::Object(normalized)).unwrap(),
            r##"{"plan":"# Plan\n\n1. Do it"}"##
        );
        assert!(!tool.is_concurrency_safe(&raw));
        assert!(tool.paths(&raw).is_empty());
        assert_eq!(tool.command(&raw), None);
        assert_eq!(tool.apply_resolved_paths(&raw, &["/tmp/a".to_owned()]), raw);

        let spaced = tool
            .parse_arguments(&args(json!({"plan": " "})))
            .expect("whitespace is non-empty");
        assert_eq!(spaced["plan"], json!(" "));
        let newline = tool
            .parse_arguments(&args(json!({"plan": "\n"})))
            .expect("newline is non-empty");
        assert_eq!(newline["plan"], json!("\n"));
    }

    #[test]
    fn arguments_match_zod_errors() {
        let tool = PlanTool;
        let cases = [
            (
                json!({}),
                "plan: Invalid input: expected string, received undefined",
            ),
            (
                json!({"plan": null}),
                "plan: Invalid input: expected string, received null",
            ),
            (
                json!({"plan": 5}),
                "plan: Invalid input: expected string, received number",
            ),
            (
                json!({"plan": ["x"]}),
                "plan: Invalid input: expected string, received array",
            ),
            (
                json!({"plan": true}),
                "plan: Invalid input: expected string, received boolean",
            ),
            (
                json!({"plan": {"a": 1}}),
                "plan: Invalid input: expected string, received object",
            ),
            (
                json!({"plan": ""}),
                "plan: Too small: expected string to have >=1 characters",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(tool.parse_arguments(&args(input)).unwrap_err(), expected);
        }
    }

    #[test]
    fn execute_reports_js_string_length_and_is_stateless() {
        let tool = PlanTool;
        let context = ToolContext::new("test-session", ".");
        let result =
            block_on(tool.execute(args(json!({"plan": "# 计划\n😀", "extra": 1})), &context))
                .expect("plan executes");
        assert_eq!(
            result.content,
            "Plan submitted for approval (7 characters)."
        );
        assert!(!result.is_error);
        assert!(result.changed_paths.is_empty());
        assert!(!result.paused);
        assert!(result.images.is_empty());

        let emoji = block_on(tool.execute(args(json!({"plan": "😀"})), &context))
            .expect("emoji plan executes");
        assert_eq!(emoji.content, "Plan submitted for approval (2 characters).");

        let again = block_on(tool.execute(args(json!({"plan": "😀"})), &context))
            .expect("repeated plan executes");
        assert_eq!(again, emoji);

        let error = block_on(tool.execute(args(json!({})), &context)).unwrap_err();
        assert_eq!(
            error.message,
            "plan: Invalid input: expected string, received undefined"
        );
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("test runtime")
            .block_on(future)
    }
}
