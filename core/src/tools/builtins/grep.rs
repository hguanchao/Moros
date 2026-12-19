//! `grep` 工具：在文件或目录中按行搜索字面量或正则。
//!
//! 对应原 `packages/core/src/tools/builtins/grep.ts`。

use std::borrow::Cow;
use std::fs;
use std::path::Path;

use regex::RegexBuilder;
use serde_json::{Map, Value, json};
use tokio::task;

use super::glob::GlobPattern;
use crate::support::fs_error::is_missing_path;
use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const IGNORED_DIRECTORIES: &[&str] = &[".git", ".moros", "node_modules", "dist"];
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LINE_LENGTH: usize = 4000;
const BINARY_SAMPLE_BYTES: usize = 8192;
const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: u64 = 1000;
const MAX_PATTERN_LENGTH: usize = 512;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const DESCRIPTION: &str = "Search file contents for a literal string or regular expression. Use it for content search; use glob to find files by name. Returns path:line:text matches. Set literal=true to treat the pattern as plain text.";

/// `grep` 内置工具。
#[derive(Debug, Clone, Copy, Default)]
pub struct GrepTool;

impl GrepTool {
    pub const fn new() -> Self {
        Self
    }
}

impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        grep_parameters()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_grep_arguments(arguments)?;
        let mut normalized = Map::new();
        normalized.insert("pattern".to_owned(), Value::String(parsed.pattern));
        normalized.insert("path".to_owned(), Value::String(parsed.path));
        if let Some(glob) = parsed.glob {
            normalized.insert("glob".to_owned(), Value::String(glob));
        }
        normalized.insert("ignoreCase".to_owned(), Value::Bool(parsed.ignore_case));
        normalized.insert("literal".to_owned(), Value::Bool(parsed.literal));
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
            let parsed = parse_grep_arguments(&arguments).map_err(ToolError::new)?;
            search_files(parsed).await
        })
    }
}

fn grep_parameters() -> Map<String, Value> {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "maxLength": 512,
                "description": "Literal text or regular expression to search for."
            },
            "path": {
                "default": ".",
                "description": "File or directory to search; defaults to the workspace root.",
                "type": "string"
            },
            "glob": {
                "description": "Optional glob filter for file names, for example `*.ts`.",
                "type": "string"
            },
            "ignoreCase": {
                "default": false,
                "description": "Perform a case-insensitive search.",
                "type": "boolean"
            },
            "literal": {
                "default": false,
                "description": "Treat the pattern as literal text instead of a regular expression.",
                "type": "boolean"
            },
            "limit": {
                "default": 100,
                "description": "Maximum number of matching lines to return.",
                "type": "integer",
                "exclusiveMinimum": 0,
                "maximum": 1000
            }
        },
        "required": ["pattern", "path", "ignoreCase", "literal", "limit"],
        "additionalProperties": false
    })
    .as_object()
    .expect("grep schema is an object")
    .clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GrepArgs {
    pattern: String,
    path: String,
    glob: Option<String>,
    ignore_case: bool,
    literal: bool,
    limit: usize,
}

fn parse_grep_arguments(arguments: &Map<String, Value>) -> Result<GrepArgs, String> {
    let pattern = match arguments.get("pattern") {
        Some(Value::String(pattern)) => {
            if pattern.encode_utf16().count() > MAX_PATTERN_LENGTH {
                return Err("pattern: Too big: expected string to have <=512 characters".to_owned());
            }
            pattern.clone()
        }
        Some(value) => {
            return Err(format!(
                "pattern: Invalid input: expected string, received {}",
                json_type_name(value)
            ));
        }
        None => {
            return Err("pattern: Invalid input: expected string, received undefined".to_owned());
        }
    };
    let path = match arguments.get("path") {
        Some(Value::String(path)) => path.clone(),
        Some(value) => {
            return Err(format!(
                "path: Invalid input: expected string, received {}",
                json_type_name(value)
            ));
        }
        None => ".".to_owned(),
    };
    let glob = match arguments.get("glob") {
        Some(Value::String(glob)) => Some(glob.clone()),
        Some(value) => {
            return Err(format!(
                "glob: Invalid input: expected string, received {}",
                json_type_name(value)
            ));
        }
        None => None,
    };
    let ignore_case = parse_bool_argument(arguments, "ignoreCase", false)?;
    let literal = parse_bool_argument(arguments, "literal", false)?;
    let limit = match arguments.get("limit") {
        Some(value) => parse_limit(value)?,
        None => DEFAULT_LIMIT,
    };
    Ok(GrepArgs {
        pattern,
        path,
        glob,
        ignore_case,
        literal,
        limit,
    })
}

