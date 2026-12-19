use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use moros_core::config::model_catalog::metadata::{
    LookupCatalogOptions, MetadataFillable, ModelCatalog, ModelMetadata, RefreshCatalogOptions,
    apply_model_metadata, bundled_model_catalog, lookup_model_metadata, parse_catalog,
    refresh_model_catalog,
};
use moros_core::config::schema::{ModelInputType, ModelReasoningEffort};

fn clock(value: u64) -> Option<Arc<dyn Fn() -> u64 + Send + Sync>> {
    Some(Arc::new(move || value))
}

fn metadata(
    name: Option<&str>,
    context_window: Option<u64>,
    max_tokens: Option<u64>,
) -> ModelMetadata {
    ModelMetadata {
        name: name.map(str::to_string),
        context_window,
        max_tokens,
        ..Default::default()
    }
}

fn defaults() -> MetadataFillable {
    MetadataFillable {
        name: String::new(),
        context_window: String::new(),
        max_tokens: "8192".to_string(),
        input: vec![ModelInputType::Text],
        reasoning_efforts: Vec::new(),
    }
}

struct MockServer {
    url: String,
    count: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(status: u16, body: impl Into<Vec<u8>>, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let body = Arc::new(body.into());
        let count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_count = Arc::clone(&count);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        thread_count.fetch_add(1, Ordering::Relaxed);
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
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
                        if !delay.is_zero() {
                            thread::sleep(delay);
                        }
                        let _ = stream.write_all(&http_response(status, &body));
                        let _ = stream.flush();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://{address}/api.json"),
            count,
            stop,
            handle: Some(handle),
        }
    }

    fn finish(&mut self) -> usize {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.count.load(Ordering::Relaxed)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.finish();
    }
}

fn http_response(status: u16, body: &[u8]) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}

