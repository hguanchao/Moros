use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use moros_core::config::{
    DiscoverModelsError, DiscoverModelsRequest, DiscoverProviderModelsInput,
    DiscoverProviderModelsOptions, DiscoveredModel, ModelInputType, ModelReasoningEffort,
    ProviderApi, discover_provider_models,
};

struct CapturedRequest {
    path: String,
    headers: HashMap<String, String>,
}

struct MockReply {
    status: u16,
    body: Vec<u8>,
    delay: Option<Duration>,
}

impl MockReply {
    fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
            delay: None,
        }
    }

    fn delayed(status: u16, body: impl Into<Vec<u8>>, delay: Duration) -> Self {
        Self {
            status,
            body: body.into(),
            delay: Some(delay),
        }
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "Status",
    }
}

fn serve_many(replies: Vec<MockReply>) -> (String, JoinHandle<Vec<CapturedRequest>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let base_url = format!("http://{address}");
    let handle = thread::spawn(move || {
        let mut captured = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 2048];
            loop {
                let read = stream.read(&mut buffer).unwrap_or(0);
                if read == 0 {
                    break;
                }
                raw.extend_from_slice(&buffer[..read]);
                if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&raw);
            let mut lines = text.split("\r\n");
            let path = lines
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("")
                .to_string();
            let mut headers = HashMap::new();
            for line in lines {
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                }
            }
            captured.push(CapturedRequest { path, headers });

            if let Some(delay) = reply.delay {
                thread::sleep(delay);
            }
            let reason = reason_phrase(reply.status);
            let head = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply.status,
                reason,
                reply.body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&reply.body);
            let _ = stream.flush();
        }
        captured
    });
    (base_url, handle)
}

fn serve_once(status: u16, body: impl Into<Vec<u8>>) -> (String, JoinHandle<Vec<CapturedRequest>>) {
    serve_many(vec![MockReply::new(status, body)])
}

fn input(api: ProviderApi, base_url: &str, api_key: &str) -> DiscoverProviderModelsInput {
    DiscoverProviderModelsInput {
        api,
        base_url: base_url.to_string(),
        api_key: api_key.to_string(),
        timeout_ms: None,
    }
}

#[tokio::test]
async fn discovers_models_with_bearer_auth_env_secret_and_url_normalization() {
    let (root, handle) = serve_once(
        200,
        json!({
            "data": [
                {
                    "id": "  gpt-4o  ",
                    "name": "GPT-4o",
                    "context_window": 128_000,
                    "max_output_tokens": 16_384,
                    "reasoning": true
                },
                { "id": "gpt-4o" },
                { "id": "o3", "modalities": { "input": ["text", "image/jpeg"] } }
            ]
        })
        .to_string(),
    );
    let mut env = HashMap::new();
    env.insert("TEST_KEY".to_string(), "env-secret".to_string());
    let options = DiscoverProviderModelsOptions {
        env: Some(&env),
        cancel: None,
    };
    let models = discover_provider_models(
        &input(
            ProviderApi::ChatCompletions,
            &format!("{root}/v1///?foo=1#frag"),
            "  ${TEST_KEY}  ",
        ),
        &options,
    )
    .await
    .unwrap();

    let requests = handle.join().unwrap();
    assert_eq!(requests[0].path, "/v1/models");
    assert_eq!(
        requests[0].headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some("Bearer env-secret")
    );
    assert!(!requests[0].headers.contains_key("x-api-key"));
    assert_eq!(
        serde_json::to_value(&models).unwrap(),
        json!([
            {
                "id": "gpt-4o",
                "name": "GPT-4o",
                "contextWindow": 128_000,
                "maxTokens": 16_384,
                "reasoning": true
            },
            { "id": "o3", "input": ["text", "image"] }
        ])
    );
}

