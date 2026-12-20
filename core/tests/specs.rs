use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use moros_core::events::{Event, EventRecord, ToolCallPayload};
use moros_core::specs::{
    SpecProgress, SpecStage, allocate_spec_slug, allocate_spec_slug_at, assert_spec_slug,
    ensure_spec_directory, infer_spec_progress, latest_spec_submission, next_spec_stage,
    spec_directory, spec_exists, spec_implementation_prompt, spec_relative_directory,
    spec_slug_from_goal, spec_stage_prompt, specs_root, write_spec_document,
};
use serde_json::{Value, json};

fn tool_call(seq: u64, tool: &str, args: Value) -> EventRecord {
    EventRecord {
        seq,
        ts: "2026-12-20T00:00:00Z".to_owned(),
        corr: None,
        event: Event::ToolCall {
            payload: ToolCallPayload {
                tool: tool.to_owned(),
                args,
                tool_call_id: format!("call-{seq}"),
            },
        },
    }
}

#[test]
fn slug_generation_and_validation_match_typescript_cases() {
    assert_eq!(
        spec_slug_from_goal("Fix the login flow: v2?"),
        "Fix-the-login-flow-v2"
    );
    assert_eq!(spec_slug_from_goal("  登录 流程 重构  "), "登录-流程-重构");
    assert_eq!(spec_slug_from_goal("***"), "");
    let long = "a".repeat(60);
    assert_eq!(spec_slug_from_goal(&long).chars().count(), 40);

    assert_eq!(assert_spec_slug(" 正常-名字 ").unwrap(), "正常-名字");
    assert_eq!(assert_spec_slug("").unwrap_err(), "Spec name is required");
    for invalid in ["..", "a/b", "a\\b"] {
        assert_eq!(
            assert_spec_slug(invalid).unwrap_err(),
            format!("Invalid spec name: {invalid}")
        );
    }
}

#[tokio::test]
async fn allocate_spec_slug_appends_numeric_suffixes() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let specs = specs_root(&project);
    fs::create_dir_all(specs.join("demo")).unwrap();
    fs::create_dir_all(specs.join("demo-2")).unwrap();

    assert_eq!(
        allocate_spec_slug(&project, "demo").await.unwrap(),
        "demo-3"
    );
    assert_eq!(
        allocate_spec_slug(&project, "新名字").await.unwrap(),
        "新名字"
    );
    assert!(!specs.join("新名字").exists());

    let first = allocate_spec_slug_at(&project, "***", UNIX_EPOCH)
        .await
        .unwrap();
    assert_eq!(first, "spec-19700101-000000");
    fs::create_dir_all(specs.join(&first)).unwrap();

    let second = allocate_spec_slug_at(&project, "***", UNIX_EPOCH)
        .await
        .unwrap();
    assert_eq!(second, "spec-19700101-000000-2");
}

#[tokio::test]
async fn spec_directory_contains_slug_and_rejects_escape() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let root = specs_root(&project);
    assert!(root.ends_with(Path::new(".moros").join("specs")));
    assert_eq!(spec_directory(&project, "demo").unwrap(), root.join("demo"));
    assert_eq!(spec_directory(&project, ".").unwrap(), root);
    assert_eq!(spec_relative_directory("demo"), ".moros/specs/demo");

    assert_eq!(
        spec_directory(&project, "../escape").unwrap_err(),
        "Invalid spec slug: ../escape"
    );
    assert_eq!(
        spec_exists(&project, "../escape").await.unwrap_err(),
        "Invalid spec slug: ../escape"
    );
}

