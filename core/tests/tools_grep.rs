use std::fs;
use std::path::Path;

use moros_core::tools::{GrepTool, Tool, ToolContext, ToolError, ToolResource, ToolResult};
use serde_json::{Map, Value, json};
use tempfile::tempdir;

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

async fn execute(tool: &GrepTool, arguments: Value) -> Result<ToolResult, ToolError> {
    let context = ToolContext::new("test-session", std::env::temp_dir());
    tool.execute(args(arguments), &context).await
}

async fn grep(
    tool: &GrepTool,
    root: &Path,
    pattern: &str,
    extra: Value,
) -> Result<ToolResult, ToolError> {
    let mut arguments = Map::new();
    arguments.insert("pattern".to_owned(), Value::String(pattern.to_owned()));
    arguments.insert(
        "path".to_owned(),
        Value::String(root.to_string_lossy().into_owned()),
    );
    if let Some(extra) = extra.as_object() {
        arguments.extend(extra.clone());
    }
    execute(tool, Value::Object(arguments)).await
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

fn sorted_content_lines(content: &str, trailing_notes: usize) -> Vec<&str> {
    let mut lines: Vec<&str> = content.lines().collect();
    lines.truncate(lines.len() - trailing_notes);
    lines.sort_unstable();
    lines
}

#[test]
fn metadata_matches_ts_tool_contract() {
    let tool = GrepTool::new();
    assert_eq!(tool.name(), "grep");
    assert_eq!(tool.resource(), ToolResource::Read);
    assert_eq!(
        tool.description(),
        "Search file contents for a literal string or regular expression. Use it for content search; use glob to find files by name. Returns path:line:text matches. Set literal=true to treat the pattern as plain text."
    );

    let schema = tool.parameters();
    assert_eq!(
        schema["$schema"],
        json!("https://json-schema.org/draft/2020-12/schema")
    );
    assert_eq!(schema["type"], json!("object"));
    assert_eq!(
        schema["required"],
        json!(["pattern", "path", "ignoreCase", "literal", "limit"])
    );
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(
        schema["properties"]["pattern"],
        json!({
            "type": "string",
            "maxLength": 512,
            "description": "Literal text or regular expression to search for."
        })
    );
    assert_eq!(
        schema["properties"]["path"],
        json!({
            "default": ".",
            "description": "File or directory to search; defaults to the workspace root.",
            "type": "string"
        })
    );
    assert_eq!(
        schema["properties"]["glob"],
        json!({
            "description": "Optional glob filter for file names, for example `*.ts`.",
            "type": "string"
        })
    );
    assert_eq!(
        schema["properties"]["ignoreCase"],
        json!({
            "default": false,
            "description": "Perform a case-insensitive search.",
            "type": "boolean"
        })
    );
    assert_eq!(
        schema["properties"]["literal"],
        json!({
            "default": false,
            "description": "Treat the pattern as literal text instead of a regular expression.",
            "type": "boolean"
        })
    );
    assert_eq!(
        schema["properties"]["limit"],
        json!({
            "default": 100,
            "description": "Maximum number of matching lines to return.",
            "type": "integer",
            "exclusiveMinimum": 0,
            "maximum": 1000
        })
    );

    let without_path = args(json!({"pattern": "needle"}));
    assert!(tool.paths(&without_path).is_empty());
    assert!(tool.is_concurrency_safe(&without_path));
    let original = args(json!({"pattern": "needle", "path": "src"}));
    assert_eq!(tool.paths(&original), ["src"]);
    let resolved = tool.apply_resolved_paths(&original, &["E:/proj/src".to_owned()]);
    assert_eq!(resolved["path"], json!("E:/proj/src"));
    assert_eq!(resolved["pattern"], json!("needle"));
    let resolved_without_path = tool.apply_resolved_paths(&without_path, &["E:/proj".to_owned()]);
    assert_eq!(resolved_without_path["path"], json!("E:/proj"));

    let parsed = tool
        .parse_arguments(&args(json!({
            "pattern": "needle",
            "glob": "*.ts",
            "extra": true
        })))
        .unwrap();
    assert_eq!(
        parsed.keys().map(String::as_str).collect::<Vec<_>>(),
        ["pattern", "path", "glob", "ignoreCase", "literal", "limit"]
    );
    assert_eq!(parsed["path"], json!("."));
    assert_eq!(parsed["ignoreCase"], json!(false));
    assert_eq!(parsed["literal"], json!(false));
    assert_eq!(parsed["limit"], json!(100));
    assert_eq!(
        tool.parse_arguments(&args(json!({"pattern": "x", "limit": 1001})))
            .unwrap_err(),
        "limit: Too big: expected number to be <=1000"
    );
}

#[tokio::test]
async fn searches_directory_with_glob_filter_and_limit() {
    let dir = tempdir().unwrap();
    write(
        dir.path(),
        "src/a.ts",
        "alpha\nneedle one\nbeta\nneedle two\n",
    );
    write(dir.path(), "src/b.tsx", "needle tsx\n");
    write(dir.path(), "src/c.md", "needle markdown\n");
    write(dir.path(), "nested/d.ts", "before\nneedle deep\nafter\n");
    let tool = GrepTool;

    let result = grep(&tool, dir.path(), "needle", json!({})).await.unwrap();
    assert!(!result.is_error);
    assert_eq!(
        sorted_content_lines(&result.content, 0),
        [
            "nested/d.ts:2:needle deep",
            "src/a.ts:2:needle one",
            "src/a.ts:4:needle two",
            "src/b.tsx:1:needle tsx",
            "src/c.md:1:needle markdown",
        ]
    );

    let ts_only = grep(&tool, dir.path(), "needle", json!({"glob": "*.ts"}))
        .await
        .unwrap();
    assert_eq!(
        sorted_content_lines(&ts_only.content, 0),
        [
            "nested/d.ts:2:needle deep",
            "src/a.ts:2:needle one",
            "src/a.ts:4:needle two",
        ]
    );

    let braces = grep(&tool, dir.path(), "needle", json!({"glob": "*.{ts,tsx}"}))
        .await
        .unwrap();
    assert_eq!(
        sorted_content_lines(&braces.content, 0),
        [
            "nested/d.ts:2:needle deep",
            "src/a.ts:2:needle one",
            "src/a.ts:4:needle two",
            "src/b.tsx:1:needle tsx",
        ]
    );

    let markdown = grep(&tool, dir.path(), "needle", json!({"glob": "*.md"}))
        .await
        .unwrap();
    assert_eq!(markdown.content, "src/c.md:1:needle markdown");

    let empty_glob = grep(&tool, dir.path(), "needle", json!({"glob": ""}))
        .await
        .unwrap();
    assert_eq!(sorted_content_lines(&empty_glob.content, 0).len(), 5);

    let single = dir.path().join("src/a.ts");
    let limited = grep(&tool, &single, "needle", json!({"limit": 1}))
        .await
        .unwrap();
    assert_eq!(
        limited.content,
        "a.ts:2:needle one\n[truncated at 1 matching lines]"
    );

    let exactly_at_limit = grep(&tool, &single, "needle", json!({"limit": 2}))
        .await
        .unwrap();
    assert_eq!(
        exactly_at_limit.content,
        "a.ts:2:needle one\na.ts:4:needle two\n[truncated at 2 matching lines]"
    );

    let below_limit = grep(&tool, &single, "needle", json!({"limit": 5}))
        .await
        .unwrap();
    assert_eq!(below_limit.content, "a.ts:2:needle one\na.ts:4:needle two");

    let directory_limited = grep(&tool, dir.path(), "needle", json!({"limit": 2}))
        .await
        .unwrap();
    let lines: Vec<&str> = directory_limited.content.lines().collect();
    assert_eq!(lines.last(), Some(&"[truncated at 2 matching lines]"));
    assert_eq!(lines.len(), 3);
}

#[tokio::test]
async fn supports_literal_case_insensitive_empty_pattern_and_safe_regex() {
    let dir = tempdir().unwrap();
    write(
        dir.path(),
        "Case.txt",
        "Hello World\nhello world\nHELLO\nspecial a.b axb\naxb\n",
    );
    let file = dir.path().join("Case.txt");
    let tool = GrepTool;

    let literal_ci = grep(
        &tool,
        &file,
        "hello",
        json!({"literal": true, "ignoreCase": true}),
    )
    .await
    .unwrap();
    assert_eq!(
        literal_ci.content,
        "Case.txt:1:Hello World\nCase.txt:2:hello world\nCase.txt:3:HELLO"
    );

    let regex_ci = grep(&tool, &file, "^hello", json!({"ignoreCase": true}))
        .await
        .unwrap();
    assert_eq!(regex_ci.content, literal_ci.content);

    let literal = grep(&tool, &file, "a.b", json!({"literal": true}))
        .await
        .unwrap();
    assert_eq!(literal.content, "Case.txt:4:special a.b axb");

    let regex = grep(&tool, &file, "a.b", json!({})).await.unwrap();
    assert_eq!(regex.content, "Case.txt:4:special a.b axb\nCase.txt:5:axb");

    let empty_regex = grep(&tool, &file, "", json!({})).await.unwrap();
    assert_eq!(
        empty_regex.content,
        "Case.txt:1:Hello World\nCase.txt:2:hello world\nCase.txt:3:HELLO\nCase.txt:4:special a.b axb\nCase.txt:5:axb\nCase.txt:6:"
    );
    let empty_literal = grep(&tool, &file, "", json!({"literal": true}))
        .await
        .unwrap();
    assert_eq!(empty_literal.content, empty_regex.content);

    write(dir.path(), "aaa.txt", "aaaa\nbb\n");
    let nested_quantifier = grep(&tool, &dir.path().join("aaa.txt"), "^(a+)+$", json!({}))
        .await
        .unwrap();
    assert_eq!(nested_quantifier.content, "aaa.txt:1:aaaa");

    let invalid = grep(&tool, &file, "(", json!({})).await.unwrap_err();
    assert!(invalid.message.starts_with("Invalid regular expression:"));
    let lookahead = grep(&tool, &file, "(?=a)", json!({})).await.unwrap_err();
    assert!(lookahead.message.starts_with("Invalid regular expression:"));
    let lookahead_literal = grep(&tool, &file, "(?=a)", json!({"literal": true}))
        .await
        .unwrap();
    assert_eq!(lookahead_literal.content, "No matches.");
}

#[tokio::test]
async fn skips_ignored_directories_binary_oversized_and_symlinks() {
    let dir = tempdir().unwrap();
    for relative in [
        ".git/hit.txt",
        ".moros/hit.txt",
        "node_modules/hit.txt",
        "dist/hit.txt",
    ] {
        write(dir.path(), relative, "needle\n");
    }
    write(dir.path(), ".env", "needle\n");
    write(dir.path(), "src/keep.txt", "needle\n");
    write(dir.path(), "src/bin.dat", "needle\u{0}hidden\n");
    let large_path = dir.path().join("src/large.txt");
    fs::create_dir_all(large_path.parent().unwrap()).unwrap();
    let large = fs::File::create(&large_path).unwrap();
    large.set_len(32 * 1024 * 1024 + 1).unwrap();
    write(dir.path(), "src/empty.txt", "");
    let tool = GrepTool;

    let result = grep(&tool, dir.path(), "needle", json!({})).await.unwrap();
    let lines: Vec<&str> = result.content.lines().collect();
    assert_eq!(
        lines.last(),
        Some(&"[1 binary file(s), 1 oversized file(s) skipped]")
    );
    let mut matches = lines[..lines.len() - 1].to_vec();
    matches.sort_unstable();
    assert_eq!(matches, [".env:1:needle", "src/keep.txt:1:needle"]);

    let binary_only = grep(&tool, &dir.path().join("src/bin.dat"), "needle", json!({}))
        .await
        .unwrap();
    assert_eq!(
        binary_only.content,
        "No matches. [1 binary file(s) skipped]"
    );

    let large_only = grep(&tool, &large_path, "needle", json!({})).await.unwrap();
    assert_eq!(
        large_only.content,
        "No matches. [1 oversized file(s) skipped]"
    );

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            dir.path().join("src/keep.txt"),
            dir.path().join("src/link.txt"),
        )
        .unwrap();
        std::os::unix::fs::symlink(dir.path().join("src"), dir.path().join("linked")).unwrap();
        let linked = grep(&tool, dir.path(), "needle", json!({})).await.unwrap();
        let linked_lines: Vec<&str> = linked.content.lines().collect();
        let mut linked_matches = linked_lines[..linked_lines.len() - 1].to_vec();
        linked_matches.sort_unstable();
        assert_eq!(linked_matches, [".env:1:needle", "src/keep.txt:1:needle"]);
    }
}

