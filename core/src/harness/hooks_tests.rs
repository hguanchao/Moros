use std::sync::Mutex;

use serde_json::json;

use super::*;

fn warning_sink() -> (HookWarningCallback, Arc<Mutex<Vec<String>>>) {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let callback: HookWarningCallback = Arc::new(move |message| {
        sink.lock().unwrap().push(message);
    });
    (callback, warnings)
}

#[test]
fn defaults_and_serialization_follow_contract() {
    let empty = parse_hooks_file("{}").unwrap();
    assert!(empty.enabled);
    for event in HOOK_EVENT_NAMES {
        assert!(empty.hooks.handlers_for(event).is_empty());
    }
    assert_eq!(
        serde_json::to_value(&empty).unwrap(),
        json!({"enabled": true, "hooks": {}})
    );

    let raw = r#"{
        "hooks": {
            "UserPromptSubmit": [{"command": "echo context"}],
            "PreToolUse": [{
                "command": "guard",
                "matcher": "bash,write",
                "timeoutMs": 5000
            }],
            "SessionEnd": [{"command": "audit"}]
        }
    }"#;
    let parsed = parse_hooks_file(raw).unwrap();
    assert!(parsed.enabled);
    assert_eq!(
        parsed.hooks.handlers_for(HookEventName::UserPromptSubmit),
        &[HookHandlerConfig {
            command: "echo context".to_owned(),
            matcher: None,
            timeout_ms: None,
        }]
    );
    assert_eq!(
        parsed.hooks.handlers_for(HookEventName::PreToolUse),
        &[HookHandlerConfig {
            command: "guard".to_owned(),
            matcher: Some("bash,write".to_owned()),
            timeout_ms: Some(5000),
        }]
    );
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        json!({
            "enabled": true,
            "hooks": {
                "UserPromptSubmit": [{"command": "echo context"}],
                "PreToolUse": [{
                    "command": "guard",
                    "matcher": "bash,write",
                    "timeoutMs": 5000
                }],
                "SessionEnd": [{"command": "audit"}]
            }
        })
    );
}

#[test]
fn rejects_unknown_fields_and_wrong_types() {
    let cases = [
        ("[]", "expected hooks config to be a JSON object"),
        ("{\"extra\":1}", "unknown field"),
        ("{\"enabled\":null}", "invalid type"),
        ("{\"hooks\":null}", "expected hooks to be a JSON object"),
        ("{\"hooks\":[]}", "expected hooks to be a JSON object"),
        ("{\"hooks\":{\"Bogus\":[]}}", "unknown field"),
        ("{\"hooks\":{\"PreToolUse\":{}}}", "expected a JSON array"),
        ("{\"hooks\":{\"PreToolUse\":null}}", "expected a JSON array"),
        ("{\"hooks\":{\"PreToolUse\":[\"x\"]}}", "JSON object"),
        (
            "{\"hooks\":{\"PreToolUse\":[{}]}}",
            "missing field `command`",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"\"}]}}",
            "command must not be empty",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":1}]}}",
            "invalid type",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"extra\":1}]}}",
            "unknown field",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"matcher\":null}]}}",
            "invalid type",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"matcher\":1}]}}",
            "invalid type",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":null}]}}",
            "invalid type",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":99}]}}",
            "timeoutMs must be between 100 and 600000",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":600001}]}}",
            "timeoutMs must be between 100 and 600000",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":100.5}]}}",
            "invalid type",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":-1}]}}",
            "expected u64",
        ),
        (
            "{\"hooks\":{\"PreToolUse\":[{\"command\":\"x\",\"timeoutMs\":\"100\"}]}}",
            "invalid type",
        ),
    ];
    for (raw, expected) in cases {
        let error = parse_hooks_file(raw).unwrap_err().to_string();
        assert!(
            error.contains(expected),
            "raw={raw} error={error} expected={expected}"
        );
    }
    let invalid_json = parse_hooks_file("{bad").unwrap_err().to_string();
    assert!(!invalid_json.is_empty());
}

