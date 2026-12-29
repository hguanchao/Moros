use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::Number;

fn args(value: Value) -> Map<String, Value> {
    value.as_object().expect("object args").clone()
}

fn root() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\workspace")
    } else {
        PathBuf::from("/workspace")
    }
}

fn file_uri(name: &str) -> String {
    to_lsp_uri(&root().join(name))
}

fn location(name: &str, line: u64, character: u64) -> LspLocation {
    LspLocation {
        uri: file_uri(name),
        range: LspRange {
            start: LspPosition { line, character },
            end: LspPosition {
                line: line + 1,
                character,
            },
        },
    }
}

fn text_edit(line: u64, character: u64, new_text: &str) -> LspTextEdit {
    LspTextEdit {
        range: LspRange {
            start: LspPosition { line, character },
            end: LspPosition {
                line: line + 1,
                character,
            },
        },
        new_text: new_text.to_owned(),
    }
}

struct EmptyManager;

impl LspManager for EmptyManager {
    fn max_results(&self) -> usize {
        100
    }

    fn for_file<'a>(
        &'a self,
        _file_path: &'a str,
    ) -> ToolFuture<'a, Result<LspDocumentContext, String>> {
        Box::pin(async { Err("unused".to_owned()) })
    }
}

struct RecordingClient {
    calls: Mutex<Vec<String>>,
}

impl RecordingClient {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl LspClient for RecordingClient {
    fn sync_document<'a>(
        &'a self,
        uri: &'a str,
        language_id: &'a str,
        text: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let cancelled = signal.is_some_and(CancellationToken::is_cancelled);
            self.push(format!("sync:{uri}:{language_id}:{text}:{cancelled}"));
            Ok(())
        })
    }

    fn definition<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        _signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>> {
        Box::pin(async move {
            self.push(format!("definition:{uri}:{line}:{character}"));
            Ok(vec![LspLocation {
                uri: uri.to_owned(),
                range: LspRange {
                    start: LspPosition {
                        line: 1,
                        character: 2,
                    },
                    end: LspPosition {
                        line: 1,
                        character: 5,
                    },
                },
            }])
        })
    }

    fn references<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        include_declaration: bool,
        _signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>> {
        Box::pin(async move {
            self.push(format!(
                "references:{uri}:{line}:{character}:{include_declaration}"
            ));
            Ok(Vec::new())
        })
    }

    fn diagnostics<'a>(
        &'a self,
        uri: &'a str,
        _signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspDiagnostic>, String>> {
        Box::pin(async move {
            self.push(format!("diagnostics:{uri}"));
            Ok(vec![LspDiagnostic {
                range: LspRange {
                    start: LspPosition {
                        line: 0,
                        character: 1,
                    },
                    end: LspPosition {
                        line: 0,
                        character: 2,
                    },
                },
                severity: Some(1.0),
                code: Some(LspDiagnosticCode::String("TS1".to_owned())),
                source: Some("ts".to_owned()),
                message: "boom".to_owned(),
            }])
        })
    }

    fn rename<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        new_name: &'a str,
        _signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<LspWorkspaceEdit, String>> {
        Box::pin(async move {
            self.push(format!("rename:{uri}:{line}:{character}:{new_name}"));
            let mut changes = BTreeMap::new();
            changes.insert(uri.to_owned(), vec![text_edit(0, 0, new_name)]);
            Ok(LspWorkspaceEdit {
                changes: Some(changes),
                document_changes: None,
            })
        })
    }
}

struct RecordingManager {
    client: Arc<RecordingClient>,
}

impl LspManager for RecordingManager {
    fn max_results(&self) -> usize {
        100
    }

    fn for_file<'a>(
        &'a self,
        _file_path: &'a str,
    ) -> ToolFuture<'a, Result<LspDocumentContext, String>> {
        Box::pin(async {
            Ok(LspDocumentContext {
                client: self.client.clone(),
                language_id: "typescript".to_owned(),
            })
        })
    }
}