fn parse_bool_argument(
    arguments: &Map<String, Value>,
    field: &str,
    default: bool,
) -> Result<bool, String> {
    match arguments.get(field) {
        Some(Value::Bool(value)) => Ok(*value),
        Some(value) => Err(format!(
            "{field}: Invalid input: expected boolean, received {}",
            json_type_name(value)
        )),
        None => Ok(default),
    }
}

fn parse_limit(value: &Value) -> Result<usize, String> {
    let Value::Number(number) = value else {
        return Err(format!(
            "limit: Invalid input: expected number, received {}",
            json_type_name(value)
        ));
    };
    let integer = if let Some(value) = number.as_u64() {
        i128::from(value)
    } else if let Some(value) = number.as_i64() {
        i128::from(value)
    } else {
        let Some(float) = number.as_f64() else {
            return Err("limit: Invalid input: expected int, received number".to_owned());
        };
        if !float.is_finite() || float.fract() != 0.0 {
            return Err("limit: Invalid input: expected int, received number".to_owned());
        }
        if float > MAX_SAFE_INTEGER as f64 {
            return Err("limit: Too big: expected int to be <=9007199254740991".to_owned());
        }
        if float < -(MAX_SAFE_INTEGER as f64) {
            return Err("limit: Too small: expected int to be >=-9007199254740991".to_owned());
        }
        float as i128
    };
    if integer > i128::from(MAX_SAFE_INTEGER) {
        return Err("limit: Too big: expected int to be <=9007199254740991".to_owned());
    }
    if integer < -i128::from(MAX_SAFE_INTEGER) {
        return Err("limit: Too small: expected int to be >=-9007199254740991".to_owned());
    }
    if integer <= 0 {
        return Err("limit: Too small: expected number to be >0".to_owned());
    }
    if integer > i128::from(MAX_LIMIT) {
        return Err("limit: Too big: expected number to be <=1000".to_owned());
    }
    usize::try_from(integer).map_err(|_| "limit: Too big: expected number to be <=1000".to_owned())
}

async fn search_files(args: GrepArgs) -> Result<ToolResult, ToolError> {
    task::spawn_blocking(move || search_files_blocking(&args))
        .await
        .map_err(|error| ToolError::new(error.to_string()))?
}

enum LineMatcher {
    Regex(regex::Regex),
    LiteralCaseSensitive(String),
    LiteralIgnoreCase(String),
}

impl LineMatcher {
    fn new(pattern: &str, literal: bool, ignore_case: bool) -> Result<Self, ToolError> {
        if literal {
            if ignore_case {
                Ok(Self::LiteralIgnoreCase(pattern.to_lowercase()))
            } else {
                Ok(Self::LiteralCaseSensitive(pattern.to_owned()))
            }
        } else {
            let regex = RegexBuilder::new(pattern)
                .case_insensitive(ignore_case)
                .build()
                .map_err(|error| ToolError::new(format!("Invalid regular expression: {error}")))?;
            Ok(Self::Regex(regex))
        }
    }

    fn is_match(&self, line: &str) -> bool {
        match self {
            Self::Regex(regex) => regex.is_match(line),
            Self::LiteralCaseSensitive(needle) => line.contains(needle),
            Self::LiteralIgnoreCase(needle) => line.to_lowercase().contains(needle),
        }
    }
}

struct SearchState {
    matches: Vec<String>,
    limit: usize,
    truncated: bool,
    skipped_binary: usize,
    skipped_large: usize,
    skipped_unreadable: usize,
    skipped_directories: usize,
}

impl SearchState {
    fn new(limit: usize) -> Self {
        Self {
            matches: Vec::new(),
            limit,
            truncated: false,
            skipped_binary: 0,
            skipped_large: 0,
            skipped_unreadable: 0,
            skipped_directories: 0,
        }
    }

    fn reached_limit(&self) -> bool {
        self.matches.len() >= self.limit
    }

