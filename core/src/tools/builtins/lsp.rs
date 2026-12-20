//! LSP 代码智能工具：`lsp_definition` / `lsp_references` / `lsp_diagnostics` / `lsp_rename`。
//!
//! 对应原 `packages/core/src/tools/builtins/lsp.ts`：工具层只负责参数校验、
//! 文档准备（读文件 → 取 manager → 同步文档）、调用 `LspClient` 与结果格式化；
//! 真实语言服务器配置、协议与进程管理由后续 `lsp/*` 子系统实现这些 trait。

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::fs;
use tokio_util::sync::CancellationToken;

pub use crate::lsp::protocol::{
    LspDiagnostic, LspDiagnosticCode, LspDocumentChange, LspLocation, LspPosition, LspRange,
    LspTextDocumentIdentifier, LspTextEdit, LspWorkspaceEdit, from_lsp_uri, to_lsp_uri,
};
use crate::tools::builtins::background_task::invalid_input;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const RENAME_NEW_TEXT_LIMIT: usize = 200;

const DEFINITION_DESCRIPTION: &str = "Find symbol definitions with a configured language server.";
const REFERENCES_DESCRIPTION: &str = "Find symbol references with a configured language server.";
const DIAGNOSTICS_DESCRIPTION: &str =
    "Read compiler and linter diagnostics for a source file from its language server.";
const RENAME_DESCRIPTION: &str = "Preview cross-file text edits for renaming a symbol. Returns edits only; apply them with edit/write tools.";

const PATH_DESCRIPTION: &str = "Workspace-relative or absolute source file path.";
const LINE_DESCRIPTION: &str = "1-based line number.";
const CHARACTER_DESCRIPTION: &str = "1-based character column.";
const NEW_NAME_DESCRIPTION: &str = "Replacement identifier.";

const NO_DEFINITIONS: &str = "No LSP definitions found";
const NO_REFERENCES: &str = "No LSP references found";
const NO_DIAGNOSTICS: &str = "No LSP diagnostics";
const NO_RENAME_EDITS: &str = "No LSP rename edits";

/// 工具层依赖的 LSP 客户端接口；真实 JSON-RPC 客户端在 `lsp/client.rs` 实现。
pub trait LspClient: Send + Sync {
    fn sync_document<'a>(
        &'a self,
        uri: &'a str,
        language_id: &'a str,
        text: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<(), String>>;

    fn definition<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>>;

    fn references<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        include_declaration: bool,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspLocation>, String>>;

    fn diagnostics<'a>(
        &'a self,
        uri: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<Vec<LspDiagnostic>, String>>;

    fn rename<'a>(
        &'a self,
        uri: &'a str,
        line: u64,
        character: u64,
        new_name: &'a str,
        signal: Option<&'a CancellationToken>,
    ) -> ToolFuture<'a, Result<LspWorkspaceEdit, String>>;
}

/// `LspManager::for_file` 的返回结果。
#[derive(Clone)]
pub struct LspDocumentContext {
    pub client: Arc<dyn LspClient>,
    pub language_id: String,
}

/// 工具层依赖的 LSP 管理器接口；真实管理器在 `lsp/manager.rs` 实现。
pub trait LspManager: Send + Sync {
    fn max_results(&self) -> usize;

    fn for_file<'a>(
        &'a self,
        file_path: &'a str,
    ) -> ToolFuture<'a, Result<LspDocumentContext, String>>;
}

