//! `glob` 工具：在指定路径下递归查找匹配 glob 模式的文件。
//!
//! 对应原 `packages/core/src/tools/builtins/glob.ts`。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use tokio::task;

use crate::support::fs_error::is_missing_path;
use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const IGNORED_DIRECTORIES: &[&str] = &[".git", ".moros", "node_modules", "dist"];
const MAX_MATCHES: usize = 10_000;
const DESCRIPTION: &str = "List files matching a glob pattern under a workspace path. Use it for discovery by file name or path; use grep for content search. Searches recursively, skips .git, .moros, node_modules, and dist, and does not follow symlinks.";

/// `glob` 内置工具。
#[derive(Debug, Clone, Copy, Default)]
pub struct GlobTool;

impl GlobTool {
    pub const fn new() -> Self {
        Self
    }
}

impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        glob_parameters()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let parsed = parse_glob_arguments(arguments)?;
        let mut normalized = Map::new();
        normalized.insert("pattern".to_owned(), Value::String(parsed.pattern));
        normalized.insert("path".to_owned(), Value::String(parsed.path));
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
            let parsed = parse_glob_arguments(&arguments).map_err(ToolError::new)?;
            find_files(PathBuf::from(parsed.path), parsed.pattern).await
        })
    }
}

fn glob_parameters() -> Map<String, Value> {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "minLength": 1,
                "description": "Glob pattern, for example `src/**/*.ts`."
            },
            "path": {
                "default": ".",
                "description": "Directory or file to search from; defaults to the workspace root.",
                "type": "string"
            }
        },
        "required": ["pattern", "path"],
        "additionalProperties": false
    })
    .as_object()
    .expect("glob schema is an object")
    .clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GlobArgs {
    pattern: String,
    path: String,
}

fn parse_glob_arguments(arguments: &Map<String, Value>) -> Result<GlobArgs, String> {
    let pattern = match arguments.get("pattern") {
        Some(Value::String(pattern)) if !pattern.is_empty() => pattern.clone(),
        Some(Value::String(_)) => {
            return Err("pattern: Too small: expected string to have >=1 characters".to_owned());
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
    Ok(GlobArgs { pattern, path })
}

async fn find_files(root: PathBuf, pattern: String) -> Result<ToolResult, ToolError> {
    task::spawn_blocking(move || find_files_blocking(&root, &pattern))
        .await
        .map_err(|error| ToolError::new(error.to_string()))?
}

fn find_files_blocking(root: &Path, pattern: &str) -> Result<ToolResult, ToolError> {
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
    let matcher = GlobPattern::new(pattern);
    if info.is_file() {
        let name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Ok(ToolResult::text(if matcher.is_match(&name) {
            name
        } else {
            "No files match.".to_owned()
        }));
    }

    let mut matches = Vec::new();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    let mut skipped_directories = 0usize;
    while !pending.is_empty() && matches.len() < MAX_MATCHES {
        let (directory, relative_dir) = pending.pop().expect("pending is non-empty");
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => {
                skipped_directories += 1;
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    skipped_directories += 1;
                    break;
                }
            };
            let name = entry.file_name();
            let name_text = name.to_string_lossy();
            if IGNORED_DIRECTORIES
                .iter()
                .any(|ignored| *ignored == name_text.as_ref())
            {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let relative_path = if relative_dir.is_empty() {
                name_text.into_owned()
            } else {
                format!("{relative_dir}/{name_text}")
            };
            if file_type.is_dir() {
                pending.push((entry.path(), relative_path));
            } else if file_type.is_file() && matcher.is_match(&relative_path) {
                matches.push(relative_path);
                if matches.len() >= MAX_MATCHES {
                    break;
                }
            }
        }
    }
    Ok(render_result(matches, skipped_directories))
}

fn render_result(mut matches: Vec<String>, skipped_directories: usize) -> ToolResult {
    if matches.is_empty() {
        let content = if skipped_directories == 0 {
            "No files match.".to_owned()
        } else {
            format!(
                "No files match. [{skipped_directories} {} skipped]",
                directories(skipped_directories)
            )
        };
        return ToolResult::text(content);
    }
    matches.sort();
    let mut content = matches.join("\n");
    let mut notes = Vec::new();
    if matches.len() >= MAX_MATCHES {
        notes.push(format!("[truncated at {MAX_MATCHES} matches]"));
    }
    if skipped_directories > 0 {
        notes.push(format!(
            "[{skipped_directories} {} skipped]",
            directories(skipped_directories)
        ));
    }
    if !notes.is_empty() {
        content.push('\n');
        content.push_str(&notes.join("\n"));
    }
    ToolResult::text(content)
}

fn directories(count: usize) -> &'static str {
    if count == 1 {
        "directory"
    } else {
        "directories"
    }
}

