//! `read` 工具：带行号、offset/limit 与单次输出预算的文本读取，以及图片/二进制文件识别。
//!
//! 对应原 `packages/core/src/tools/builtins/read.ts`。

use std::fmt::Write as _;
use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};
use tokio::fs::{self, File};
use tokio::io::AsyncReadExt;

use crate::events::ImageMediaType;
use crate::session::prepare_image_buffer;
use crate::support::fs_error::is_missing_path;
use crate::tools::output_collector::READ_RESULT_MAX_BYTES;
use crate::tools::tool_utils::{json_type_name, utf8_boundary_end};
use crate::tools::{
    Tool, ToolContext, ToolError, ToolFuture, ToolImageInput, ToolResource, ToolResult,
};

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const LINE_PREFIX_BYTES: usize = 12;
const BINARY_SAMPLE_BYTES: usize = 8192;
const DEFAULT_LIMIT: usize = 1000;
const MAX_LIMIT: u64 = 20_000;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const DESCRIPTION: &str = "Read a text file from the workspace, optionally restricted to a line range. Use it to inspect source, configuration, and documents; read before editing a file. Images are returned as multimodal attachments; other binary files return metadata.";

/// `read` 内置工具。
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadTool;

impl ReadTool {
    pub const fn new() -> Self {
        Self
    }
}

impl Tool for ReadTool {
    fn name(&self) -> &str {
        "read"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        read_parameters()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_read_arguments(arguments)?;
        let mut normalized = Map::new();
        normalized.insert("path".to_owned(), Value::String(parsed.path));
        normalized.insert("offset".to_owned(), json!(parsed.offset));
        normalized.insert("limit".to_owned(), json!(parsed.limit));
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

    fn is_concurrency_safe(&self, _arguments: &Map<String, Value>) -> bool {
        true
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let parsed = parse_read_arguments(&arguments).map_err(ToolError::new)?;
            read_file(Path::new(&parsed.path), parsed.offset, parsed.limit).await
        })
    }
}

fn read_parameters() -> Map<String, Value> {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "minLength": 1,
                "description": "Workspace-relative or absolute file path."
            },
            "offset": {
                "default": 0,
                "description": "Zero-based line offset to start from; returned lines are prefixed with 1-based line numbers.",
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_SAFE_INTEGER
            },
            "limit": {
                "default": 1000,
                "description": "Maximum number of lines to return; one call also stops at 16 KiB.",
                "type": "integer",
                "exclusiveMinimum": 0,
                "maximum": MAX_LIMIT
            }
        },
        "required": ["path", "offset", "limit"],
        "additionalProperties": false
    })
    .as_object()
    .expect("read schema is an object")
    .clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReadArgs {
    path: String,
    offset: usize,
    limit: usize,
}

fn parse_read_arguments(arguments: &Map<String, Value>) -> Result<ReadArgs, String> {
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
    let offset = match arguments.get("offset") {
        Some(value) => parse_offset(value)?,
        None => 0,
    };
    let limit = match arguments.get("limit") {
        Some(value) => parse_limit(value)?,
        None => DEFAULT_LIMIT,
    };
    Ok(ReadArgs {
        path,
        offset,
        limit,
    })
}

fn parse_offset(value: &Value) -> Result<usize, String> {
    let integer = parse_integer_argument("offset", value)?;
    if integer < 0 {
        return Err("offset: Too small: expected number to be >=0".to_owned());
    }
    usize::try_from(integer)
        .map_err(|_| "offset: Too big: expected int to be <=9007199254740991".to_owned())
}

fn parse_limit(value: &Value) -> Result<usize, String> {
    let integer = parse_integer_argument("limit", value)?;
    if integer <= 0 {
        return Err("limit: Too small: expected number to be >0".to_owned());
    }
    if integer > i128::from(MAX_LIMIT) {
        return Err("limit: Too big: expected number to be <=20000".to_owned());
    }
    usize::try_from(integer)
        .map_err(|_| "limit: Invalid input: expected int, received number".to_owned())
}

fn parse_integer_argument(field: &str, value: &Value) -> Result<i128, String> {
    let Value::Number(number) = value else {
        return Err(format!(
            "{field}: Invalid input: expected number, received {}",
            json_type_name(value)
        ));
    };
    let integer = if let Some(integer) = number.as_u64() {
        i128::from(integer)
    } else if let Some(integer) = number.as_i64() {
        i128::from(integer)
    } else {
        let float = number
            .as_f64()
            .ok_or_else(|| format!("{field}: Invalid input: expected int, received number"))?;
        if !float.is_finite() || float.fract() != 0.0 {
            return Err(format!(
                "{field}: Invalid input: expected int, received number"
            ));
        }
        return check_safe_integer(field, float);
    };
    check_safe_integer_int(field, integer)
}

fn check_safe_integer(field: &str, value: f64) -> Result<i128, String> {
    if value > MAX_SAFE_INTEGER as f64 {
        return Err(format!(
            "{field}: Too big: expected int to be <=9007199254740991"
        ));
    }
    if value < -(MAX_SAFE_INTEGER as f64) {
        return Err(format!(
            "{field}: Too small: expected int to be >=-9007199254740991"
        ));
    }
    Ok(value as i128)
}