/// 按 TS 固定顺序创建四个 LSP 只读工具。
pub fn create_lsp_tools(manager: Arc<dyn LspManager>) -> Vec<Arc<dyn Tool>> {
    [
        LspToolKind::Definition,
        LspToolKind::References,
        LspToolKind::Diagnostics,
        LspToolKind::Rename,
    ]
    .into_iter()
    .map(|kind| {
        Arc::new(LspTool {
            kind,
            manager: Arc::clone(&manager),
        }) as Arc<dyn Tool>
    })
    .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LspToolKind {
    Definition,
    References,
    Diagnostics,
    Rename,
}

struct LspTool {
    kind: LspToolKind,
    manager: Arc<dyn LspManager>,
}

impl LspTool {
    fn parse(&self, arguments: &Map<String, Value>) -> Result<ParsedLspArgs, String> {
        match self.kind {
            LspToolKind::Definition => {
                parse_position_args(arguments).map(ParsedLspArgs::Definition)
            }
            LspToolKind::References => {
                parse_references_args(arguments).map(ParsedLspArgs::References)
            }
            LspToolKind::Diagnostics => {
                parse_diagnostics_args(arguments).map(ParsedLspArgs::Diagnostics)
            }
            LspToolKind::Rename => parse_rename_args(arguments).map(ParsedLspArgs::Rename),
        }
    }
}

impl Tool for LspTool {
    fn name(&self) -> &str {
        match self.kind {
            LspToolKind::Definition => "lsp_definition",
            LspToolKind::References => "lsp_references",
            LspToolKind::Diagnostics => "lsp_diagnostics",
            LspToolKind::Rename => "lsp_rename",
        }
    }

    fn description(&self) -> &str {
        match self.kind {
            LspToolKind::Definition => DEFINITION_DESCRIPTION,
            LspToolKind::References => REFERENCES_DESCRIPTION,
            LspToolKind::Diagnostics => DIAGNOSTICS_DESCRIPTION,
            LspToolKind::Rename => RENAME_DESCRIPTION,
        }
    }

    fn parameters(&self) -> Map<String, Value> {
        match self.kind {
            LspToolKind::Definition => definition_parameters(),
            LspToolKind::References => references_parameters(),
            LspToolKind::Diagnostics => diagnostics_parameters(),
            LspToolKind::Rename => rename_parameters(),
        }
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        Ok(self.parse(arguments)?.into_arguments())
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
        context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let parsed = self.parse(&arguments).map_err(ToolError::new)?;
            let path = parsed.path().to_owned();
            let prepared = prepare(self.manager.as_ref(), &path, context).await?;
            let roots = context.effective_roots();
            let max_results = self.manager.max_results();
            let signal = context.signal.as_ref();
            let content = match parsed {
                ParsedLspArgs::Definition(args) => {
                    let locations = prepared
                        .client
                        .definition(&prepared.uri, args.line - 1, args.character - 1, signal)
                        .await
                        .map_err(ToolError::new)?;
                    format_locations(&locations, roots, max_results, NO_DEFINITIONS)
                }
                ParsedLspArgs::References(args) => {
                    let locations = prepared
                        .client
                        .references(
                            &prepared.uri,
                            args.line - 1,
                            args.character - 1,
                            args.include_declaration,
                            signal,
                        )
                        .await
                        .map_err(ToolError::new)?;
                    format_locations(&locations, roots, max_results, NO_REFERENCES)
                }
                ParsedLspArgs::Diagnostics(_) => {
                    let diagnostics = prepared
                        .client
                        .diagnostics(&prepared.uri, signal)
                        .await
                        .map_err(ToolError::new)?;
                    format_diagnostics(&diagnostics, max_results)
                }
                ParsedLspArgs::Rename(args) => {
                    let edit = prepared
                        .client
                        .rename(
                            &prepared.uri,
                            args.line - 1,
                            args.character - 1,
                            &args.new_name,
                            signal,
                        )
                        .await
                        .map_err(ToolError::new)?;
                    format_workspace_edit(&edit, roots, max_results)
                }
            };
            Ok(ToolResult::text(content))
        })
    }
}

fn position_properties() -> Value {
    json!({
        "path": {
            "type": "string",
            "minLength": 1,
            "description": PATH_DESCRIPTION
        },
        "line": {
            "type": "integer",
            "exclusiveMinimum": 0,
            "maximum": MAX_SAFE_INTEGER,
            "description": LINE_DESCRIPTION
        },
        "character": {
            "type": "integer",
            "exclusiveMinimum": 0,
            "maximum": MAX_SAFE_INTEGER,
            "description": CHARACTER_DESCRIPTION
        }
    })
}

fn schema_object(properties: Value, required: &[&str]) -> Map<String, Value> {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
    .as_object()
    .expect("LSP schema is an object")
    .clone()
}

fn definition_parameters() -> Map<String, Value> {
    schema_object(position_properties(), &["path", "line", "character"])
}

