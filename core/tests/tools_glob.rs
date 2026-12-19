use std::fs;
use std::path::Path;

use moros_core::tools::{GlobTool, Tool, ToolContext, ToolError, ToolResource, ToolResult};
use serde_json::{Map, Value, json};
use tempfile::tempdir;

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

async fn execute(tool: &GlobTool, arguments: Value) -> Result<ToolResult, ToolError> {
    let context = ToolContext::new("test-session", std::env::temp_dir());
    tool.execute(args(arguments), &context).await
}

async fn glob(tool: &GlobTool, root: &Path, pattern: &str) -> Result<ToolResult, ToolError> {
    let mut arguments = Map::new();
    arguments.insert("pattern".to_owned(), Value::String(pattern.to_owned()));
    arguments.insert(
        "path".to_owned(),
        Value::String(root.to_string_lossy().into_owned()),
    );
    execute(tool, Value::Object(arguments)).await
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

#[test]
fn metadata_matches_ts_tool_contract() {
    let tool = GlobTool::new();
    assert_eq!(tool.name(), "glob");
    assert_eq!(tool.resource(), ToolResource::Read);
    assert_eq!(
        tool.description(),
        "List files matching a glob pattern under a workspace path. Use it for discovery by file name or path; use grep for content search. Searches recursively, skips .git, .moros, node_modules, and dist, and does not follow symlinks."
    );

    let schema = tool.parameters();
    assert_eq!(
        schema["$schema"],
        json!("https://json-schema.org/draft/2020-12/schema")
    );
    assert_eq!(schema["type"], json!("object"));
    assert_eq!(schema["required"], json!(["pattern", "path"]));
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(
        schema["properties"]["pattern"],
        json!({
            "type": "string",
            "minLength": 1,
            "description": "Glob pattern, for example `src/**/*.ts`."
        })
    );
    assert_eq!(
        schema["properties"]["path"],
        json!({
            "default": ".",
            "description": "Directory or file to search from; defaults to the workspace root.",
            "type": "string"
        })
    );

    let original = args(json!({"pattern": "src/**/*.ts", "path": "src"}));
    assert_eq!(tool.paths(&original), ["src"]);
    assert!(tool.is_concurrency_safe(&original));
    let resolved = tool.apply_resolved_paths(&original, &["E:/proj/src".to_owned()]);
    assert_eq!(resolved["path"], json!("E:/proj/src"));
    assert_eq!(resolved["pattern"], json!("src/**/*.ts"));

    let parsed = tool.parse_arguments(&args(json!({"pattern": "*", "extra": true})));
    let parsed = parsed.expect("defaults parse");
    assert_eq!(
        parsed.keys().map(String::as_str).collect::<Vec<_>>(),
        ["pattern", "path"]
    );
    assert_eq!(parsed["path"], json!("."));
    assert_eq!(
        tool.parse_arguments(&args(json!({}))).unwrap_err(),
        "pattern: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"pattern": ""})))
            .unwrap_err(),
        "pattern: Too small: expected string to have >=1 characters"
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"pattern": "*", "path": 1})))
            .unwrap_err(),
        "path: Invalid input: expected string, received number"
    );
}

#[tokio::test]
async fn finds_recursive_matches_sorted_and_root_anchored() {
    let dir = tempdir().unwrap();
    for relative in [
        "a.ts",
        "root.js",
        "sub/b.ts",
        "src/a.ts",
        "src/readme.md",
        "src/x/b.ts",
        "src/x/y/c.tsx",
        "src/.hidden/d.ts",
    ] {
        write(dir.path(), relative, "x");
    }
    let tool = GlobTool;

    let result = glob(&tool, dir.path(), "src/**/*.ts").await.unwrap();
    assert!(!result.is_error);
    assert_eq!(result.content, "src/.hidden/d.ts\nsrc/a.ts\nsrc/x/b.ts");

    let root_only = glob(&tool, dir.path(), "*.ts").await.unwrap();
    assert_eq!(root_only.content, "a.ts");

    let all = glob(&tool, dir.path(), "**/*.ts").await.unwrap();
    assert_eq!(
        all.content,
        "a.ts\nsrc/.hidden/d.ts\nsrc/a.ts\nsrc/x/b.ts\nsub/b.ts"
    );

    let braces = glob(&tool, dir.path(), "**/*.{ts,tsx}").await.unwrap();
    assert_eq!(
        braces.content,
        "a.ts\nsrc/.hidden/d.ts\nsrc/a.ts\nsrc/x/b.ts\nsrc/x/y/c.tsx\nsub/b.ts"
    );

    write(dir.path(), "src/汉字.ts", "x");
    let double_question = glob(&tool, dir.path(), "src/??.ts").await.unwrap();
    assert_eq!(double_question.content, "src/汉字.ts");

    let none = glob(&tool, dir.path(), "**/*.rs").await.unwrap();
    assert_eq!(none.content, "No files match.");
}

