//! `lsp` 四工具的公开契约集成测试：纯内存 fake manager/client，不启动真实语言服务器。

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use moros_core::tools::{
    LspClient, LspDiagnostic, LspDiagnosticCode, LspDocumentChange, LspDocumentContext,
    LspLocation, LspManager, LspPosition, LspRange, LspTextDocumentIdentifier, LspTextEdit,
    LspWorkspaceEdit, Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult,
    create_lsp_tools, to_lsp_uri,
};
use serde_json::{Map, Number, Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime")
        .block_on(future)
}

fn json_args(value: Value) -> Map<String, Value> {
    value.as_object().expect("object args").clone()
}

async fn execute_tool(
    tool: &Arc<dyn Tool>,
    args: Value,
    context: &ToolContext,
) -> Result<ToolResult, ToolError> {
    tool.execute(json_args(args), context).await
}

fn write_file(root: &Path, relative: &str, contents: &[u8]) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, contents).unwrap();
    path
}

fn position(line: u64, character: u64) -> LspPosition {
    LspPosition { line, character }
}

fn range(line: u64, character: u64) -> LspRange {
    LspRange {
        start: position(line, character),
        end: position(line + 1, character),
    }
}

fn location(path: &Path, line: u64, character: u64) -> LspLocation {
    LspLocation {
        uri: to_lsp_uri(path),
        range: range(line, character),
    }
}

fn text_edit(line: u64, character: u64, new_text: &str) -> LspTextEdit {
    LspTextEdit {
        range: range(line, character),
        new_text: new_text.to_owned(),
    }
}

fn diagnostic(
    line: u64,
    character: u64,
    severity: Option<f64>,
    code: Option<LspDiagnosticCode>,
    source: Option<&str>,
    message: &str,
) -> LspDiagnostic {
    LspDiagnostic {
        range: range(line, character),
        severity,
        code,
        source: source.map(str::to_owned),
        message: message.to_owned(),
    }
}

#[derive(Default)]
struct CallLog {
    entries: Mutex<Vec<String>>,
}

impl CallLog {
    fn record(&self, entry: String) {
        self.entries.lock().unwrap().push(entry);
    }

    fn entries(&self) -> Vec<String> {
        self.entries.lock().unwrap().clone()
    }
}

struct FakeClient {
    log: Arc<CallLog>,
    definitions: Vec<LspLocation>,
    references: Vec<LspLocation>,
    diagnostics: Vec<LspDiagnostic>,
    rename: LspWorkspaceEdit,
    sync_error: Option<String>,
    query_error: Option<String>,
}

impl FakeClient {
    fn new(log: Arc<CallLog>) -> Self {
        Self {
            log,
            definitions: Vec::new(),
            references: Vec::new(),
            diagnostics: Vec::new(),
            rename: LspWorkspaceEdit::default(),
            sync_error: None,
            query_error: None,
        }
    }
}

fn signal_label(signal: Option<&CancellationToken>) -> String {
    match signal {
        Some(token) => format!("some({})", token.is_cancelled()),
        None => "none".to_owned(),
    }
}

impl LspClient for FakeClient {
    fn sync_document<'a>(
        &'a self,
        uri: &'a str,
        language_id: &'a str,
        text: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.log.record(format!(
                "sync|{uri}|{language_id}|{text}|{}",
                signal_label(signal)
            ));
            match &self.sync_error {
                Some(error) => Err(error.clone()),
                None => Ok(()),
            }
        })
    }

    fn definition<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>> {
        Box::pin(async move {
            self.log.record(format!(
                "definition|{uri}|{line}|{character}|{}",
                signal_label(signal)
            ));
            match &self.query_error {
                Some(error) => Err(error.clone()),
                None => Ok(self.definitions.clone()),
            }
        })
    }

    fn references<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        include_declaration: bool,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>> {
        Box::pin(async move {
            self.log.record(format!(
                "references|{uri}|{line}|{character}|{include_declaration}|{}",
                signal_label(signal)
            ));
            match &self.query_error {
                Some(error) => Err(error.clone()),
                None => Ok(self.references.clone()),
            }
        })
    }

    fn diagnostics<'a>(
        &'a self,
        uri: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspDiagnostic>, String>> {
        Box::pin(async move {
            self.log
                .record(format!("diagnostics|{uri}|{}", signal_label(signal)));
            match &self.query_error {
                Some(error) => Err(error.clone()),
                None => Ok(self.diagnostics.clone()),
            }
        })
    }

    fn rename<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        new_name: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<LspWorkspaceEdit, String>> {
        Box::pin(async move {
            self.log.record(format!(
                "rename|{uri}|{line}|{character}|{new_name}|{}",
                signal_label(signal)
            ));
            match &self.query_error {
                Some(error) => Err(error.clone()),
                None => Ok(self.rename.clone()),
            }
        })
    }
}