fn references_parameters() -> Map<String, Value> {
    let mut properties = position_properties();
    properties
        .as_object_mut()
        .expect("position properties are an object")
        .insert(
            "includeDeclaration".to_owned(),
            json!({"default": true, "type": "boolean"}),
        );
    schema_object(
        properties,
        &["path", "line", "character", "includeDeclaration"],
    )
}

fn diagnostics_parameters() -> Map<String, Value> {
    let properties = json!({
        "path": {
            "type": "string",
            "minLength": 1,
            "description": PATH_DESCRIPTION
        }
    });
    schema_object(properties, &["path"])
}

fn rename_parameters() -> Map<String, Value> {
    let mut properties = position_properties();
    properties
        .as_object_mut()
        .expect("position properties are an object")
        .insert(
            "newName".to_owned(),
            json!({
                "type": "string",
                "minLength": 1,
                "description": NEW_NAME_DESCRIPTION
            }),
        );
    schema_object(properties, &["path", "line", "character", "newName"])
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PositionArgs {
    path: String,
    line: u64,
    character: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReferencesArgs {
    path: String,
    line: u64,
    character: u64,
    include_declaration: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiagnosticsArgs {
    path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RenameArgs {
    path: String,
    line: u64,
    character: u64,
    new_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedLspArgs {
    Definition(PositionArgs),
    References(ReferencesArgs),
    Diagnostics(DiagnosticsArgs),
    Rename(RenameArgs),
}

impl ParsedLspArgs {
    fn path(&self) -> &str {
        match self {
            Self::Definition(args) => &args.path,
            Self::References(args) => &args.path,
            Self::Diagnostics(args) => &args.path,
            Self::Rename(args) => &args.path,
        }
    }

    fn into_arguments(self) -> Map<String, Value> {
        let mut normalized = Map::new();
        match self {
            Self::Definition(args) => {
                normalized.insert("path".to_owned(), Value::String(args.path));
                normalized.insert("line".to_owned(), json!(args.line));
                normalized.insert("character".to_owned(), json!(args.character));
            }
            Self::References(args) => {
                normalized.insert("path".to_owned(), Value::String(args.path));
                normalized.insert("line".to_owned(), json!(args.line));
                normalized.insert("character".to_owned(), json!(args.character));
                normalized.insert(
                    "includeDeclaration".to_owned(),
                    Value::Bool(args.include_declaration),
                );
            }
            Self::Diagnostics(args) => {
                normalized.insert("path".to_owned(), Value::String(args.path));
            }
            Self::Rename(args) => {
                normalized.insert("path".to_owned(), Value::String(args.path));
                normalized.insert("line".to_owned(), json!(args.line));
                normalized.insert("character".to_owned(), json!(args.character));
                normalized.insert("newName".to_owned(), Value::String(args.new_name));
            }
        }
        normalized
    }
}

fn parse_required_string(field: &str, arguments: &Map<String, Value>) -> Result<String, String> {
    match arguments.get(field) {
        Some(Value::String(value)) if !value.is_empty() => Ok(value.clone()),
        Some(Value::String(_)) => Err(format!(
            "{field}: Too small: expected string to have >=1 characters"
        )),
        Some(value) => Err(format!("{field}: {}", invalid_input("string", value))),
        None => Err(format!(
            "{field}: Invalid input: expected string, received undefined"
        )),
    }
}

fn parse_positive_integer(field: &str, arguments: &Map<String, Value>) -> Result<u64, String> {
    let Some(value) = arguments.get(field) else {
        return Err(format!(
            "{field}: Invalid input: expected number, received undefined"
        ));
    };
    let Value::Number(number) = value else {
        return Err(format!("{field}: {}", invalid_input("number", value)));
    };
    let number = number.as_f64().unwrap_or(f64::INFINITY);
    if !number.is_finite() || number.fract() != 0.0 {
        return Err(format!(
            "{field}: Invalid input: expected int, received number"
        ));
    }
    let min_safe = -(MAX_SAFE_INTEGER as f64);
    let max_safe = MAX_SAFE_INTEGER as f64;
    if number > max_safe || number <= 0.0 || number < min_safe {
        let mut issues = Vec::new();
        if number < min_safe {
            issues.push(format!(
                "Too small: expected int to be >=-{MAX_SAFE_INTEGER}"
            ));
        }
        if number > max_safe {
            issues.push(format!("Too big: expected int to be <={MAX_SAFE_INTEGER}"));
        }
        if number <= 0.0 {
            issues.push("Too small: expected number to be >0".to_owned());
        }
        return Err(format!("{field}: {}", issues.join("; ")));
    }
    Ok(number as u64)
}

fn parse_position_args(arguments: &Map<String, Value>) -> Result<PositionArgs, String> {
    Ok(PositionArgs {
        path: parse_required_string("path", arguments)?,
        line: parse_positive_integer("line", arguments)?,
        character: parse_positive_integer("character", arguments)?,
    })
}

fn parse_references_args(arguments: &Map<String, Value>) -> Result<ReferencesArgs, String> {
    let position = parse_position_args(arguments)?;
    let include_declaration = match arguments.get("includeDeclaration") {
        None => true,
        Some(Value::Bool(flag)) => *flag,
        Some(value) => {
            return Err(format!(
                "includeDeclaration: {}",
                invalid_input("boolean", value)
            ));
        }
    };
    Ok(ReferencesArgs {
        path: position.path,
        line: position.line,
        character: position.character,
        include_declaration,
    })
}

fn parse_diagnostics_args(arguments: &Map<String, Value>) -> Result<DiagnosticsArgs, String> {
    Ok(DiagnosticsArgs {
        path: parse_required_string("path", arguments)?,
    })
}

fn parse_rename_args(arguments: &Map<String, Value>) -> Result<RenameArgs, String> {
    let position = parse_position_args(arguments)?;
    let new_name = parse_required_string("newName", arguments)?;
    Ok(RenameArgs {
        path: position.path,
        line: position.line,
        character: position.character,
        new_name,
    })
}

struct PreparedLsp {
    client: Arc<dyn LspClient>,
    uri: String,
}

/// 解析工作区相对路径（绝对路径则词法规范化），不做 symlink canonicalize。
fn resolve_input_path(file_path: &str, project_root: &Path) -> PathBuf {
    let path = Path::new(file_path);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_root.join(path)
    };
    std::path::absolute(&candidate).unwrap_or(candidate)
}

async fn prepare(
    manager: &dyn LspManager,
    file_path: &str,
    context: &ToolContext,
) -> Result<PreparedLsp, ToolError> {
    let absolute = resolve_input_path(file_path, &context.project_root);
    let bytes = fs::read(&absolute).await.map_err(|error| {
        ToolError::new(format!("Failed to read {}: {error}", absolute.display()))
    })?;
    let text = String::from_utf8_lossy(&bytes);
    let absolute_text = absolute.to_string_lossy().into_owned();
    let document = manager
        .for_file(&absolute_text)
        .await
        .map_err(ToolError::new)?;
    let uri = to_lsp_uri(&absolute);
    document
        .client
        .sync_document(&uri, &document.language_id, &text, context.signal.as_ref())
        .await
        .map_err(ToolError::new)?;
    Ok(PreparedLsp {
        client: document.client,
        uri,
    })
}

fn absolute_lexical(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn components_equal(left: &Component<'_>, right: &Component<'_>) -> bool {
    if cfg!(windows) {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    } else {
        left == right
    }
}

fn relative_under(root: &Path, target: &Path) -> Option<String> {
    let root_components: Vec<_> = root.components().collect();
    let target_components: Vec<_> = target.components().collect();
    if target_components.len() < root_components.len() {
        return None;
    }
    if !root_components
        .iter()
        .zip(&target_components)
        .all(|(left, right)| components_equal(left, right))
    {
        return None;
    }
    if target_components.len() == root_components.len() {
        return Some(String::new());
    }
    let relative: PathBuf = target_components[root_components.len()..].iter().collect();
    Some(relative.to_string_lossy().into_owned())
}

fn display_path(uri: &str, roots: &[PathBuf]) -> String {
    let Some(path) = from_lsp_uri(uri) else {
        return uri.to_owned();
    };
    if !path.is_absolute() {
        return path.to_string_lossy().into_owned();
    }
    let target = absolute_lexical(&path);
    for root in roots {
        let root = absolute_lexical(root);
        if let Some(relative) = relative_under(&root, &target) {
            return relative;
        }
    }
    target.to_string_lossy().into_owned()
}

fn with_limit(content: String, total: usize, max_results: usize) -> String {
    if total > max_results {
        format!("{content}\n[Showing {max_results} of {total} results]")
    } else {
        content
    }
}

fn format_locations(
    locations: &[LspLocation],
    roots: &[PathBuf],
    max_results: usize,
    empty_message: &str,
) -> String {
    if locations.is_empty() {
        return empty_message.to_owned();
    }
    let total = locations.len();
    let lines: Vec<String> = locations
        .iter()
        .take(max_results)
        .map(|location| {
            format!(
                "{}:{}:{}",
                display_path(&location.uri, roots),
                location.range.start.line.saturating_add(1),
                location.range.start.character.saturating_add(1)
            )
        })
        .collect();
    with_limit(lines.join("\n"), total, max_results)
}

fn severity_label(severity: Option<f64>) -> &'static str {
    match severity {
        Some(1.0) => "error",
        Some(2.0) => "warning",
        Some(3.0) => "info",
        Some(4.0) => "hint",
        _ => "diagnostic",
    }
}

fn format_diagnostics(diagnostics: &[LspDiagnostic], max_results: usize) -> String {
    if diagnostics.is_empty() {
        return NO_DIAGNOSTICS.to_owned();
    }
    let total = diagnostics.len();
    let lines: Vec<String> = diagnostics
        .iter()
        .take(max_results)
        .map(|diagnostic| {
            let severity = severity_label(diagnostic.severity);
            let code = match &diagnostic.code {
                Some(code) => format!(" [{code}]"),
                None => String::new(),
            };
            let source = match diagnostic.source.as_deref() {
                Some(source) if !source.is_empty() => format!("{source}: "),
                _ => String::new(),
            };
            format!(
                "{severity}{code} at {}:{} {source}{}",
                diagnostic.range.start.line.saturating_add(1),
                diagnostic.range.start.character.saturating_add(1),
                diagnostic.message
            )
        })
        .collect();
    with_limit(lines.join("\n"), total, max_results)
}

fn truncate_for_preview(text: &str) -> String {
    if text.encode_utf16().count() <= RENAME_NEW_TEXT_LIMIT {
        return text.to_owned();
    }
    let mut units = 0usize;
    let mut preview = String::with_capacity(text.len());
    for character in text.chars() {
        let width = character.len_utf16();
        if units + width > RENAME_NEW_TEXT_LIMIT {
            break;
        }
        preview.push(character);
        units += width;
    }
    preview.push('…');
    preview
}

fn json_string(text: &str) -> String {
    match serde_json::to_string(text) {
        Ok(encoded) => encoded,
        Err(_) => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

fn format_workspace_edit(edit: &LspWorkspaceEdit, roots: &[PathBuf], max_results: usize) -> String {
    let mut entries: Vec<(&str, &LspTextEdit)> = Vec::new();
    if let Some(changes) = &edit.changes {
        for (uri, edits) in changes {
            for item in edits {
                entries.push((uri.as_str(), item));
            }
        }
    }
    if let Some(document_changes) = &edit.document_changes {
        for change in document_changes {
            let Some(text_document) = &change.text_document else {
                continue;
            };
            for item in &change.edits {
                entries.push((text_document.uri.as_str(), item));
            }
        }
    }
    if entries.is_empty() {
        return NO_RENAME_EDITS.to_owned();
    }
    let total = entries.len();
    let lines: Vec<String> = entries
        .iter()
        .take(max_results)
        .map(|(uri, item)| {
            let text = json_string(&truncate_for_preview(&item.new_text));
            format!(
                "{}:{}:{} {text}",
                display_path(uri, roots),
                item.range.start.line.saturating_add(1),
                item.range.start.character.saturating_add(1)
            )
        })
        .collect();
    with_limit(lines.join("\n"), total, max_results)
}

#[cfg(test)]
mod tests {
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
        let project_root =
            std::env::temp_dir().join(format!("moros-lsp-test-{}", std::process::id()));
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
}