#[test]
fn tool_metadata_schemas_and_resources() {
    let tools = create_lsp_tools(Arc::new(EmptyManager));
    let names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
    assert_eq!(
        names,
        [
            "lsp_definition",
            "lsp_references",
            "lsp_diagnostics",
            "lsp_rename"
        ]
    );
    assert_eq!(tools[0].description(), DEFINITION_DESCRIPTION);
    assert_eq!(tools[1].description(), REFERENCES_DESCRIPTION);
    assert_eq!(tools[2].description(), DIAGNOSTICS_DESCRIPTION);
    assert_eq!(tools[3].description(), RENAME_DESCRIPTION);

    for tool in &tools {
        assert_eq!(tool.resource(), ToolResource::Read);
        assert!(tool.risk().is_none());
        assert!(tool.command(&Map::new()).is_none());
        assert!(tool.is_concurrency_safe(&Map::new()));
    }

    let definition_schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "path": {"type": "string", "minLength": 1, "description": "Workspace-relative or absolute source file path."},
            "line": {"type": "integer", "exclusiveMinimum": 0, "maximum": 9007199254740991u64, "description": "1-based line number."},
            "character": {"type": "integer", "exclusiveMinimum": 0, "maximum": 9007199254740991u64, "description": "1-based character column."}
        },
        "required": ["path", "line", "character"],
        "additionalProperties": false
    });
    assert_eq!(Value::Object(tools[0].parameters()), definition_schema);

    let references_schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "path": {"type": "string", "minLength": 1, "description": "Workspace-relative or absolute source file path."},
            "line": {"type": "integer", "exclusiveMinimum": 0, "maximum": 9007199254740991u64, "description": "1-based line number."},
            "character": {"type": "integer", "exclusiveMinimum": 0, "maximum": 9007199254740991u64, "description": "1-based character column."},
            "includeDeclaration": {"default": true, "type": "boolean"}
        },
        "required": ["path", "line", "character", "includeDeclaration"],
        "additionalProperties": false
    });
    assert_eq!(Value::Object(tools[1].parameters()), references_schema);

    let diagnostics_schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "path": {"type": "string", "minLength": 1, "description": "Workspace-relative or absolute source file path."}
        },
        "required": ["path"],
        "additionalProperties": false
    });
    assert_eq!(Value::Object(tools[2].parameters()), diagnostics_schema);

    let rename_schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "path": {"type": "string", "minLength": 1, "description": "Workspace-relative or absolute source file path."},
            "line": {"type": "integer", "exclusiveMinimum": 0, "maximum": 9007199254740991u64, "description": "1-based line number."},
            "character": {"type": "integer", "exclusiveMinimum": 0, "maximum": 9007199254740991u64, "description": "1-based character column."},
            "newName": {"type": "string", "minLength": 1, "description": "Replacement identifier."}
        },
        "required": ["path", "line", "character", "newName"],
        "additionalProperties": false
    });
    assert_eq!(Value::Object(tools[3].parameters()), rename_schema);

    let input = args(json!({"path": "src/main.ts", "line": 2, "character": 3}));
    assert_eq!(tools[0].paths(&input), ["src/main.ts"]);
    assert!(tools[2].paths(&Map::new()).is_empty());
    let updated = tools[0].apply_resolved_paths(&input, &["/abs/main.ts".to_owned()]);
    assert_eq!(updated["path"], json!("/abs/main.ts"));
    assert_eq!(updated["line"], json!(2));
}

