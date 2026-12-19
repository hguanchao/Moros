//! `config::model_ref` 行为测试（原 `model-ref.test.ts` 5 个用例全部平移并补边界）。

use std::collections::BTreeMap;

use moros_core::config::{ModelRef, parse_model_ref};
use serde_json::json;

fn providers() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([
        ("hiyo", "chat-completions"),
        ("openrouter", "chat-completions"),
    ])
}

#[test]
fn recognises_registered_provider_prefix() {
    let providers = providers();
    let parsed = parse_model_ref("hiyo/deepseek-v4.1-flash-1017", |name| {
        providers.contains_key(name)
    });
    assert_eq!(
        parsed,
        ModelRef {
            provider: Some("hiyo"),
            model: "deepseek-v4.1-flash-1017",
        }
    );
}

#[test]
fn omits_provider_when_only_model_id_is_given() {
    let providers = providers();
    let parsed = parse_model_ref("deepseek-v4.1-flash-1017", |name| {
        providers.contains_key(name)
    });
    assert_eq!(
        parsed,
        ModelRef {
            provider: None,
            model: "deepseek-v4.1-flash-1017",
        }
    );
}

#[test]
fn treats_unknown_prefix_as_part_of_model_id() {
    let providers = providers();
    let parsed = parse_model_ref("meta-llama/llama-3-70b", |name| {
        providers.contains_key(name)
    });
    assert_eq!(
        parsed,
        ModelRef {
            provider: None,
            model: "meta-llama/llama-3-70b",
        }
    );
}

#[test]
fn does_not_split_empty_prefix_or_suffix() {
    let providers = providers();
    for value in ["/model", "hiyo/"] {
        let parsed = parse_model_ref(value, |name| providers.contains_key(name));
        assert_eq!(
            parsed,
            ModelRef {
                provider: None,
                model: value,
            }
        );
    }
}

#[test]
fn trims_surrounding_whitespace() {
    let providers = providers();
    let parsed = parse_model_ref("  hiyo/deepseek-v4.1-flash-1017  ", |name| {
        providers.contains_key(name)
    });
    assert_eq!(
        parsed,
        ModelRef {
            provider: Some("hiyo"),
            model: "deepseek-v4.1-flash-1017",
        }
    );
}

#[test]
fn keeps_extra_slashes_in_model_id_after_registered_prefix() {
    let providers = providers();
    let parsed = parse_model_ref("hiyo/org/model", |name| providers.contains_key(name));
    assert_eq!(
        parsed,
        ModelRef {
            provider: Some("hiyo"),
            model: "org/model",
        }
    );
}

#[test]
fn provider_lookup_is_case_sensitive_and_handles_empty_input() {
    let providers = providers();
    let wrong_case = parse_model_ref("Hiyo/model", |name| providers.contains_key(name));
    assert_eq!(
        wrong_case,
        ModelRef {
            provider: None,
            model: "Hiyo/model",
        }
    );

    for value in ["", "   "] {
        assert_eq!(
            parse_model_ref(value, |name| providers.contains_key(name)),
            ModelRef {
                provider: None,
                model: "",
            }
        );
    }
}

#[test]
fn serializes_without_provider_when_absent() {
    let providers = providers();
    let with_provider = parse_model_ref("hiyo/model", |name| providers.contains_key(name));
    assert_eq!(
        serde_json::to_value(with_provider).unwrap(),
        json!({ "provider": "hiyo", "model": "model" })
    );

    let without_provider = parse_model_ref("model", |name| providers.contains_key(name));
    assert_eq!(
        serde_json::to_value(without_provider).unwrap(),
        json!({ "model": "model" })
    );
}
