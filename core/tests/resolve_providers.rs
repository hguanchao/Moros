use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use moros_core::config::{
    AppConfig, ModelInputType, ProviderApi, ProviderResolutionOptions, ProviderResolveError,
    ProvidersFile, SecretError, fallback_api_key, is_local_endpoint, parse_config,
    parse_providers_file, resolve_active_provider,
};

fn env_map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

fn active_config(provider: Option<&str>, model: Option<&str>) -> AppConfig {
    let mut config = parse_config(&json!({})).unwrap().config;
    config.provider = provider.map(str::to_string);
    config.model = model.map(str::to_string);
    config
}

fn basic_model() -> Value {
    json!({
        "id": "m",
        "maxTokens": 4096,
        "reasoning": false,
        "input": ["text"]
    })
}

fn provider_json(
    api: &str,
    base_url: &str,
    api_key: &str,
    headers: Option<Value>,
    models: Value,
) -> Value {
    let mut provider = json!({
        "api": api,
        "baseUrl": base_url,
        "apiKey": api_key,
        "models": models
    });
    if let Some(headers) = headers {
        provider["headers"] = headers;
    }
    provider
}

fn fixture(provider: Value) -> ProvidersFile {
    parse_providers_file(&json!({ "providers": { "p": provider } }))
        .unwrap()
        .providers
}

fn header_fixture(headers: Value) -> ProvidersFile {
    fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "",
        Some(headers),
        json!([basic_model()]),
    ))
}

#[tokio::test]
async fn returns_none_when_provider_or_model_is_missing_or_empty() {
    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "key",
        None,
        json!([basic_model()]),
    ));
    let cases = [
        (None, None),
        (None, Some("m")),
        (Some("p"), None),
        (Some(""), Some("m")),
        (Some("p"), Some("")),
        (Some(""), Some("")),
    ];
    for (provider, model) in cases {
        let config = active_config(provider, model);
        let result =
            resolve_active_provider(&config, &providers, &ProviderResolutionOptions::default())
                .await
                .unwrap();
        assert_eq!(result, None, "{provider:?}/{model:?}");
    }
}

#[tokio::test]
async fn errors_for_unknown_provider_or_model_in_ts_order() {
    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "key",
        None,
        json!([basic_model()]),
    ));
    let env = env_map(&[]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };

    let missing_provider = active_config(Some("missing"), Some("m"));
    let error = resolve_active_provider(&missing_provider, &providers, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::UnknownProvider("missing".to_string())
    );
    assert_eq!(error.to_string(), "Unknown provider configured: missing");

    let missing_model = active_config(Some("p"), Some("none"));
    let error = resolve_active_provider(&missing_model, &providers, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::UnknownModel {
            provider: "p".to_string(),
            model: "none".to_string(),
        }
    );
    assert_eq!(error.to_string(), "Unknown model configured: p/none");

    // provider 缺失时先报 provider，不再检查 model。
    let both_missing = active_config(Some("missing"), Some("none"));
    let error = resolve_active_provider(&both_missing, &providers, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::UnknownProvider("missing".to_string())
    );
}

#[tokio::test]
async fn resolves_plaintext_provider_headers_model_and_camel_case_contract() {
    let env = env_map(&[("HEADER_SECRET", "header-secret")]);
    let providers = fixture(json!({
        "api": "responses",
        "baseUrl": "https://api.example.com/v1",
        "apiKey": "literal-key",
        "headers": { "X-Test": "${HEADER_SECRET}", "X-Note": "plain" },
        "timeoutMs": 45000,
        "models": [{
            "id": "vision",
            "name": "Vision",
            "contextWindow": 128000,
            "maxTokens": 8192,
            "reasoning": true,
            "input": ["text", "image"]
        }]
    }));
    let config = active_config(Some("p"), Some("vision"));
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let resolved = resolve_active_provider(&config, &providers, &options)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(resolved.name, "p");
    assert_eq!(resolved.api, ProviderApi::Responses);
    assert_eq!(resolved.base_url, "https://api.example.com/v1");
    assert_eq!(resolved.api_key, "literal-key");
    assert_eq!(
        resolved.headers,
        BTreeMap::from([
            ("X-Note".to_string(), "plain".to_string()),
            ("X-Test".to_string(), "header-secret".to_string()),
        ])
    );
    assert_eq!(resolved.timeout_ms, 45000);
    assert_eq!(resolved.model_id, "vision");
    assert_eq!(resolved.max_tokens, 8192);
    assert_eq!(resolved.context_window, 128000);
    assert!(resolved.reasoning);
    assert_eq!(
        resolved.input,
        vec![ModelInputType::Text, ModelInputType::Image]
    );

    let value = serde_json::to_value(&resolved).unwrap();
    let keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "name",
            "api",
            "baseUrl",
            "apiKey",
            "headers",
            "timeoutMs",
            "modelId",
            "maxTokens",
            "contextWindow",
            "reasoning",
            "input",
        ]
    );
    assert_eq!(
        value,
        json!({
            "name": "p",
            "api": "responses",
            "baseUrl": "https://api.example.com/v1",
            "apiKey": "literal-key",
            "headers": { "X-Note": "plain", "X-Test": "header-secret" },
            "timeoutMs": 45000,
            "modelId": "vision",
            "maxTokens": 8192,
            "contextWindow": 128000,
            "reasoning": true,
            "input": ["text", "image"]
        })
    );
}