#[test]
fn parse_arguments_normalizes_and_matches_zod_errors() {
    let tools = create_lsp_tools(Arc::new(EmptyManager));

    let parsed = tools[1]
        .parse_arguments(&args(json!({
            "path": "a.ts",
            "line": 1.0,
            "character": 2,
            "extra": "drop"
        })))
        .unwrap();
    assert_eq!(
        parsed,
        args(json!({
            "path": "a.ts",
            "line": 1,
            "character": 2,
            "includeDeclaration": true
        }))
    );
    assert!(!parsed.contains_key("extra"));

    let parsed = tools[1]
        .parse_arguments(&args(json!({
            "path": "a.ts",
            "line": 1,
            "character": 2,
            "includeDeclaration": false
        })))
        .unwrap();
    assert_eq!(parsed["includeDeclaration"], json!(false));

    assert_eq!(
        tools[0].parse_arguments(&args(json!({}))).unwrap_err(),
        "path: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        tools[0]
            .parse_arguments(&args(json!({"path": ""})))
            .unwrap_err(),
        "path: Too small: expected string to have >=1 characters"
    );
    assert_eq!(
        tools[0]
            .parse_arguments(&args(json!({"path": 1})))
            .unwrap_err(),
        "path: Invalid input: expected string, received number"
    );
    assert_eq!(
        tools[0]
            .parse_arguments(&args(json!({"path": "a", "line": "1"})))
            .unwrap_err(),
        "line: Invalid input: expected number, received string"
    );
    assert_eq!(
        tools[0]
            .parse_arguments(&args(json!({"path": "a", "line": 0.5, "character": 1})))
            .unwrap_err(),
        "line: Invalid input: expected int, received number"
    );
    for invalid in [0, -1] {
        assert_eq!(
            tools[0]
                .parse_arguments(&args(json!({
                    "path": "a",
                    "line": invalid,
                    "character": 1
                })))
                .unwrap_err(),
            "line: Too small: expected number to be >0"
        );
    }
    assert_eq!(
        tools[0]
            .parse_arguments(&args(json!({
                "path": "a",
                "line": 9_007_199_254_740_992u64,
                "character": 1
            })))
            .unwrap_err(),
        "line: Too big: expected int to be <=9007199254740991"
    );
    assert_eq!(
        tools[0]
            .parse_arguments(&args(json!({
                "path": "a",
                "line": 9_007_199_254_740_991u64,
                "character": 1
            })))
            .unwrap()["line"],
        json!(9_007_199_254_740_991u64)
    );
    assert_eq!(
        tools[1]
            .parse_arguments(&args(json!({
                "path": "a",
                "line": 1,
                "character": 1,
                "includeDeclaration": "yes"
            })))
            .unwrap_err(),
        "includeDeclaration: Invalid input: expected boolean, received string"
    );
    assert_eq!(
        tools[3]
            .parse_arguments(&args(json!({
                "path": "a",
                "line": 1,
                "character": 1
            })))
            .unwrap_err(),
        "newName: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        tools[3]
            .parse_arguments(&args(json!({
                "path": "a",
                "line": 1,
                "character": 1,
                "newName": ""
            })))
            .unwrap_err(),
        "newName: Too small: expected string to have >=1 characters"
    );
    assert_eq!(
        tools[2]
            .parse_arguments(&args(json!({"path": "a", "line": 1})))
            .unwrap(),
        args(json!({"path": "a"}))
    );
}

#[test]
fn uri_round_trip_and_display_path() {
    let uri = to_lsp_uri(&root().join("a b/中#?.txt"));
    assert_eq!(
        uri,
        if cfg!(windows) {
            "file:///C:/workspace/a%20b/%E4%B8%AD%23%3F.txt"
        } else {
            "file:///workspace/a%20b/%E4%B8%AD%23%3F.txt"
        }
    );
    assert_eq!(from_lsp_uri(&uri).unwrap(), root().join("a b/中#?.txt"));
    let percent = to_lsp_uri(&root().join("a%20b"));
    assert!(percent.ends_with("/a%2520b"));
    assert_eq!(from_lsp_uri(&percent).unwrap(), root().join("a%20b"));

    assert_eq!(from_lsp_uri("untitled:foo"), None);
    assert_eq!(from_lsp_uri("file:///bad%2Fslash"), None);
    assert_eq!(from_lsp_uri("file:///bad%5Cslash"), None);
    assert_eq!(from_lsp_uri("file:///bad%zz"), None);
    assert_eq!(from_lsp_uri("file:///bad%"), None);

    let root = root();
    let roots = vec![root.clone()];
    assert_eq!(display_path(&file_uri("src/main.ts"), &roots), {
        if cfg!(windows) {
            r"src\main.ts".to_owned()
        } else {
            "src/main.ts".to_owned()
        }
    });
    assert_eq!(display_path(&to_lsp_uri(&root), &roots), "");
    let outside = if cfg!(windows) {
        PathBuf::from(r"D:\elsewhere\a.ts")
    } else {
        PathBuf::from("/elsewhere/a.ts")
    };
    assert_eq!(
        display_path(&to_lsp_uri(&outside), &roots),
        outside.to_string_lossy()
    );
    let other = if cfg!(windows) {
        PathBuf::from(r"C:\other")
    } else {
        PathBuf::from("/other")
    };
    assert_eq!(
        display_path(&to_lsp_uri(&other.join("x.ts")), &[other.clone(), root]),
        "x.ts"
    );
    assert_eq!(display_path("untitled:foo", &roots), "untitled:foo");

    assert_eq!(with_limit("a".to_owned(), 2, 2), "a");
    assert_eq!(
        with_limit("a".to_owned(), 2, 1),
        "a\n[Showing 1 of 2 results]"
    );
}