async fn wait_for_cache(path: &Path, ready: impl Fn(&Value) -> bool) -> Option<Value> {
    for _ in 0..200 {
        if let Ok(text) = tokio::fs::read_to_string(path).await
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && ready(&value)
        {
            return Some(value);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    None
}

#[test]
fn parse_catalog_normalizes_limits_modalities_and_efforts() {
    let catalog = parse_catalog(&json!({
        "anthropic": {
            "models": {
                "claude-x": {
                    "name": "  Claude X  ",
                    "limit": { "context": 200000, "output": 64000 },
                    "modalities": {
                        "input": ["video/mp4", "IMAGE/png", "text/plain", "application/pdf", "audio/wav"],
                        "output": ["text"]
                    },
                    "reasoning_options": [{ "type": "effort", "values": ["low", "high", "xhigh"] }]
                }
            }
        }
    }));

    let expected = ModelMetadata {
        name: Some("Claude X".to_string()),
        context_window: Some(200000),
        max_tokens: Some(64000),
        input: Some(vec![
            ModelInputType::Text,
            ModelInputType::Image,
            ModelInputType::Video,
            ModelInputType::Pdf,
        ]),
        reasoning_efforts: Some(vec![
            ModelReasoningEffort::Low,
            ModelReasoningEffort::High,
            ModelReasoningEffort::Xhigh,
        ]),
    };
    assert_eq!(catalog["claude-x"], expected);
    assert_eq!(
        serde_json::to_value(&catalog["claude-x"]).unwrap(),
        json!({
            "name": "Claude X",
            "contextWindow": 200000,
            "maxTokens": 64000,
            "input": ["text", "image", "video", "pdf"],
            "reasoningEfforts": ["low", "high", "xhigh"]
        })
    );
}

#[test]
fn parse_catalog_reasoning_fallbacks_and_edge_values() {
    let catalog = parse_catalog(&json!({
        "openai": {
            "models": {
                "gpt-x": { "name": "GPT X", "reasoning": true },
                "no-reasoning": { "reasoning": false },
                "effort-union": {
                    "reasoning": true,
                    "reasoning_options": [
                        { "type": "effort", "values": ["xhigh", "low", "HIGH", "bogus"] },
                        { "type": "budget", "values": ["max"] },
                        { "type": "effort", "values": ["max", "minimal", "low"] }
                    ]
                },
                "effort-invalid-fallback": {
                    "reasoning": true,
                    "reasoning_options": [{ "type": "effort", "values": ["bogus"] }]
                },
                "effort-explicit": {
                    "reasoning": false,
                    "reasoning_options": [{ "type": "effort", "values": ["max", "low"] }]
                },
                "non-positive": {
                    "limit": { "context": 0, "output": -1 },
                    "modalities": { "input": ["font/woff2"] }
                },
                "float-limits": {
                    "limit": { "context": 1000.0, "output": 64.5 },
                    "modalities": { "input": ["PDF", "text/plain", "pdf/x", "foo/pdf?x"] }
                },
                "invalid-limits": {
                    "name": "   ",
                    "limit": { "context": "100", "output": true },
                    "reasoning_options": "not-array"
                }
            }
        }
    }));

    assert_eq!(
        catalog["gpt-x"].reasoning_efforts,
        Some(vec![ModelReasoningEffort::Medium])
    );
    assert_eq!(catalog["no-reasoning"], ModelMetadata::default());
    assert_eq!(
        catalog["effort-union"].reasoning_efforts,
        Some(vec![
            ModelReasoningEffort::Minimal,
            ModelReasoningEffort::Low,
            ModelReasoningEffort::Xhigh,
            ModelReasoningEffort::Max,
        ])
    );
    assert_eq!(
        catalog["effort-invalid-fallback"].reasoning_efforts,
        Some(vec![ModelReasoningEffort::Medium])
    );
    assert_eq!(
        catalog["effort-explicit"].reasoning_efforts,
        Some(vec![ModelReasoningEffort::Low, ModelReasoningEffort::Max])
    );
    assert_eq!(catalog["non-positive"], ModelMetadata::default());
    assert_eq!(
        catalog["float-limits"],
        ModelMetadata {
            context_window: Some(1000),
            max_tokens: None,
            input: Some(vec![ModelInputType::Text, ModelInputType::Pdf]),
            ..Default::default()
        }
    );
    assert_eq!(catalog["invalid-limits"], ModelMetadata::default());
}

#[test]
fn parse_catalog_merges_duplicate_ids_field_by_field_in_first_seen_order() {
    let catalog = parse_catalog(&json!({
        "first": {
            "models": {
                "shared": { "name": "First", "limit": { "context": 100 } },
                "empty": {},
                "bad": 42,
                "": { "name": "skipped" }
            }
        },
        "not-a-provider": 42,
        "no-models": { "models": [] },
        "second": {
            "models": {
                "shared": {
                    "name": "Second",
                    "limit": { "context": 200, "output": 50 },
                    "modalities": { "input": ["text", "image/jpeg"] },
                    "reasoning": true
                },
                "empty": { "name": "Later" }
            }
        },
        "third": {
            "models": {
                "shared": { "name": "Third", "limit": { "context": 999, "output": 999 } }
            }
        }
    }));

    assert_eq!(
        catalog["shared"],
        ModelMetadata {
            name: Some("First".to_string()),
            context_window: Some(100),
            max_tokens: Some(50),
            input: Some(vec![ModelInputType::Text, ModelInputType::Image]),
            reasoning_efforts: Some(vec![ModelReasoningEffort::Medium]),
        }
    );
    assert_eq!(catalog["empty"], metadata(Some("Later"), None, None));
    assert!(!catalog.contains_key("bad"));
    assert!(!catalog.contains_key(""));
}

#[test]
fn parse_catalog_non_objects_and_empty_payloads_yield_empty_table() {
    for payload in [
        Value::Null,
        json!([]),
        json!("text"),
        json!(42),
        json!(true),
        json!({}),
        json!({ "provider": { "models": null } }),
    ] {
        assert!(parse_catalog(&payload).is_empty(), "payload: {payload}");
    }
}

#[test]
fn apply_model_metadata_only_fills_defaults_without_mutating_current() {
    let current = defaults();
    let metadata = ModelMetadata {
        name: Some("Filled Name".to_string()),
        context_window: Some(128000),
        max_tokens: Some(32000),
        input: Some(vec![ModelInputType::Text, ModelInputType::Image]),
        reasoning_efforts: Some(vec![ModelReasoningEffort::Low, ModelReasoningEffort::High]),
    };
    let filled = apply_model_metadata(&current, &defaults(), &metadata);
    assert_eq!(
        filled,
        MetadataFillable {
            name: "Filled Name".to_string(),
            context_window: "128000".to_string(),
            max_tokens: "32000".to_string(),
            input: vec![ModelInputType::Text, ModelInputType::Image],
            reasoning_efforts: vec![ModelReasoningEffort::Low, ModelReasoningEffort::High,],
        }
    );
    assert_eq!(current, defaults());
    assert_eq!(
        serde_json::to_value(&filled).unwrap(),
        json!({
            "name": "Filled Name",
            "contextWindow": "128000",
            "maxTokens": "32000",
            "input": ["text", "image"],
            "reasoningEfforts": ["low", "high"]
        })
    );
}

#[test]
fn apply_model_metadata_preserves_user_modified_fields_and_missing_metadata() {
    let metadata = ModelMetadata {
        name: Some("Filled Name".to_string()),
        context_window: Some(128000),
        max_tokens: Some(32000),
        input: Some(vec![ModelInputType::Text, ModelInputType::Image]),
        reasoning_efforts: Some(vec![ModelReasoningEffort::Low, ModelReasoningEffort::High]),
    };
    let modified = MetadataFillable {
        name: "My Name".to_string(),
        context_window: "999".to_string(),
        max_tokens: "1234".to_string(),
        input: vec![ModelInputType::Text, ModelInputType::Pdf],
        reasoning_efforts: vec![ModelReasoningEffort::Max],
    };
    assert_eq!(
        apply_model_metadata(&modified, &defaults(), &metadata),
        modified
    );

    let current = MetadataFillable {
        name: "Keep".to_string(),
        ..defaults()
    };
    let filled = apply_model_metadata(
        &current,
        &defaults(),
        &ModelMetadata {
            context_window: Some(64000),
            ..Default::default()
        },
    );
    assert_eq!(filled.name, "Keep");
    assert_eq!(filled.context_window, "64000");
    assert_eq!(filled.max_tokens, "8192");
    assert_eq!(filled.input, vec![ModelInputType::Text]);
    assert!(filled.reasoning_efforts.is_empty());
}

#[tokio::test]
async fn refresh_writes_normalized_catalog_and_cache_file() {
    let payload = json!({
        "x": { "models": { "m1": { "name": " M1 ", "limit": { "context": 10 } } } }
    });
    let mut server = MockServer::start(200, payload.to_string(), Duration::ZERO);
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("model-catalog.json");
    let options = RefreshCatalogOptions {
        cache_path: Some(cache_path.clone()),
        source_url: Some(server.url.clone()),
        timeout_ms: Some(2000),
        now: clock(1000),
    };

    assert!(refresh_model_catalog(&options).await);
    assert_eq!(server.finish(), 1);
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(
        written,
        json!({
            "fetchedAt": 1000,
            "catalog": { "m1": { "name": "M1", "contextWindow": 10 } }
        })
    );
}

#[tokio::test]
async fn refresh_without_cache_path_still_returns_true() {
    let payload = json!({ "x": { "models": { "m1": { "name": "M1" } } } });
    let mut server = MockServer::start(200, payload.to_string(), Duration::ZERO);
    let options = RefreshCatalogOptions {
        source_url: Some(server.url.clone()),
        timeout_ms: Some(2000),
        ..Default::default()
    };
    assert!(refresh_model_catalog(&options).await);
    assert_eq!(server.finish(), 1);
}

#[tokio::test]
async fn refresh_returns_false_on_http_failure_empty_catalog_and_invalid_json() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("cache.json");

    let mut server = MockServer::start(500, "{}", Duration::ZERO);
    let options = RefreshCatalogOptions {
        cache_path: Some(cache_path.clone()),
        source_url: Some(server.url.clone()),
        timeout_ms: Some(2000),
        now: clock(1),
    };
    assert!(!refresh_model_catalog(&options).await);
    assert_eq!(server.finish(), 1);

    let mut server = MockServer::start(200, "{}", Duration::ZERO);
    let options = RefreshCatalogOptions {
        source_url: Some(server.url.clone()),
        timeout_ms: Some(2000),
        ..Default::default()
    };
    assert!(!refresh_model_catalog(&options).await);
    assert_eq!(server.finish(), 1);

    let mut server = MockServer::start(200, "not json", Duration::ZERO);
    let options = RefreshCatalogOptions {
        source_url: Some(server.url.clone()),
        timeout_ms: Some(2000),
        ..Default::default()
    };
    assert!(!refresh_model_catalog(&options).await);
    assert_eq!(server.finish(), 1);

    let options = RefreshCatalogOptions {
        source_url: Some("not a url".to_string()),
        timeout_ms: Some(100),
        ..Default::default()
    };
    assert!(!refresh_model_catalog(&options).await);
    assert!(!cache_path.exists());
}

#[tokio::test]
async fn refresh_times_out_and_returns_false() {
    let payload = json!({ "x": { "models": { "m1": { "name": "M1" } } } }).to_string();
    let mut server = MockServer::start(200, payload, Duration::from_millis(300));
    let options = RefreshCatalogOptions {
        source_url: Some(server.url.clone()),
        timeout_ms: Some(50),
        ..Default::default()
    };
    let started = Instant::now();
    assert!(!refresh_model_catalog(&options).await);
    assert!(started.elapsed() < Duration::from_millis(250));
    assert_eq!(server.finish(), 1);
}

#[tokio::test]
async fn lookup_uses_injected_catalog_and_prefix_fallback() {
    let catalog = ModelCatalog::from([
        (
            "known".to_string(),
            metadata(Some("Known"), Some(100), None),
        ),
        (
            "deepseek-v4.1-flash".to_string(),
            metadata(Some("Flash"), Some(100), None),
        ),
        (
            "gateway/flash".to_string(),
            metadata(Some("Prefixed"), Some(1), None),
        ),
        ("flash".to_string(), metadata(Some("Bare"), Some(2), None)),
    ]);
    let options = LookupCatalogOptions {
        catalog: Some(&catalog),
        ..Default::default()
    };

    assert_eq!(
        lookup_model_metadata("known", &options).await,
        Some(metadata(Some("Known"), Some(100), None))
    );
    assert_eq!(lookup_model_metadata("missing", &options).await, None);
    assert_eq!(
        lookup_model_metadata("auto/deepseek-v4.1-flash", &options).await,
        Some(metadata(Some("Flash"), Some(100), None))
    );
    assert_eq!(
        lookup_model_metadata("gateway/flash", &options).await,
        Some(metadata(Some("Prefixed"), Some(1), None))
    );
    assert_eq!(
        lookup_model_metadata("auto/unique-prefixed-only", &options).await,
        None
    );
}

#[tokio::test]
async fn bundled_snapshot_loads_lazily_and_supports_default_lookup() {
    let snapshot = bundled_model_catalog();
    assert!(snapshot.len() > 1000);
    let entry = snapshot.get("glm-4.7").expect("snapshot entry");
    assert_eq!(entry.name.as_deref(), Some("GLM-4.7"));
    assert_eq!(entry.context_window, Some(202752));
    assert_eq!(entry.max_tokens, Some(16384));
    assert_eq!(entry.input, Some(vec![ModelInputType::Text]));
    assert_eq!(
        entry.reasoning_efforts,
        Some(vec![ModelReasoningEffort::Medium])
    );

    let options = LookupCatalogOptions::default();
    let result = lookup_model_metadata("glm-4.7", &options).await;
    assert_eq!(result.as_ref(), Some(entry));
}

#[tokio::test]
async fn fresh_cache_merges_fields_with_base_priority() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("catalog.json");
    std::fs::write(
        &cache_path,
        r#"{"fetchedAt":1000,"catalog":{"known":{"name":"Cached","maxTokens":42},"new-key":{"name":"Cached Only"}}}"#,
    )
    .unwrap();
    let catalog = ModelCatalog::from([(
        "known".to_string(),
        metadata(Some("Known"), Some(100), None),
    )]);
    let options = LookupCatalogOptions {
        catalog: Some(&catalog),
        cache_path: Some(cache_path),
        now: clock(2000),
        cache_ttl_ms: Some(5000),
        ..Default::default()
    };

    assert_eq!(
        lookup_model_metadata("known", &options).await,
        Some(metadata(Some("Known"), Some(100), Some(42)))
    );
    assert_eq!(
        lookup_model_metadata("new-key", &options).await,
        Some(metadata(Some("Cached Only"), None, None))
    );
}

