use std::collections::BTreeMap;

use moros_core::llm::{ClientIdentity, client_identity_user_agent, request_client_headers};
use serde_json::json;

const PRESETS: [(ClientIdentity, &str); 6] = [
    (ClientIdentity::Default, ""),
    (
        ClientIdentity::Codex,
        "codex_cli_rs/0.177.1 (Mac OS 26.3.1; arm64) iTerm.app/3.6.9",
    ),
    (
        ClientIdentity::ClaudeCode,
        "claude-cli/2.1.321 (external, cli)",
    ),
    (ClientIdentity::Opencode, "opencode/1.19.6"),
    (ClientIdentity::Zcode, "ZCode/4.2.0"),
    (
        ClientIdentity::Antigravity,
        "antigravity/hub/2.40.0 (aidev_client; os_type=darwin; arch=arm64; cl=1042482837)",
    ),
];

fn headers(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect()
}

#[test]
fn client_identity_user_agents_match_fixed_presets() {
    for (identity, expected) in PRESETS {
        assert_eq!(
            client_identity_user_agent(identity),
            expected,
            "unexpected user agent for {identity:?}"
        );
    }
}

#[test]
fn default_identity_preserves_provider_headers_or_omits_empty() {
    assert_eq!(
        request_client_headers(&BTreeMap::new(), ClientIdentity::Default),
        None
    );

    let provider = headers(&[
        ("authorization", "Bearer secret"),
        ("user-agent", "custom-agent/1.0"),
        ("X-Test", "yes"),
    ]);
    let result = request_client_headers(&provider, ClientIdentity::Default).expect("headers");
    assert_eq!(result, provider);
}

#[test]
fn preset_identity_replaces_user_agent_case_insensitively_without_mutating_input() {
    let provider = headers(&[
        ("user-agent", "old-lower/1.0"),
        ("USER-AGENT", "old-upper/2.0"),
        ("User-Agent", "old-title/3.0"),
        ("authorization", "Bearer secret"),
        ("X-Test", "yes"),
    ]);
    let original = provider.clone();

    let result =
        request_client_headers(&provider, ClientIdentity::Codex).expect("preset should set UA");

    assert_eq!(provider, original, "provider headers must not be mutated");
    assert_eq!(result.len(), 3);
    assert_eq!(
        result.get("User-Agent").map(String::as_str),
        Some("codex_cli_rs/0.177.1 (Mac OS 26.3.1; arm64) iTerm.app/3.6.9")
    );
    assert_eq!(
        result.get("authorization").map(String::as_str),
        Some("Bearer secret")
    );
    assert_eq!(result.get("X-Test").map(String::as_str), Some("yes"));
    assert_eq!(
        result
            .keys()
            .filter(|name| name.eq_ignore_ascii_case("user-agent"))
            .count(),
        1
    );
}

#[test]
fn every_preset_sets_user_agent_even_with_empty_provider_headers() {
    for (identity, expected) in PRESETS.into_iter().skip(1) {
        let result =
            request_client_headers(&BTreeMap::new(), identity).expect("preset should set UA");
        assert_eq!(result.len(), 1);
        assert_eq!(result.get("User-Agent").map(String::as_str), Some(expected));
    }
}

#[test]
fn every_preset_keeps_non_user_agent_headers() {
    let provider = headers(&[("user-agent", "configured"), ("X-Trace", "abc")]);
    for (identity, expected) in PRESETS.into_iter().skip(1) {
        let result = request_client_headers(&provider, identity).expect("preset should set UA");
        assert_eq!(result.len(), 2);
        assert_eq!(result.get("User-Agent").map(String::as_str), Some(expected));
        assert_eq!(result.get("X-Trace").map(String::as_str), Some("abc"));
        assert_eq!(
            result
                .keys()
                .filter(|name| name.eq_ignore_ascii_case("user-agent"))
                .count(),
            1
        );
    }
}

#[test]
fn client_identity_serde_matches_config_values() {
    let cases = [
        ("default", ClientIdentity::Default),
        ("codex", ClientIdentity::Codex),
        ("claude-code", ClientIdentity::ClaudeCode),
        ("opencode", ClientIdentity::Opencode),
        ("zcode", ClientIdentity::Zcode),
        ("antigravity", ClientIdentity::Antigravity),
    ];
    for (value, identity) in cases {
        assert_eq!(serde_json::to_value(identity).unwrap(), json!(value));
        assert_eq!(
            serde_json::from_value::<ClientIdentity>(json!(value)).unwrap(),
            identity
        );
    }
}
