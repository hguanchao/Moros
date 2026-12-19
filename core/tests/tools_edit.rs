use std::fs;
use std::path::Path;

use moros_core::tools::{EditTool, Tool, ToolContext, ToolError, ToolResource, ToolResult};
use serde_json::{Map, Value, json};
use tempfile::tempdir;

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

async fn execute(tool: &EditTool, arguments: Value) -> Result<ToolResult, ToolError> {
    let context = ToolContext::new("test-session", std::env::temp_dir());
    tool.execute(args(arguments), &context).await
}

fn edit_args(path: &Path, edits: Value) -> Value {
    json!({
        "path": path.to_string_lossy(),
        "edits": edits
    })
}

#[test]
fn metadata_matches_ts_tool_contract() {
    let tool = EditTool::new();
    assert_eq!(tool.name(), "edit");
    assert_eq!(tool.resource(), ToolResource::Write);
    assert_eq!(
        tool.description(),
        "Apply exact, unique text replacements to an existing workspace file. Read the file first; oldText must match the current content exactly, including whitespace. Use write only for new files or full rewrites."
    );

    let schema = serde_json::to_string(&Value::Object(tool.parameters())).unwrap();
    assert_eq!(
        schema,
        r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace file to edit."},"edits":{"minItems":1,"type":"array","items":{"type":"object","properties":{"oldText":{"type":"string","description":"Exact text to replace; must occur exactly once in the original file, including whitespace."},"newText":{"type":"string","description":"Replacement text."}},"required":["oldText","newText"],"additionalProperties":false},"description":"Non-overlapping replacements applied to the original file."}},"required":["path","edits"],"additionalProperties":false}"#
    );

    let without_path = args(json!({"edits": [{"oldText": "x", "newText": "y"}]}));
    assert!(tool.paths(&without_path).is_empty());
    assert!(!tool.is_concurrency_safe(&without_path));

    let original = args(json!({"path": "src/a.ts", "edits": []}));
    assert_eq!(tool.paths(&original), ["src/a.ts"]);
    assert!(!tool.is_concurrency_safe(&original));
    let resolved = tool.apply_resolved_paths(&original, &["E:/proj/src/a.ts".to_owned()]);
    assert_eq!(resolved["path"], json!("E:/proj/src/a.ts"));

    let parsed = tool
        .parse_arguments(&args(json!({
            "path": "src/a.ts",
            "edits": [{"newText": "y", "oldText": "x", "extra": true}],
            "extra": true
        })))
        .unwrap();
    assert_eq!(
        serde_json::to_string(&Value::Object(parsed)).unwrap(),
        r#"{"path":"src/a.ts","edits":[{"oldText":"x","newText":"y"}]}"#
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"path": "a"})))
            .unwrap_err(),
        "edits: Invalid input: expected array, received undefined"
    );
}

#[tokio::test]
async fn applies_multiple_edits_against_original_file_and_allows_touching_ranges() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sample.txt");
    fs::write(&path, "alpha\nbeta\ngamma\n你好世界\n").unwrap();
    let tool = EditTool;

    let result = execute(
        &tool,
        edit_args(
            &path,
            json!([
                {"oldText": "世界", "newText": "Rust"},
                {"oldText": "gamma", "newText": "GAMMA"},
                {"oldText": "alpha", "newText": "ALPHA"}
            ]),
        ),
    )
    .await
    .unwrap();

    assert!(!result.is_error);
    assert_eq!(result.content, "Updated sample.txt (3 replacement(s)).");
    assert_eq!(
        result.changed_paths,
        vec![path.to_string_lossy().into_owned()]
    );
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "ALPHA\nbeta\nGAMMA\n你好Rust\n"
    );

    let touching = dir.path().join("touching.txt");
    fs::write(&touching, "abcdef").unwrap();
    let result = execute(
        &tool,
        edit_args(
            &touching,
            json!([
                {"oldText": "abc", "newText": "X"},
                {"oldText": "def", "newText": "Y"}
            ]),
        ),
    )
    .await
    .unwrap();
    assert_eq!(result.content, "Updated touching.txt (2 replacement(s)).");
    assert_eq!(fs::read_to_string(&touching).unwrap(), "XY");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[tokio::test]