#[tokio::test]
async fn parses_capabilities_aliases_and_quirks_matching_ts_oracle() {
    let payload = json!({
        "models": [
            "  str-model  ",
            "",
            42,
            { "id": "gpt-4o", "name": "GPT-4o", "reasoning": true },
            {
                "id": "null-id",
                "model": null,
                "name": "fallback-name",
                "inputTokenLimit": 0,
                "context_window": 128_000,
                "context_length": 64_000
            },
            {
                "id": "float-ints",
                "context_length": 1_000_000.0,
                "max_output_tokens": 1_000_000.0,
                "context_window": 0.5
            },
            {
                "id": "modalities",
                "modalities": {
                    "input": ["IMAGE/jpeg", "text/plain", "image/png", "pdf", "font/woff2", "video/mp4", "application/pdf"]
                }
            },
            {
                "id": "efforts",
                "reasoning": "true",
                "reasoning_levels": ["high", "off", "low", "bogus", "high"],
                "supported_reasoning_levels": [
                    { "effort": "max" },
                    { "effort": "off" },
                    "medium",
                    { "effort": "minimal" },
                    { "effort": "xhigh" }
                ]
            },
            { "id": "dup" },
            { "id": "  dup  " },
            { "model": "model-only", "displayName": "Display", "display_name": "Other" },
            { "model": "display-null", "displayName": null, "display_name": "Snake", "name": "Name" },
            { "model": "name-eq", "name": "name-eq" },
            { "model": "name-space", "name": " name-space " }
        ]
    });
    let (root, _handle) = serve_once(200, payload.to_string());
    let models = discover_provider_models(
        &input(ProviderApi::Responses, &format!("{root}/v1"), "r-key"),
        &DiscoverProviderModelsOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(&models).unwrap(),
        json!([
            { "id": "str-model" },
            { "id": "gpt-4o", "name": "GPT-4o", "reasoning": true },
            { "id": "null-id", "name": "fallback-name" },
            { "id": "float-ints", "maxTokens": 1_000_000 },
            { "id": "modalities", "input": ["text", "image", "video", "pdf"] },
            { "id": "efforts", "reasoningEfforts": ["minimal", "low", "high", "xhigh", "max"] },
            { "id": "dup" },
            { "id": "model-only", "name": "Display" },
            { "id": "display-null", "name": "Snake" },
            { "id": "name-eq" },
            { "id": "name-space", "name": "name-space" }
        ])
    );
}