struct FakeManager {
    client: Arc<FakeClient>,
    log: Arc<CallLog>,
    max_results: usize,
    language_id: String,
    for_file_error: Option<String>,
}

impl FakeManager {
    fn new(client: Arc<FakeClient>, log: Arc<CallLog>) -> Self {
        Self {
            client,
            log,
            max_results: 100,
            language_id: "typescript".to_owned(),
            for_file_error: None,
        }
    }
}

impl LspManager for FakeManager {
    fn max_results(&self) -> usize {
        self.max_results
    }

    fn for_file<'a>(
        &'a self,
        file_path: &'a str,
    ) -> ToolFuture<'a, Result<LspDocumentContext, String>> {
        Box::pin(async move {
            self.log.record(format!("for_file|{file_path}"));
            if let Some(error) = &self.for_file_error {
                return Err(error.clone());
            }
            Ok(LspDocumentContext {
                client: Arc::clone(&self.client) as Arc<dyn LspClient>,
                language_id: self.language_id.clone(),
            })
        })
    }
}

struct Harness {
    dir: TempDir,
    log: Arc<CallLog>,
    tools: Vec<Arc<dyn Tool>>,
    context: ToolContext,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = Arc::new(CallLog::default());
        let client = Arc::new(FakeClient::new(Arc::clone(&log)));
        let manager = Arc::new(FakeManager::new(client, Arc::clone(&log)));
        let tools = create_lsp_tools(manager);
        let context = ToolContext::new("session-1", dir.path());
        Self {
            dir,
            log,
            tools,
            context,
        }
    }

    /// 重新用带自定义响应的 fake client / manager 覆盖工具（保留同一目录与 context）。
    fn install(
        &mut self,
        configure: impl FnOnce(&mut FakeClient),
        configure_manager: impl FnOnce(&mut FakeManager),
    ) {
        let log = Arc::new(CallLog::default());
        let mut client = FakeClient::new(Arc::clone(&log));
        configure(&mut client);
        let client = Arc::new(client);
        let mut manager = FakeManager::new(Arc::clone(&client), Arc::clone(&log));
        configure_manager(&mut manager);
        self.tools = create_lsp_tools(Arc::new(manager));
        self.log = log;
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn tool(&self, index: usize) -> &Arc<dyn Tool> {
        &self.tools[index]
    }
}