#[test]
fn accepts_timeout_bounds_and_disabled_file() {
    let raw = r#"{
        "enabled": false,
        "hooks": {
            "SessionStart": [{"command": "a", "timeoutMs": 100}],
            "Stop": [{"command": "b", "timeoutMs": 600000}],
            "PostToolUse": []
        }
    }"#;
    let parsed = parse_hooks_file(raw).unwrap();
    assert!(!parsed.enabled);
    assert_eq!(
        parsed.hooks.session_start.as_ref().unwrap()[0].timeout_ms,
        Some(100)
    );
    assert_eq!(
        parsed.hooks.stop.as_ref().unwrap()[0].timeout_ms,
        Some(600000)
    );
    assert_eq!(parsed.hooks.post_tool_use.as_deref(), Some(&[][..]));
    assert!(parsed.hooks.pre_tool_use.is_none());
}

#[test]
fn hook_file_paths_resolve_project_root_only() {
    let home = Path::new("relative-home");
    let project = Path::new("relative-project");
    let paths = hook_file_paths(home, project);
    assert_eq!(paths[0], PathBuf::from("relative-home/.moros/hooks.json"));
    let resolved = std::path::absolute(project).unwrap();
    assert_eq!(paths[1], resolved.join(".moros").join("hooks.json"));
}

#[test]
fn matches_hook_uses_trimmed_comma_separated_exact_names() {
    assert!(matches_hook(None, None));
    assert!(matches_hook(Some(""), None));
    assert!(matches_hook(Some("  \t"), None));
    assert!(matches_hook(Some(" * "), None));
    assert!(!matches_hook(Some("bash"), None));
    assert!(!matches_hook(Some("bash,edit"), None));
    assert!(matches_hook(Some("bash"), Some("bash")));
    assert!(!matches_hook(Some("bash"), Some("Bash")));
    assert!(matches_hook(Some("bash, edit"), Some("edit")));
    assert!(matches_hook(Some("bash,*"), Some("write")));
    assert!(matches_hook(Some("bash,*"), Some("anything")));
    assert!(!matches_hook(Some("bash|edit"), Some("bash")));
    assert!(!matches_hook(Some("bash.*"), Some("bash")));
}

#[test]
fn parse_hook_output_handles_json_decisions() {
    let (warn, warnings) = warning_sink();
    assert_eq!(
        parse_hook_output(
            " \n\t{\"decision\":\"allow\",\"reason\":\"ok\",\"additionalContext\":\" ctx \",\"extra\":1}\n",
            HookEventName::PermissionRequest,
            Some(&warn),
        ),
        Some(HookDecision {
            decision: Some(HookDecisionKind::Allow),
            reason: Some("ok".to_owned()),
            additional_context: Some(" ctx ".to_owned()),
        })
    );
    assert!(warnings.lock().unwrap().is_empty());

    assert_eq!(
        parse_hook_output("{}", HookEventName::PreToolUse, Some(&warn)),
        Some(HookDecision::default())
    );
    assert_eq!(
        parse_hook_output(
            "{\"decision\":\"deny\"}",
            HookEventName::PreToolUse,
            Some(&warn)
        ),
        Some(HookDecision {
            decision: Some(HookDecisionKind::Deny),
            reason: None,
            additional_context: None,
        })
    );
    assert_eq!(
        parse_hook_output(
            "{\"additionalContext\":\"\"}",
            HookEventName::Stop,
            Some(&warn)
        ),
        Some(HookDecision {
            decision: None,
            reason: None,
            additional_context: Some(String::new()),
        })
    );
    assert!(warnings.lock().unwrap().is_empty());
}

#[test]
fn parse_hook_output_warns_and_ignores_invalid_json_or_decision() {
    let (warn, warnings) = warning_sink();
    assert_eq!(
        parse_hook_output("   ", HookEventName::PreToolUse, Some(&warn)),
        None
    );
    assert_eq!(
        parse_hook_output(" \u{feff} ", HookEventName::PreToolUse, Some(&warn)),
        None
    );
    assert_eq!(
        parse_hook_output("{bad", HookEventName::PreToolUse, Some(&warn)),
        None
    );
    assert_eq!(
        warnings.lock().unwrap().as_slice(),
        &["PreToolUse hook returned invalid JSON"]
    );
    warnings.lock().unwrap().clear();

    for raw in [
        "{\"decision\":\"ask\"}",
        "{\"decision\":\"block\"}",
        "{\"decision\":null}",
        "{\"decision\":true}",
        "{\"reason\":1}",
        "{\"reason\":null}",
        "{\"additionalContext\":{}}",
        "{\"additionalContext\":null}",
    ] {
        assert_eq!(
            parse_hook_output(raw, HookEventName::PostToolUse, Some(&warn)),
            None,
            "raw={raw}"
        );
    }
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 8);
    assert!(
        warnings
            .iter()
            .all(|message| message == "PostToolUse hook returned invalid decision JSON")
    );
}