#[tokio::test]
async fn google_api_normalizes_base_url_paths_and_uses_goog_header() {
    let (root, handle) = serve_many(vec![
        MockReply::new(200, r#"{"models":[{"id":"gemini"}]}"#),
        MockReply::new(200, r#"{"models":[{"id":"gemini"}]}"#),
        MockReply::new(200, r#"{"models":[{"id":"gemini"}]}"#),
        MockReply::new(200, r#"{"models":[{"id":"gemini"}]}"#),
        MockReply::new(200, r#"{"models":[{"id":"gemini"}]}"#),
    ]);
    let bases = [
        (format!("{root}/"), "/v1beta/models"),
        (format!("{root}/v1beta/models/"), "/v1beta/models"),
        (format!("{root}/models"), "/v1beta/models"),
        (format!("{root}/v1/?x=1#f"), "/v1/models"),
        (format!("{root}/a%2Fb/"), "/a%2Fb/v1beta/models"),
    ];
    for (base_url, _) in &bases {
        let models = discover_provider_models(
            &input(ProviderApi::GoogleGenerativeAi, base_url, "g-key"),
            &DiscoverProviderModelsOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(models[0].id, "models/gemini");
    }

    let requests = handle.join().unwrap();
    for (request, (_, expected_path)) in requests.iter().zip(&bases) {
        assert_eq!(request.path, *expected_path);
        assert_eq!(
            request.headers.get("x-goog-api-key").map(String::as_str),
            Some("g-key")
        );
        assert_eq!(
            request.headers.get("accept").map(String::as_str),
            Some("application/json")
        );
        assert!(!request.headers.contains_key("authorization"));
        assert!(!request.headers.contains_key("anthropic-version"));
    }
}

#[tokio::test]
async fn google_api_normalizes_object_ids_but_not_string_candidates() {
    let (root, _handle) = serve_once(
        200,
        json!({
            "models": [
                "gemini-string",
                { "id": "gemini-object", "name": "gemini-object" },
                { "id": "models/gemini-prefixed", "displayName": "Prefixed" }
            ]
        })
        .to_string(),
    );
    let models = discover_provider_models(
        &input(ProviderApi::GoogleGenerativeAi, &root, "g-key"),
        &DiscoverProviderModelsOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(&models).unwrap(),
        json!([
            { "id": "gemini-string" },
            { "id": "models/gemini-object" },
            { "id": "models/gemini-prefixed", "name": "Prefixed" }
        ])
    );
}

#[tokio::test]
async fn anthropic_api_uses_api_key_and_version_headers_with_data_shape() {
    let (root, handle) = serve_once(
        200,
        json!({
            "data": [
                { "id": "claude-x", "display_name": "Claude X" },
                { "id": "claude-y", "reasoning": true }
            ]
        })
        .to_string(),
    );
    let models = discover_provider_models(
        &input(ProviderApi::AnthropicMessages, &root, "a-key"),
        &DiscoverProviderModelsOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(&models).unwrap(),
        json!([
            { "id": "claude-x", "name": "Claude X" },
            { "id": "claude-y", "reasoning": true }
        ])
    );

    let requests = handle.join().unwrap();
    assert_eq!(requests[0].path, "/models");
    assert_eq!(
        requests[0].headers.get("x-api-key").map(String::as_str),
        Some("a-key")
    );
    assert_eq!(
        requests[0]
            .headers
            .get("anthropic-version")
            .map(String::as_str),
        Some("2023-06-01")
    );
    assert_eq!(
        requests[0].headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert!(!requests[0].headers.contains_key("authorization"));
    assert!(!requests[0].headers.contains_key("x-goog-api-key"));
}

#[tokio::test]
async fn validates_base_url_and_api_key_with_ts_error_precedence() {
    let options = DiscoverProviderModelsOptions::default();

    let error = discover_provider_models(
        &input(ProviderApi::ChatCompletions, "not a url", "  "),
        &options,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::InvalidBaseUrl));
    assert_eq!(error.to_string(), "请填写有效的 Base URL");

    let error = discover_provider_models(
        &input(ProviderApi::ChatCompletions, "ftp://example.com", ""),
        &options,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        DiscoverModelsError::UnsupportedBaseUrlScheme
    ));
    assert_eq!(error.to_string(), "Base URL 必须是 HTTP 或 HTTPS 地址");

    let error = discover_provider_models(
        &input(ProviderApi::ChatCompletions, "https://example.com", "  "),
        &options,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::MissingApiKey));
    assert_eq!(error.to_string(), "请先填写 API Key");

    let empty_env = HashMap::new();
    let env_options = DiscoverProviderModelsOptions {
        env: Some(&empty_env),
        cancel: None,
    };
    let error = discover_provider_models(
        &input(
            ProviderApi::ChatCompletions,
            "https://example.com",
            " ${NOPE} ",
        ),
        &env_options,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::Secret(_)));
    assert_eq!(
        error.to_string(),
        "Secret environment variable NOPE is not set"
    );

    let error = discover_provider_models(
        &input(ProviderApi::ChatCompletions, "https://example.com", " ! "),
        &options,
    )
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "Secret command is empty");
}

#[tokio::test]
async fn supports_bare_array_and_models_array_but_rejects_models_object() {
    let (root, _handle) = serve_many(vec![
        MockReply::new(200, r#"[{"id":"bare"}]"#),
        MockReply::new(200, r#"{"models":["alpha",{"model":"beta"}]}"#),
        MockReply::new(200, r#"{"models":{"data":[{"id":"nested"}]}}"#),
        MockReply::new(200, r#"{"data":[],"models":[{"id":"ignored"}]}"#),
    ]);
    let options = DiscoverProviderModelsOptions::default();
    let base = format!("{root}/v1");

    let bare = discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&bare).unwrap(),
        json!([{ "id": "bare" }])
    );

    let models =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap();
    assert_eq!(
        serde_json::to_value(&models).unwrap(),
        json!([{ "id": "alpha" }, { "id": "beta" }])
    );

    let error =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::NoModels));
    assert_eq!(error.to_string(), "供应商未返回可用模型");

    let error =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap_err();
    assert_eq!(error.to_string(), "供应商未返回可用模型");
}

#[tokio::test]
async fn invalid_json_maps_to_invalid_json_error() {
    let (root, _handle) = serve_many(vec![
        MockReply::new(200, "not json"),
        MockReply::new(200, ""),
        MockReply::new(200, "{}"),
    ]);
    let options = DiscoverProviderModelsOptions::default();
    for _ in 0..2 {
        let error = discover_provider_models(
            &input(ProviderApi::ChatCompletions, &format!("{root}/v1"), "k"),
            &options,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, DiscoverModelsError::InvalidJson));
        assert_eq!(error.to_string(), "模型列表响应不是有效 JSON");
    }
    let error = discover_provider_models(
        &input(ProviderApi::ChatCompletions, &format!("{root}/v1"), "k"),
        &options,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::NoModels));
}