#[tokio::test]
async fn uses_defaults_for_timeout_context_window_headers_and_input() {
    let env = env_map(&[]);
    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "key",
        None,
        json!([{ "id": "plain", "maxTokens": 100, "reasoning": false }]),
    ));
    let config = active_config(Some("p"), Some("plain"));
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let resolved = resolve_active_provider(&config, &providers, &options)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(resolved.timeout_ms, 120000);
    assert_eq!(resolved.context_window, 0);
    assert!(resolved.headers.is_empty());
    assert_eq!(resolved.input, vec![ModelInputType::Text]);
    assert_eq!(serde_json::to_value(&resolved.headers).unwrap(), json!({}));
}

#[tokio::test]
async fn resolves_env_and_command_secrets_for_key_and_headers() {
    let env = env_map(&[("API_KEY", "env-key"), ("HEADER_SECRET", "header-secret")]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let config = active_config(Some("p"), Some("m"));

    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "${API_KEY}",
        Some(json!({
            "X-Test": "${HEADER_SECRET}",
            "X-Literal": "plain",
            "X-Command": "!echo command-header"
        })),
        json!([basic_model()]),
    ));
    let resolved = resolve_active_provider(&config, &providers, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "env-key");
    assert_eq!(
        resolved.headers,
        BTreeMap::from([
            ("X-Command".to_string(), "command-header".to_string()),
            ("X-Literal".to_string(), "plain".to_string()),
            ("X-Test".to_string(), "header-secret".to_string()),
        ])
    );

    let command_key_providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "!echo command-key",
        None,
        json!([basic_model()]),
    ));
    let resolved = resolve_active_provider(&config, &command_key_providers, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "command-key");
}

#[test]
fn classifies_local_endpoints_and_rejects_invalid_url() {
    let cases = [
        ("http://localhost", true),
        ("http://LOCALHOST:11434/v1", true),
        ("http://api.localhost/v1", true),
        ("http://localhost./v1", false),
        ("http://foo.localhost./v1", false),
        ("http://127.0.0.1:8080/v1", true),
        ("http://127.0.0.2/v1", false),
        ("http://[::1]:8080/v1", true),
        ("http://[0:0:0:0:0:0:0:1]:8080/v1", true),
        ("http://localhost.evil.com", false),
        ("http://217.0.0.1/v1", false),
        ("file://localhost/tmp", false),
        ("file:///tmp", false),
    ];
    for (url, expected) in cases {
        assert_eq!(is_local_endpoint(url).unwrap(), expected, "{url}");
    }

    let error = is_local_endpoint("not a url").unwrap_err();
    assert_eq!(error, ProviderResolveError::InvalidBaseUrl);
    assert_eq!(error.to_string(), "Invalid URL");
}

#[tokio::test]
async fn local_endpoints_allow_empty_api_key_without_credential_header() {
    let urls = [
        "http://localhost:11434/v1",
        "http://LOCALHOST:11434/v1",
        "http://api.localhost/v1",
        "http://127.0.0.1:8080/v1",
        "http://[::1]:8080/v1",
        "http://[0:0:0:0:0:0:0:1]:8080/v1",
    ];
    let env = env_map(&[]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let config = active_config(Some("p"), Some("m"));
    for url in urls {
        let providers = fixture(provider_json(
            "chat-completions",
            url,
            "",
            None,
            json!([basic_model()]),
        ));
        let resolved = resolve_active_provider(&config, &providers, &options)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resolved.api_key, "");
        assert_eq!(resolved.base_url, url);
        assert!(resolved.headers.is_empty());
    }
}