pub(crate) struct GlobPattern {
    alternatives: Vec<Vec<SegmentPattern>>,
}

impl GlobPattern {
    pub(crate) fn new(pattern: &str) -> Self {
        let mut normalized = pattern;
        while let Some(rest) = normalized.strip_prefix("./") {
            normalized = rest;
        }
        let alternatives = expand_braces(normalized)
            .into_iter()
            .map(|expanded| expanded.split('/').map(compile_segment).collect())
            .collect();
        Self { alternatives }
    }

    pub(crate) fn is_match(&self, relative_path: &str) -> bool {
        let path_segments: Vec<&str> = relative_path.split('/').collect();
        self.alternatives
            .iter()
            .any(|pattern| match_segments(pattern, &path_segments))
    }
}

enum SegmentPattern {
    Recursive,
    Tokens(Vec<Token>),
}

enum Token {
    Star,
    AnyChar,
    Literal(char),
    Class {
        negated: bool,
        members: Vec<ClassMember>,
    },
}

enum ClassMember {
    Char(char),
    Range(char, char),
}

fn compile_segment(segment: &str) -> SegmentPattern {
    if segment == "**" || (segment.len() > 2 && segment.chars().all(|ch| ch == '*')) {
        return SegmentPattern::Recursive;
    }
    let chars: Vec<char> = segment.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '*' => {
                if !matches!(tokens.last(), Some(Token::Star)) {
                    tokens.push(Token::Star);
                }
                index += 1;
            }
            '?' => {
                tokens.push(Token::AnyChar);
                index += 1;
            }
            '\\' => {
                index += 1;
                if index < chars.len() {
                    tokens.push(Token::Literal(chars[index]));
                    index += 1;
                } else {
                    tokens.push(Token::Literal('\\'));
                }
            }
            '[' => {
                if let Some((token, next)) = parse_class(&chars, index) {
                    tokens.push(token);
                    index = next;
                } else {
                    tokens.push(Token::Literal('['));
                    index += 1;
                }
            }
            ch => {
                tokens.push(Token::Literal(ch));
                index += 1;
            }
        }
    }
    SegmentPattern::Tokens(tokens)
}

fn parse_class(chars: &[char], open: usize) -> Option<(Token, usize)> {
    let mut index = open + 1;
    let negated = chars.get(index) == Some(&'^');
    if negated {
        index += 1;
    }
    let mut members = Vec::new();
    let mut first = true;
    while index < chars.len() {
        let ch = chars[index];
        if ch == ']' && !first {
            return Some((Token::Class { negated, members }, index + 1));
        }
        let (start, next) = if ch == '\\' && index + 1 < chars.len() {
            (chars[index + 1], index + 2)
        } else {
            (ch, index + 1)
        };
        if next + 1 < chars.len() && chars[next] == '-' && chars[next + 1] != ']' {
            let (end, after) = if chars[next + 1] == '\\' && next + 2 < chars.len() {
                (chars[next + 2], next + 3)
            } else {
                (chars[next + 1], next + 2)
            };
            members.push(ClassMember::Range(start, end));
            index = after;
        } else {
            members.push(ClassMember::Char(start));
            index = next;
        }
        first = false;
    }
    None
}

fn match_segments(pattern: &[SegmentPattern], path: &[&str]) -> bool {
    let mut dp = vec![vec![false; path.len() + 1]; pattern.len() + 1];
    dp[pattern.len()][path.len()] = true;
    for pattern_index in (0..pattern.len()).rev() {
        match &pattern[pattern_index] {
            SegmentPattern::Recursive => {
                for path_index in (0..=path.len()).rev() {
                    dp[pattern_index][path_index] = dp[pattern_index + 1][path_index]
                        || (path_index < path.len() && dp[pattern_index][path_index + 1]);
                }
            }
            SegmentPattern::Tokens(tokens) => {
                for path_index in 0..path.len() {
                    dp[pattern_index][path_index] = segment_matches(tokens, path[path_index])
                        && dp[pattern_index + 1][path_index + 1];
                }
            }
        }
    }
    dp[0][0]
}