#[tokio::test]
async fn skips_ignored_directories_and_symlinks() {
    let dir = tempdir().unwrap();
    for relative in [
        ".git/config.ts",
        ".moros/x.ts",
        "node_modules/pkg/index.ts",
        "dist/bundle.js",
        "src/keep.ts",
        "src/.env",
    ] {
        write(dir.path(), relative, "x");
    }
    let tool = GlobTool;

    let result = glob(&tool, dir.path(), "**/*.ts").await.unwrap();
    assert_eq!(result.content, "src/keep.ts");

    let hidden = glob(&tool, dir.path(), "src/*").await.unwrap();
    assert_eq!(hidden.content, "src/.env\nsrc/keep.ts");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            dir.path().join("src/keep.ts"),
            dir.path().join("src/link.ts"),
        )
        .unwrap();
        std::os::unix::fs::symlink(dir.path().join("src"), dir.path().join("linked")).unwrap();
        let files = glob(&tool, dir.path(), "src/*.ts").await.unwrap();
        assert_eq!(files.content, "src/keep.ts");
        let linked = glob(&tool, dir.path(), "linked/**/*.ts").await.unwrap();
        assert_eq!(linked.content, "No files match.");
    }
}

#[tokio::test]
async fn single_file_target_matches_basename() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("single.ts");
    fs::write(&file, "x").unwrap();
    let hidden = dir.path().join(".env");
    fs::write(&hidden, "x").unwrap();
    let tool = GlobTool;

    let matched = glob(&tool, &file, "*.ts").await.unwrap();
    assert_eq!(matched.content, "single.ts");
    let missed = glob(&tool, &file, "*.md").await.unwrap();
    assert_eq!(missed.content, "No files match.");
    let hidden_matched = glob(&tool, &hidden, "*").await.unwrap();
    assert_eq!(hidden_matched.content, ".env");
}

#[tokio::test]
async fn reports_missing_path_empty_directory_and_invalid_arguments() {
    let dir = tempdir().unwrap();
    let tool = GlobTool;

    let missing = dir.path().join("missing");
    let error = glob(&tool, &missing, "**/*").await.unwrap_err();
    assert_eq!(
        error.message,
        format!("Path does not exist: {}", missing.display())
    );

    let empty = exec_empty_dir(&dir).await;
    assert_eq!(empty.content, "No files match.");

    let error = execute(&tool, json!({"pattern": ""})).await.unwrap_err();
    assert_eq!(
        error.message,
        "pattern: Too small: expected string to have >=1 characters"
    );
}

async fn exec_empty_dir(dir: &tempfile::TempDir) -> ToolResult {
    let nested = dir.path().join("empty");
    fs::create_dir(&nested).unwrap();
    let context = ToolContext::new("test-session", std::env::temp_dir());
    let mut arguments = Map::new();
    arguments.insert("pattern".to_owned(), Value::String("**/*".to_owned()));
    arguments.insert(
        "path".to_owned(),
        Value::String(nested.to_string_lossy().into_owned()),
    );
    GlobTool.execute(arguments, &context).await.unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn reports_skipped_directories_when_read_dir_fails() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().unwrap();
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("a.ts"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked).is_ok() {
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let result = glob(&GlobTool, dir.path(), "**/*.ts").await.unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result.content, "No files match. [1 directory skipped]");
}
