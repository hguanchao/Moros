//! `memory` 长期记忆工具组：读取、搜索、保存、更新与软删除持久记忆。
//!
//! 对应原 `packages/core/src/tools/builtins/memory.ts`；工具只负责 schema、
//! 参数校验与结果渲染，实际读写由注入的 [`MemoryStore`] 完成。

use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::memory::{MemoryEntry, MemoryStore, MemoryType, MemoryUpdateInput, MemoryWriteInput};
use crate::tools::tool_utils::json_type_name;
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const READ_MEMORY_DESCRIPTION: &str =
    "Read one persistent memory topic from this project's memory store.";
const SEARCH_MEMORY_DESCRIPTION: &str =
    "Search persistent memories for durable facts relevant to the current task.";
const REMEMBER_DESCRIPTION: &str = "Save a durable user preference, feedback, project decision, or external reference for future sessions. Do not store secrets, raw commands, or tool logs.";
const UPDATE_MEMORY_DESCRIPTION: &str =
    "Update an existing persistent memory while keeping a short history entry.";
const FORGET_MEMORY_DESCRIPTION: &str =
    "Soft-delete a persistent memory by moving it to the trash directory.";

const INVALID_MEMORY_TYPE: &str =
    "Invalid option: expected one of \"user\"|\"feedback\"|\"project\"|\"reference\"";

const MAX_ID_LEN: usize = 80;
const MAX_QUERY_LEN: usize = 200;
const MAX_TITLE_LEN: usize = 120;
const MAX_SUMMARY_LEN: usize = 240;
const MAX_BODY_LEN: usize = 8192;
const MAX_RELATED_LEN: usize = 240;
const MAX_RELATED_ITEMS: usize = 20;
const DEFAULT_SEARCH_LIMIT: usize = 8;
const MAX_SEARCH_LIMIT: usize = 20;
const MAX_SAFE_INTEGER: i128 = 9_007_199_254_740_991;

struct MemoryToolContext {
    store: Arc<dyn MemoryStore>,
    project_root: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemoryToolKind {
    Read,
    Search,
    Remember,
    Update,
    Forget,
}

impl MemoryToolKind {
    const ALL: [Self; 5] = [
        Self::Read,
        Self::Search,
        Self::Remember,
        Self::Update,
        Self::Forget,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Read => "read_memory",
            Self::Search => "search_memory",
            Self::Remember => "remember",
            Self::Update => "update_memory",
            Self::Forget => "forget_memory",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Read => READ_MEMORY_DESCRIPTION,
            Self::Search => SEARCH_MEMORY_DESCRIPTION,
            Self::Remember => REMEMBER_DESCRIPTION,
            Self::Update => UPDATE_MEMORY_DESCRIPTION,
            Self::Forget => FORGET_MEMORY_DESCRIPTION,
        }
    }

    fn resource(self) -> ToolResource {
        match self {
            Self::Read | Self::Search => ToolResource::Read,
            Self::Remember | Self::Update | Self::Forget => ToolResource::Write,
        }
    }

    fn parameters(self) -> Map<String, Value> {
        match self {
            Self::Read | Self::Forget => id_schema(),
            Self::Search => search_schema(),
            Self::Remember => remember_schema(),
            Self::Update => update_schema(),
        }
    }

    fn parse_arguments(self, arguments: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        match self {
            Self::Read | Self::Forget => {
                let id = parse_id_arguments(arguments.clone())?;
                Ok(id_to_arguments(id))
            }
            Self::Search => {
                let parsed = parse_search_arguments(arguments.clone())?;
                Ok(search_to_arguments(parsed.query, parsed.limit))
            }
            Self::Remember => {
                let input = parse_remember_arguments(arguments.clone())?;
                Ok(remember_to_arguments(input))
            }
            Self::Update => {
                let (id, input) = parse_update_arguments(arguments.clone())?;
                Ok(update_to_arguments(id, input))
            }
        }
    }
}

struct MemoryTool {
    kind: MemoryToolKind,
    context: Arc<MemoryToolContext>,
}