#[test]
fn format_locations_and_diagnostics() {
    let roots = vec![root()];
    assert_eq!(
        format_locations(&[], &roots, 100, NO_DEFINITIONS),
        "No LSP definitions found"
    );
    assert_eq!(
        format_locations(&[], &roots, 100, NO_REFERENCES),
        "No LSP references found"
    );
    let locations = vec![
        location("a.ts", 1, 2),
        location("b.ts", 0, 0),
        location("c.ts", 4, 5),
    ];
    assert_eq!(
        format_locations(&locations, &roots, 2, NO_DEFINITIONS),
        "a.ts:2:3\nb.ts:1:1\n[Showing 2 of 3 results]"
    );
    assert_eq!(
        format_locations(&locations, &roots, 100, NO_DEFINITIONS),
        "a.ts:2:3\nb.ts:1:1\nc.ts:5:6"
    );
}

#[test]
fn format_diagnostics_covers_severity_code_source_and_limit() {
    let diagnostic = |severity: Option<f64>,
                      code: Option<LspDiagnosticCode>,
                      source: Option<&str>,
                      message: &str| LspDiagnostic {
        range: LspRange {
            start: LspPosition {
                line: 0,
                character: 4,
            },
            end: LspPosition {
                line: 0,
                character: 5,
            },
        },
        severity,
        code,
        source: source.map(str::to_owned),
        message: message.to_owned(),
    };
    assert_eq!(format_diagnostics(&[], 100), "No LSP diagnostics");
    let items = vec![
        diagnostic(
            Some(1.0),
            Some(LspDiagnosticCode::String("TS1".to_owned())),
            Some("ts"),
            "first",
        ),
        diagnostic(
            Some(2.0),
            Some(LspDiagnosticCode::Number(Number::from(7))),
            None,
            "second",
        ),
        diagnostic(Some(3.0), None, Some(""), "third"),
        diagnostic(Some(4.0), None, None, "fourth"),
        diagnostic(Some(5.0), None, None, "fifth"),
        diagnostic(None, None, None, "sixth"),
    ];
    assert_eq!(
        format_diagnostics(&items[..4], 100),
        "error [TS1] at 1:5 ts: first\nwarning [7] at 1:5 second\ninfo at 1:5 third\nhint at 1:5 fourth"
    );
    assert_eq!(
        format_diagnostics(&items[4..], 100),
        "diagnostic at 1:5 fifth\ndiagnostic at 1:5 sixth"
    );
    assert_eq!(
        format_diagnostics(&items, 2),
        "error [TS1] at 1:5 ts: first\nwarning [7] at 1:5 second\n[Showing 2 of 6 results]"
    );
}