#[tokio::test]
async fn single_file_target_uses_basename_and_respects_glob_and_ignored_name() {
    let dir = tempdir().unwrap();
    write(dir.path(), "single.rs", "needle\nother\nneedle\n");
    let tool = GrepTool;
    let file = dir.path().join("single.rs");

    let result = grep(&tool, &file, "needle", json!({})).await.unwrap();
    assert_eq!(result.content, "single.rs:1:needle\nsingle.rs:3:needle");

    let miss = grep(&tool, &file, "needle", json!({"glob": "*.ts"}))
        .await
        .unwrap();
    assert_eq!(miss.content, "No matches.");

    let hit = grep(&tool, &file, "needle", json!({"glob": "*.rs"}))
        .await
        .unwrap();
    assert_eq!(hit.content, result.content);

    for ignored_name in ["dist", "node_modules"] {
        let ignored = dir.path().join(ignored_name);
        fs::write(&ignored, "needle\n").unwrap();
        let skipped = grep(&tool, &ignored, "needle", json!({})).await.unwrap();
        assert_eq!(skipped.content, "No matches.");
    }
}

#[tokio::test]
async fn handles_line_endings_bom_long_lines_and_invalid_utf8() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("lines.txt");
    let mut data = Vec::new();
    data.extend_from_slice(b"\xEF\xBB\xBFneedle first\r\n");
    data.extend_from_slice(b"second needle\r\n");
    data.extend_from_slice(b"needle lone\rcr\r\n");
    data.extend_from_slice(format!("needle {}\n", "x".repeat(5000)).as_bytes());
    data.extend_from_slice(b"needle \xff\n");
    data.extend_from_slice(b"needle after\n");
    fs::write(&path, data).unwrap();
    let tool = GrepTool;

    let result = grep(&tool, &path, "needle", json!({})).await.unwrap();
    let lines: Vec<&str> = result.content.split('\n').collect();
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[0], "lines.txt:1:needle first");
    assert_eq!(lines[1], "lines.txt:2:second needle");
    assert_eq!(lines[2], "lines.txt:3:needle lone\rcr");
    let expected_long = format!("lines.txt:4:needle {}…", "x".repeat(3993));
    assert_eq!(lines[3], expected_long);
    assert_eq!(lines[4], "lines.txt:5:needle \u{FFFD}");
    assert_eq!(lines[5], "lines.txt:6:needle after");

    write(
        dir.path(),
        "beyond.txt",
        &format!("{}needle\n", "a".repeat(4500)),
    );
    let beyond = grep(&tool, &dir.path().join("beyond.txt"), "needle", json!({}))
        .await
        .unwrap();
    assert_eq!(beyond.content, "No matches.");

    write(dir.path(), "cr.txt", "alpha\rneedle\rbeta");
    let lone_cr = grep(&tool, &dir.path().join("cr.txt"), "needle", json!({}))
        .await
        .unwrap();
    assert_eq!(lone_cr.content, "cr.txt:1:alpha\rneedle\rbeta");
}

