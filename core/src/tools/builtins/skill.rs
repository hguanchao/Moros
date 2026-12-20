//! `skill` 工具：按名称加载技能正文，绕开技能目录位于工作区外时的路径沙箱限制。
//!
//! 对应原 `packages/core/src/tools/builtins/skill.ts`；技能清单由 Core 注入，
//! 正文通过注入的 [`SkillBodyReader`] 按需读取（对应原 `readSkillBody`）。

use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::tools::tool_utils::{is_js_whitespace, json_type_name};
use crate::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const SKILL_DESCRIPTION: &str = "Load a skill's full instructions by name. Use it when a skill listed in the Skills section matches the task; call it before following that skill's workflow. The name must match the list exactly.";

pub use crate::skills::{SkillScope, SkillSummary};

/// 技能正文读取通道；Core 注入对应 `readSkillBody` 的异步函数。
pub type SkillBodyReader =
    Arc<dyn Fn(SkillSummary) -> ToolFuture<'static, Result<String, ToolError>> + Send + Sync>;

/// `skill` 技能正文加载工具。
#[derive(Clone)]
pub struct SkillTool {
    skills: Vec<SkillSummary>,
    reader: SkillBodyReader,
}

impl fmt::Debug for SkillTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SkillTool")
            .field("skills", &self.skills.len())
            .finish_non_exhaustive()
    }
}

impl SkillTool {
    /// 用当前会话技能清单与正文读取通道构造工具。
    pub fn new<F, Fut>(skills: Vec<SkillSummary>, reader: F) -> Self
    where
        F: Fn(SkillSummary) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<String, ToolError>> + Send + 'static,
    {
        let reader = Arc::new(reader);
        let callback: SkillBodyReader = Arc::new(move |skill| {
            let reader = Arc::clone(&reader);
            Box::pin(async move { reader(skill).await })
        });
        Self {
            skills,
            reader: callback,
        }
    }
}

impl Tool for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn description(&self) -> &str {
        SKILL_DESCRIPTION
    }

    fn parameters(&self) -> Map<String, Value> {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Exact skill name from the Skills section."
                }
            },
            "required": ["name"],
            "additionalProperties": false
        })
        .as_object()
        .expect("skill schema is a JSON object")
        .clone()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Read
    }

    fn parse_arguments(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let name = parse_skill_arguments(arguments.clone())?;
        let mut normalized = Map::new();
        normalized.insert("name".to_owned(), Value::String(name));
        Ok(normalized)
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        let reader = Arc::clone(&self.reader);
        Box::pin(async move {
            let raw_name = parse_skill_arguments(arguments).map_err(ToolError::new)?;
            let lookup = raw_name.trim_matches(is_js_whitespace);
            let skill = self
                .skills
                .iter()
                .find(|skill| skill.name.as_str() == lookup && skill.scope == SkillScope::Project)
                .or_else(|| {
                    self.skills
                        .iter()
                        .find(|skill| skill.name.as_str() == lookup)
                })
                .cloned();
            let Some(skill) = skill else {
                return Ok(ToolResult::error(format!(
                    "Unknown skill: {lookup}. Available skills: {}",
                    format_available_skills(&self.skills)
                )));
            };
            let body = reader(skill.clone()).await?;
            let base_directory = base_directory(&skill.path);
            Ok(ToolResult::text(format!(
                "<skill_content name=\"{}\">\n{body}\nBase directory for this skill: {base_directory}\nRelative paths in this skill are relative to this base directory.\n</skill_content>",
                xml_escape_attr(&skill.name)
            )))
        })
    }
}

fn parse_skill_arguments(mut arguments: Map<String, Value>) -> Result<String, String> {
    let name = match arguments.remove("name") {
        Some(Value::String(name)) => name,
        Some(value) => {
            return Err(format!(
                "name: Invalid input: expected string, received {}",
                json_type_name(&value)
            ));
        }
        None => return Err("name: Invalid input: expected string, received undefined".to_owned()),
    };
    if name.is_empty() {
        return Err("name: Too small: expected string to have >=1 characters".to_owned());
    }
    Ok(name)
}

fn format_available_skills(skills: &[SkillSummary]) -> String {
    let mut names: Vec<&str> = skills.iter().map(|skill| skill.name.as_str()).collect();
    names.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
    names.dedup();
    if names.is_empty() {
        "(none)".to_owned()
    } else {
        names.join(", ")
    }
}

