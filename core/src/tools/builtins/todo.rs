//! `todo` 工具：整表替换用户可见的任务清单。
//!
//! 对应原 `packages/core/src/tools/builtins/todo.ts`。

use serde_json::{Map, Value, json};

use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const DESCRIPTION: &str = "Record and update the user-visible task list for multi-step work (3+ distinct steps). Skip it for trivial single-step or purely conversational requests. Send the complete list on every call — it replaces the previous list. Add one todo per concrete step before you start, keep exactly one item in_progress while working, and mark each completed as soon as it is done. Do not call it just to repeat an unchanged list, and do not restate the list in your reply — the harness already displays it. Use it for progress tracking, not for notes or results.";
const STATUS_INVALID: &str =
    "Invalid option: expected one of \"pending\"|\"in_progress\"|\"completed\"|\"failed\"";

/// `todo` 内置工具。
#[derive(Debug, Clone, Copy, Default)]
pub struct TodoTool;

impl TodoTool {
    pub const fn new() -> Self {
        Self
    }
}

impl Tool for TodoTool {
    fn name(&self) -> &str {
        "todo"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "todos": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "content": {
                                "type": "string",
                                "minLength": 1,
                                "description": "Task description shown to the user."
                            },
                            "status": {
                                "type": "string",
                                "enum": ["pending", "in_progress", "completed", "failed"],
                                "description": "One of pending, in_progress, completed, or failed."
                            },
                            "explanation": {
                                "description": "Optional short note for this task.",
                                "type": "string"
                            }
                        },
                        "required": ["content", "status"],
                        "additionalProperties": false
                    },
                    "description": "The full task list; each call replaces the previous list."
                },
                "explanation": {
                    "description": "Optional note shown with the task list.",
                    "type": "string"
                }
            },
            "required": ["todos"],
            "additionalProperties": false
        })
        .as_object()
        .expect("todo schema is an object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_todo_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        let todos = parsed
            .todos
            .into_iter()
            .map(|todo| {
                let mut item = Map::new();
                item.insert("content".to_owned(), Value::String(todo.content));
                item.insert(
                    "status".to_owned(),
                    Value::String(todo.status.as_str().to_owned()),
                );
                if let Some(explanation) = todo.explanation {
                    item.insert("explanation".to_owned(), Value::String(explanation));
                }
                Value::Object(item)
            })
            .collect();
        normalized.insert("todos".to_owned(), Value::Array(todos));
        if let Some(explanation) = parsed.explanation {
            normalized.insert("explanation".to_owned(), Value::String(explanation));
        }
        Ok(normalized)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let parsed = parse_todo_arguments(arguments).map_err(ToolError::new)?;
            let count = parsed.todos.len();
            let noun = if count == 1 { "task" } else { "tasks" };
            Ok(ToolResult::text(format!(
                "Task list updated ({count} {noun})."
            )))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

impl TodoStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

struct TodoArgs {
    todos: Vec<TodoItem>,
    explanation: Option<String>,
}

struct TodoItem {
    content: String,
    status: TodoStatus,
    explanation: Option<String>,
}

fn parse_todo_arguments(mut arguments: Map<String, Value>) -> Result<TodoArgs, String> {
    let todos = match arguments.remove("todos") {
        Some(Value::Array(items)) => {
            let mut todos = Vec::with_capacity(items.len());
            for (index, item) in items.into_iter().enumerate() {
                let Value::Object(mut item) = item else {
                    return Err(format!(
                        "todos[{index}]: Invalid input: expected object, received {}",
                        json_type_name(&item)
                    ));
                };
                let content = match item.remove("content") {
                    Some(Value::String(content)) if !content.is_empty() => content,
                    Some(Value::String(_)) => {
                        return Err(format!(
                            "todos[{index}].content: Too small: expected string to have >=1 characters"
                        ));
                    }
                    Some(value) => {
                        return Err(format!(
                            "todos[{index}].content: Invalid input: expected string, received {}",
                            json_type_name(&value)
                        ));
                    }
                    None => {
                        return Err(format!(
                            "todos[{index}].content: Invalid input: expected string, received undefined"
                        ));
                    }
                };
                let status = match item.remove("status") {
                    Some(Value::String(status)) => match status.as_str() {
                        "pending" => TodoStatus::Pending,
                        "in_progress" => TodoStatus::InProgress,
                        "completed" => TodoStatus::Completed,
                        "failed" => TodoStatus::Failed,
                        _ => return Err(status_error(index)),
                    },
                    _ => return Err(status_error(index)),
                };
                let explanation = parse_optional_explanation(
                    item.remove("explanation"),
                    &format!("todos[{index}].explanation"),
                )?;
                todos.push(TodoItem {
                    content,
                    status,
                    explanation,
                });
            }
            todos
        }
        Some(value) => {
            return Err(format!(
                "todos: Invalid input: expected array, received {}",
                json_type_name(&value)
            ));
        }
        None => {
            return Err("todos: Invalid input: expected array, received undefined".to_owned());
        }
    };
    let explanation = parse_optional_explanation(arguments.remove("explanation"), "explanation")?;
    Ok(TodoArgs { todos, explanation })
}

fn status_error(index: usize) -> String {
    format!("todos[{index}].status: {STATUS_INVALID}")
}

fn parse_optional_explanation(value: Option<Value>, field: &str) -> Result<Option<String>, String> {
    match value {
        Some(Value::String(explanation)) => Ok(Some(explanation)),
        Some(value) => Err(format!(
            "{field}: Invalid input: expected string, received {}",
            json_type_name(&value)
        )),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value
            .as_object()
            .expect("test arguments are objects")
            .clone()
    }

    #[test]
    fn parameters_match_zod_output_schema() {
        let serialized = serde_json::to_string(&Value::Object(TodoTool.parameters())).unwrap();
        assert_eq!(
            serialized,
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"todos":{"type":"array","items":{"type":"object","properties":{"content":{"type":"string","minLength":1,"description":"Task description shown to the user."},"status":{"type":"string","enum":["pending","in_progress","completed","failed"],"description":"One of pending, in_progress, completed, or failed."},"explanation":{"description":"Optional short note for this task.","type":"string"}},"required":["content","status"],"additionalProperties":false},"description":"The full task list; each call replaces the previous list."},"explanation":{"description":"Optional note shown with the task list.","type":"string"}},"required":["todos"],"additionalProperties":false}"#
        );
    }

    #[test]
    fn parse_arguments_normalizes_optional_fields_and_strips_unknown_keys() {
        let parsed = TodoTool
            .parse_arguments(&args(json!({
                "extra": true,
                "explanation": "top",
                "todos": [
                    {
                        "status": "in_progress",
                        "content": "step one",
                        "explanation": "note",
                        "extra": 1
                    },
                    {"content": "step two", "status": "failed"}
                ]
            })))
            .expect("arguments parse");
        assert_eq!(
            serde_json::to_string(&Value::Object(parsed)).unwrap(),
            r#"{"todos":[{"content":"step one","status":"in_progress","explanation":"note"},{"content":"step two","status":"failed"}],"explanation":"top"}"#
        );

        let empty = TodoTool
            .parse_arguments(&args(json!({"todos": [], "explanation": ""})))
            .expect("empty list parses");
        assert_eq!(
            serde_json::to_string(&Value::Object(empty)).unwrap(),
            r#"{"todos":[],"explanation":""}"#
        );

        let statuses = TodoTool
            .parse_arguments(&args(json!({
                "todos": [
                    {"content": "a", "status": "pending"},
                    {"content": "b", "status": "in_progress"},
                    {"content": "c", "status": "completed"},
                    {"content": "d", "status": "failed"}
                ]
            })))
            .expect("all statuses parse");
        assert_eq!(
            serde_json::to_string(&Value::Object(statuses)).unwrap(),
            r#"{"todos":[{"content":"a","status":"pending"},{"content":"b","status":"in_progress"},{"content":"c","status":"completed"},{"content":"d","status":"failed"}]}"#
        );
    }

    #[test]
    fn parse_arguments_matches_zod_errors_in_field_order() {
        let invalid_status = "todos[0].status: Invalid option: expected one of \"pending\"|\"in_progress\"|\"completed\"|\"failed\"";
        let cases = [
            (
                json!({}),
                "todos: Invalid input: expected array, received undefined",
            ),
            (
                json!({"todos": "x"}),
                "todos: Invalid input: expected array, received string",
            ),
            (
                json!({"todos": [null]}),
                "todos[0]: Invalid input: expected object, received null",
            ),
            (
                json!({"todos": [{}]}),
                "todos[0].content: Invalid input: expected string, received undefined",
            ),
            (
                json!({"todos": [{"content": "", "status": "pending"}]}),
                "todos[0].content: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"todos": [{"content": 1, "status": "pending"}]}),
                "todos[0].content: Invalid input: expected string, received number",
            ),
            (json!({"todos": [{"content": "a"}]}), invalid_status),
            (
                json!({"todos": [{"content": "a", "status": "done"}]}),
                invalid_status,
            ),
            (
                json!({"todos": [{"content": "a", "status": 1}]}),
                invalid_status,
            ),
            (
                json!({"todos": [{"content": "a", "status": "pending", "explanation": 1}]}),
                "todos[0].explanation: Invalid input: expected string, received number",
            ),
            (
                json!({"todos": [{"content": "a", "status": "pending", "explanation": null}]}),
                "todos[0].explanation: Invalid input: expected string, received null",
            ),
            (
                json!({"todos": [], "explanation": 1}),
                "explanation: Invalid input: expected string, received number",
            ),
            (
                json!({"todos": [], "explanation": null}),
                "explanation: Invalid input: expected string, received null",
            ),
            (
                json!({"todos": [{"content": "", "status": "done"}], "explanation": 1}),
                "todos[0].content: Too small: expected string to have >=1 characters",
            ),
            (
                json!({
                    "todos": [{"content": "a", "status": "done", "explanation": 1}],
                    "explanation": 1
                }),
                invalid_status,
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                TodoTool.parse_arguments(&args(input.clone())).unwrap_err(),
                expected,
                "input: {input}"
            );
        }
    }
}