#[test]
fn parse_hook_output_plain_text_only_on_context_events() {
    let (warn, warnings) = warning_sink();
    for event in [
        HookEventName::SessionStart,
        HookEventName::UserPromptSubmit,
        HookEventName::Stop,
    ] {
        assert_eq!(
            parse_hook_output("  \u{feff}plain context \n", event, Some(&warn)),
            Some(HookDecision {
                decision: None,
                reason: None,
                additional_context: Some("plain context".to_owned()),
            })
        );
    }
    for event in [
        HookEventName::PermissionRequest,
        HookEventName::PreToolUse,
        HookEventName::PostToolUse,
        HookEventName::SessionEnd,
    ] {
        assert_eq!(parse_hook_output("plain text", event, Some(&warn)), None);
        assert_eq!(parse_hook_output("[1,2]", event, Some(&warn)), None);
    }
    assert_eq!(
        parse_hook_output("[1,2]", HookEventName::Stop, Some(&warn)),
        Some(HookDecision {
            decision: None,
            reason: None,
            additional_context: Some("[1,2]".to_owned()),
        })
    );
    assert!(warnings.lock().unwrap().is_empty());
}

#[test]
fn trigger_input_fills_cwd_and_timestamp_defaults() {
    let trigger = HookTriggerInput {
        session_id: "s1".to_owned(),
        project_root: PathBuf::from("/tmp/project"),
        cwd: None,
        timestamp: None,
        prompt: Some("hello".to_owned()),
        tool: None,
        tool_input: None,
        tool_result: None,
        is_error: None,
        reason: None,
        final_text: None,
    };
    let input = trigger.into_input(HookEventName::UserPromptSubmit, "2026-12-20T00:00:00.000Z");
    assert_eq!(input.cwd, PathBuf::from("/tmp/project"));
    assert_eq!(input.timestamp, "2026-12-20T00:00:00.000Z");
    assert_eq!(input.prompt.as_deref(), Some("hello"));

    let trigger = HookTriggerInput {
        session_id: "s2".to_owned(),
        project_root: PathBuf::from("/tmp/project"),
        cwd: Some(PathBuf::from("/tmp/other")),
        timestamp: Some("fixed".to_owned()),
        prompt: None,
        tool: Some("bash".to_owned()),
        tool_input: Some(json!({"command": "ls"})),
        tool_result: None,
        is_error: Some(false),
        reason: None,
        final_text: None,
    };
    let input = trigger.into_input(HookEventName::PreToolUse, "ignored");
    assert_eq!(input.cwd, PathBuf::from("/tmp/other"));
    assert_eq!(input.timestamp, "fixed");
    assert_eq!(input.tool.as_deref(), Some("bash"));
    assert_eq!(input.tool_input, Some(json!({"command": "ls"})));
    assert_eq!(input.is_error, Some(false));
}

#[tokio::test]
async fn read_limited_caps_capture_and_drains_rest() {
    let data = vec![b'x'; HOOK_OUTPUT_LIMIT + 100];
    let captured = read_limited(Some(std::io::Cursor::new(data))).await;
    assert_eq!(captured.len(), HOOK_OUTPUT_LIMIT);
    assert!(captured.iter().all(|byte| *byte == b'x'));

    let none: Option<std::io::Cursor<Vec<u8>>> = None;
    assert!(read_limited(none).await.is_empty());
}

#[test]
fn input_json_uses_camel_case_and_omits_absent_fields() {
    let mut input = HookInput::new(
        HookEventName::PreToolUse,
        "sess-1",
        "/tmp/project",
        "/tmp/project/sub",
        "2026-12-20T00:00:00.000Z",
    );
    input.tool = Some("bash".to_owned());
    input.tool_input = Some(json!({"command": "ls"}));
    input.is_error = Some(false);
    let value = serde_json::to_value(&input).unwrap();
    assert_eq!(value["sessionId"], "sess-1");
    assert_eq!(value["projectRoot"], "/tmp/project");
    assert_eq!(value["toolInput"]["command"], "ls");
    assert_eq!(value["isError"], false);
    assert!(value.get("prompt").is_none());
    assert!(value.get("reason").is_none());
    assert!(value.get("finalText").is_none());
}