#[tokio::test]
async fn reports_missing_path_invalid_regex_and_invalid_arguments() {
    let dir = tempdir().unwrap();
    let tool = GrepTool;
    let missing = dir.path().join("missing");

    let error = grep(&tool, &missing, "needle", json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        format!("Path does not exist: {}", missing.display())
    );

    let invalid_regex = grep(&tool, dir.path(), "needle(", json!({}))
        .await
        .unwrap_err();
    assert!(
        invalid_regex
            .message
            .starts_with("Invalid regular expression:")
    );

    let invalid_argument = execute(&tool, json!({"pattern": 1, "path": dir.path()}))
        .await
        .unwrap_err();
    assert_eq!(
        invalid_argument.message,
        "pattern: Invalid input: expected string, received number"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn counts_unreadable_files_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().unwrap();
    write(dir.path(), "ok.txt", "needle\n");
    let secret = dir.path().join("secret.txt");
    fs::write(&secret, "needle\n").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
    let tool = GrepTool;

    let result = grep(&tool, dir.path(), "needle", json!({})).await.unwrap();
    let lines: Vec<&str> = result.content.lines().collect();
    assert_eq!(lines.last(), Some(&"[1 unreadable file(s) skipped]"));
    assert_eq!(&lines[..lines.len() - 1], ["ok.txt:1:needle"]);
}