#[tokio::test]
async fn remote_endpoints_without_key_or_credential_headers_error() {
    let env = env_map(&[]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let config = active_config(Some("p"), Some("m"));
    let rejected_headers = [
        None,
        Some(json!({ "X-Note": "1" })),
        Some(json!({ "secret": "x" })),
        Some(json!({ "password": "x" })),
        Some(json!({ "cookie": "x" })),
        Some(json!({ "Authorization": "" })),
        Some(json!({ "apiXXkey": "x" })),
        Some(json!({ "api\nkey": "x" })),
    ];
    for headers in rejected_headers {
        let providers = fixture(provider_json(
            "chat-completions",
            "https://api.example.com/v1",
            "",
            headers.clone(),
            json!([basic_model()]),
        ));
        let error = resolve_active_provider(&config, &providers, &options)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ProviderResolveError::NoApiKey {
                provider: "p".to_string()
            },
            "{headers:?}"
        );
        assert_eq!(error.to_string(), "Provider p has no API key configured");
    }
}

#[tokio::test]
async fn credential_headers_bypass_missing_key_with_exact_ts_pattern() {
    let env = env_map(&[]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let config = active_config(Some("p"), Some("m"));
    let accepted_names = [
        "Authorization",
        "x-authorization",
        "apiKey",
        "X-Api-Key",
        "api_key",
        "api-key",
        "apiXkey",
        "api key",
        "apikey",
        "token",
        "my-token",
    ];
    for name in accepted_names {
        let mut object = Map::new();
        object.insert(name.to_string(), json!("v"));
        let providers = header_fixture(Value::Object(object));
        let resolved = resolve_active_provider(&config, &providers, &options)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resolved.api_key, "");
        assert_eq!(resolved.headers.get(name).map(String::as_str), Some("v"));
    }

    // 空白值长度为 1，仍算凭据类 header。
    let whitespace = header_fixture(json!({ "Authorization": " " }));
    let resolved = resolve_active_provider(&config, &whitespace, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        resolved.headers.get("Authorization").map(String::as_str),
        Some(" ")
    );

    // 原始占位符非空，先通过无密钥检查，解析 header 时才报缺失环境变量。
    let placeholder = header_fixture(json!({ "X-Api-Key": "${MISSING}" }));
    let error = resolve_active_provider(&config, &placeholder, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::Secret(SecretError::MissingEnv("MISSING".to_string()))
    );
    assert_eq!(
        error.to_string(),
        "Secret environment variable MISSING is not set"
    );
}