/// 构造按 TS 顺序排列的五个记忆工具，共享同一存储与项目根。
pub fn create_memory_tools(
    store: Arc<dyn MemoryStore>,
    project_root: impl Into<String>,
) -> Vec<Arc<dyn Tool>> {
    let context = Arc::new(MemoryToolContext {
        store,
        project_root: project_root.into(),
    });
    MemoryToolKind::ALL
        .into_iter()
        .map(|kind| {
            Arc::new(MemoryTool {
                kind,
                context: Arc::clone(&context),
            }) as Arc<dyn Tool>
        })
        .collect()
}

impl Tool for MemoryTool {
    fn name(&self) -> &str {
        self.kind.name()
    }

    fn description(&self) -> &str {
        self.kind.description()
    }

    fn parameters(&self) -> Map<String, Value> {
        self.kind.parameters()
    }

    fn resource(&self) -> ToolResource {
        self.kind.resource()
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        self.kind.parse_arguments(arguments)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        let context = Arc::clone(&self.context);
        let kind = self.kind;
        Box::pin(async move {
            match kind {
                MemoryToolKind::Read => {
                    let id = parse_id_arguments(arguments).map_err(ToolError::new)?;
                    let entry = context
                        .store
                        .read(&context.project_root, &id)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(render_entry(&entry)))
                }
                MemoryToolKind::Search => {
                    let parsed = parse_search_arguments(arguments).map_err(ToolError::new)?;
                    let entries = context
                        .store
                        .search(&context.project_root, &parsed.query, parsed.limit)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(render_search_results(&entries)))
                }
                MemoryToolKind::Remember => {
                    let input = parse_remember_arguments(arguments).map_err(ToolError::new)?;
                    let entry = context
                        .store
                        .write(&context.project_root, input)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!("Saved memory {}.", entry.id)))
                }
                MemoryToolKind::Update => {
                    let (id, input) = parse_update_arguments(arguments).map_err(ToolError::new)?;
                    let entry = context
                        .store
                        .update(&context.project_root, &id, input)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!("Updated memory {}.", entry.id)))
                }
                MemoryToolKind::Forget => {
                    let id = parse_id_arguments(arguments).map_err(ToolError::new)?;
                    context
                        .store
                        .forget(&context.project_root, &id)
                        .await
                        .map_err(ToolError::new)?;
                    Ok(ToolResult::text(format!("Forgot memory {id}.")))
                }
            }
        })
    }
}

fn schema_object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => unreachable!("memory schema is a JSON object"),
    }
}

fn id_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1, "maxLength": 80 }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
}

fn search_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "query": { "type": "string", "minLength": 1, "maxLength": 200 },
            "limit": { "default": 8, "type": "integer", "minimum": 1, "maximum": 20 }
        },
        "required": ["query", "limit"],
        "additionalProperties": false
    }))
}

fn remember_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1, "maxLength": 80 },
            "type": {
                "default": "project",
                "type": "string",
                "enum": ["user", "feedback", "project", "reference"]
            },
            "title": { "type": "string", "minLength": 1, "maxLength": 120 },
            "summary": { "type": "string", "minLength": 1, "maxLength": 240 },
            "body": { "type": "string", "minLength": 1, "maxLength": 8192 },
            "related": {
                "maxItems": 20,
                "type": "array",
                "items": { "type": "string", "minLength": 1, "maxLength": 240 }
            }
        },
        "required": ["type", "title", "summary", "body"],
        "additionalProperties": false
    }))
}

fn update_schema() -> Map<String, Value> {
    schema_object(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1, "maxLength": 80 },
            "type": {
                "type": "string",
                "enum": ["user", "feedback", "project", "reference"]
            },
            "title": { "type": "string", "minLength": 1, "maxLength": 120 },
            "summary": { "type": "string", "minLength": 1, "maxLength": 240 },
            "body": { "type": "string", "minLength": 1, "maxLength": 8192 },
            "related": {
                "maxItems": 20,
                "type": "array",
                "items": { "type": "string", "minLength": 1, "maxLength": 240 }
            }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
}

struct SearchArguments {
    query: String,
    limit: usize,
}

