//! `write` 工具：整文件创建或覆盖。
//!
//! 对应原 `packages/core/src/tools/builtins/write.ts`。

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::is_missing_path;
use crate::tools::tool_utils::{basename, json_type_name};
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const DESCRIPTION: &str = "Create a new workspace file or overwrite an existing one with complete content. Prefer edit for small changes to an existing file, and read before overwriting.";
const PATH_TOO_SMALL: &str = "path: Too small: expected string to have >=1 characters";

/// `write` 内置工具。
#[derive(Debug, Clone, Copy, Default)]
pub struct WriteTool;

impl WriteTool {
    pub const fn new() -> Self {
        Self
    }
}

impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Workspace file path to create or overwrite."
                },
                "content": {
                    "type": "string",
                    "description": "Complete file content; this replaces the existing file."
                }
            },
            "required": ["path", "content"],
            "additionalProperties": false
        })
        .as_object()
        .expect("write schema is an object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Write
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_owned_write_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        normalized.insert("path".to_owned(), Value::String(parsed.path));
        normalized.insert("content".to_owned(), Value::String(parsed.content));
        Ok(normalized)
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
            updated.insert("path".to_owned(), Value::String(path.clone()));
        }
        updated
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let parsed = parse_owned_write_arguments(arguments).map_err(ToolError::new)?;
            write_file(parsed).await
        })
    }
}

struct WriteArgs {
    path: String,
    content: String,
}

fn parse_owned_write_arguments(mut arguments: Map<String, Value>) -> Result<WriteArgs, String> {
    let path = match arguments.remove("path") {
        Some(Value::String(path)) if !path.is_empty() => path,
        Some(Value::String(_)) => return Err(PATH_TOO_SMALL.to_owned()),
        Some(value) => {
            return Err(format!(
                "path: Invalid input: expected string, received {}",
                json_type_name(&value)
            ));
        }
        None => {
            return Err("path: Invalid input: expected string, received undefined".to_owned());
        }
    };
    let content = match arguments.remove("content") {
        Some(Value::String(content)) => content,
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
    Ok(WriteArgs { path, content })
}

async fn write_file(args: WriteArgs) -> Result<ToolResult, ToolError> {
    let path = Path::new(&args.path);
    match tokio::fs::metadata(path).await {
        Ok(info) if info.is_dir() => {
            return Err(ToolError::new("Path is a directory; write targets a file"));
        }
        Ok(_) => {}
        Err(error) if is_missing_path(&error) => {}
        Err(error) => return Err(error.into()),
    }
    atomic_write_file(path, args.content.as_bytes()).await?;
    let characters = args.content.encode_utf16().count();
    let mut result = ToolResult::text(format!(
        "Wrote {} ({characters} characters).",
        basename(path)
    ));
    result.changed_paths.push(args.path);
    Ok(result)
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
        let expected: Value = serde_json::from_str(
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace file path to create or overwrite."},"content":{"type":"string","description":"Complete file content; this replaces the existing file."}},"required":["path","content"],"additionalProperties":false}"#,
        )
        .expect("schema JSON parses");
        assert_eq!(Value::Object(WriteTool.parameters()), expected);
    }

    #[test]
    fn parse_arguments_strips_unknown_keys_and_matches_zod_errors() {
        let parsed = WriteTool
            .parse_arguments(&args(json!({
                "extra": true,
                "content": "",
                "path": "src/a.ts"
            })))
            .expect("arguments parse");
        assert_eq!(
            parsed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["path", "content"]
        );
        assert_eq!(parsed["path"], json!("src/a.ts"));
        assert_eq!(parsed["content"], json!(""));

        let cases = [
            (
                json!({}),
                "path: Invalid input: expected string, received undefined",
            ),
            (
                json!({"content": "x"}),
                "path: Invalid input: expected string, received undefined",
            ),
            (
                json!({"path": ""}),
                "path: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"path": 1, "content": "x"}),
                "path: Invalid input: expected string, received number",
            ),
            (
                json!({"path": null, "content": "x"}),
                "path: Invalid input: expected string, received null",
            ),
            (
                json!({"path": "a.txt"}),
                "content: Invalid input: expected string, received undefined",
            ),
            (
                json!({"path": "a.txt", "content": 1}),
                "content: Invalid input: expected string, received number",
            ),
            (
                json!({"path": "a.txt", "content": null}),
                "content: Invalid input: expected string, received null",
            ),
            (
                json!({"path": "a.txt", "content": true}),
                "content: Invalid input: expected string, received boolean",
            ),
            (
                json!({"path": [], "content": "x"}),
                "path: Invalid input: expected string, received array",
            ),
            (
                json!({"path": "a.txt", "content": {}}),
                "content: Invalid input: expected string, received object",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                WriteTool.parse_arguments(&args(input.clone())).unwrap_err(),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn basename_matches_node_path_basename_cases() {
        assert_eq!(basename(Path::new("foo.txt")), "foo.txt");
        assert_eq!(basename(Path::new("/a/b/foo.txt")), "foo.txt");
        assert_eq!(basename(Path::new("/a/b/")), "b");
        assert_eq!(basename(Path::new("a/..")), "..");
        assert_eq!(basename(Path::new(".")), ".");
        assert_eq!(basename(Path::new("/")), "");
        assert_eq!(basename(Path::new("中文 文件.txt")), "中文 文件.txt");
    }
}