fn segment_matches(tokens: &[Token], text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut token_index = 0usize;
    let mut text_index = 0usize;
    let mut star: Option<(usize, usize)> = None;
    while text_index < chars.len() {
        let matched = match tokens.get(token_index) {
            Some(Token::Star) => {
                star = Some((token_index, text_index));
                token_index += 1;
                continue;
            }
            Some(token) => token_matches(token, chars[text_index]),
            None => false,
        };
        if matched {
            token_index += 1;
            text_index += 1;
            continue;
        }
        match star {
            Some((star_token, star_text)) if star_text < chars.len() => {
                token_index = star_token + 1;
                text_index = star_text + 1;
                star = Some((star_token, text_index));
            }
            _ => return false,
        }
    }
    while matches!(tokens.get(token_index), Some(Token::Star)) {
        token_index += 1;
    }
    token_index == tokens.len()
}

fn token_matches(token: &Token, ch: char) -> bool {
    match token {
        Token::Star => true,
        Token::AnyChar => true,
        Token::Literal(expected) => *expected == ch,
        Token::Class { negated, members } => {
            let matched = members.iter().any(|member| match member {
                ClassMember::Char(candidate) => *candidate == ch,
                ClassMember::Range(start, end) => ch >= *start && ch <= *end,
            });
            matched != *negated
        }
    }
}

fn expand_braces(pattern: &str) -> Vec<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let Some((open, close, alternatives)) = find_brace_alternatives(&chars) else {
        return vec![pattern.to_owned()];
    };
    let prefix: String = chars[..open].iter().collect();
    let suffix: String = chars[close + 1..].iter().collect();
    let mut expanded = Vec::new();
    for alternative in alternatives {
        expanded.extend(expand_braces(&format!("{prefix}{alternative}{suffix}")));
    }
    expanded
}

fn find_brace_alternatives(chars: &[char]) -> Option<(usize, usize, Vec<String>)> {
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '{'
            && let Some((close, parts)) = parse_brace(chars, index)
        {
            return Some((index, close, parts));
        }
        index += 1;
    }
    None
}

