use std::fs;
use std::path::Path;

use moros_core::events::ImageMediaType;
use moros_core::tools::{
    READ_RESULT_MAX_BYTES, ReadTool, Tool, ToolContext, ToolError, ToolResource, ToolResult,
};
use serde_json::{Map, Value, json};
use tempfile::tempdir;

fn args(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .expect("test arguments are objects")
        .clone()
}

async fn execute(tool: &ReadTool, arguments: Value) -> Result<ToolResult, ToolError> {
    let context = ToolContext::new("test-session", std::env::temp_dir());
    tool.execute(args(arguments), &context).await
}

async fn read_path(tool: &ReadTool, path: &Path, extra: Value) -> Result<ToolResult, ToolError> {
    let mut arguments = extra.as_object().cloned().unwrap_or_default();
    arguments.insert(
        "path".to_owned(),
        Value::String(path.to_string_lossy().into_owned()),
    );
    execute(tool, Value::Object(arguments)).await
}

fn minimal_png_header() -> Vec<u8> {
    vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, // PNG signature
        0x00, 0x00, 0x00, 0x0d, // IHDR length
        b'I', b'H', b'D', b'R', // IHDR type
        0x00, 0x00, 0x00, 0x01, // width = 1
        0x00, 0x00, 0x00, 0x01, // height = 1
    ]
}

#[test]
fn metadata_matches_ts_tool_contract() {
    let tool = ReadTool::new();
    assert_eq!(tool.name(), "read");
    assert_eq!(tool.resource(), ToolResource::Read);
    assert_eq!(
        tool.description(),
        "Read a text file from the workspace, optionally restricted to a line range. Use it to inspect source, configuration, and documents; read before editing a file. Images are returned as multimodal attachments; other binary files return metadata."
    );

    let schema = tool.parameters();
    assert_eq!(
        schema["$schema"],
        json!("https://json-schema.org/draft/2020-12/schema")
    );
    assert_eq!(schema["type"], json!("object"));
    assert_eq!(schema["required"], json!(["path", "offset", "limit"]));
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(
        schema["properties"]["path"],
        json!({
            "type": "string",
            "minLength": 1,
            "description": "Workspace-relative or absolute file path."
        })
    );
    assert_eq!(
        schema["properties"]["offset"],
        json!({
            "default": 0,
            "description": "Zero-based line offset to start from; returned lines are prefixed with 1-based line numbers.",
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991u64
        })
    );
    assert_eq!(
        schema["properties"]["limit"],
        json!({
            "default": 1000,
            "description": "Maximum number of lines to return; one call also stops at 16 KiB.",
            "type": "integer",
            "exclusiveMinimum": 0,
            "maximum": 20000
        })
    );

    let original = args(json!({"path": "src", "offset": 7}));
    assert_eq!(tool.paths(&original), ["src"]);
    assert!(tool.is_concurrency_safe(&original));
    let resolved = tool.apply_resolved_paths(&original, &["E:/proj/src".to_owned()]);
    assert_eq!(resolved["path"], json!("E:/proj/src"));
    assert_eq!(resolved["offset"], json!(7));

    let parsed = tool.parse_arguments(&original).expect("valid arguments");
    assert_eq!(
        parsed.keys().map(String::as_str).collect::<Vec<_>>(),
        ["path", "offset", "limit"]
    );
    assert_eq!(parsed["limit"], json!(1000));
    assert_eq!(
        tool.parse_arguments(&args(json!({}))).unwrap_err(),
        "path: Invalid input: expected string, received undefined"
    );
}

#[tokio::test]
async fn reads_small_file_with_line_numbers_and_paging() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("small.txt");
    fs::write(&path, "alpha\nbeta\n").unwrap();
    let tool = ReadTool;

    let result = read_path(&tool, &path, json!({})).await.unwrap();
    assert_eq!(result.content, "1\talpha\n2\tbeta");
    assert!(!result.is_error);
    assert!(result.images.is_empty());

    let page = read_path(&tool, &path, json!({"offset": 1, "limit": 1}))
        .await
        .unwrap();
    assert_eq!(page.content, "2\tbeta");

    let continued = read_path(&tool, &path, json!({"limit": 1})).await.unwrap();
    assert_eq!(
        continued.content,
        "1\talpha\n\n[Showing lines 1-1 of 2. Use offset=1 to continue.]"
    );

    let past_end = read_path(&tool, &path, json!({"offset": 2})).await.unwrap();
    assert_eq!(
        past_end.content,
        "(no content: offset 2 is past the end of a 2-line file)"
    );
}

