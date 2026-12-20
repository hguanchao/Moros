//! `spec` 工具：规格驱动工作流中逐阶段提交规格文档。
//!
//! 对应原 `packages/core/src/tools/builtins/spec.ts`；工具只读、不落盘，
//! 审批通过后由后续 `specs` 服务把文档写入 `.moros/specs/<slug>/`。

use serde_json::{Map, Value, json};

use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const SPEC_DESCRIPTION: &str = "Submit one spec document for user review. Use it only in spec mode: pass the current stage (\"requirements\", \"design\", or \"tasks\") and the complete document in Markdown. The document is saved to the spec directory only after the user approves it. Produce one stage at a time, then end your turn and wait for review; never implement the spec here.";
const STAGE_ERROR: &str =
    "stage: Invalid option: expected one of \"requirements\"|\"design\"|\"tasks\"";

pub use crate::specs::SpecStage;

/// `spec` 规格文档提交工具。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecTool {
    slug: String,
    stage: SpecStage,
}

impl SpecTool {
    /// 为当前活跃规格（目录名 + 当前阶段）构造提交工具。
    pub fn new(slug: impl Into<String>, stage: SpecStage) -> Self {
        Self {
            slug: slug.into(),
            stage,
        }
    }
}

impl Tool for SpecTool {
    fn name(&self) -> &str {
        "spec"
    }