#[tokio::test]
async fn infer_spec_progress_and_write_document_round_trip() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");

    assert!(!spec_exists(&project, "demo").await.unwrap());
    assert_eq!(
        infer_spec_progress(&project, "demo").await.unwrap(),
        SpecProgress::Requirements
    );

    ensure_spec_directory(&project, "demo").await.unwrap();
    ensure_spec_directory(&project, "demo").await.unwrap();
    assert!(spec_exists(&project, "demo").await.unwrap());

    let requirements_path =
        write_spec_document(&project, "demo", SpecStage::Requirements, "# Requirements")
            .await
            .unwrap();
    assert_eq!(
        fs::read_to_string(&requirements_path).unwrap(),
        "# Requirements\n"
    );
    assert_eq!(
        infer_spec_progress(&project, "demo").await.unwrap(),
        SpecProgress::Design
    );

    let design_path = write_spec_document(&project, "demo", SpecStage::Design, "# Design\n")
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&design_path).unwrap(), "# Design\n");
    assert_eq!(
        infer_spec_progress(&project, "demo").await.unwrap(),
        SpecProgress::Tasks
    );

    let tasks_path = write_spec_document(&project, "demo", SpecStage::Tasks, "")
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&tasks_path).unwrap(), "\n");
    assert_eq!(
        infer_spec_progress(&project, "demo").await.unwrap(),
        SpecProgress::Implementation
    );

    write_spec_document(&project, "demo", SpecStage::Design, "# Design v2")
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&design_path).unwrap(), "# Design v2\n");
}

#[test]
fn latest_spec_submission_uses_latest_valid_submission_for_stage() {
    let events = vec![
        tool_call(
            1,
            "spec",
            json!({"stage": "requirements", "content": "first"}),
        ),
        tool_call(
            2,
            "plan",
            json!({"stage": "requirements", "content": "wrong tool"}),
        ),
        tool_call(3, "spec", json!({"stage": "design", "content": "d"})),
        tool_call(
            4,
            "spec",
            json!({"stage": "requirements", "content": "second"}),
        ),
        tool_call(5, "spec", json!({"stage": "requirements"})),
        tool_call(6, "spec", json!({"stage": "requirements", "content": ""})),
        tool_call(7, "spec", json!("not-an-object")),
    ];

    assert_eq!(
        latest_spec_submission(&events, SpecStage::Requirements),
        Some("second".to_owned())
    );
    assert_eq!(
        latest_spec_submission(&events, SpecStage::Design),
        Some("d".to_owned())
    );
    assert_eq!(latest_spec_submission(&events, SpecStage::Tasks), None);

    let with_extra = vec![
        tool_call(
            1,
            "spec",
            json!({"stage": "requirements", "content": "old"}),
        ),
        tool_call(2, "spec", json!({"stage": "requirements"})),
        tool_call(
            3,
            "spec",
            json!({"stage": "requirements", "content": "new", "extra": true}),
        ),
    ];
    assert_eq!(
        latest_spec_submission(&with_extra, SpecStage::Requirements),
        Some("new".to_owned())
    );
    assert_eq!(latest_spec_submission(&[], SpecStage::Requirements), None);
}

#[test]
fn stage_progression_and_prompts_match_original_text() {
    assert_eq!(
        next_spec_stage(SpecStage::Requirements),
        Some(SpecStage::Design)
    );
    assert_eq!(next_spec_stage(SpecStage::Design), Some(SpecStage::Tasks));
    assert_eq!(next_spec_stage(SpecStage::Tasks), None);

    assert_eq!(
        spec_stage_prompt("demo", SpecStage::Requirements),
        "Spec \"demo\": resume at the requirements stage (directory .moros/specs/demo/). Explore the workspace as needed, then submit the requirements document with the spec tool (stage \"requirements\"): the goal, scope in and out, and numbered requirements with acceptance criteria."
    );
    assert_eq!(
        spec_stage_prompt("demo", SpecStage::Design),
        "Spec \"demo\": the requirements are approved and saved to .moros/specs/demo/requirements.md. Read them first, then produce the design document: the technical approach, interfaces and data changes, a file-level change plan, risks, and the test strategy. Submit it with the spec tool (stage \"design\")."
    );
    assert_eq!(
        spec_stage_prompt("demo", SpecStage::Tasks),
        "Spec \"demo\": the design is approved and saved to .moros/specs/demo/design.md. Read it first, then produce the task list: ordered, independently verifiable implementation tasks; each states what to change, where, and how to verify it. Submit it with the spec tool (stage \"tasks\")."
    );
    assert_eq!(
        spec_implementation_prompt("demo"),
        "Spec \"demo\" is approved; the documents are at .moros/specs/demo/. Read requirements.md, design.md, and tasks.md, then implement the spec: follow tasks.md in order, keep the task list updated with the todo tool (exactly one item in_progress at a time), re-read files before changing them, and verify each task before marking it done."
    );
}