#[tokio::test]
async fn limit_stops_large_file_with_continuation_hint() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("large.txt");
    let mut text = String::new();
    for index in 0..3000 {
        text.push_str(&format!("{index:04} {}\n", "z".repeat(50)));
    }
    fs::write(&path, text).unwrap();
    let tool = ReadTool;

    let result = read_path(&tool, &path, json!({})).await.unwrap();
    let content = result.content;
    assert!(content.starts_with(&format!("   1\t0000 {}", "z".repeat(50))));
    assert!(content.contains("\n\n[Showing lines 1-"));
    let footer = "[Showing lines 1-";
    let start = content.rfind(footer).unwrap() + footer.len();
    let rest = &content[start..];
    let end_marker = " of 3000. Use offset=";
    let end_index = rest.find(" of 3000.").expect("footer mentions total lines");
    let end: usize = rest[..end_index].parse().unwrap();
    assert!((100..1000).contains(&end), "end = {end}");
    assert!(content.ends_with(&format!("Use offset={end} to continue.]")));
    assert!(rest.contains(end_marker));
    assert!(content.len() <= READ_RESULT_MAX_BYTES + 200);
}

#[tokio::test]
async fn single_long_line_is_truncated_and_continuation_starts_next_line() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("long-line.txt");
    fs::write(&path, format!("{}\nsecond\n", "x".repeat(40_000))).unwrap();
    let tool = ReadTool;

    let result = read_path(&tool, &path, json!({})).await.unwrap();
    let content = result.content;
    assert!(content.len() <= READ_RESULT_MAX_BYTES + 200);
    assert!(content.starts_with(&format!("1\t{}...", "x".repeat(16381))));
    assert!(content.ends_with("\n\n[Showing lines 1-1 of 2. Use offset=1 to continue.]"));
    assert!(!content.contains(&"x".repeat(20_000)));

    let next = read_path(&tool, &path, json!({"offset": 1})).await.unwrap();
    assert_eq!(next.content, "2\tsecond");
}

#[tokio::test]
async fn handles_lf_crlf_cr_bom_and_blank_lines() {
    let dir = tempdir().unwrap();
    let tool = ReadTool;

    let mixed = dir.path().join("mixed.txt");
    fs::write(&mixed, b"\xEF\xBB\xBFalpha\r\nbeta\rgamma").unwrap();
    assert_eq!(
        read_path(&tool, &mixed, json!({})).await.unwrap().content,
        "1\talpha\n2\tbeta\n3\tgamma"
    );

    let double_cr = dir.path().join("double-cr.txt");
    fs::write(&double_cr, b"a\r\r\nb").unwrap();
    assert_eq!(
        read_path(&tool, &double_cr, json!({}))
            .await
            .unwrap()
            .content,
        "1\ta\n2\t\n3\tb"
    );

    let newline_only = dir.path().join("newline.txt");
    fs::write(&newline_only, b"\n").unwrap();
    assert_eq!(
        read_path(&tool, &newline_only, json!({}))
            .await
            .unwrap()
            .content,
        "1\t"
    );

    let trailing_blank = dir.path().join("trailing-blank.txt");
    fs::write(&trailing_blank, b"a\n\n").unwrap();
    assert_eq!(
        read_path(&tool, &trailing_blank, json!({}))
            .await
            .unwrap()
            .content,
        "1\ta\n2\t"
    );

    let bom_only = dir.path().join("bom-only.txt");
    fs::write(&bom_only, b"\xEF\xBB\xBF").unwrap();
    assert_eq!(
        read_path(&tool, &bom_only, json!({}))
            .await
            .unwrap()
            .content,
        "1\t"
    );
}