fn parse_brace(chars: &[char], open: usize) -> Option<(usize, Vec<String>)> {
    let mut index = open + 1;
    let mut depth = 1usize;
    let mut current = String::new();
    let mut parts = Vec::new();
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' {
            current.push(ch);
            index += 1;
            if index < chars.len() {
                current.push(chars[index]);
                index += 1;
            }
            continue;
        }
        match ch {
            '{' => {
                depth += 1;
                current.push(ch);
                index += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    parts.push(current);
                    return (parts.len() > 1).then_some((index, parts));
                }
                current.push(ch);
                index += 1;
            }
            ',' if depth == 1 => {
                parts.push(std::mem::take(&mut current));
                index += 1;
            }
            _ => {
                current.push(ch);
                index += 1;
            }
        }
    }
    None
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
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"pattern":{"type":"string","minLength":1,"description":"Glob pattern, for example `src/**/*.ts`."},"path":{"default":".","description":"Directory or file to search from; defaults to the workspace root.","type":"string"}},"required":["pattern","path"],"additionalProperties":false}"#,
        )
        .expect("schema JSON parses");
        assert_eq!(Value::Object(GlobTool.parameters()), expected);
    }

    #[test]
    fn parse_arguments_applies_defaults_and_reports_errors() {
        let parsed = GlobTool
            .parse_arguments(&args(
                json!({"path": "src", "pattern": "**/*.ts", "extra": 1}),
            ))
            .expect("valid arguments");
        assert_eq!(
            parsed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["pattern", "path"]
        );
        assert_eq!(parsed["pattern"], json!("**/*.ts"));
        assert_eq!(parsed["path"], json!("src"));

        let defaults = GlobTool
            .parse_arguments(&args(json!({"pattern": "*"})))
            .expect("defaults parse");
        assert_eq!(defaults["path"], json!("."));

        let cases = [
            (
                json!({}),
                "pattern: Invalid input: expected string, received undefined",
            ),
            (
                json!({"pattern": ""}),
                "pattern: Too small: expected string to have >=1 characters",
            ),
            (
                json!({"pattern": 1}),
                "pattern: Invalid input: expected string, received number",
            ),
            (
                json!({"pattern": "*", "path": 1}),
                "path: Invalid input: expected string, received number",
            ),
            (
                json!({"pattern": "*", "path": null}),
                "path: Invalid input: expected string, received null",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                GlobTool.parse_arguments(&args(input.clone())).unwrap_err(),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn glob_matches_micromatch_vectors() {
        let matches = |path: &str, pattern: &str| GlobPattern::new(pattern).is_match(path);
        let cases = [
            ("src/a.ts", "src/**/*.ts", true),
            ("src/x/a.ts", "src/**/*.ts", true),
            ("src/x/y/a.ts", "src/**/*.ts", true),
            ("src/.hidden/a.ts", "src/**/*.ts", true),
            ("a.ts", "*.ts", true),
            ("sub/a.ts", "*.ts", false),
            ("src/x/a.ts", "src/**", true),
            ("src/a.ts", "src/**", true),
            ("src/a.ts", "src/**/*", true),
            ("a.ts", "**/*.ts", true),
            ("a.ts", "*.{ts,tsx}", true),
            ("a.tsx", "*.{ts,tsx}", true),
            ("a.js", "*.{ts,tsx}", false),
            (".eslintrc", "*", true),
            (".github/a.yml", "**/*.yml", true),
            ("src/a.ts", "./src/**/*.ts", true),
            ("a/b.ts", "a/**/b.ts", true),
            ("a1s", "a[0-9]s", true),
            ("aXs", "a[^0-9]s", true),
            ("aXs", "a[!0-9]s", false),
            ("a1s", "a[!0-9]s", true),
            ("src/a.ts", "src/*", true),
            ("src/x/a.ts", "src/*", false),
            ("a.ts", "a.?s", true),
            ("a/b.ts", "a?b.ts", false),
            ("src/foo.ts", "src/foo.ts", true),
            ("src/foo.ts", "SRC/FOO.TS", false),
            ("src", "src/**", true),
        ];
        for (path, pattern, expected) in cases {
            assert_eq!(
                matches(path, pattern),
                expected,
                "path: {path}, pattern: {pattern}"
            );
        }
    }

    #[test]
    fn brace_expansion_supports_nested_and_multiple_groups() {
        assert_eq!(
            expand_braces("src/**/*.{ts,tsx}"),
            ["src/**/*.ts", "src/**/*.tsx"]
        );
        assert_eq!(
            expand_braces("{src,lib}/**/*.{ts,js}"),
            ["src/**/*.ts", "src/**/*.js", "lib/**/*.ts", "lib/**/*.js"]
        );
        assert_eq!(expand_braces("{a,{b,c}}"), ["a", "b", "c"]);
        assert_eq!(expand_braces("src/{a}"), ["src/{a}"]);
        let matcher = GlobPattern::new("{src,lib}/**/*.{ts,js}");
        assert!(matcher.is_match("lib/a/b.ts"));
        assert!(matcher.is_match("src/a.js"));
        assert!(!matcher.is_match("test/a.ts"));
    }

    #[test]
    fn character_classes_escapes_and_result_notes() {
        let matcher = GlobPattern::new("a\\*b?[0-9].txt");
        assert!(matcher.is_match("a*bx1.txt"));
        assert!(!matcher.is_match("aZZbx1.txt"));
        assert!(!matcher.is_match("a*bx1.TXT"));
        assert!(!GlobPattern::new("[abc").is_match("abc"));
        assert!(GlobPattern::new("[abc").is_match("[abc"));
        assert!(GlobPattern::new("[]a]").is_match("]"));
        assert!(GlobPattern::new("[]a]").is_match("a"));

        let truncated = render_result(
            (0..MAX_MATCHES)
                .map(|index| format!("{index:05}.txt"))
                .collect(),
            0,
        );
        assert!(
            truncated
                .content
                .ends_with("\n[truncated at 10000 matches]")
        );
        let skipped = render_result(Vec::new(), 1);
        assert_eq!(skipped.content, "No files match. [1 directory skipped]");
        let skipped_plural = render_result(vec!["a.ts".to_owned()], 2);
        assert_eq!(skipped_plural.content, "a.ts\n[2 directories skipped]");
    }
}