#[tokio::test]
async fn http_error_extracts_error_message_or_falls_back_to_trimmed_text() {
    let (root, _handle) = serve_many(vec![
        MockReply::new(401, r#"{"error":{"message":"Invalid API key"}}"#),
        MockReply::new(400, r#"{"message":"  top  "}"#),
        MockReply::new(500, ""),
        MockReply::new(502, "  raw plain error  "),
        MockReply::new(403, r#"{"error":"Forbidden key"}"#),
    ]);
    let options = DiscoverProviderModelsOptions::default();
    let base = format!("{root}/v1");

    let error =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap_err();
    assert!(matches!(
        error,
        DiscoverModelsError::HttpStatus { status: 401, .. }
    ));
    assert_eq!(
        error.to_string(),
        "获取模型失败（HTTP 401）：Invalid API key"
    );
    match error {
        DiscoverModelsError::HttpStatus { status, detail } => {
            assert_eq!(status, 401);
            assert_eq!(detail, "Invalid API key");
        }
        _ => unreachable!(),
    }

    let error =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap_err();
    assert_eq!(error.to_string(), "获取模型失败（HTTP 400）：  top  ");

    let error =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap_err();
    assert_eq!(error.to_string(), "获取模型失败（HTTP 500）");

    let error =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap_err();
    assert_eq!(
        error.to_string(),
        "获取模型失败（HTTP 502）：raw plain error"
    );

    let error =
        discover_provider_models(&input(ProviderApi::ChatCompletions, &base, "k"), &options)
            .await
            .unwrap_err();
    assert_eq!(error.to_string(), "获取模型失败（HTTP 403）：Forbidden key");
}

#[tokio::test]
async fn http_error_truncates_detail_to_300_utf16_units() {
    let long_detail = "错".repeat(301);
    let (root, _handle) = serve_once(502, long_detail);
    let error = discover_provider_models(
        &input(ProviderApi::ChatCompletions, &format!("{root}/v1"), "k"),
        &DiscoverProviderModelsOptions::default(),
    )
    .await
    .unwrap_err();
    let expected_detail = format!("{}…", "错".repeat(299));
    assert_eq!(expected_detail.encode_utf16().count(), 300);
    assert_eq!(
        error.to_string(),
        format!("获取模型失败（HTTP 502）：{expected_detail}")
    );
}

#[tokio::test]
async fn timeout_returns_timeout_message_and_aborts_request() {
    let (root, _handle) = serve_many(vec![MockReply::delayed(
        200,
        r#"{"data":[{"id":"slow"}]}"#,
        Duration::from_millis(400),
    )]);
    let mut request_input = input(ProviderApi::ChatCompletions, &format!("{root}/v1"), "k");
    request_input.timeout_ms = Some(40);
    let started = Instant::now();
    let error = discover_provider_models(&request_input, &DiscoverProviderModelsOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::Timeout));
    assert_eq!(error.to_string(), "获取模型超时，请检查网络或 Base URL");
    assert!(started.elapsed() < Duration::from_millis(300));
}

#[tokio::test]
async fn cancellation_returns_aborted_error() {
    let (root, _handle) = serve_many(vec![MockReply::delayed(
        200,
        r#"{"data":[{"id":"slow"}]}"#,
        Duration::from_millis(400),
    )]);
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        trigger.cancel();
    });
    let mut request_input = input(ProviderApi::ChatCompletions, &format!("{root}/v1"), "k");
    request_input.timeout_ms = Some(5_000);
    let options = DiscoverProviderModelsOptions {
        env: None,
        cancel: Some(&cancel),
    };
    let started = Instant::now();
    let error = discover_provider_models(&request_input, &options)
        .await
        .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::Aborted));
    assert_eq!(error.to_string(), "Model discovery aborted");
    assert!(started.elapsed() < Duration::from_millis(300));
}