fn parse_id_arguments(mut arguments: Map<String, Value>) -> Result<String, String> {
    take_string(&mut arguments, "id", 1, MAX_ID_LEN)
}

fn parse_search_arguments(mut arguments: Map<String, Value>) -> Result<SearchArguments, String> {
    let query = take_string(&mut arguments, "query", 1, MAX_QUERY_LEN)?;
    let limit = parse_limit(arguments.remove("limit"))?;
    Ok(SearchArguments { query, limit })
}

fn parse_remember_arguments(mut arguments: Map<String, Value>) -> Result<MemoryWriteInput, String> {
    let id = take_optional_string(&mut arguments, "id", 1, MAX_ID_LEN)?;
    let memory_type = match arguments.remove("type") {
        Some(value) => parse_memory_type_value(value)?,
        None => MemoryType::Project,
    };
    let title = take_string(&mut arguments, "title", 1, MAX_TITLE_LEN)?;
    let summary = take_string(&mut arguments, "summary", 1, MAX_SUMMARY_LEN)?;
    let body = take_string(&mut arguments, "body", 1, MAX_BODY_LEN)?;
    let related = take_optional_related(&mut arguments)?;
    Ok(MemoryWriteInput {
        id,
        memory_type,
        title,
        summary,
        body,
        related,
    })
}

fn parse_update_arguments(
    mut arguments: Map<String, Value>,
) -> Result<(String, MemoryUpdateInput), String> {
    let id = take_string(&mut arguments, "id", 1, MAX_ID_LEN)?;
    let memory_type = match arguments.remove("type") {
        Some(value) => Some(parse_memory_type_value(value)?),
        None => None,
    };
    let title = take_optional_string(&mut arguments, "title", 1, MAX_TITLE_LEN)?;
    let summary = take_optional_string(&mut arguments, "summary", 1, MAX_SUMMARY_LEN)?;
    let body = take_optional_string(&mut arguments, "body", 1, MAX_BODY_LEN)?;
    let related = take_optional_related(&mut arguments)?;
    Ok((
        id,
        MemoryUpdateInput {
            memory_type,
            title,
            summary,
            body,
            related,
        },
    ))
}

fn take_string(
    arguments: &mut Map<String, Value>,
    field: &str,
    min_len: usize,
    max_len: usize,
) -> Result<String, String> {
    let Some(value) = arguments.remove(field) else {
        return Err(format!(
            "{field}: Invalid input: expected string, received undefined"
        ));
    };
    parse_string_value(value, field, min_len, max_len)
}

fn take_optional_string(
    arguments: &mut Map<String, Value>,
    field: &str,
    min_len: usize,
    max_len: usize,
) -> Result<Option<String>, String> {
    match arguments.remove(field) {
        Some(value) => parse_string_value(value, field, min_len, max_len).map(Some),
        None => Ok(None),
    }
}

fn parse_string_value(
    value: Value,
    path: &str,
    min_len: usize,
    max_len: usize,
) -> Result<String, String> {
    let Value::String(text) = value else {
        return Err(format!(
            "{path}: Invalid input: expected string, received {}",
            json_type_name(&value)
        ));
    };
    let length = text.encode_utf16().count();
    if length < min_len {
        return Err(format!(
            "{path}: Too small: expected string to have >={min_len} characters"
        ));
    }
    if length > max_len {
        return Err(format!(
            "{path}: Too big: expected string to have <={max_len} characters"
        ));
    }
    Ok(text)
}

fn parse_memory_type_value(value: Value) -> Result<MemoryType, String> {
    value
        .as_str()
        .and_then(MemoryType::from_name)
        .ok_or_else(|| format!("type: {INVALID_MEMORY_TYPE}"))
}

fn take_optional_related(
    arguments: &mut Map<String, Value>,
) -> Result<Option<Vec<String>>, String> {
    let Some(value) = arguments.remove("related") else {
        return Ok(None);
    };
    let Value::Array(items) = value else {
        return Err(format!(
            "related: Invalid input: expected array, received {}",
            json_type_name(&value)
        ));
    };
    if items.len() > MAX_RELATED_ITEMS {
        return Err(format!(
            "related: Too big: expected array to have <={MAX_RELATED_ITEMS} items"
        ));
    }
    let mut related = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let path = format!("related[{index}]");
        related.push(parse_string_value(item, &path, 1, MAX_RELATED_LEN)?);
    }
    Ok(Some(related))
}

