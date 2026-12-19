//! `edit` 工具：对已有文件做精确、唯一的文本替换。
//!
//! 对应原 `packages/core/src/tools/builtins/edit.ts`。

use std::borrow::Cow;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::support::atomic_file::atomic_write_file;
use crate::support::fs_error::{is_directory_error, is_missing_path};
use crate::tools::tool_utils::{basename, json_type_name};
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const DESCRIPTION: &str = "Apply exact, unique text replacements to an existing workspace file. Read the file first; oldText must match the current content exactly, including whitespace. Use write only for new files or full rewrites.";
const MAX_PREVIEW_UTF16_UNITS: usize = 80;

/// `edit` 内置工具。
#[derive(Debug, Clone, Copy, Default)]
pub struct EditTool;

impl EditTool {
    pub const fn new() -> Self {
        Self
    }
}

impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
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
                    "description": "Workspace file to edit."
                },
                "edits": {
                    "minItems": 1,
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "oldText": {
                                "type": "string",
                                "description": "Exact text to replace; must occur exactly once in the original file, including whitespace."
                            },
                            "newText": {
                                "type": "string",
                                "description": "Replacement text."
                            }
                        },
                        "required": ["oldText", "newText"],
                        "additionalProperties": false
                    },
                    "description": "Non-overlapping replacements applied to the original file."
                }
            },
            "required": ["path", "edits"],
            "additionalProperties": false
        })
        .as_object()
        .expect("edit schema is an object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Write
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_edit_arguments(arguments)?;
        let mut normalized = Map::new();
        normalized.insert("path".to_owned(), Value::String(parsed.path));
        let edits = parsed
            .edits
            .into_iter()
            .map(|edit| {
                let mut item = Map::new();
                item.insert("oldText".to_owned(), Value::String(edit.old_text));
                item.insert("newText".to_owned(), Value::String(edit.new_text));
                Value::Object(item)
            })
            .collect();
        normalized.insert("edits".to_owned(), Value::Array(edits));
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
            let parsed = parse_edit_arguments(&arguments).map_err(ToolError::new)?;
            apply_edits(parsed).await
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EditArgs {
    path: String,
    edits: Vec<TextEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextEdit {
    old_text: String,
    new_text: String,
}

fn parse_edit_arguments(arguments: &Map<String, Value>) -> Result<EditArgs, String> {
    let path = match arguments.get("path") {
        Some(Value::String(path)) if !path.is_empty() => path.clone(),
        Some(Value::String(_)) => {
            return Err("path: Too small: expected string to have >=1 characters".to_owned());
        }
        Some(value) => {
            return Err(format!(
                "path: Invalid input: expected string, received {}",
                json_type_name(value)
            ));
        }
        None => {
            return Err("path: Invalid input: expected string, received undefined".to_owned());
        }
    };
    let edits = match arguments.get("edits") {
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Err("edits: Too small: expected array to have >=1 items".to_owned());
            }
            let mut edits = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Value::Object(item) = item else {
                    return Err(format!(
                        "edits[{index}]: Invalid input: expected object, received {}",
                        json_type_name(item)
                    ));
                };
                let old_text = match item.get("oldText") {
                    Some(Value::String(old_text)) => old_text.clone(),
                    Some(value) => {
                        return Err(format!(
                            "edits[{index}].oldText: Invalid input: expected string, received {}",
                            json_type_name(value)
                        ));
                    }
                    None => {
                        return Err(format!(
                            "edits[{index}].oldText: Invalid input: expected string, received undefined"
                        ));
                    }
                };
                let new_text = match item.get("newText") {
                    Some(Value::String(new_text)) => new_text.clone(),
                    Some(value) => {
                        return Err(format!(
                            "edits[{index}].newText: Invalid input: expected string, received {}",
                            json_type_name(value)
                        ));
                    }
                    None => {
                        return Err(format!(
                            "edits[{index}].newText: Invalid input: expected string, received undefined"
                        ));
                    }
                };
                edits.push(TextEdit { old_text, new_text });
            }
            edits
        }
        Some(value) => {
            return Err(format!(
                "edits: Invalid input: expected array, received {}",
                json_type_name(value)
            ));
        }
        None => {
            return Err("edits: Invalid input: expected array, received undefined".to_owned());
        }
    };
    Ok(EditArgs { path, edits })
}

struct ReplacementRange {
    start: usize,
    end: usize,
    replacement: String,
}

async fn apply_edits(args: EditArgs) -> Result<ToolResult, ToolError> {
    let path = Path::new(&args.path);
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if is_missing_path(&error) => {
            return Err(ToolError::new(format!(
                "File does not exist: {}",
                args.path
            )));
        }
        Err(error) => {
            let is_directory = is_directory_error(&error)
                || tokio::fs::metadata(path)
                    .await
                    .is_ok_and(|info| info.is_dir());
            if is_directory {
                return Err(ToolError::new("Path is a directory; edit targets a file"));
            }
            return Err(error.into());
        }
    };
    let decoded = String::from_utf8_lossy(&bytes);
    let original: &str = &decoded;
    let crlf = original.contains("\r\n");
    let normalized = if crlf {
        Cow::Owned(original.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(original)
    };
    let normalized_text: &str = &normalized;

    let mut ranges = Vec::with_capacity(args.edits.len());
    for edit in &args.edits {
        let old_text = normalize_newlines(&edit.old_text);
        let new_text = normalize_newlines(&edit.new_text);
        let old_text: &str = &old_text;
        if old_text.is_empty() {
            return Err(ToolError::new("Edit targets cannot be empty"));
        }
        let preview = preview_target(old_text);
        let Some(start) = normalized_text.find(old_text) else {
            return Err(ToolError::new(format!("Edit target not found: {preview}")));
        };
        let occurrences = normalized_text.match_indices(old_text).count();
        if occurrences > 1 {
            return Err(ToolError::new(format!(
                "Edit target occurs {occurrences} times; include more surrounding context: {preview}"
            )));
        }
        ranges.push(ReplacementRange {
            start,
            end: start + old_text.len(),
            replacement: new_text.into_owned(),
        });
    }

    ranges.sort_by_key(|range| range.start);
    for pair in ranges.windows(2) {
        if pair[1].start < pair[0].end {
            return Err(ToolError::new("Edit ranges must not overlap"));
        }
    }

    let mut updated = apply_ranges(normalized_text, &ranges);
    if crlf {
        updated = updated.replace('\n', "\r\n");
    }
    atomic_write_file(path, updated.as_bytes()).await?;
    let mut result = ToolResult::text(format!(
        "Updated {} ({} replacement(s)).",
        basename(path),
        args.edits.len()
    ));
    result.changed_paths.push(args.path);
    Ok(result)
}