fn check_safe_integer_int(field: &str, value: i128) -> Result<i128, String> {
    if value > i128::from(MAX_SAFE_INTEGER) {
        return Err(format!(
            "{field}: Too big: expected int to be <=9007199254740991"
        ));
    }
    if value < -i128::from(MAX_SAFE_INTEGER) {
        return Err(format!(
            "{field}: Too small: expected int to be >=-9007199254740991"
        ));
    }
    Ok(value)
}

async fn read_file(path: &Path, offset: usize, limit: usize) -> Result<ToolResult, ToolError> {
    let metadata = match fs::metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if is_missing_path(&error) => {
            return Err(ToolError::new(format!(
                "Path does not exist: {}",
                path.display()
            )));
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.is_dir() {
        return Err(ToolError::new(
            "Path is a directory; use glob or grep to list or search it",
        ));
    }
    let size = metadata.len();
    if size == 0 {
        return Ok(ToolResult::text("(empty file)"));
    }
    if size > MAX_FILE_BYTES {
        return Err(ToolError::new(format!(
            "File is {size} bytes, over the {MAX_FILE_BYTES}-byte read limit; use grep to locate content"
        )));
    }

    if is_image_path(path) {
        let bytes = fs::read(path).await?;
        let image =
            prepare_image_buffer(&bytes).map_err(|error| ToolError::new(error.to_string()))?;
        let media_type = media_type_str(image.media_type);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        return Ok(ToolResult {
            content: format!("Image file ({media_type}, {size} bytes): {name}"),
            images: vec![ToolImageInput {
                media_type: image.media_type,
                data: image.data,
                width: image.width,
                height: image.height,
            }],
            ..ToolResult::default()
        });
    }

    if starts_binary(path).await? {
        return Ok(ToolResult::text(format!(
            "Binary file ({size} bytes); inspect it with the shell"
        )));
    }

    let selection = read_text_lines(path, offset, limit).await?;
    let total = selection.total;
    if offset >= total {
        return Ok(ToolResult::text(format!(
            "(no content: offset {offset} is past the end of a {total}-line file)"
        )));
    }
    let end = (offset + selection.lines.len()).min(total);
    let number_width = total.to_string().len();
    let mut content = String::with_capacity(READ_RESULT_MAX_BYTES + 256);
    for (index, line) in selection.lines.iter().enumerate() {
        if index > 0 {
            content.push('\n');
        }
        let number = offset + index + 1;
        write!(&mut content, "{number:>number_width$}\t{line}")
            .expect("writing to a String cannot fail");
    }
    if end < total {
        write!(
            &mut content,
            "\n\n[Showing lines {}-{end} of {total}. Use offset={end} to continue.]",
            offset + 1
        )
        .expect("writing to a String cannot fail");
    }
    Ok(ToolResult::text(content))
}

fn is_image_path(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    ["png", "jpg", "jpeg", "webp", "gif"]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

fn media_type_str(media_type: ImageMediaType) -> &'static str {
    match media_type {
        ImageMediaType::Png => "image/png",
        ImageMediaType::Jpeg => "image/jpeg",
        ImageMediaType::Webp => "image/webp",
        ImageMediaType::Gif => "image/gif",
    }
}

async fn starts_binary(path: &Path) -> Result<bool, io::Error> {
    let mut file = File::open(path).await?;
    let mut sample = [0u8; BINARY_SAMPLE_BYTES];
    let mut filled = 0;
    while filled < sample.len() {
        let read = file.read(&mut sample[filled..]).await?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(sample[..filled].contains(&0))
}

struct LineSelection {
    offset: usize,
    limit: usize,
    total: usize,
    lines: Vec<String>,
    bytes: usize,
    stopped: bool,
}

impl LineSelection {
    fn new(offset: usize, limit: usize) -> Self {
        Self {
            offset,
            limit,
            total: 0,
            lines: Vec::new(),
            bytes: 0,
            stopped: false,
        }
    }

    fn push_line(&mut self, raw: &[u8]) {
        let index = self.total;
        self.total += 1;
        let raw = if index == 0 {
            raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw)
        } else {
            raw
        };
        if index < self.offset || self.stopped || self.lines.len() >= self.limit {
            return;
        }
        let line = String::from_utf8_lossy(raw).into_owned();
        let size = line.len() + LINE_PREFIX_BYTES;
        if self.bytes + size > READ_RESULT_MAX_BYTES {
            if self.lines.is_empty() {
                self.lines.push(truncate_line(&line, READ_RESULT_MAX_BYTES));
            }
            self.stopped = true;
            return;
        }
        self.bytes += size;
        self.lines.push(line);
    }
}

fn truncate_line(line: &str, limit: usize) -> String {
    let end = utf8_boundary_end(line.as_bytes(), limit.saturating_sub(3));
    format!("{}...", &line[..end])
}

async fn read_text_lines(
    path: &Path,
    offset: usize,
    limit: usize,
) -> Result<LineSelection, io::Error> {
    let mut file = File::open(path).await?;
    let mut selection = LineSelection::new(offset, limit);
    let mut pending = Vec::new();
    let mut after_cr = false;
    let mut buffer = [0u8; 8192];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        for &byte in &buffer[..read] {
            if after_cr {
                after_cr = false;
                if byte == b'\n' {
                    continue;
                }
            }
            match byte {
                b'\r' => {
                    selection.push_line(&pending);
                    pending.clear();
                    after_cr = true;
                }
                b'\n' => {
                    selection.push_line(&pending);
                    pending.clear();
                }
                _ => pending.push(byte),
            }
        }
    }
    if !pending.is_empty() {
        selection.push_line(&pending);
    }
    Ok(selection)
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
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace-relative or absolute file path."},"offset":{"default":0,"description":"Zero-based line offset to start from; returned lines are prefixed with 1-based line numbers.","type":"integer","minimum":0,"maximum":9007199254740991},"limit":{"default":1000,"description":"Maximum number of lines to return; one call also stops at 16 KiB.","type":"integer","exclusiveMinimum":0,"maximum":20000}},"required":["path","offset","limit"],"additionalProperties":false}"#,
        )
        .expect("schema JSON parses");
        assert_eq!(Value::Object(ReadTool.parameters()), expected);
    }

    #[test]
    fn parse_arguments_applies_defaults_and_strips_unknown_keys() {
        let parsed = ReadTool
            .parse_arguments(&args(
                json!({"limit": 5, "path": "src/lib.rs", "extra": true, "offset": 2}),
            ))
            .expect("valid arguments parse");
        assert_eq!(
            parsed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["path", "offset", "limit"]
        );
        assert_eq!(parsed["path"], json!("src/lib.rs"));
        assert_eq!(parsed["offset"], json!(2));
        assert_eq!(parsed["limit"], json!(5));

        let defaults = ReadTool
            .parse_arguments(&args(json!({"path": "a.txt"})))
            .expect("defaults parse");
        assert_eq!(defaults["offset"], json!(0));
        assert_eq!(defaults["limit"], json!(1000));
    }

    #[test]
    fn parse_arguments_reports_zod_style_field_errors() {
        let cases = [
            (
                json!({}),
                "path: Invalid input: expected string, received undefined",
            ),
            (
                json!({"path": ""}),
                "path: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"path": null}),
                "path: Invalid input: expected string, received null",
            ),
            (
                json!({"path": 3}),
                "path: Invalid input: expected string, received number",
            ),
            (
                json!({"path": "a", "offset": -1}),
                "offset: Too small: expected number to be >=0",
            ),
            (
                json!({"path": "a", "offset": 1.5}),
                "offset: Invalid input: expected int, received number",
            ),
            (
                json!({"path": "a", "offset": "1"}),
                "offset: Invalid input: expected number, received string",
            ),
            (
                json!({"path": "a", "offset": 1e16}),
                "offset: Too big: expected int to be <=9007199254740991",
            ),
            (
                json!({"path": "a", "limit": 0}),
                "limit: Too small: expected number to be >0",
            ),
            (
                json!({"path": "a", "limit": -2}),
                "limit: Too small: expected number to be >0",
            ),
            (
                json!({"path": "a", "limit": 20001}),
                "limit: Too big: expected number to be <=20000",
            ),
            (
                json!({"path": "a", "limit": []}),
                "limit: Invalid input: expected number, received array",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                ReadTool.parse_arguments(&args(input.clone())).unwrap_err(),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn truncate_line_respects_utf8_boundaries_and_budget() {
        assert_eq!(truncate_line("abcdef", 10), "abcdef...");
        assert_eq!(truncate_line("abcdefghijkl", 10), "abcdefg...");
        assert_eq!(truncate_line("中文中文中文", 10), "中文...");
        assert_eq!(truncate_line("abc", 2), "...");
        let truncated = truncate_line(&"z".repeat(40_000), READ_RESULT_MAX_BYTES);
        assert_eq!(truncated.len(), READ_RESULT_MAX_BYTES);
        assert!(truncated.ends_with("..."));
    }

    #[test]
    fn line_selection_matches_ts_budget_and_first_line_truncation() {
        let mut selection = LineSelection::new(0, 2);
        for line in ["first", "second", "third"] {
            selection.push_line(line.as_bytes());
        }
        assert_eq!(selection.total, 3);
        assert_eq!(selection.lines, ["first", "second"]);
        assert_eq!(
            selection.bytes,
            "first".len() + LINE_PREFIX_BYTES + "second".len() + LINE_PREFIX_BYTES
        );

        let mut truncated = LineSelection::new(0, 1000);
        truncated.push_line(&vec![b'x'; 40_000]);
        truncated.push_line(b"next");
        assert_eq!(truncated.total, 2);
        assert_eq!(truncated.lines.len(), 1);
        assert_eq!(truncated.lines[0].len(), READ_RESULT_MAX_BYTES);
        assert!(truncated.lines[0].ends_with("..."));
        assert!(truncated.stopped);
    }
}
