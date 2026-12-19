use std::fs;
use std::path::Path;

use moros_core::tools::{Tool, ToolContext, ToolError, ToolResource, ToolResult, WriteTool};
use serde_json::{Map, Value, json};
use tempfile::tempdir;

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

async fn execute(tool: &WriteTool, arguments: Value) -> Result<ToolResult, ToolError> {
    let context = ToolContext::new("test-session", std::env::temp_dir());
    tool.execute(args(arguments), &context).await
}

fn write_args(path: &Path, content: &str) -> Value {
    json!({
        "path": path.to_string_lossy(),
        "content": content
    })
}

#[test]
fn metadata_matches_ts_tool_contract() {
    let tool = WriteTool::new();
    assert_eq!(tool.name(), "write");
    assert_eq!(tool.resource(), ToolResource::Write);
    assert_eq!(
        tool.description(),
        "Create a new workspace file or overwrite an existing one with complete content. Prefer edit for small changes to an existing file, and read before overwriting."
    );

    let expected_schema: Value = serde_json::from_str(
        r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace file path to create or overwrite."},"content":{"type":"string","description":"Complete file content; this replaces the existing file."}},"required":["path","content"],"additionalProperties":false}"#,
    )
    .unwrap();
    assert_eq!(Value::Object(tool.parameters()), expected_schema);

    let without_path = args(json!({"content": "x"}));
    assert!(tool.paths(&without_path).is_empty());
    assert!(!tool.is_concurrency_safe(&without_path));

    let original = args(json!({"path": "src/a.ts", "content": "x"}));
    assert_eq!(tool.paths(&original), ["src/a.ts"]);
    assert!(!tool.is_concurrency_safe(&original));
    let resolved = tool.apply_resolved_paths(&original, &["E:/proj/src/a.ts".to_owned()]);
    assert_eq!(resolved["path"], json!("E:/proj/src/a.ts"));
    assert_eq!(resolved["content"], json!("x"));
    let resolved_without_path =
        tool.apply_resolved_paths(&without_path, &["E:/proj/a.ts".to_owned()]);
    assert_eq!(resolved_without_path["path"], json!("E:/proj/a.ts"));

    let parsed = tool
        .parse_arguments(&args(json!({
            "path": "src/a.ts",
            "content": "",
            "extra": true
        })))
        .unwrap();
    assert_eq!(
        parsed.keys().map(String::as_str).collect::<Vec<_>>(),
        ["path", "content"]
    );
    assert_eq!(parsed["content"], json!(""));
    assert_eq!(
        tool.parse_arguments(&args(json!({"content": "x"})))
            .unwrap_err(),
        "path: Invalid input: expected string, received undefined"
    );
}

#[tokio::test]
async fn creates_nested_file_reporting_utf16_length_and_changed_path() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("src").join("deep").join("new.txt");
    let content = "hello\n😀";
    let tool = WriteTool;

    let result = execute(&tool, write_args(&path, content)).await.unwrap();

    assert!(!result.is_error);
    assert_eq!(result.content, "Wrote new.txt (8 characters).");
    assert_eq!(
        result.changed_paths,
        vec![path.to_string_lossy().into_owned()]
    );
    assert_eq!(fs::read(&path).unwrap(), content.as_bytes());
    let parent = path.parent().unwrap();
    let names: Vec<String> = fs::read_dir(parent)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["new.txt"]);
}

#[tokio::test]
async fn overwrites_existing_file_and_allows_empty_content() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("notes.md");
    fs::write(&path, "old content that is longer\n").unwrap();
    let tool = WriteTool;

    let result = execute(&tool, write_args(&path, "new\n")).await.unwrap();
    assert_eq!(result.content, "Wrote notes.md (4 characters).");
    assert_eq!(
        result.changed_paths,
        vec![path.to_string_lossy().into_owned()]
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");

    let empty = execute(&tool, write_args(&path, "")).await.unwrap();
    assert_eq!(empty.content, "Wrote notes.md (0 characters).");
    assert_eq!(fs::read(&path).unwrap(), b"");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn rejects_existing_directory_target_without_side_effects() {
    let dir = tempdir().unwrap();
    let folder = dir.path().join("folder");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("keep.txt"), "keep\n").unwrap();
    let tool = WriteTool;

    let error = execute(&tool, write_args(&folder, "replacement"))
        .await
        .unwrap_err();
    assert_eq!(error.message, "Path is a directory; write targets a file");
    assert!(folder.is_dir());
    assert_eq!(
        fs::read_to_string(folder.join("keep.txt")).unwrap(),
        "keep\n"
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn reports_invalid_arguments_and_does_not_touch_disk() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("missing-content.txt");
    let tool = WriteTool;

    let error = execute(&tool, json!({"path": path.to_string_lossy()}))
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "content: Invalid input: expected string, received undefined"
    );
    assert!(!path.exists());

    let empty_path = execute(&tool, json!({"path": "", "content": "x"}))
        .await
        .unwrap_err();
    assert_eq!(
        empty_path.message,
        "path: Too small: expected string to have >=1 characters"
    );

    let wrong_content = execute(&tool, json!({"path": path.to_string_lossy(), "content": 1}))
        .await
        .unwrap_err();
    assert_eq!(
        wrong_content.message,
        "content: Invalid input: expected string, received number"
    );

    let wrong_path = execute(&tool, json!({"path": 1, "content": "x"}))
        .await
        .unwrap_err();
    assert_eq!(
        wrong_path.message,
        "path: Invalid input: expected string, received number"
    );
    assert!(!path.exists());
}