fn parse_limit(value: Option<Value>) -> Result<usize, String> {
    let Some(value) = value else {
        return Ok(DEFAULT_SEARCH_LIMIT);
    };
    let Value::Number(number) = value else {
        return Err(format!(
            "limit: Invalid input: expected number, received {}",
            json_type_name(&value)
        ));
    };
    let integer = if let Some(integer) = number.as_u64() {
        i128::from(integer)
    } else if let Some(integer) = number.as_i64() {
        i128::from(integer)
    } else {
        let Some(float) = number.as_f64() else {
            return Err("limit: Invalid input: expected int, received number".to_owned());
        };
        if !float.is_finite() || float.fract() != 0.0 {
            return Err("limit: Invalid input: expected int, received number".to_owned());
        }
        if float > MAX_SAFE_INTEGER as f64 {
            return Err("limit: Too big: expected int to be <=9007199254740991".to_owned());
        }
        if float < -(MAX_SAFE_INTEGER as f64) {
            return Err("limit: Too small: expected int to be >=-9007199254740991".to_owned());
        }
        float as i128
    };
    if integer > MAX_SAFE_INTEGER {
        return Err("limit: Too big: expected int to be <=9007199254740991".to_owned());
    }
    if integer < -MAX_SAFE_INTEGER {
        return Err("limit: Too small: expected int to be >=-9007199254740991".to_owned());
    }
    if integer < 1 {
        return Err("limit: Too small: expected number to be >=1".to_owned());
    }
    if integer > MAX_SEARCH_LIMIT as i128 {
        return Err("limit: Too big: expected number to be <=20".to_owned());
    }
    Ok(integer as usize)
}

fn id_to_arguments(id: String) -> Map<String, Value> {
    let mut arguments = Map::new();
    arguments.insert("id".to_owned(), Value::String(id));
    arguments
}

fn search_to_arguments(query: String, limit: usize) -> Map<String, Value> {
    let mut arguments = Map::new();
    arguments.insert("query".to_owned(), Value::String(query));
    arguments.insert("limit".to_owned(), Value::from(limit as u64));
    arguments
}

fn remember_to_arguments(input: MemoryWriteInput) -> Map<String, Value> {
    let mut arguments = Map::new();
    if let Some(id) = input.id {
        arguments.insert("id".to_owned(), Value::String(id));
    }
    arguments.insert(
        "type".to_owned(),
        Value::String(input.memory_type.as_str().to_owned()),
    );
    arguments.insert("title".to_owned(), Value::String(input.title));
    arguments.insert("summary".to_owned(), Value::String(input.summary));
    arguments.insert("body".to_owned(), Value::String(input.body));
    if let Some(related) = input.related {
        arguments.insert("related".to_owned(), string_array(related));
    }
    arguments
}

fn update_to_arguments(id: String, input: MemoryUpdateInput) -> Map<String, Value> {
    let mut arguments = Map::new();
    arguments.insert("id".to_owned(), Value::String(id));
    if let Some(memory_type) = input.memory_type {
        arguments.insert(
            "type".to_owned(),
            Value::String(memory_type.as_str().to_owned()),
        );
    }
    if let Some(title) = input.title {
        arguments.insert("title".to_owned(), Value::String(title));
    }
    if let Some(summary) = input.summary {
        arguments.insert("summary".to_owned(), Value::String(summary));
    }
    if let Some(body) = input.body {
        arguments.insert("body".to_owned(), Value::String(body));
    }
    if let Some(related) = input.related {
        arguments.insert("related".to_owned(), string_array(related));
    }
    arguments
}

fn string_array(items: Vec<String>) -> Value {
    Value::Array(items.into_iter().map(Value::String).collect())
}

