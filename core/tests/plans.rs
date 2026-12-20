use std::fs;

use moros_core::events::{Event, EventRecord, ToolCallPayload};
use moros_core::plans::{
    PLANS_RELATIVE_DIRECTORY, PlanSubmission, latest_plan_submission, plan_implementation_prompt,
    plan_relative_path, plans_root, write_plan_document,
};
use serde_json::{Value, json};

fn tool_call(seq: u64, tool: &str, args: Value, tool_call_id: &str) -> EventRecord {
    EventRecord {
        seq,
        ts: "2026-12-20T00:00:00Z".to_owned(),
        corr: Some(tool_call_id.to_owned()),
        event: Event::ToolCall {
            payload: ToolCallPayload {
                tool: tool.to_owned(),
                args,
                tool_call_id: tool_call_id.to_owned(),
            },
        },
    }
}

#[test]
fn plan_relative_path_and_prompt_match_original_text() {
    assert_eq!(PLANS_RELATIVE_DIRECTORY, ".moros/plans");
    assert_eq!(
        plan_relative_path("test-plan-2"),
        ".moros/plans/test-plan-2.md"
    );
    assert_eq!(
        plan_implementation_prompt(".moros/plans/test-plan-2.md", "# Test Plan\n\n1. Do it"),
        "Implement this plan (saved to .moros/plans/test-plan-2.md):\n\n# Test Plan\n\n1. Do it\n\nRe-read the files you need before changing them."
    );
}

#[tokio::test]
async fn write_plan_document_creates_directory_and_normalizes_newline() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");

    let root = plans_root(&project);
    assert!(root.ends_with(std::path::Path::new(".moros").join("plans")));
    assert_eq!(plans_root(&project.join(".")), root);

    let path = write_plan_document(&project, "test-plan-2", "# Test Plan\n\n1. Do it")
        .await
        .unwrap();
    assert_eq!(path, root.join("test-plan-2.md"));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "# Test Plan\n\n1. Do it\n"
    );

    let overwritten = write_plan_document(&project, "test-plan-2", "# Revised\n")
        .await
        .unwrap();
    assert_eq!(overwritten, path);
    assert_eq!(fs::read_to_string(&path).unwrap(), "# Revised\n");

    write_plan_document(&project, "empty-plan", "")
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("empty-plan.md")).unwrap(),
        "\n"
    );
}

#[test]
fn latest_plan_submission_skips_old_history_and_invalid_entries() {
    let events = vec![
        tool_call(2, "plan", json!({"plan": "# Old"}), "old"),
        tool_call(4, "plan", json!({"plan": "# New"}), "new"),
    ];
    assert_eq!(
        latest_plan_submission(&events, 3),
        Some(PlanSubmission {
            text: "# New".to_owned(),
            tool_call_id: "new".to_owned(),
            seq: 4,
        })
    );
    assert_eq!(latest_plan_submission(&events, 4), None);
    assert_eq!(
        latest_plan_submission(&events, 0).map(|submission| submission.text),
        Some("# New".to_owned())
    );

    let invalid_newer = vec![
        tool_call(2, "plan", json!({"plan": "# Legacy"}), "legacy"),
        tool_call(3, "plan", json!({"plan": ""}), "empty"),
        tool_call(4, "plan", json!({}), "missing"),
        tool_call(5, "other", json!({"plan": "# Wrong tool"}), "other"),
        tool_call(6, "plan", json!("not-an-object"), "scalar"),
    ];
    assert_eq!(
        latest_plan_submission(&invalid_newer, 1),
        Some(PlanSubmission {
            text: "# Legacy".to_owned(),
            tool_call_id: "legacy".to_owned(),
            seq: 2,
        })
    );
    assert_eq!(latest_plan_submission(&invalid_newer, 2), None);

    let whitespace_extra = vec![tool_call(
        7,
        "plan",
        json!({"plan": " ", "extra": true}),
        "ws",
    )];
    assert_eq!(
        latest_plan_submission(&whitespace_extra, 0),
        Some(PlanSubmission {
            text: " ".to_owned(),
            tool_call_id: "ws".to_owned(),
            seq: 7,
        })
    );
    assert_eq!(latest_plan_submission(&[], 0), None);
}