#[tokio::test]
async fn invalid_base_url_is_reported_before_credential_header_check() {
    let env = env_map(&[]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let config = active_config(Some("p"), Some("m"));

    let mut with_header = header_fixture(json!({ "X-Api-Key": "k" }));
    with_header.providers.get_mut("p").unwrap().base_url = "not a url".to_string();
    let error = resolve_active_provider(&config, &with_header, &options)
        .await
        .unwrap_err();
    assert_eq!(error, ProviderResolveError::InvalidBaseUrl);
    assert_eq!(error.to_string(), "Invalid URL");

    let mut without_header = header_fixture(json!({}));
    without_header.providers.get_mut("p").unwrap().base_url = "not a url".to_string();
    let error = resolve_active_provider(&config, &without_header, &options)
        .await
        .unwrap_err();
    assert_eq!(error, ProviderResolveError::InvalidBaseUrl);

    // 有 API Key 时不解析本地端点，非法 baseUrl 不在此阶段报错。
    let mut with_key = header_fixture(json!({}));
    let provider = with_key.providers.get_mut("p").unwrap();
    provider.base_url = "not a url".to_string();
    provider.api_key = "key".to_string();
    let resolved = resolve_active_provider(&config, &with_key, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "key");
    assert_eq!(resolved.base_url, "not a url");
}

#[test]
fn fallback_api_key_maps_protocols_and_keeps_nullish_google_semantics() {
    let all = env_map(&[
        ("ANTHROPIC_API_KEY", "anthropic-env"),
        ("GEMINI_API_KEY", "gemini-env"),
        ("GOOGLE_API_KEY", "google-env"),
        ("OPENAI_API_KEY", "openai-env"),
    ]);
    assert_eq!(
        fallback_api_key(ProviderApi::AnthropicMessages, &all),
        Some("anthropic-env".to_string())
    );
    assert_eq!(
        fallback_api_key(ProviderApi::GoogleGenerativeAi, &all),
        Some("gemini-env".to_string())
    );
    assert_eq!(
        fallback_api_key(ProviderApi::ChatCompletions, &all),
        Some("openai-env".to_string())
    );
    assert_eq!(
        fallback_api_key(ProviderApi::Responses, &all),
        Some("openai-env".to_string())
    );

    let google_only = env_map(&[("GOOGLE_API_KEY", "google-env")]);
    assert_eq!(
        fallback_api_key(ProviderApi::GoogleGenerativeAi, &google_only),
        Some("google-env".to_string())
    );

    // GEMINI_API_KEY 为空字符串时 ?? 不继续回退 GOOGLE_API_KEY。
    let empty_gemini = env_map(&[("GEMINI_API_KEY", ""), ("GOOGLE_API_KEY", "google-env")]);
    assert_eq!(
        fallback_api_key(ProviderApi::GoogleGenerativeAi, &empty_gemini),
        Some(String::new())
    );

    let empty = env_map(&[]);
    assert_eq!(
        fallback_api_key(ProviderApi::AnthropicMessages, &empty),
        None
    );
    assert_eq!(fallback_api_key(ProviderApi::Responses, &empty), None);
    assert_eq!(
        fallback_api_key(ProviderApi::GoogleGenerativeAi, &empty),
        None
    );
}

#[tokio::test]
async fn resolve_uses_protocol_fallback_env_and_preserves_google_empty_gemini_quirk() {
    let config = active_config(Some("p"), Some("m"));

    let env = env_map(&[
        ("ANTHROPIC_API_KEY", "anthropic-env"),
        ("OPENAI_API_KEY", "openai-env"),
        ("GEMINI_API_KEY", ""),
        ("GOOGLE_API_KEY", "google-env"),
    ]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };

    let anthropic = fixture(provider_json(
        "anthropic-messages",
        "https://api.example.com/v1",
        "",
        None,
        json!([basic_model()]),
    ));
    let resolved = resolve_active_provider(&config, &anthropic, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "anthropic-env");

    let responses = fixture(provider_json(
        "responses",
        "https://api.example.com/v1",
        "",
        None,
        json!([basic_model()]),
    ));
    let resolved = resolve_active_provider(&config, &responses, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "openai-env");

    // GEMINI_API_KEY 存在但为空串时得到空密钥，远端无 header 直接报无 API Key。
    let google = fixture(provider_json(
        "google-generative-ai",
        "https://generativelanguage.googleapis.com/v1beta",
        "",
        None,
        json!([basic_model()]),
    ));
    let error = resolve_active_provider(&config, &google, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::NoApiKey {
            provider: "p".to_string()
        }
    );

    let google_env = env_map(&[("GOOGLE_API_KEY", "google-env")]);
    let google_options = ProviderResolutionOptions {
        env: Some(&google_env),
        cancel: None,
    };
    let resolved = resolve_active_provider(&config, &google, &google_options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "google-env");

    let explicit = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "explicit",
        None,
        json!([basic_model()]),
    ));
    let resolved = resolve_active_provider(&config, &explicit, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "explicit");
}

#[tokio::test]
async fn whitespace_api_key_is_truthy_and_preserved_without_trimming() {
    let env = env_map(&[]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let config = active_config(Some("p"), Some("m"));
    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "  ",
        None,
        json!([basic_model()]),
    ));
    let resolved = resolve_active_provider(&config, &providers, &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.api_key, "  ");
}

#[tokio::test]
async fn header_secret_errors_propagate_after_no_key_check() {
    let env = env_map(&[]);
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: None,
    };
    let config = active_config(Some("p"), Some("m"));

    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "api-key",
        Some(json!({ "X-Note": "${MISSING}" })),
        json!([basic_model()]),
    ));
    let error = resolve_active_provider(&config, &providers, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::Secret(SecretError::MissingEnv("MISSING".to_string()))
    );
    assert_eq!(
        error.to_string(),
        "Secret environment variable MISSING is not set"
    );

    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "api-key",
        Some(json!({ "X-Note": "!" })),
        json!([basic_model()]),
    ));
    let error = resolve_active_provider(&config, &providers, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::Secret(SecretError::EmptyCommand)
    );
    assert_eq!(error.to_string(), "Secret command is empty");
}

#[tokio::test]
async fn cancel_token_stops_header_command_resolution() {
    let env = env_map(&[]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let options = ProviderResolutionOptions {
        env: Some(&env),
        cancel: Some(&cancel),
    };
    let config = active_config(Some("p"), Some("m"));
    let providers = fixture(provider_json(
        "chat-completions",
        "https://api.example.com/v1",
        "api-key",
        Some(json!({ "X-Note": "!echo never" })),
        json!([basic_model()]),
    ));
    let error = resolve_active_provider(&config, &providers, &options)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderResolveError::Secret(SecretError::CommandFailed)
    );
}