fn normalize_newlines(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn preview_target(target: &str) -> String {
    let escaped = target.replace('\n', "\\n");
    let mut units = 0;
    let mut end = 0;
    for (index, character) in escaped.char_indices() {
        let width = character.len_utf16();
        if units + width > MAX_PREVIEW_UTF16_UNITS {
            break;
        }
        units += width;
        end = index + character.len_utf8();
    }
    escaped[..end].to_owned()
}

fn apply_ranges(normalized: &str, ranges: &[ReplacementRange]) -> String {
    let removed: usize = ranges.iter().map(|range| range.end - range.start).sum();
    let inserted: usize = ranges.iter().map(|range| range.replacement.len()).sum();
    let mut updated = String::with_capacity(normalized.len() - removed + inserted);
    let mut cursor = 0;
    for range in ranges {
        updated.push_str(&normalized[cursor..range.start]);
        updated.push_str(&range.replacement);
        cursor = range.end;
    }
    updated.push_str(&normalized[cursor..]);
    updated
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
        let serialized = serde_json::to_string(&Value::Object(EditTool.parameters())).unwrap();
        assert_eq!(
            serialized,
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace file to edit."},"edits":{"minItems":1,"type":"array","items":{"type":"object","properties":{"oldText":{"type":"string","description":"Exact text to replace; must occur exactly once in the original file, including whitespace."},"newText":{"type":"string","description":"Replacement text."}},"required":["oldText","newText"],"additionalProperties":false},"description":"Non-overlapping replacements applied to the original file."}},"required":["path","edits"],"additionalProperties":false}"#
        );
    }

    #[test]
    fn parse_arguments_strips_unknown_keys_and_matches_zod_errors() {
        let parsed = EditTool
            .parse_arguments(&args(json!({
                "extra": true,
                "edits": [{"newText": "y", "oldText": "x", "extra": 1}],
                "path": "src/a.ts"
            })))
            .expect("arguments parse");
        assert_eq!(
            serde_json::to_string(&Value::Object(parsed)).unwrap(),
            r#"{"path":"src/a.ts","edits":[{"oldText":"x","newText":"y"}]}"#
        );

        let cases = [
            (
                json!({}),
                "path: Invalid input: expected string, received undefined",
            ),
            (
                json!({"edits": []}),
                "path: Invalid input: expected string, received undefined",
            ),
            (
                json!({"path": ""}),
                "path: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"path": 1, "edits": []}),
                "path: Invalid input: expected string, received number",
            ),
            (
                json!({"path": "a"}),
                "edits: Invalid input: expected array, received undefined",
            ),
            (
                json!({"path": "a", "edits": {}}),
                "edits: Invalid input: expected array, received object",
            ),
            (
                json!({"path": "a", "edits": []}),
                "edits: Too small: expected array to have >=1 items",
            ),
            (
                json!({"path": "a", "edits": [null]}),
                "edits[0]: Invalid input: expected object, received null",
            ),
            (
                json!({"path": "a", "edits": [[]]}),
                "edits[0]: Invalid input: expected object, received array",
            ),
            (
                json!({"path": "a", "edits": [{}]}),
                "edits[0].oldText: Invalid input: expected string, received undefined",
            ),
            (
                json!({"path": "a", "edits": [{"oldText": 1}]}),
                "edits[0].oldText: Invalid input: expected string, received number",
            ),
            (
                json!({"path": "a", "edits": [{"oldText": "x"}]}),
                "edits[0].newText: Invalid input: expected string, received undefined",
            ),
            (
                json!({"path": "a", "edits": [{"oldText": "x", "newText": null}]}),
                "edits[0].newText: Invalid input: expected string, received null",
            ),
            (
                json!({"path": "a", "edits": [{"oldText": "x", "newText": "y"}, {}]}),
                "edits[1].oldText: Invalid input: expected string, received undefined",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                EditTool.parse_arguments(&args(input.clone())).unwrap_err(),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn preview_escapes_newlines_and_truncates_on_utf16_boundary() {
        assert_eq!(preview_target("a\nb"), "a\\nb");
        assert_eq!(preview_target(&"a".repeat(100)), "a".repeat(80));
        assert_eq!(preview_target(&"😀".repeat(41)), "😀".repeat(40));
        assert_eq!(normalize_newlines("a\r\nb\rc"), "a\nb\rc");
        assert_eq!(normalize_newlines("plain"), "plain");
    }
}