    fn search_file(&mut self, path: &Path, label: &str, matcher: &LineMatcher) {
        let size = match fs::metadata(path) {
            Ok(info) => info.len(),
            Err(_) => {
                self.skipped_unreadable += 1;
                return;
            }
        };
        if size > MAX_FILE_BYTES {
            self.skipped_large += 1;
            return;
        }
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(_) => {
                self.skipped_unreadable += 1;
                return;
            }
        };
        if data.len() as u64 > MAX_FILE_BYTES {
            self.skipped_large += 1;
            return;
        }
        if data[..data.len().min(BINARY_SAMPLE_BYTES)].contains(&0) {
            self.skipped_binary += 1;
            return;
        }
        let decoded = String::from_utf8_lossy(&data);
        let text: &str = decoded.as_ref();
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        let mut line_number = 0usize;
        let mut rest = text;
        loop {
            line_number += 1;
            let (line, next) = match rest.find('\n') {
                Some(index) => {
                    let before = &rest[..index];
                    let line = before.strip_suffix('\r').unwrap_or(before);
                    (line, Some(&rest[index + 1..]))
                }
                None => (rest, None),
            };
            let display = line_for_match(line);
            if matcher.is_match(display.as_ref()) {
                self.matches
                    .push(format!("{label}:{line_number}:{}", display.as_ref()));
                if self.matches.len() >= self.limit {
                    self.truncated = true;
                    return;
                }
            }
            match next {
                Some(next) => rest = next,
                None => break,
            }
        }
    }
}

fn line_for_match(line: &str) -> Cow<'_, str> {
    match line.char_indices().nth(MAX_LINE_LENGTH) {
        Some((byte_index, _)) => {
            let mut truncated = String::with_capacity(byte_index + '…'.len_utf8());
            truncated.push_str(&line[..byte_index]);
            truncated.push('…');
            Cow::Owned(truncated)
        }
        None => Cow::Borrowed(line),
    }
}

fn search_files_blocking(args: &GrepArgs) -> Result<ToolResult, ToolError> {
    let matcher = LineMatcher::new(&args.pattern, args.literal, args.ignore_case)?;
    let glob_filter = args
        .glob
        .as_deref()
        .filter(|glob| !glob.is_empty())
        .map(GlobPattern::new);
    let root = Path::new(&args.path);
    let info = match fs::metadata(root) {
        Ok(info) => info,
        Err(error) if is_missing_path(&error) => {
            return Err(ToolError::new(format!(
                "Path does not exist: {}",
                root.display()
            )));
        }
        Err(error) => return Err(error.into()),
    };
    let mut state = SearchState::new(args.limit);
    if info.is_file() {
        let name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !is_ignored_name(&name)
            && glob_filter
                .as_ref()
                .is_none_or(|filter| filter.is_match(&name))
        {
            state.search_file(root, &name, &matcher);
        }
        return Ok(render_result(&state));
    }

    let mut pending = vec![(root.to_path_buf(), String::new())];
    'walk: while !pending.is_empty() && !state.reached_limit() {
        let (directory, relative_dir) = pending.pop().expect("pending is non-empty");
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => {
                state.skipped_directories += 1;
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    state.skipped_directories += 1;
                    break;
                }
            };
            let name = entry.file_name();
            let name_text = name.to_string_lossy();
            if is_ignored_name(name_text.as_ref()) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let relative_path = if relative_dir.is_empty() {
                name_text.as_ref().to_owned()
            } else {
                format!("{relative_dir}/{}", name_text.as_ref())
            };
            if file_type.is_dir() {
                pending.push((entry.path(), relative_path));
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if let Some(filter) = &glob_filter
                && !filter.is_match(name_text.as_ref())
            {
                continue;
            }
            state.search_file(&entry.path(), &relative_path, &matcher);
            if state.reached_limit() {
                break 'walk;
            }
        }
    }
    Ok(render_result(&state))
}

fn is_ignored_name(name: &str) -> bool {
    IGNORED_DIRECTORIES.contains(&name)
}

