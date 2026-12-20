use moros_core::events::Mode;
use moros_core::harness::{
    AccessDecision, PolicyId, PolicyOverlay, PolicyProfile, ResourceAccess, ToolRateLimit,
    create_policy,
};
use serde_json::json;

fn expected_rate_limit() -> ToolRateLimit {
    ToolRateLimit {
        max_consecutive_failures: 5,
    }
}

fn assert_read_only_overlay(profile: PolicyProfile, id: PolicyId) {
    assert_eq!(
        profile,
        PolicyProfile {
            id,
            sandbox_path_lock: true,
            access: ResourceAccess {
                read: AccessDecision::Allow,
                write: AccessDecision::Deny,
                shell: AccessDecision::Deny,
            },
            snapshot: false,
            breakpoint: false,
            tool_rate_limit: expected_rate_limit(),
        }
    );
}

#[test]
fn standard_profile_is_read_only_without_snapshot_or_breakpoint() {
    let profile = create_policy(Mode::Standard, false);
    assert_eq!(
        profile,
        PolicyProfile {
            id: PolicyId::Standard,
            sandbox_path_lock: true,
            access: ResourceAccess {
                read: AccessDecision::Allow,
                write: AccessDecision::Deny,
                shell: AccessDecision::Deny,
            },
            snapshot: false,
            breakpoint: false,
            tool_rate_limit: expected_rate_limit(),
        }
    );
    assert_eq!(profile, create_policy(Mode::Standard, PolicyOverlay::None));
}

#[test]
fn creator_profile_allows_write_requires_shell_approval_and_enables_snapshot_breakpoint() {
    let profile = create_policy(Mode::Creator, false);
    assert_eq!(
        profile,
        PolicyProfile {
            id: PolicyId::Creator,
            sandbox_path_lock: true,
            access: ResourceAccess {
                read: AccessDecision::Allow,
                write: AccessDecision::Allow,
                shell: AccessDecision::Approve,
            },
            snapshot: true,
            breakpoint: true,
            tool_rate_limit: expected_rate_limit(),
        }
    );
    assert_eq!(profile, create_policy(Mode::Creator, PolicyOverlay::None));
}

#[test]
fn plan_overlay_is_read_only_for_both_modes_and_does_not_rewrite_mode() {
    for mode in [Mode::Standard, Mode::Creator] {
        assert_read_only_overlay(create_policy(mode, true), PolicyId::Plan);
        assert_read_only_overlay(create_policy(mode, PolicyOverlay::Plan), PolicyId::Plan);
        assert_eq!(
            create_policy(mode, true),
            create_policy(mode, PolicyOverlay::Plan)
        );
    }
    // 叠加层是值返回，不改变调用方持有的会话模式；无叠加时仍按原模式取策略。
    let mode = Mode::Creator;
    assert_eq!(create_policy(mode, true).id, PolicyId::Plan);
    assert_eq!(create_policy(mode, false).id, PolicyId::Creator);
    assert_eq!(create_policy(Mode::Standard, false).id, PolicyId::Standard);
}

#[test]
fn spec_overlay_is_read_only_and_marks_spec_source() {
    for mode in [Mode::Standard, Mode::Creator] {
        let plan = create_policy(mode, PolicyOverlay::Plan);
        let spec = create_policy(mode, PolicyOverlay::Spec);
        assert_read_only_overlay(spec, PolicyId::Spec);
        assert_ne!(spec.id, plan.id);
        // 除来源 id 外与 plan 叠加层字段完全一致。
        assert_eq!(
            PolicyProfile {
                id: plan.id,
                ..spec
            },
            plan
        );
    }
}

#[test]
fn overlay_accepts_boolean_and_enum_conversions() {
    assert_eq!(PolicyOverlay::default(), PolicyOverlay::None);
    assert_eq!(PolicyOverlay::from(false), PolicyOverlay::None);
    assert_eq!(PolicyOverlay::from(true), PolicyOverlay::Plan);

    assert_eq!(
        create_policy(Mode::Creator, true),
        create_policy(Mode::Creator, PolicyOverlay::Plan)
    );
    assert_eq!(
        create_policy(Mode::Creator, false),
        create_policy(Mode::Creator, PolicyOverlay::None)
    );
    assert_eq!(
        create_policy(Mode::Standard, PolicyOverlay::default()),
        create_policy(Mode::Standard, false)
    );
}

#[test]
fn policy_ids_and_access_decisions_have_stable_string_forms() {
    let ids = [
        (PolicyId::Standard, "standard"),
        (PolicyId::Creator, "creator"),
        (PolicyId::Plan, "plan"),
        (PolicyId::Spec, "spec"),
    ];
    for (id, expected) in ids {
        assert_eq!(id.as_str(), expected);
        assert_eq!(id.to_string(), expected);
    }

    let decisions = [
        (AccessDecision::Allow, "allow"),
        (AccessDecision::Approve, "approve"),
        (AccessDecision::Deny, "deny"),
    ];
    for (decision, expected) in decisions {
        assert_eq!(serde_json::to_value(decision).unwrap(), json!(expected));
    }
}

#[test]
fn policy_profile_serializes_with_ts_field_names_and_round_trips() {
    let standard = create_policy(Mode::Standard, false);
    let creator = create_policy(Mode::Creator, false);
    let plan = create_policy(Mode::Creator, true);
    let spec = create_policy(Mode::Creator, PolicyOverlay::Spec);

    let standard_json = json!({
        "id": "standard",
        "sandboxPathLock": true,
        "access": { "read": "allow", "write": "deny", "shell": "deny" },
        "snapshot": false,
        "breakpoint": false,
        "toolRateLimit": { "maxConsecutiveFailures": 5 },
    });
    let creator_json = json!({
        "id": "creator",
        "sandboxPathLock": true,
        "access": { "read": "allow", "write": "allow", "shell": "approve" },
        "snapshot": true,
        "breakpoint": true,
        "toolRateLimit": { "maxConsecutiveFailures": 5 },
    });
    let plan_json = json!({
        "id": "plan",
        "sandboxPathLock": true,
        "access": { "read": "allow", "write": "deny", "shell": "deny" },
        "snapshot": false,
        "breakpoint": false,
        "toolRateLimit": { "maxConsecutiveFailures": 5 },
    });
    let spec_json = json!({
        "id": "spec",
        "sandboxPathLock": true,
        "access": { "read": "allow", "write": "deny", "shell": "deny" },
        "snapshot": false,
        "breakpoint": false,
        "toolRateLimit": { "maxConsecutiveFailures": 5 },
    });

    for (profile, expected) in [
        (standard, standard_json),
        (creator, creator_json),
        (plan, plan_json),
        (spec, spec_json),
    ] {
        let value = serde_json::to_value(profile).unwrap();
        assert_eq!(value, expected);
        let decoded: PolicyProfile = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, profile);
    }
}

#[test]
fn copied_policy_profile_remains_stable_across_calls() {
    let first = create_policy(Mode::Creator, false);
    let copy = first;
    let second = create_policy(Mode::Creator, false);
    assert_eq!(first, copy);
    assert_eq!(first, second);
    assert_eq!(create_policy(Mode::Creator, true).id, PolicyId::Plan);
    assert_eq!(second.id, PolicyId::Creator);
}