#[tokio::test]
async fn distinguishes_empty_binary_and_text_with_nul_after_sample() {
    let dir = tempdir().unwrap();
    let tool = ReadTool;

    let empty = dir.path().join("empty.txt");
    fs::write(&empty, b"").unwrap();
    let result = read_path(&tool, &empty, json!({})).await.unwrap();
    assert_eq!(result.content, "(empty file)");

    let binary = dir.path().join("binary.dat");
    fs::write(&binary, b"a\0bc").unwrap();
    let result = read_path(&tool, &binary, json!({})).await.unwrap();
    assert_eq!(
        result.content,
        "Binary file (4 bytes); inspect it with the shell"
    );

    let mut nul_inside_sample = vec![b'a'; 8191];
    nul_inside_sample.extend_from_slice(b"\0tail");
    let inside = dir.path().join("inside.txt");
    fs::write(&inside, &nul_inside_sample).unwrap();
    let result = read_path(&tool, &inside, json!({})).await.unwrap();
    assert_eq!(
        result.content,
        format!(
            "Binary file ({} bytes); inspect it with the shell",
            nul_inside_sample.len()
        )
    );

    let mut nul_after_sample = vec![b'a'; 8192];
    nul_after_sample.push(0);
    nul_after_sample.push(b'\n');
    let after = dir.path().join("after.txt");
    fs::write(&after, &nul_after_sample).unwrap();
    let result = read_path(&tool, &after, json!({})).await.unwrap();
    assert!(!result.content.starts_with("Binary file"));
    assert!(result.content.starts_with("1\t"));
    assert!(result.content.contains('\0'));
}

#[tokio::test]
async fn returns_image_attachment_and_rejects_corrupt_image() {
    let dir = tempdir().unwrap();
    let tool = ReadTool;

    let image_path = dir.path().join("photo.PNG");
    let png = minimal_png_header();
    fs::write(&image_path, &png).unwrap();
    let result = read_path(&tool, &image_path, json!({})).await.unwrap();
    assert_eq!(
        result.content,
        "Image file (image/png, 24 bytes): photo.PNG"
    );
    assert!(!result.is_error);
    assert_eq!(result.images.len(), 1);
    let image = &result.images[0];
    assert_eq!(image.media_type, ImageMediaType::Png);
    assert_eq!(image.width, 1);
    assert_eq!(image.height, 1);
    assert!(image.data.starts_with("iVBORw0KGgo"));
    assert_eq!(image.data, result.images[0].data);

    let corrupt = dir.path().join("bad.jpg");
    fs::write(&corrupt, b"not an image").unwrap();
    let error = read_path(&tool, &corrupt, json!({})).await.unwrap_err();
    assert_eq!(
        error.message,
        "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
    );

    let empty_png = dir.path().join("empty.png");
    fs::write(&empty_png, b"").unwrap();
    let result = read_path(&tool, &empty_png, json!({})).await.unwrap();
    assert_eq!(result.content, "(empty file)");
    assert!(result.images.is_empty());
}

#[tokio::test]
async fn decodes_invalid_utf8_with_replacement_characters_per_line() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("invalid-utf8.txt");
    fs::write(
        &path,
        [0x61, 0xff, 0x62, 0x0a, 0xc3, 0x0a, 0xe2, 0x82, 0x0a],
    )
    .unwrap();
    let result = read_path(&ReadTool, &path, json!({})).await.unwrap();
    assert_eq!(result.content, "1\ta\u{FFFD}b\n2\t\u{FFFD}\n3\t\u{FFFD}");
}

#[tokio::test]
async fn reports_missing_directory_oversized_and_invalid_arguments() {
    let dir = tempdir().unwrap();
    let tool = ReadTool;

    let missing = dir.path().join("missing.txt");
    let error = read_path(&tool, &missing, json!({})).await.unwrap_err();
    assert_eq!(
        error.message,
        format!("Path does not exist: {}", missing.display())
    );

    let error = read_path(&tool, dir.path(), json!({})).await.unwrap_err();
    assert_eq!(
        error.message,
        "Path is a directory; use glob or grep to list or search it"
    );

    let oversized = dir.path().join("oversized.bin");
    let file = fs::File::create(&oversized).unwrap();
    file.set_len(32 * 1024 * 1024 + 1).unwrap();
    drop(file);
    let error = read_path(&tool, &oversized, json!({})).await.unwrap_err();
    assert_eq!(
        error.message,
        "File is 33554433 bytes, over the 33554432-byte read limit; use grep to locate content"
    );

    let error = execute(&tool, json!({"path": ""})).await.unwrap_err();
    assert_eq!(
        error.message,
        "path: Too small: expected string to have >=1 characters"
    );
}