    fn description(&self) -> &str {
        SPEC_DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "stage": {
                    "type": "string",
                    "enum": ["requirements", "design", "tasks"],
                    "description": "The stage this document belongs to: \"requirements\", \"design\", or \"tasks\"."
                },
                "content": {
                    "type": "string",
                    "minLength": 1,
                    "description": "The complete document for the current stage, in Markdown."
                }
            },
            "required": ["stage", "content"],
            "additionalProperties": false
        })
        .as_object()
        .expect("spec schema is a JSON object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_spec_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        normalized.insert(
            "stage".to_owned(),
            Value::String(parsed.stage.as_str().to_owned()),
        );
        normalized.insert("content".to_owned(), Value::String(parsed.content));
        Ok(normalized)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        let slug = self.slug.clone();
        let active_stage = self.stage;
        Box::pin(async move {
            let parsed = parse_spec_arguments(arguments).map_err(ToolError::new)?;
            if parsed.stage != active_stage {
                let active_name = active_stage.as_str();
                return Ok(ToolResult::error(format!(
                    "Stage mismatch: the spec \"{slug}\" is at the \"{active_name}\" stage. Submit the \"{active_name}\" document now; later stages come after this one is approved."
                )));
            }
            let length = parsed.content.encode_utf16().count();
            Ok(ToolResult::text(format!(
                "The {} document was submitted for review ({length} characters). Waiting for the user's approval.",
                parsed.stage.as_str()
            )))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SpecArgs {
    stage: SpecStage,
    content: String,
}

fn parse_spec_arguments(mut arguments: Map<String, Value>) -> Result<SpecArgs, String> {
    let stage = match arguments.remove("stage") {
        Some(Value::String(value)) => {
            SpecStage::parse(&value).ok_or_else(|| STAGE_ERROR.to_owned())?
        }
        Some(_) | None => return Err(STAGE_ERROR.to_owned()),
    };
    let content = match arguments.remove("content") {
        Some(Value::String(content)) if !content.is_empty() => content,
        Some(Value::String(_)) => {
            return Err("content: Too small: expected string to have >=1 characters".to_owned());
        }
        Some(value) => {
            return Err(format!(
                "content: Invalid input: expected string, received {}",
                json_type_name(&value)
            ));
        }
        None => {
            return Err("content: Invalid input: expected string, received undefined".to_owned());
        }
    };
    Ok(SpecArgs { stage, content })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"stage":{"type":"string","enum":["requirements","design","tasks"],"description":"The stage this document belongs to: \"requirements\", \"design\", or \"tasks\"."},"content":{"type":"string","minLength":1,"description":"The complete document for the current stage, in Markdown."}},"required":["stage","content"],"additionalProperties":false}"#;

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

    #[test]
    fn schema_and_metadata_match_zod() {
        let tool = SpecTool::new("login-flow", SpecStage::Requirements);
        assert_eq!(tool.name(), "spec");
        assert_eq!(tool.description(), SPEC_DESCRIPTION);
        assert_eq!(tool.resource(), ToolResource::Read);
        assert_eq!(Value::Object(tool.parameters()).to_string(), SPEC_SCHEMA);

        for (stage, name) in [
            (SpecStage::Requirements, "requirements"),
            (SpecStage::Design, "design"),
            (SpecStage::Tasks, "tasks"),
        ] {
            assert_eq!(stage.as_str(), name);
            let raw = args(json!({"stage": name, "content": "# 文档\n正文", "extra": true}));
            let normalized = tool.parse_arguments(&raw).expect("valid spec document");
            assert_eq!(
                serde_json::to_string(&Value::Object(normalized)).unwrap(),
                format!("{{\"stage\":\"{name}\",\"content\":\"# 文档\\n正文\"}}")
            );
            assert!(!tool.is_concurrency_safe(&raw));
        }
        let raw = args(json!({"stage": "requirements", "content": " "}));
        assert!(tool.paths(&raw).is_empty());
        assert!(tool.command(&raw).is_none());
        assert_eq!(tool.apply_resolved_paths(&raw, &["/tmp/a".to_owned()]), raw);
        assert_eq!(
            tool.parse_arguments(&raw)
                .expect("whitespace content passes"),
            args(json!({"stage": "requirements", "content": " "}))
        );
    }

    #[test]
    fn arguments_match_zod_errors() {
        let tool = SpecTool::new("login-flow", SpecStage::Requirements);
        let cases = [
            (json!({}), STAGE_ERROR),
            (json!({"content": "x"}), STAGE_ERROR),
            (
                json!({"stage": "implementation", "content": "x"}),
                STAGE_ERROR,
            ),
            (json!({"stage": null, "content": "x"}), STAGE_ERROR),
            (json!({"stage": 5, "content": "x"}), STAGE_ERROR),
            (json!({"stage": true, "content": "x"}), STAGE_ERROR),
            (
                json!({"stage": ["requirements"], "content": "x"}),
                STAGE_ERROR,
            ),
            (
                json!({"stage": {"value": "design"}, "content": "x"}),
                STAGE_ERROR,
            ),
            (
                json!({"stage": "requirements"}),
                "content: Invalid input: expected string, received undefined",
            ),
            (
                json!({"stage": "requirements", "content": null}),
                "content: Invalid input: expected string, received null",
            ),
            (
                json!({"stage": "requirements", "content": 5}),
                "content: Invalid input: expected string, received number",
            ),
            (
                json!({"stage": "requirements", "content": ["x"]}),
                "content: Invalid input: expected string, received array",
            ),
            (
                json!({"stage": "requirements", "content": false}),
                "content: Invalid input: expected string, received boolean",
            ),
            (
                json!({"stage": "requirements", "content": {"a": 1}}),
                "content: Invalid input: expected string, received object",
            ),
            (
                json!({"stage": "requirements", "content": ""}),
                "content: Too small: expected string to have >=1 characters",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(tool.parse_arguments(&args(input)).unwrap_err(), expected);
        }
    }

    #[test]
    fn execute_submits_current_stage_and_counts_utf16() {
        let context = ToolContext::new("test-session", ".");
        let cases = [
            (SpecStage::Requirements, "requirements", "# 需求\n😀", 7),
            (SpecStage::Design, "design", "😀", 2),
            (SpecStage::Tasks, "tasks", "# 任务\r\n完成", 8),
        ];
        for (stage, name, content, length) in cases {
            let tool = SpecTool::new("demo", stage);
            let result = block_on(tool.execute(
                args(json!({"stage": name, "content": content, "extra": 1})),
                &context,
            ))
            .expect("spec executes");
            assert_eq!(
                result.content,
                format!(
                    "The {name} document was submitted for review ({length} characters). Waiting for the user's approval."
                )
            );
            assert!(!result.is_error);
            assert!(result.changed_paths.is_empty());
            assert!(!result.paused);
            assert!(result.images.is_empty());
        }

        let tool = SpecTool::new("登录流程重构", SpecStage::Tasks);
        let result = block_on(tool.execute(
            args(json!({"stage": "requirements", "content": "需求正文"})),
            &context,
        ))
        .expect("mismatch returns a tool result");
        assert!(result.is_error);
        assert_eq!(
            result.content,
            "Stage mismatch: the spec \"登录流程重构\" is at the \"tasks\" stage. Submit the \"tasks\" document now; later stages come after this one is approved."
        );
        assert!(result.changed_paths.is_empty());
        assert!(!result.paused);
        assert!(result.images.is_empty());

        let next_tool = SpecTool::new("登录流程重构", SpecStage::Requirements);
        let result = block_on(next_tool.execute(
            args(json!({"stage": "requirements", "content": "需求正文"})),
            &context,
        ))
        .expect("new stage accepts the submission");
        assert!(!result.is_error);
        assert_eq!(
            result.content,
            "The requirements document was submitted for review (4 characters). Waiting for the user's approval."
        );
    }

    #[test]
    fn execute_validates_arguments_before_stage_mismatch() {
        let tool = SpecTool::new("demo", SpecStage::Requirements);
        let context = ToolContext::new("test-session", ".");
        let missing = block_on(tool.execute(args(json!({"stage": "design"})), &context))
            .expect_err("missing content is a validation error");
        assert_eq!(
            missing.message,
            "content: Invalid input: expected string, received undefined"
        );
        let empty =
            block_on(tool.execute(args(json!({"stage": "design", "content": ""})), &context))
                .expect_err("empty content is a validation error");
        assert_eq!(
            empty.message,
            "content: Too small: expected string to have >=1 characters"
        );
        let bad_stage = block_on(tool.execute(
            args(json!({"stage": "implementation", "content": "x"})),
            &context,
        ))
        .expect_err("invalid stage is a validation error");
        assert_eq!(bad_stage.message, STAGE_ERROR);
    }
}