async fn matches_lf_edits_against_crlf_file_and_restores_crlf() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("crlf.txt");
    fs::write(&path, b"line1\r\nline2\r\nline3\r\n").unwrap();
    let tool = EditTool;

    let result = execute(
        &tool,
        edit_args(
            &path,
            json!([{"oldText": "line1\nline2", "newText": "ONE\r\nTWO"}]),
        ),
    )
    .await
    .unwrap();

    assert_eq!(result.content, "Updated crlf.txt (1 replacement(s)).");
    assert_eq!(
        result.changed_paths,
        vec![path.to_string_lossy().into_owned()]
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        b"ONE\r\nTWO\r\nline3\r\n".to_vec()
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn reports_missing_file_and_directory_targets() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("missing.txt");
    let tool = EditTool;

    let error = execute(
        &tool,
        edit_args(&missing, json!([{"oldText": "x", "newText": "y"}])),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.message,
        format!("File does not exist: {}", missing.to_string_lossy())
    );

    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let error = execute(
        &tool,
        edit_args(&folder, json!([{"oldText": "x", "newText": "y"}])),
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Path is a directory; edit targets a file");
    assert!(folder.is_dir());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
}

#[tokio::test]
async fn rejects_invalid_edits_without_modifying_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("doc.txt");
    let original = "foo foo foo\nabcdef\n";
    fs::write(&path, original).unwrap();
    let tool = EditTool;

    let cases = [
        (
            json!([{"oldText": "", "newText": "x"}]),
            "Edit targets cannot be empty",
        ),
        (
            json!([{"oldText": "missing\r\ntext", "newText": "x"}]),
            "Edit target not found: missing\\ntext",
        ),
        (
            json!([{"oldText": "z".repeat(100), "newText": "x"}]),
            &format!("Edit target not found: {}", "z".repeat(80)),
        ),
        (
            json!([{"oldText": "foo", "newText": "x"}]),
            "Edit target occurs 3 times; include more surrounding context: foo",
        ),
        (
            json!([
                {"oldText": "abcd", "newText": "X"},
                {"oldText": "cdef", "newText": "Y"}
            ]),
            "Edit ranges must not overlap",
        ),
        (
            json!([
                {"oldText": "abcdef", "newText": "X"},
                {"oldText": "missing", "newText": "Y"}
            ]),
            "Edit target not found: missing",
        ),
    ];
    for (edits, expected) in cases {
        let error = execute(&tool, edit_args(&path, edits)).await.unwrap_err();
        assert_eq!(error.message, expected);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn reports_invalid_arguments_without_touching_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("guard.txt");
    fs::write(&path, "keep\n").unwrap();
    let path_string = path.to_string_lossy().into_owned();
    let tool = EditTool;

    let cases = [
        (
            json!({"edits": [{"oldText": "keep", "newText": "x"}]}),
            "path: Invalid input: expected string, received undefined",
        ),
        (
            json!({"path": path_string, "edits": []}),
            "edits: Too small: expected array to have >=1 items",
        ),
        (
            json!({"path": path_string, "edits": [null]}),
            "edits[0]: Invalid input: expected object, received null",
        ),
        (
            json!({"path": path_string, "edits": [{"oldText": "keep"}]}),
            "edits[0].newText: Invalid input: expected string, received undefined",
        ),
        (
            json!({"path": path_string, "edits": [{"oldText": 1, "newText": "x"}]}),
            "edits[0].oldText: Invalid input: expected string, received number",
        ),
        (
            json!({"path": "", "edits": [{"oldText": "keep", "newText": "x"}]}),
            "path: Too small: expected string to have >=1 characters",
        ),
    ];
    for (arguments, expected) in cases {
        let error = execute(&tool, arguments).await.unwrap_err();
        assert_eq!(error.message, expected);
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep\n");
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