#[tokio::test]
async fn connection_failure_surfaces_request_error_with_source() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let error = discover_provider_models(
        &input(
            ProviderApi::ChatCompletions,
            &format!("http://{address}/v1"),
            "k",
        ),
        &DiscoverProviderModelsOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, DiscoverModelsError::Request(_)));
    assert!(!error.to_string().is_empty());
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn request_and_discovered_model_json_contract_matches_camel_case() {
    let request = DiscoverModelsRequest {
        api: ProviderApi::ChatCompletions,
        base_url: "https://api.example.com/v1".to_string(),
        api_key: Some("${KEY}".to_string()),
        provider_name: Some("fixture".to_string()),
        timeout_ms: Some(20_000),
    };
    assert_eq!(
        serde_json::to_string(&request).unwrap(),
        r#"{"api":"chat-completions","baseUrl":"https://api.example.com/v1","apiKey":"${KEY}","providerName":"fixture","timeoutMs":20000}"#
    );
    let minimal = DiscoverModelsRequest {
        api: ProviderApi::GoogleGenerativeAi,
        base_url: "https://g.example".to_string(),
        api_key: None,
        provider_name: None,
        timeout_ms: None,
    };
    assert_eq!(
        serde_json::to_string(&minimal).unwrap(),
        r#"{"api":"google-generative-ai","baseUrl":"https://g.example"}"#
    );

    let model = DiscoveredModel {
        id: "gpt-4o".to_string(),
        name: Some("GPT-4o".to_string()),
        context_window: Some(128_000),
        max_tokens: Some(16_384),
        input: Some(vec![ModelInputType::Text, ModelInputType::Image]),
        reasoning: Some(true),
        reasoning_efforts: Some(vec![ModelReasoningEffort::Low, ModelReasoningEffort::High]),
    };
    assert_eq!(
        serde_json::to_string(&model).unwrap(),
        r#"{"id":"gpt-4o","name":"GPT-4o","contextWindow":128000,"maxTokens":16384,"input":["text","image"],"reasoning":true,"reasoningEfforts":["low","high"]}"#
    );
    let parsed: Value = serde_json::from_str(r#"{"id":"bare"}"#).unwrap();
    let bare: DiscoveredModel = serde_json::from_value(parsed).unwrap();
    assert_eq!(bare.id, "bare");
    assert!(bare.name.is_none());
    assert!(bare.reasoning_efforts.is_none());
}