fn base_directory(path: &Path) -> String {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| parent.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|| ".".to_owned())
}

fn xml_escape_attr(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;

    const SKILL_SCHEMA: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"name":{"type":"string","minLength":1,"description":"Exact skill name from the Skills section."}},"required":["name"],"additionalProperties":false}"#;

    fn args(value: Value) -> Map<String, Value> {
        value
            .as_object()
            .expect("test arguments are objects")
            .clone()
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("test runtime")
            .block_on(future)
    }

    fn summary(name: &str, scope: SkillScope, path: &str) -> SkillSummary {
        SkillSummary {
            name: name.to_owned(),
            description: format!("{name} 描述"),
            scope,
            path: PathBuf::from(path),
        }
    }

    fn tool_with_body(
        skills: Vec<SkillSummary>,
        body: &'static str,
    ) -> (SkillTool, Arc<Mutex<Vec<SkillSummary>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let tool = SkillTool::new(skills, move |skill: SkillSummary| {
            let recorded = Arc::clone(&recorded);
            async move {
                recorded.lock().unwrap().push(skill);
                Ok::<String, ToolError>(body.to_owned())
            }
        });
        (tool, calls)
    }

    #[test]
    fn schema_metadata_and_parse_match_zod() {
        let (tool, _) = tool_with_body(
            vec![summary(
                "greet",
                SkillScope::User,
                "/home/u/.moros/skills/greet/SKILL.md",
            )],
            "正文",
        );
        assert_eq!(tool.name(), "skill");
        assert_eq!(tool.description(), SKILL_DESCRIPTION);
        assert_eq!(tool.resource(), ToolResource::Read);
        assert_eq!(Value::Object(tool.parameters()).to_string(), SKILL_SCHEMA);

        let raw = args(json!({"name": " greet ", "extra": true}));
        assert!(!tool.is_concurrency_safe(&raw));
        assert!(tool.paths(&raw).is_empty());
        assert!(tool.command(&raw).is_none());
        assert_eq!(tool.apply_resolved_paths(&raw, &["/tmp/a".to_owned()]), raw);
        let normalized = tool.parse_arguments(&raw).expect("valid name");
        assert_eq!(
            serde_json::to_string(&Value::Object(normalized)).unwrap(),
            r#"{"name":" greet "}"#
        );
        assert_eq!(
            tool.parse_arguments(&args(json!({"name": " "})))
                .expect("whitespace passes schema"),
            args(json!({"name": " "}))
        );
    }

    #[test]
    fn arguments_match_zod_errors() {
        let (tool, _) = tool_with_body(Vec::new(), "正文");
        let cases = [
            (
                json!({}),
                "name: Invalid input: expected string, received undefined",
            ),
            (
                json!({"name": null}),
                "name: Invalid input: expected string, received null",
            ),
            (
                json!({"name": 5}),
                "name: Invalid input: expected string, received number",
            ),
            (
                json!({"name": ["x"]}),
                "name: Invalid input: expected string, received array",
            ),
            (
                json!({"name": true}),
                "name: Invalid input: expected string, received boolean",
            ),
            (
                json!({"name": {"a": 1}}),
                "name: Invalid input: expected string, received object",
            ),
            (
                json!({"name": ""}),
                "name: Too small: expected string to have >=1 characters",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(tool.parse_arguments(&args(input)).unwrap_err(), expected);
        }
    }

    #[test]
    fn execute_trims_name_and_wraps_body_with_base_directory() {
        let (tool, calls) = tool_with_body(
            vec![summary(
                "greet",
                SkillScope::User,
                "/home/u/.moros/skills/greet/SKILL.md",
            )],
            "\n请用一句话问候。\n",
        );
        let context = ToolContext::new("test-session", ".");
        let result = block_on(tool.execute(args(json!({"name": " greet ", "extra": 1})), &context))
            .expect("skill loads");

        assert_eq!(
            result.content,
            "<skill_content name=\"greet\">\n\n请用一句话问候。\n\nBase directory for this skill: /home/u/.moros/skills/greet\nRelative paths in this skill are relative to this base directory.\n</skill_content>"
        );
        assert!(!result.is_error);
        assert!(result.changed_paths.is_empty());
        assert!(!result.paused);
        assert!(result.images.is_empty());

        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0],
            summary(
                "greet",
                SkillScope::User,
                "/home/u/.moros/skills/greet/SKILL.md"
            )
        );
    }

    #[test]
    fn execute_prefers_project_scope_and_propagates_reader_errors() {
        let user = summary(
            "shared",
            SkillScope::User,
            "/home/u/.moros/skills/shared/SKILL.md",
        );
        let project_first = summary(
            "shared",
            SkillScope::Project,
            "/repo/.moros/skills/shared/SKILL.md",
        );
        let project_second = summary(
            "shared",
            SkillScope::Project,
            "/other/.moros/skills/shared/SKILL.md",
        );
        let (tool, calls) = tool_with_body(vec![user, project_first, project_second], "项目级正文");
        let context = ToolContext::new("test-session", ".");
        let result = block_on(tool.execute(args(json!({"name": "shared"})), &context))
            .expect("project skill loads");
        assert!(result.content.contains("项目级正文"));
        assert!(result.content.contains("/repo/.moros/skills/shared"));
        assert_eq!(
            calls.lock().unwrap()[0].path,
            PathBuf::from("/repo/.moros/skills/shared/SKILL.md")
        );

        let calls = Arc::new(Mutex::new(0usize));
        let recorded = Arc::clone(&calls);
        let failing_tool = SkillTool::new(
            vec![summary(
                "huge",
                SkillScope::User,
                "/home/u/.moros/skills/huge/SKILL.md",
            )],
            move |_skill: SkillSummary| {
                let recorded = Arc::clone(&recorded);
                async move {
                    *recorded.lock().unwrap() += 1;
                    Err::<String, ToolError>(ToolError::new("SKILL.md 超过 64 KB: huge"))
                }
            },
        );
        let error = block_on(failing_tool.execute(args(json!({"name": "huge"})), &context))
            .expect_err("reader error propagates");
        assert_eq!(error.message, "SKILL.md 超过 64 KB: huge");
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[test]
    fn execute_unknown_lists_sorted_unique_names_and_does_not_read() {
        let skills = vec![
            summary("zeta", SkillScope::User, "/s/zeta/SKILL.md"),
            summary("alpha", SkillScope::User, "/s/alpha/SKILL.md"),
            summary("zeta", SkillScope::Project, "/p/zeta/SKILL.md"),
            summary("\u{ff00}", SkillScope::User, "/s/fullwidth/SKILL.md"),
            summary("😀", SkillScope::User, "/s/emoji/SKILL.md"),
        ];
        let (tool, calls) = tool_with_body(skills, "正文");
        let context = ToolContext::new("test-session", ".");

        let missing = block_on(tool.execute(args(json!({"name": "missing"})), &context))
            .expect("unknown is tool result");
        assert!(missing.is_error);
        assert_eq!(
            missing.content,
            "Unknown skill: missing. Available skills: alpha, zeta, 😀, \u{ff00}"
        );
        assert!(calls.lock().unwrap().is_empty());

        let blank = block_on(tool.execute(args(json!({"name": "   "})), &context))
            .expect("blank is unknown result");
        assert!(blank.is_error);
        assert_eq!(
            blank.content,
            "Unknown skill: . Available skills: alpha, zeta, 😀, \u{ff00}"
        );

        let (empty_tool, _) = tool_with_body(Vec::new(), "正文");
        let empty = block_on(empty_tool.execute(args(json!({"name": "missing"})), &context))
            .expect("empty list is unknown result");
        assert!(empty.is_error);
        assert_eq!(
            empty.content,
            "Unknown skill: missing. Available skills: (none)"
        );
    }

    #[test]
    fn xml_escapes_name_attribute_and_handles_base_directory_edges() {
        let weird = summary("a\"'&<>", SkillScope::User, "/skills/weird/SKILL.md");
        let (tool, _) = tool_with_body(vec![weird], "正文");
        let context = ToolContext::new("test-session", ".");
        let result = block_on(tool.execute(args(json!({"name": "a\"'&<>"})), &context))
            .expect("weird name loads");
        assert!(
            result
                .content
                .starts_with("<skill_content name=\"a&quot;&apos;&amp;&lt;&gt;\">\n正文\n")
        );

        assert_eq!(base_directory(Path::new("SKILL.md")), ".");
        assert_eq!(
            base_directory(Path::new("/skills/greet/SKILL.md")),
            "/skills/greet"
        );
        #[cfg(windows)]
        assert_eq!(
            base_directory(Path::new(r"C:\Users\me\.moros\skills\greet\SKILL.md")),
            "C:/Users/me/.moros/skills/greet"
        );
    }
}