#[test]
fn format_workspace_edit_preview() {
    let roots = vec![root()];
    let empty = LspWorkspaceEdit::default();
    assert_eq!(
        format_workspace_edit(&empty, &roots, 100),
        "No LSP rename edits"
    );
    let mut changes = BTreeMap::new();
    changes.insert(file_uri("a.ts"), vec![text_edit(0, 0, "newName")]);
    let long = "x".repeat(201);
    let edit = LspWorkspaceEdit {
        changes: Some(changes),
        document_changes: Some(vec![
            LspDocumentChange {
                text_document: None,
                edits: vec![text_edit(0, 0, "ignored")],
            },
            LspDocumentChange {
                text_document: Some(LspTextDocumentIdentifier {
                    uri: file_uri("b.ts"),
                    version: Some(3),
                }),
                edits: vec![text_edit(2, 3, &long), text_edit(1, 1, "quote\"slash\\\n")],
            },
        ]),
    };
    let rendered = format_workspace_edit(&edit, &roots, 100);
    let a = display_path(&file_uri("a.ts"), &roots);
    let b = display_path(&file_uri("b.ts"), &roots);
    let expected = format!(
        "{a}:1:1 \"newName\"\n{b}:3:4 \"{}…\"\n{b}:2:2 \"quote\\\"slash\\\\\\n\"",
        "x".repeat(200)
    );
    assert_eq!(rendered, expected);
    assert_eq!(
        format_workspace_edit(&edit, &roots, 1),
        format!("{a}:1:1 \"newName\"\n[Showing 1 of 3 results]")
    );
    assert_eq!(truncate_for_preview(&"x".repeat(200)), "x".repeat(200));
    assert_eq!(
        truncate_for_preview(&format!("{}😀", "x".repeat(198))),
        format!("{}😀", "x".repeat(198))
    );
    assert_eq!(
        truncate_for_preview(&format!("{}😀", "x".repeat(199))),
        format!("{}…", "x".repeat(199))
    );
}

#[test]
fn execute_contract_with_recording_fake() {
    let client = Arc::new(RecordingClient::new());
    let manager = Arc::new(RecordingManager {
        client: Arc::clone(&client),
    });
    let tools = create_lsp_tools(manager);
    let project_root = std::env::temp_dir().join(format!("moros-lsp-test-{}", std::process::id()));
    std::fs::create_dir_all(&project_root).unwrap();
    let file = project_root.join("lib.ts");
    std::fs::write(&file, "const value = 1;\n").unwrap();
    let context = ToolContext::new("session", &project_root);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let definition = runtime
        .block_on(tools[0].execute(
            args(json!({"path": "lib.ts", "line": 2, "character": 3})),
            &context,
        ))
        .unwrap();
    let uri = to_lsp_uri(&file);
    assert!(definition.content.ends_with(":2:3"));
    assert!(definition.content.contains("lib.ts"));

    let references = runtime
        .block_on(tools[1].execute(
            args(json!({
                "path": "lib.ts",
                "line": 1,
                "character": 1,
                "includeDeclaration": false
            })),
            &context,
        ))
        .unwrap();
    assert_eq!(references.content, "No LSP references found");

    let diagnostics = runtime
        .block_on(tools[2].execute(args(json!({"path": "lib.ts"})), &context))
        .unwrap();
    assert_eq!(diagnostics.content, "error [TS1] at 1:2 ts: boom");

    let rename = runtime
        .block_on(tools[3].execute(
            args(json!({
                "path": "lib.ts",
                "line": 1,
                "character": 1,
                "newName": "renamed"
            })),
            &context,
        ))
        .unwrap();
    assert!(rename.content.ends_with(":1:1 \"renamed\""));
    assert!(rename.content.contains("lib.ts"));

    let calls = client.calls.lock().unwrap().clone();
    assert_eq!(
        calls[0],
        format!("sync:{uri}:typescript:const value = 1;\n:false")
    );
    assert_eq!(calls[1], format!("definition:{uri}:1:2"));
    assert_eq!(
        calls[2],
        format!("sync:{uri}:typescript:const value = 1;\n:false")
    );
    assert_eq!(calls[3], format!("references:{uri}:0:0:false"));
    assert_eq!(
        calls[4],
        format!("sync:{uri}:typescript:const value = 1;\n:false")
    );
    assert_eq!(calls[5], format!("diagnostics:{uri}"));
    assert_eq!(
        calls[6],
        format!("sync:{uri}:typescript:const value = 1;\n:false")
    );
    assert_eq!(calls[7], format!("rename:{uri}:0:0:renamed"));

    let error = runtime
        .block_on(tools[0].execute(
            args(json!({"path": "missing.ts", "line": 1, "character": 1})),
            &context,
        ))
        .unwrap_err();
    assert!(error.message.starts_with("Failed to read "));
    assert_eq!(client.calls.lock().unwrap().len(), 8);

    let _ = std::fs::remove_dir_all(&project_root);
}