#[tokio::test]
async fn stale_cache_falls_back_to_catalog_and_refreshes_in_background() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("catalog.json");
    std::fs::write(&cache_path, r#"{"fetchedAt":0,"catalog":{}}"#).unwrap();
    let payload = json!({
        "x": { "models": { "known": { "name": "Fresh" } } }
    })
    .to_string();
    let mut server = MockServer::start(200, payload, Duration::ZERO);
    let injected =
        ModelCatalog::from([("known".to_string(), metadata(Some("Snapshot"), None, None))]);
    let options = LookupCatalogOptions {
        catalog: Some(&injected),
        cache_path: Some(cache_path.clone()),
        source_url: Some(server.url.clone()),
        timeout_ms: Some(2000),
        now: clock(999_999),
        cache_ttl_ms: Some(1000),
    };

    let result = lookup_model_metadata("known", &options).await;
    assert_eq!(result, Some(metadata(Some("Snapshot"), None, None)));
    let written = wait_for_cache(&cache_path, |value| value["fetchedAt"] == json!(999_999))
        .await
        .expect("background refresh writes cache");
    assert_eq!(written["catalog"]["known"]["name"], "Fresh");
    assert_eq!(server.finish(), 1);
}

#[tokio::test]
async fn background_refresh_is_deduplicated_per_cache_path() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("missing-catalog.json");
    let payload = json!({
        "x": { "models": { "known": { "name": "Fresh" } } }
    })
    .to_string();
    let mut server = MockServer::start(200, payload, Duration::from_millis(120));
    let injected =
        ModelCatalog::from([("known".to_string(), metadata(Some("Snapshot"), None, None))]);
    let options = LookupCatalogOptions {
        catalog: Some(&injected),
        cache_path: Some(cache_path.clone()),
        source_url: Some(server.url.clone()),
        timeout_ms: Some(3000),
        now: clock(5000),
        cache_ttl_ms: Some(1000),
    };

    let (first, second) = tokio::join!(
        lookup_model_metadata("known", &options),
        lookup_model_metadata("known", &options)
    );
    assert_eq!(first, Some(metadata(Some("Snapshot"), None, None)));
    assert_eq!(second, first);
    let written = wait_for_cache(&cache_path, |value| value["fetchedAt"] == json!(5000))
        .await
        .expect("background refresh writes cache");
    assert_eq!(written["catalog"]["known"]["name"], "Fresh");
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(server.finish(), 1);
}

#[tokio::test]
async fn corrupt_or_invalid_cache_falls_back_silently() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = ModelCatalog::from([(
        "known".to_string(),
        metadata(Some("Known"), Some(100), None),
    )]);
    let contents = [
        "{ not json",
        r#"{"fetchedAt":"bad","catalog":{}}"#,
        r#"{"fetchedAt":1,"catalog":[]}"#,
        r#"{"fetchedAt":1,"catalog":{"known":42}}"#,
    ];
    for (index, content) in contents.into_iter().enumerate() {
        let cache_path = dir.path().join(format!("cache-{index}.json"));
        std::fs::write(&cache_path, content).unwrap();
        let options = LookupCatalogOptions {
            catalog: Some(&catalog),
            cache_path: Some(cache_path),
            source_url: Some("http://127.0.0.1:1/unused".to_string()),
            timeout_ms: Some(100),
            now: clock(1),
            cache_ttl_ms: Some(1000),
        };
        let result = lookup_model_metadata("known", &options).await;
        assert_eq!(
            result,
            Some(metadata(Some("Known"), Some(100), None)),
            "{content}"
        );
    }
}