#[test]
fn lsp_tools_execute_end_to_end_with_fake_client() {
    let mut harness = Harness::new();
    let main_path = write_file(harness.dir.path(), "main.ts", b"const value = 1;\nvalue;\n");
    let other_path = write_file(harness.dir.path(), "other.ts", b"export const value = 2;\n");
    let main_uri = to_lsp_uri(&main_path);
    let other_uri = to_lsp_uri(&other_path);
    let original_other = other_path.clone();

    let long_text = "a".repeat(201);
    harness.install(
        |client| {
            client.definitions = vec![
                location(&main_path, 1, 2),
                location(&original_other, 0, 0),
                location(&main_path, 3, 4),
            ];
            client.references = vec![location(&original_other, 0, 1)];
            client.diagnostics = vec![
                diagnostic(
                    0,
                    1,
                    Some(2.0),
                    Some(LspDiagnosticCode::Number(Number::from(2322))),
                    None,
                    "Type mismatch",
                ),
                diagnostic(1, 2, None, None, Some("eslint"), "unused value"),
            ];
            let mut changes = BTreeMap::new();
            changes.insert(main_uri.clone(), vec![text_edit(0, 6, "renamed")]);
            client.rename = LspWorkspaceEdit {
                changes: Some(changes),
                document_changes: Some(vec![
                    LspDocumentChange {
                        text_document: None,
                        edits: vec![text_edit(0, 0, "ignored")],
                    },
                    LspDocumentChange {
                        text_document: Some(LspTextDocumentIdentifier {
                            uri: other_uri.clone(),
                            version: Some(2),
                        }),
                        edits: vec![text_edit(1, 2, &long_text)],
                    },
                ]),
            };
        },
        |manager| {
            manager.max_results = 2;
        },
    );

    let definition = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "main.ts", "line": 2, "character": 3, "ignored": true}),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(
        definition,
        ToolResult::text("main.ts:2:3\nother.ts:1:1\n[Showing 2 of 3 results]")
    );

    let references = block_on(execute_tool(
        harness.tool(1),
        json!({"path": "main.ts", "line": 1, "character": 3}),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(references.content, "other.ts:1:2");

    let diagnostics = block_on(execute_tool(
        harness.tool(2),
        json!({"path": "main.ts"}),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(
        diagnostics.content,
        "warning [2322] at 1:2 Type mismatch\ndiagnostic at 2:3 eslint: unused value"
    );

    let rename = block_on(execute_tool(
        harness.tool(3),
        json!({
            "path": "main.ts",
            "line": 1,
            "character": 7,
            "newName": "renamed"
        }),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(
        rename.content,
        format!(
            "main.ts:1:7 \"renamed\"\nother.ts:2:3 \"{}…\"",
            "a".repeat(200)
        )
    );

    let log = harness.log.entries();
    assert_eq!(log[0], format!("for_file|{}", main_path.to_string_lossy()));
    assert_eq!(
        log[1],
        format!("sync|{main_uri}|typescript|const value = 1;\nvalue;\n|none")
    );
    assert_eq!(log[2], format!("definition|{main_uri}|1|2|none"));
    assert_eq!(log[3], format!("for_file|{}", main_path.to_string_lossy()));
    assert_eq!(
        log[4],
        format!("sync|{main_uri}|typescript|const value = 1;\nvalue;\n|none")
    );
    assert_eq!(log[5], format!("references|{main_uri}|0|2|true|none"));
    assert_eq!(log[6], format!("for_file|{}", main_path.to_string_lossy()));
    assert_eq!(
        log[7],
        format!("sync|{main_uri}|typescript|const value = 1;\nvalue;\n|none")
    );
    assert_eq!(log[8], format!("diagnostics|{main_uri}|none"));
    assert_eq!(log[9], format!("for_file|{}", main_path.to_string_lossy()));
    assert_eq!(
        log[10],
        format!("sync|{main_uri}|typescript|const value = 1;\nvalue;\n|none")
    );
    assert_eq!(log[11], format!("rename|{main_uri}|0|6|renamed|none"));

    let definition_args = json_args(json!({
        "path": "main.ts",
        "line": 2,
        "character": 3,
        "extra": 1
    }));
    assert_eq!(
        harness.tool(0).parse_arguments(&definition_args).unwrap(),
        json_args(json!({"path": "main.ts", "line": 2, "character": 3}))
    );
    let reference_args = json_args(json!({
        "path": "main.ts",
        "line": 2,
        "character": 3
    }));
    assert_eq!(
        harness.tool(1).parse_arguments(&reference_args).unwrap(),
        json_args(json!({
            "path": "main.ts",
            "line": 2,
            "character": 3,
            "includeDeclaration": true
        }))
    );
    assert_eq!(
        harness.tool(1).parse_arguments(&reference_args).unwrap()["includeDeclaration"],
        json!(true)
    );

    let names: Vec<&str> = harness.tools.iter().map(|tool| tool.name()).collect();
    assert_eq!(
        names,
        [
            "lsp_definition",
            "lsp_references",
            "lsp_diagnostics",
            "lsp_rename"
        ]
    );
    for tool in &harness.tools {
        assert_eq!(tool.resource(), ToolResource::Read);
        assert!(tool.is_concurrency_safe(&Map::new()));
        assert!(tool.risk().is_none());
        assert!(tool.command(&Map::new()).is_none());
    }
    assert_eq!(harness.tool(0).paths(&definition_args), ["main.ts"]);
    assert!(harness.tool(2).paths(&Map::new()).is_empty());
    let updated = harness
        .tool(0)
        .apply_resolved_paths(&definition_args, &["/resolved/main.ts".to_owned()]);
    assert_eq!(updated["path"], json!("/resolved/main.ts"));
    assert_eq!(updated["line"], json!(2));
}

#[test]
fn empty_results_and_limit_boundaries_use_ts_messages() {
    let mut harness = Harness::new();
    write_file(harness.dir.path(), "main.ts", b"const value = 1;\n");
    harness.install(
        |client| {
            client.definitions = Vec::new();
            client.references = Vec::new();
            client.diagnostics = Vec::new();
            client.rename = LspWorkspaceEdit::default();
        },
        |manager| {
            manager.max_results = 1;
        },
    );

    let definition = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "main.ts", "line": 1, "character": 1}),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(definition.content, "No LSP definitions found");

    let references = block_on(execute_tool(
        harness.tool(1),
        json!({"path": "main.ts", "line": 1, "character": 1}),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(references.content, "No LSP references found");

    let diagnostics = block_on(execute_tool(
        harness.tool(2),
        json!({"path": "main.ts"}),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(diagnostics.content, "No LSP diagnostics");

    let rename = block_on(execute_tool(
        harness.tool(3),
        json!({
            "path": "main.ts",
            "line": 1,
            "character": 1,
            "newName": "x"
        }),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(rename.content, "No LSP rename edits");
}

#[test]
fn lsp_tools_validate_paths_errors_roots_and_cancellation() {
    let mut harness = Harness::new();
    let source_path = harness.path("src/main.ts");
    write_file(harness.dir.path(), "src/main.ts", b"a\xffb");
    let source_uri = to_lsp_uri(&source_path);
    let expected_absolute = std::path::absolute(&source_path)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    harness.install(
        |client| {
            client.definitions = vec![location(&source_path, 0, 0)];
            client.references = vec![location(&source_path, 0, 0)];
        },
        |_| {},
    );

    // 相对路径按 project_root 解析；无效 UTF-8 用替换字符同步；取消信号原样透传。
    let token = CancellationToken::new();
    token.cancel();
    let mut context = harness.context.clone();
    context.signal = Some(token.clone());
    let result = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "src/main.ts", "line": 1, "character": 1}),
        &context,
    ))
    .unwrap();
    assert_eq!(
        result.content,
        if cfg!(windows) {
            "src\\main.ts:1:1"
        } else {
            "src/main.ts:1:1"
        }
    );

    // roots 覆盖 project_root 时按 roots 相对显示。
    let mut roots_context = harness.context.clone();
    roots_context.roots = Some(vec![harness.path("src")]);
    let result = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "src/main.ts", "line": 1, "character": 1}),
        &roots_context,
    ))
    .unwrap();
    assert_eq!(result.content, "main.ts:1:1");

    // 如果 roots 不包含文件所在目录，则显示绝对路径。
    let outside_root = harness.path("elsewhere");
    let mut outside_context = harness.context.clone();
    outside_context.roots = Some(vec![outside_root]);
    let result = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "src/main.ts", "line": 1, "character": 1}),
        &outside_context,
    ))
    .unwrap();
    assert_eq!(
        result.content,
        format!(
            "{}:1:1",
            std::path::absolute(&source_path).unwrap().display()
        )
    );

    // 绝对路径不受 project_root 影响，仍是该文件。
    let other_dir = tempfile::tempdir().unwrap();
    let mut absolute_context = ToolContext::new("session-2", other_dir.path());
    absolute_context.signal = Some(token);
    let result = block_on(execute_tool(
        harness.tool(0),
        json!({"path": source_path.to_string_lossy(), "line": 1, "character": 1}),
        &absolute_context,
    ))
    .unwrap();
    assert_eq!(
        result.content,
        format!(
            "{}:1:1",
            std::path::absolute(&source_path).unwrap().display()
        )
    );

    let log = harness.log.entries();
    assert_eq!(log[0], format!("for_file|{expected_absolute}"));
    assert_eq!(
        log[1],
        format!("sync|{source_uri}|typescript|a\u{fffd}b|some(true)")
    );
    assert_eq!(log[2], format!("definition|{source_uri}|0|0|some(true)"));

    // 非法参数不会读文件，也不会调用 manager/client。
    let before = harness.log.entries().len();
    let error = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "src/main.ts", "line": 0, "character": 1}),
        &harness.context,
    ))
    .unwrap_err();
    assert_eq!(error.message, "line: Too small: expected number to be >0");
    let error = block_on(execute_tool(
        harness.tool(1),
        json!({
            "path": "src/main.ts",
            "line": 1,
            "character": 1,
            "includeDeclaration": "yes"
        }),
        &harness.context,
    ))
    .unwrap_err();
    assert_eq!(
        error.message,
        "includeDeclaration: Invalid input: expected boolean, received string"
    );
    assert_eq!(harness.log.entries().len(), before);

    // 文件不存在时在 manager.for_file 之前报错。
    let error = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "missing.ts", "line": 1, "character": 1}),
        &harness.context,
    ))
    .unwrap_err();
    assert!(error.message.starts_with("Failed to read "));
    assert!(error.message.contains("missing.ts"));
    assert_eq!(harness.log.entries().len(), before);

    // manager.for_file 错误直接冒泡，之后不会 sync。
    harness.install(
        |_| {},
        |manager| {
            manager.for_file_error = Some("No LSP server configured for typescript".to_owned());
        },
    );
    let error = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "src/main.ts", "line": 1, "character": 1}),
        &harness.context,
    ))
    .unwrap_err();
    assert_eq!(error.message, "No LSP server configured for typescript");
    assert_eq!(
        harness.log.entries(),
        [format!("for_file|{expected_absolute}")]
    );

    // sync_document 错误冒泡，查询不会发出。
    harness.install(
        |client| {
            client.sync_error = Some("LSP manager is closed".to_owned());
        },
        |_| {},
    );
    let error = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "src/main.ts", "line": 1, "character": 1}),
        &harness.context,
    ))
    .unwrap_err();
    assert_eq!(error.message, "LSP manager is closed");
    let log = harness.log.entries();
    assert_eq!(log.len(), 2);
    assert!(log[0].starts_with("for_file|"));
    assert!(log[1].starts_with("sync|"));

    // 查询错误冒泡。
    harness.install(
        |client| {
            client.query_error = Some("LSP definition timed out".to_owned());
        },
        |_| {},
    );
    let error = block_on(execute_tool(
        harness.tool(0),
        json!({"path": "src/main.ts", "line": 1, "character": 1}),
        &harness.context,
    ))
    .unwrap_err();
    assert_eq!(error.message, "LSP definition timed out");
    let log = harness.log.entries();
    assert_eq!(log.len(), 3);
    assert!(log[2].starts_with("definition|"));
}

