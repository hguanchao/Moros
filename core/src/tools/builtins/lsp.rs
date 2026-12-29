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
use crate::tools::tool_utils::json_object;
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

    fn path_key(&self) -> Option<&'static str> {
        Some("path")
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
    json_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    }))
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
#[path = "lsp_tests.rs"]
mod tests;
