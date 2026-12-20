//! `skill` 工具的公开契约集成测试。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use moros_core::tools::{
    SkillScope, SkillSummary, SkillTool, Tool, ToolContext, ToolError, ToolResource,
};

const SKILL_DESCRIPTION: &str = "Load a skill's full instructions by name. Use it when a skill listed in the Skills section matches the task; call it before following that skill's workflow. The name must match the list exactly.";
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
fn metadata_schema_and_parse_contract() {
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
    let raw = args(json!({"name": " greet ", "extra": 1}));
    assert!(!tool.is_concurrency_safe(&raw));
    assert!(tool.paths(&raw).is_empty());
    assert!(tool.command(&raw).is_none());
    assert_eq!(
        serde_json::to_string(&Value::Object(tool.parse_arguments(&raw).unwrap())).unwrap(),
        r#"{"name":" greet "}"#
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"name": " "})))
            .expect("whitespace passes schema"),
        args(json!({"name": " "}))
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({}))).unwrap_err(),
        "name: Invalid input: expected string, received undefined"
    );
    assert_eq!(
        tool.parse_arguments(&args(json!({"name": ""})))
            .unwrap_err(),
        "name: Too small: expected string to have >=1 characters"
    );
}

#[test]
fn execute_loads_trimmed_skill_with_envelope_and_project_priority() {
    let user = summary(
        "shared",
        SkillScope::User,
        "/home/u/.moros/skills/shared/SKILL.md",
    );
    let project = summary(
        "shared",
        SkillScope::Project,
        "/repo/.moros/skills/shared/SKILL.md",
    );
    let greet = summary(
        "greet",
        SkillScope::User,
        "/home/u/.moros/skills/greet/SKILL.md",
    );
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);
    let tool = SkillTool::new(vec![user, project, greet], move |skill: SkillSummary| {
        let recorded = Arc::clone(&recorded);
        async move {
            tokio::task::yield_now().await;
            let body = if skill.name == "shared" {
                "项目级正文"
            } else {
                "\n请用一句话问候。\n"
            };
            recorded.lock().unwrap().push(skill);
            Ok::<String, ToolError>(body.to_owned())
        }
    });
    let context = ToolContext::new("session-1", "/tmp/project");

    let shared = block_on(tool.execute(args(json!({"name": " shared "})), &context))
        .expect("project skill loads");
    assert_eq!(
        shared.content,
        "<skill_content name=\"shared\">\n项目级正文\nBase directory for this skill: /repo/.moros/skills/shared\nRelative paths in this skill are relative to this base directory.\n</skill_content>"
    );
    assert!(!shared.is_error);
    assert!(shared.changed_paths.is_empty());
    assert!(!shared.paused);
    assert!(shared.images.is_empty());

    let greet =
        block_on(tool.execute(args(json!({"name": "greet"})), &context)).expect("user skill loads");
    assert!(
        greet
            .content
            .starts_with("<skill_content name=\"greet\">\n")
    );
    assert!(greet.content.contains("\n请用一句话问候。\n"));
    assert!(
        greet
            .content
            .contains("Base directory for this skill: /home/u/.moros/skills/greet\n")
    );

    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].scope, SkillScope::Project);
    assert_eq!(
        calls[0].path,
        PathBuf::from("/repo/.moros/skills/shared/SKILL.md")
    );
    assert_eq!(calls[1].name, "greet");
}

#[test]
fn execute_unknown_and_reader_errors_are_layered_correctly() {
    let calls = Arc::new(Mutex::new(0usize));
    let recorded = Arc::clone(&calls);
    let tool = SkillTool::new(
        vec![
            summary("beta", SkillScope::User, "/s/beta/SKILL.md"),
            summary("alpha", SkillScope::User, "/s/alpha/SKILL.md"),
            summary("alpha", SkillScope::Project, "/p/alpha/SKILL.md"),
        ],
        move |skill: SkillSummary| {
            let recorded = Arc::clone(&recorded);
            async move {
                *recorded.lock().unwrap() += 1;
                if skill.name == "alpha" {
                    Err(ToolError::new("SKILL.md 超过 64 KB: alpha"))
                } else {
                    Ok("正文".to_owned())
                }
            }
        },
    );
    let context = ToolContext::new("session-1", ".");

    let missing = block_on(tool.execute(args(json!({"name": "missing"})), &context))
        .expect("unknown is tool result error");
    assert!(missing.is_error);
    assert_eq!(
        missing.content,
        "Unknown skill: missing. Available skills: alpha, beta"
    );
    assert_eq!(*calls.lock().unwrap(), 0);

    let blank = block_on(tool.execute(args(json!({"name": "  "})), &context))
        .expect("blank name resolves to unknown");
    assert!(blank.is_error);
    assert_eq!(
        blank.content,
        "Unknown skill: . Available skills: alpha, beta"
    );

    let error = block_on(tool.execute(args(json!({"name": "alpha"})), &context))
        .expect_err("reader error stays ToolError");
    assert_eq!(error.message, "SKILL.md 超过 64 KB: alpha");
    assert_eq!(*calls.lock().unwrap(), 1);

    let (empty_tool, _) = tool_with_body(Vec::new(), "正文");
    let empty = block_on(empty_tool.execute(args(json!({"name": "missing"})), &context))
        .expect("empty skill list yields unknown result");
    assert!(empty.is_error);
    assert_eq!(
        empty.content,
        "Unknown skill: missing. Available skills: (none)"
    );
}