#[test]
fn diagnostics_without_severity_and_number_code_and_sync_signal_none() {
    let mut harness = Harness::new();
    write_file(harness.dir.path(), "lib.rs", b"fn main() {}\n");
    harness.install(
        |client| {
            client.diagnostics = vec![
                diagnostic(0, 0, Some(3.0), None, Some(""), "info"),
                diagnostic(
                    1,
                    1,
                    Some(4.0),
                    Some(LspDiagnosticCode::String("E1".to_owned())),
                    Some("rustc"),
                    "hint",
                ),
                diagnostic(2, 2, Some(9.0), None, None, "other"),
            ];
        },
        |_| {},
    );
    let result = block_on(execute_tool(
        harness.tool(2),
        json!({"path": "lib.rs"}),
        &harness.context,
    ))
    .unwrap();
    assert_eq!(
        result.content,
        "info at 1:1 info\nhint [E1] at 2:2 rustc: hint\ndiagnostic at 3:3 other"
    );
    let log = harness.log.entries();
    assert!(log[1].ends_with("|none"));
    let error = block_on(execute_tool(
        harness.tool(2),
        json!({"path": 123}),
        &harness.context,
    ))
    .unwrap_err();
    assert_eq!(
        error.message,
        "path: Invalid input: expected string, received number"
    );
}