fn render_result(state: &SearchState) -> ToolResult {
    if state.matches.is_empty() {
        let skipped = skip_note(state);
        let content = if skipped.is_empty() {
            "No matches.".to_owned()
        } else {
            format!("No matches. {skipped}")
        };
        return ToolResult::text(content);
    }
    let mut content = state.matches.join("\n");
    let mut notes = Vec::new();
    if state.truncated {
        notes.push(format!("[truncated at {} matching lines]", state.limit));
    }
    let skipped = skip_note(state);
    if !skipped.is_empty() {
        notes.push(skipped);
    }
    if !notes.is_empty() {
        content.push('\n');
        content.push_str(&notes.join("\n"));
    }
    ToolResult::text(content)
}

fn skip_note(state: &SearchState) -> String {
    let mut parts = Vec::new();
    if state.skipped_binary > 0 {
        parts.push(format!("{} binary file(s)", state.skipped_binary));
    }
    if state.skipped_large > 0 {
        parts.push(format!("{} oversized file(s)", state.skipped_large));
    }
    if state.skipped_unreadable > 0 {
        parts.push(format!("{} unreadable file(s)", state.skipped_unreadable));
    }
    if state.skipped_directories > 0 {
        let noun = if state.skipped_directories == 1 {
            "directory"
        } else {
            "directories"
        };
        parts.push(format!("{} {noun}", state.skipped_directories));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("[{} skipped]", parts.join(", "))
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
        let expected: Value = serde_json::from_str(
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"pattern":{"type":"string","maxLength":512,"description":"Literal text or regular expression to search for."},"path":{"default":".","description":"File or directory to search; defaults to the workspace root.","type":"string"},"glob":{"description":"Optional glob filter for file names, for example `*.ts`.","type":"string"},"ignoreCase":{"default":false,"description":"Perform a case-insensitive search.","type":"boolean"},"literal":{"default":false,"description":"Treat the pattern as literal text instead of a regular expression.","type":"boolean"},"limit":{"default":100,"description":"Maximum number of matching lines to return.","type":"integer","exclusiveMinimum":0,"maximum":1000}},"required":["pattern","path","ignoreCase","literal","limit"],"additionalProperties":false}"#,
        )
        .expect("schema JSON parses");
        assert_eq!(Value::Object(GrepTool.parameters()), expected);
    }

    #[test]
    fn parse_arguments_defaults_optional_glob_and_errors() {
        let parsed = GrepTool
            .parse_arguments(&args(json!({"pattern": "x", "extra": true})))
            .expect("defaults parse");
        assert_eq!(
            parsed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["pattern", "path", "ignoreCase", "literal", "limit"]
        );
        assert_eq!(parsed["path"], json!("."));
        assert_eq!(parsed["ignoreCase"], json!(false));
        assert_eq!(parsed["literal"], json!(false));
        assert_eq!(parsed["limit"], json!(100));

        let with_glob = GrepTool
            .parse_arguments(&args(json!({
                "limit": 5,
                "literal": true,
                "ignoreCase": true,
                "glob": "*.ts",
                "path": "src",
                "pattern": ""
            })))
            .expect("full arguments parse");
        assert_eq!(
            with_glob.keys().map(String::as_str).collect::<Vec<_>>(),
            ["pattern", "path", "glob", "ignoreCase", "literal", "limit"]
        );
        assert_eq!(with_glob["pattern"], json!(""));
        assert_eq!(with_glob["glob"], json!("*.ts"));
        assert_eq!(with_glob["ignoreCase"], json!(true));
        assert_eq!(with_glob["literal"], json!(true));
        assert_eq!(with_glob["limit"], json!(5));

        let too_long = "a".repeat(513);
        let cases = [
            (
                json!({}),
                "pattern: Invalid input: expected string, received undefined",
            ),
            (
                json!({"pattern": null}),
                "pattern: Invalid input: expected string, received null",
            ),
            (
                json!({"pattern": 1}),
                "pattern: Invalid input: expected string, received number",
            ),
            (
                json!({"pattern": too_long}),
                "pattern: Too big: expected string to have <=512 characters",
            ),
            (
                json!({"pattern": "x", "path": 1}),
                "path: Invalid input: expected string, received number",
            ),
            (
                json!({"pattern": "x", "glob": 1}),
                "glob: Invalid input: expected string, received number",
            ),
            (
                json!({"pattern": "x", "ignoreCase": "yes"}),
                "ignoreCase: Invalid input: expected boolean, received string",
            ),
            (
                json!({"pattern": "x", "literal": 1}),
                "literal: Invalid input: expected boolean, received number",
            ),
            (
                json!({"pattern": "x", "limit": "1"}),
                "limit: Invalid input: expected number, received string",
            ),
            (
                json!({"pattern": "x", "limit": 1.5}),
                "limit: Invalid input: expected int, received number",
            ),
            (
                json!({"pattern": "x", "limit": 0}),
                "limit: Too small: expected number to be >0",
            ),
            (
                json!({"pattern": "x", "limit": -1}),
                "limit: Too small: expected number to be >0",
            ),
            (
                json!({"pattern": "x", "limit": 1001}),
                "limit: Too big: expected number to be <=1000",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                GrepTool.parse_arguments(&args(input.clone())).unwrap_err(),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn matcher_supports_regex_literal_ignore_case_and_is_linear_time() {
        let regex = LineMatcher::new("^hello.*world$", false, true).unwrap();
        assert!(regex.is_match("Hello big world"));
        assert!(!regex.is_match("say hello world"));

        let literal = LineMatcher::new("a.b", true, false).unwrap();
        assert!(literal.is_match("xa.by"));
        assert!(!literal.is_match("axb"));

        let regex_dot = LineMatcher::new("a.b", false, false).unwrap();
        assert!(regex_dot.is_match("axb"));
        assert!(regex_dot.is_match("a.b"));

        let literal_ignore = LineMatcher::new("HeLLo", true, true).unwrap();
        assert!(literal_ignore.is_match("say HELLO there"));
        assert!(
            !LineMatcher::new("HeLLo", true, false)
                .unwrap()
                .is_match("say HELLO there")
        );

        let nested = LineMatcher::new("^(a+)+$", false, false).unwrap();
        assert!(nested.is_match(&"a".repeat(200)));
        assert!(!nested.is_match(&format!("{}b", "a".repeat(200))));

        let error = LineMatcher::new("(", false, false).err().unwrap();
        assert!(error.message.starts_with("Invalid regular expression:"));
        let lookahead = LineMatcher::new("(?=a)", false, false).err().unwrap();
        assert!(lookahead.message.starts_with("Invalid regular expression:"));
        assert!(LineMatcher::new("(?=a)", true, false).is_ok());
    }

    #[test]
    fn line_truncation_uses_char_boundaries_and_4000_chars() {
        let exact = "a".repeat(MAX_LINE_LENGTH);
        assert!(matches!(line_for_match(&exact), Cow::Borrowed(_)));
        assert_eq!(line_for_match(&exact).as_ref(), exact);

        let longer = "a".repeat(MAX_LINE_LENGTH + 1);
        let truncated = line_for_match(&longer);
        assert!(matches!(truncated, Cow::Owned(_)));
        assert_eq!(truncated.chars().count(), MAX_LINE_LENGTH + 1);
        assert!(truncated.ends_with('…'));
        assert_eq!(truncated.len(), MAX_LINE_LENGTH + '…'.len_utf8());

        let unicode = "中".repeat(MAX_LINE_LENGTH + 5);
        let truncated = line_for_match(&unicode);
        assert_eq!(truncated.chars().count(), MAX_LINE_LENGTH + 1);
        assert!(truncated.ends_with('…'));
        assert_eq!(
            truncated.len(),
            MAX_LINE_LENGTH * '中'.len_utf8() + '…'.len_utf8()
        );
    }

    #[test]
    fn result_rendering_matches_ts_notes_and_plural_forms() {
        let mut state = SearchState::new(2);
        state.matches = vec!["a.ts:1:alpha".to_owned(), "b.ts:2:beta".to_owned()];
        state.truncated = true;
        state.skipped_binary = 1;
        state.skipped_large = 2;
        state.skipped_unreadable = 1;
        state.skipped_directories = 1;
        assert_eq!(
            render_result(&state).content,
            "a.ts:1:alpha\nb.ts:2:beta\n[truncated at 2 matching lines]\n[1 binary file(s), 2 oversized file(s), 1 unreadable file(s), 1 directory skipped]"
        );

        let mut empty = SearchState::new(100);
        empty.skipped_directories = 2;
        assert_eq!(
            render_result(&empty).content,
            "No matches. [2 directories skipped]"
        );
        assert_eq!(render_result(&SearchState::new(100)).content, "No matches.");
    }
}