fn render_entry(entry: &MemoryEntry) -> String {
    let mut output = String::new();
    push_entry(&mut output, entry);
    output
}

fn push_entry(output: &mut String, entry: &MemoryEntry) {
    output.push_str(&entry.id);
    output.push_str(" [");
    output.push_str(entry.memory_type.as_str());
    output.push_str("] ");
    output.push_str(&entry.title);
    output.push('\n');
    output.push_str(&entry.summary);
    output.push_str("\n\n");
    output.push_str(&entry.body);
    for item in &entry.related {
        output.push_str("\n- ");
        output.push_str(item);
    }
}

fn render_search_results(entries: &[MemoryEntry]) -> String {
    if entries.is_empty() {
        return "No matching memories.".to_owned();
    }
    let mut output = String::new();
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            output.push_str("\n\n---\n\n");
        }
        push_entry(&mut output, entry);
    }
    output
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

    fn entry() -> MemoryEntry {
        MemoryEntry {
            id: "style".to_owned(),
            memory_type: MemoryType::User,
            title: "包管理器".to_owned(),
            summary: "偏好 pnpm".to_owned(),
            body: "始终使用 pnpm。".to_owned(),
            history: vec!["旧摘要 (2026-12-19T00:00:00.000Z)".to_owned()],
            related: vec!["reference".to_owned(), "team".to_owned()],
            updated_at: "2026-12-20T00:00:00.000Z".to_owned(),
        }
    }

    #[test]
    fn render_entry_formats_topic_text() {
        let entry = entry();
        assert_eq!(
            render_entry(&entry),
            "style [user] 包管理器\n偏好 pnpm\n\n始终使用 pnpm。\n- reference\n- team"
        );

        let mut without_related = entry;
        without_related.related.clear();
        assert_eq!(
            render_entry(&without_related),
            "style [user] 包管理器\n偏好 pnpm\n\n始终使用 pnpm。"
        );
    }

    #[test]
    fn render_search_results_joins_entries_with_separator() {
        assert_eq!(render_search_results(&[]), "No matching memories.");

        let first = entry();
        let mut second = entry();
        second.id = "deploy".to_owned();
        second.memory_type = MemoryType::Project;
        second.title = "部署".to_owned();
        second.summary = "灰度发布".to_owned();
        second.body = "先发 10% 流量。".to_owned();
        second.related.clear();
        assert_eq!(
            render_search_results(&[first, second]),
            "style [user] 包管理器\n偏好 pnpm\n\n始终使用 pnpm。\n- reference\n- team\n\n---\n\ndeploy [project] 部署\n灰度发布\n\n先发 10% 流量。"
        );
    }

    #[test]
    fn id_and_string_parsers_follow_zod_utf16_limits() {
        assert_eq!(
            parse_id_arguments(args(json!({}))).unwrap_err(),
            "id: Invalid input: expected string, received undefined"
        );
        assert_eq!(
            parse_id_arguments(args(json!({"id": null}))).unwrap_err(),
            "id: Invalid input: expected string, received null"
        );
        assert_eq!(
            parse_id_arguments(args(json!({"id": ""}))).unwrap_err(),
            "id: Too small: expected string to have >=1 characters"
        );
        assert_eq!(
            parse_id_arguments(args(json!({"id": "a".repeat(81)}))).unwrap_err(),
            "id: Too big: expected string to have <=80 characters"
        );
        assert_eq!(
            parse_id_arguments(args(json!({"id": "a".repeat(80)}))).unwrap(),
            "a".repeat(80)
        );
        assert_eq!(
            parse_id_arguments(args(json!({"id": "😀".repeat(40)}))).unwrap(),
            "😀".repeat(40)
        );
        assert_eq!(
            parse_id_arguments(args(json!({"id": "😀".repeat(41)}))).unwrap_err(),
            "id: Too big: expected string to have <=80 characters"
        );
    }

    #[test]
    fn search_parser_applies_default_and_validates_limit() {
        assert_eq!(
            parse_search_arguments(args(json!({}))).err(),
            Some("query: Invalid input: expected string, received undefined".to_owned())
        );
        assert_eq!(
            parse_search_arguments(args(json!({"query": ""}))).err(),
            Some("query: Too small: expected string to have >=1 characters".to_owned())
        );
        assert_eq!(
            parse_search_arguments(args(json!({"query": "q".repeat(201)}))).err(),
            Some("query: Too big: expected string to have <=200 characters".to_owned())
        );

        let defaulted = parse_search_arguments(args(json!({"query": "pnpm", "extra": 1}))).unwrap();
        assert_eq!(defaulted.query, "pnpm");
        assert_eq!(defaulted.limit, DEFAULT_SEARCH_LIMIT);

        let explicit = parse_search_arguments(args(json!({"query": "q", "limit": 20}))).unwrap();
        assert_eq!(explicit.limit, 20);
        assert_eq!(
            parse_search_arguments(args(json!({"query": "q", "limit": 8.0})))
                .unwrap()
                .limit,
            8
        );
        assert_eq!(
            parse_search_arguments(args(json!({"query": "q", "limit": 0}))).err(),
            Some("limit: Too small: expected number to be >=1".to_owned())
        );
        assert_eq!(
            parse_search_arguments(args(json!({"query": "q", "limit": 21}))).err(),
            Some("limit: Too big: expected number to be <=20".to_owned())
        );
        assert_eq!(
            parse_search_arguments(args(json!({"query": "q", "limit": 1.5}))).err(),
            Some("limit: Invalid input: expected int, received number".to_owned())
        );
        assert_eq!(
            parse_search_arguments(args(json!({"query": "q", "limit": "8"}))).err(),
            Some("limit: Invalid input: expected number, received string".to_owned())
        );
        assert_eq!(
            parse_search_arguments(args(json!({"query": "q", "limit": null}))).err(),
            Some("limit: Invalid input: expected number, received null".to_owned())
        );
    }

    #[test]
    fn remember_parser_applies_defaults_and_validates_fields() {
        let defaulted = parse_remember_arguments(args(json!({
            "title": "部署细节",
            "summary": "先灰度",
            "body": "先发 10% 流量。",
            "extra": 1
        })))
        .unwrap();
        assert_eq!(
            defaulted,
            MemoryWriteInput {
                id: None,
                memory_type: MemoryType::Project,
                title: "部署细节".to_owned(),
                summary: "先灰度".to_owned(),
                body: "先发 10% 流量。".to_owned(),
                related: None,
            }
        );
        assert_eq!(
            Value::Object(remember_to_arguments(defaulted)).to_string(),
            r#"{"type":"project","title":"部署细节","summary":"先灰度","body":"先发 10% 流量。"}"#
        );

        let full = parse_remember_arguments(args(json!({
            "id": "style",
            "type": "feedback",
            "title": "t",
            "summary": "s",
            "body": "b",
            "related": ["a", "b"],
            "extra": true
        })))
        .unwrap();
        assert_eq!(full.id.as_deref(), Some("style"));
        assert_eq!(full.memory_type, MemoryType::Feedback);
        assert_eq!(full.related, Some(vec!["a".to_owned(), "b".to_owned()]));
        assert_eq!(
            Value::Object(remember_to_arguments(full)).to_string(),
            r#"{"id":"style","type":"feedback","title":"t","summary":"s","body":"b","related":["a","b"]}"#
        );

        let empty_related = parse_remember_arguments(args(json!({
            "title": "t",
            "summary": "s",
            "body": "b",
            "related": []
        })))
        .unwrap();
        assert_eq!(empty_related.related, Some(Vec::new()));

        for invalid_type in [json!("other"), json!(1), json!(null)] {
            assert_eq!(
                parse_remember_arguments(args(json!({
                    "type": invalid_type,
                    "title": "t",
                    "summary": "s",
                    "body": "b"
                })))
                .err(),
                Some(format!("type: {INVALID_MEMORY_TYPE}"))
            );
        }
        assert_eq!(
            parse_remember_arguments(args(json!({"title": "t", "summary": "s"}))).err(),
            Some("body: Invalid input: expected string, received undefined".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(
                json!({"id": null, "title": "t", "summary": "s", "body": "b"})
            ))
            .err(),
            Some("id: Invalid input: expected string, received null".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(json!({"title": "", "summary": "s", "body": "b"}))).err(),
            Some("title: Too small: expected string to have >=1 characters".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(json!({
                "title": "a".repeat(121),
                "summary": "s",
                "body": "b"
            })))
            .err(),
            Some("title: Too big: expected string to have <=120 characters".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(json!({
                "title": "t",
                "summary": "s".repeat(241),
                "body": "b"
            })))
            .err(),
            Some("summary: Too big: expected string to have <=240 characters".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(json!({
                "title": "t",
                "summary": "s",
                "body": "b".repeat(8193)
            })))
            .err(),
            Some("body: Too big: expected string to have <=8192 characters".to_owned())
        );

        assert_eq!(
            parse_remember_arguments(args(
                json!({"title": "t", "summary": "s", "body": "b", "related": null})
            ))
            .err(),
            Some("related: Invalid input: expected array, received null".to_owned())
        );
        let too_many = json!({
            "title": "t",
            "summary": "s",
            "body": "b",
            "related": vec!["r"; 21]
        });
        assert_eq!(
            parse_remember_arguments(args(too_many)).err(),
            Some("related: Too big: expected array to have <=20 items".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(json!({
                "title": "t",
                "summary": "s",
                "body": "b",
                "related": ["", "ok"]
            })))
            .err(),
            Some("related[0]: Too small: expected string to have >=1 characters".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(json!({
                "title": "t",
                "summary": "s",
                "body": "b",
                "related": ["ok", 1]
            })))
            .err(),
            Some("related[1]: Invalid input: expected string, received number".to_owned())
        );
        assert_eq!(
            parse_remember_arguments(args(json!({
                "title": "t",
                "summary": "s",
                "body": "b",
                "related": ["x".repeat(241)]
            })))
            .err(),
            Some("related[0]: Too big: expected string to have <=240 characters".to_owned())
        );
    }

    #[test]
    fn update_parser_keeps_only_provided_fields_and_validates() {
        let (id, input) = parse_update_arguments(args(json!({"id": "style", "extra": 1}))).unwrap();
        assert_eq!(id, "style");
        assert_eq!(input, MemoryUpdateInput::default());
        assert_eq!(
            Value::Object(update_to_arguments(id, input)).to_string(),
            r#"{"id":"style"}"#
        );

        let (id, input) = parse_update_arguments(args(json!({
            "id": "style",
            "type": "reference",
            "title": "t",
            "summary": "s",
            "body": "b",
            "related": ["a"],
            "extra": true
        })))
        .unwrap();
        assert_eq!(id, "style");
        assert_eq!(
            input,
            MemoryUpdateInput {
                memory_type: Some(MemoryType::Reference),
                title: Some("t".to_owned()),
                summary: Some("s".to_owned()),
                body: Some("b".to_owned()),
                related: Some(vec!["a".to_owned()]),
            }
        );
        assert_eq!(
            Value::Object(update_to_arguments(id, input)).to_string(),
            r#"{"id":"style","type":"reference","title":"t","summary":"s","body":"b","related":["a"]}"#
        );

        assert_eq!(
            parse_update_arguments(args(json!({}))).err(),
            Some("id: Invalid input: expected string, received undefined".to_owned())
        );
        assert_eq!(
            parse_update_arguments(args(json!({"id": "style", "type": "other"}))).err(),
            Some(format!("type: {INVALID_MEMORY_TYPE}"))
        );
        assert_eq!(
            parse_update_arguments(args(json!({"id": "style", "title": null}))).err(),
            Some("title: Invalid input: expected string, received null".to_owned())
        );
        assert_eq!(
            parse_update_arguments(args(json!({"id": "style", "body": "b".repeat(8193)}))).err(),
            Some("body: Too big: expected string to have <=8192 characters".to_owned())
        );
        assert_eq!(
            parse_update_arguments(args(json!({"id": "style", "related": ["ok", ""]}))).err(),
            Some("related[1]: Too small: expected string to have >=1 characters".to_owned())
        );
    }
}
