use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moros_core::llm::{
    ProviderError, RetryCallback, RetryOptions, RetryRuntime, RetrySleep, is_retryable, with_retry,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio_util::sync::CancellationToken;

fn headers(entries: &[(&'static str, &'static str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in entries {
        map.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    map
}

fn fixed_runtime(now: u64, random: f64, slept: Arc<Mutex<Vec<u64>>>) -> RetryRuntime {
    let sleep: RetrySleep = Arc::new(move |delay| -> Pin<Box<dyn Future<Output = ()> + Send>> {
        slept.lock().unwrap().push(delay);
        Box::pin(async {})
    });
    RetryRuntime {
        now: Some(Arc::new(move || now)),
        random: Some(Arc::new(move || random)),
        sleep: Some(sleep),
    }
}

async fn retry_delays(
    headers: HeaderMap,
    max_delay_ms: u64,
    now: u64,
    random: f64,
    failures: usize,
) -> Vec<u64> {
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let options = RetryOptions {
        max_retries: failures as u32,
        max_delay_ms,
        ..RetryOptions::default()
    };
    let result: Result<(), ProviderError> = with_retry(
        || {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            let headers = headers.clone();
            async move {
                if call < failures {
                    Err(ProviderError::new("retry")
                        .with_status(429)
                        .with_headers(headers))
                } else {
                    Ok(())
                }
            }
        },
        options,
        fixed_runtime(now, random, Arc::clone(&slept)),
    )
    .await;
    result.unwrap();
    let delays = slept.lock().unwrap().clone();
    assert_eq!(delays.len(), failures);
    delays
}

async fn first_retry_delay(headers: HeaderMap, max_delay_ms: u64, now: u64, random: f64) -> u64 {
    retry_delays(headers, max_delay_ms, now, random, 1).await[0]
}

#[test]
fn provider_error_builders_and_display() {
    let error = ProviderError::new("boom")
        .with_status(402)
        .with_headers(headers(&[("x-test", "1")]))
        .with_retryable(false)
        .with_error_type("insufficient_quota");

    assert_eq!(error.to_string(), "boom");
    assert_eq!(error.message, "boom");
    assert_eq!(error.status, Some(402));
    assert_eq!(error.retryable, Some(false));
    assert_eq!(error.error_type.as_deref(), Some("insufficient_quota"));
    assert_eq!(
        error
            .headers
            .as_ref()
            .and_then(|headers| headers.get("x-test")),
        Some(&HeaderValue::from_static("1"))
    );
}

#[test]
fn retryable_status_classification_and_override() {
    assert!(is_retryable(&ProviderError::new("network")));
    for status in [408, 409, 429, 500, 502, 503, 599] {
        assert!(
            is_retryable(&ProviderError::new("retry").with_status(status)),
            "status {status} should be retryable"
        );
    }
    for status in [0, 400, 401, 403, 404, 413, 422, 499] {
        assert!(
            !is_retryable(&ProviderError::new("no retry").with_status(status)),
            "status {status} should not be retryable"
        );
    }
    assert!(is_retryable(
        &ProviderError::new("override")
            .with_status(400)
            .with_retryable(true)
    ));
    assert!(!is_retryable(
        &ProviderError::new("override")
            .with_status(503)
            .with_retryable(false)
    ));
    assert!(!is_retryable(
        &ProviderError::new("override").with_retryable(false)
    ));
}

#[tokio::test]
async fn success_on_first_attempt_does_not_sleep_or_retry() {
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let result: Result<u32, ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Ok(7) }
        },
        RetryOptions::default(),
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;

    assert_eq!(result.unwrap(), 7);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(slept.lock().unwrap().is_empty());
}

#[tokio::test]
async fn retries_with_backoff_until_success_and_reports_attempts() {
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let observed_by_callback = Arc::clone(&observed);
    let on_retry: RetryCallback = Arc::new(move |error, attempt, delay| {
        observed_by_callback.lock().unwrap().push((
            attempt,
            delay,
            error.status.unwrap_or_default(),
        ));
    });
    let result: Result<u32, ProviderError> = with_retry(
        || {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if call < 2 {
                    Err(ProviderError::new("server").with_status(503))
                } else {
                    Ok(99)
                }
            }
        },
        RetryOptions {
            max_retries: 3,
            max_delay_ms: 60_000,
            cancel: None,
            on_retry: Some(on_retry),
        },
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;

    assert_eq!(result.unwrap(), 99);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(*slept.lock().unwrap(), vec![500, 1_000]);
    assert_eq!(
        *observed.lock().unwrap(),
        vec![(1, 500, 503), (2, 1_000, 503)]
    );
}

#[tokio::test]
async fn exhaustion_returns_last_error_after_max_retries() {
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let callback_count = Arc::new(AtomicUsize::new(0));
    let callback_count_clone = Arc::clone(&callback_count);
    let on_retry: RetryCallback = Arc::new(move |_, _, _| {
        callback_count_clone.fetch_add(1, Ordering::SeqCst);
    });
    let result: Result<(), ProviderError> = with_retry(
        || {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                Err(ProviderError::new(format!("failure {call}")).with_status(500 + call as u16))
            }
        },
        RetryOptions {
            max_retries: 2,
            max_delay_ms: 60_000,
            cancel: None,
            on_retry: Some(on_retry),
        },
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;

    let error = result.unwrap_err();
    assert_eq!(error.message, "failure 2");
    assert_eq!(error.status, Some(502));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(callback_count.load(Ordering::SeqCst), 2);
    assert_eq!(*slept.lock().unwrap(), vec![500, 1_000]);
}

#[tokio::test]
async fn zero_max_retries_and_non_retryable_fail_immediately() {
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let result: Result<(), ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Err(ProviderError::new("too many").with_status(503)) }
        },
        RetryOptions {
            max_retries: 0,
            max_delay_ms: 60_000,
            cancel: None,
            on_retry: None,
        },
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;
    assert_eq!(result.unwrap_err().status, Some(503));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(slept.lock().unwrap().is_empty());

    let calls = AtomicUsize::new(0);
    let result: Result<(), ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Err(ProviderError::new("bad request").with_status(400)) }
        },
        RetryOptions {
            max_retries: 3,
            max_delay_ms: 60_000,
            cancel: None,
            on_retry: None,
        },
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;
    assert_eq!(result.unwrap_err().status, Some(400));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(slept.lock().unwrap().is_empty());
}

#[tokio::test]
async fn explicit_retryable_true_overrides_non_retryable_status() {
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let result: Result<(), ProviderError> = with_retry(
        || {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if call == 0 {
                    Err(ProviderError::new("retry me")
                        .with_status(400)
                        .with_retryable(true))
                } else {
                    Ok(())
                }
            }
        },
        RetryOptions {
            max_retries: 1,
            max_delay_ms: 60_000,
            cancel: None,
            on_retry: None,
        },
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;

    result.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(*slept.lock().unwrap(), vec![500]);
}

#[tokio::test]
async fn retry_after_headers_take_precedence_and_clamp() {
    assert_eq!(
        first_retry_delay(
            headers(&[("retry-after-ms", "42"), ("retry-after", "10")]),
            60_000,
            0,
            0.5,
        )
        .await,
        42
    );
    assert_eq!(
        first_retry_delay(headers(&[("retry-after-ms", "125")]), 50, 0, 0.5).await,
        50
    );
    assert_eq!(
        first_retry_delay(headers(&[("retry-after-ms", "-5")]), 60_000, 0, 0.5).await,
        0
    );
    assert_eq!(
        first_retry_delay(
            headers(&[("retry-after-ms", "bogus"), ("retry-after", "2")]),
            60_000,
            0,
            0.5,
        )
        .await,
        2_000
    );
    assert_eq!(
        first_retry_delay(headers(&[("retry-after", "1.5")]), 60_000, 0, 0.5).await,
        1_500
    );
    assert_eq!(
        first_retry_delay(headers(&[("retry-after", "10")]), 250, 0, 0.5).await,
        250
    );
    assert_eq!(
        first_retry_delay(headers(&[("retry-after", "bogus")]), 60_000, 0, 0.5).await,
        500
    );
    assert_eq!(
        first_retry_delay(headers(&[("retry-after-ms", "")]), 60_000, 0, 0.5).await,
        500
    );
}

#[tokio::test]
async fn retry_after_http_date_supports_common_http_formats() {
    assert_eq!(
        first_retry_delay(
            headers(&[("retry-after", "Thu, 01 Jan 1970 00:00:10 GMT")]),
            60_000,
            0,
            0.5,
        )
        .await,
        10_000
    );
    assert_eq!(
        first_retry_delay(
            headers(&[("retry-after", "Thu, 01 Jan 1970 00:00:10 GMT")]),
            5_000,
            0,
            0.5,
        )
        .await,
        5_000
    );
    assert_eq!(
        first_retry_delay(
            headers(&[("retry-after", "Wed, 31 Dec 1969 23:59:50 GMT")]),
            60_000,
            0,
            0.5,
        )
        .await,
        0
    );
    assert_eq!(
        first_retry_delay(
            headers(&[("retry-after", "Thursday, 01-Jan-70 00:00:10 GMT")]),
            60_000,
            0,
            0.5,
        )
        .await,
        10_000
    );
    assert_eq!(
        first_retry_delay(
            headers(&[("retry-after", "Thu Jan  1 00:00:10 1970")]),
            60_000,
            0,
            0.5,
        )
        .await,
        10_000
    );
}

#[tokio::test]
async fn exponential_backoff_uses_jitter_and_caps_base_before_jitter() {
    assert_eq!(
        retry_delays(headers(&[]), 60_000, 0, 0.0, 1).await,
        vec![375]
    );
    assert_eq!(
        retry_delays(headers(&[]), 60_000, 0, 1.0, 1).await,
        vec![625]
    );
    assert_eq!(
        retry_delays(headers(&[]), 60_000, 0, 0.5, 4).await,
        vec![500, 1_000, 2_000, 4_000]
    );
    assert_eq!(
        retry_delays(headers(&[]), 600, 0, 1.0, 2).await,
        vec![625, 750]
    );
    assert_eq!(
        retry_delays(headers(&[]), 600, 0, 0.0, 2).await,
        vec![375, 450]
    );
}

#[tokio::test]
async fn cancelled_before_operation_returns_abort_without_calling_operation() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let calls = AtomicUsize::new(0);
    let result: Result<(), ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        },
        RetryOptions {
            cancel: Some(cancel),
            ..RetryOptions::default()
        },
        RetryRuntime::default(),
    )
    .await;

    let error = result.unwrap_err();
    assert_eq!(error.message, "Request aborted");
    assert!(!is_retryable(&error));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cancellation_after_failed_operation_aborts_before_callback_and_sleep() {
    let cancel = CancellationToken::new();
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let callback_count = Arc::new(AtomicUsize::new(0));
    let callback_count_clone = Arc::clone(&callback_count);
    let on_retry: RetryCallback = Arc::new(move |_, _, _| {
        callback_count_clone.fetch_add(1, Ordering::SeqCst);
    });
    let cancel_in_operation = cancel.clone();
    let result: Result<(), ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            let cancel = cancel_in_operation.clone();
            async move {
                cancel.cancel();
                Err(ProviderError::new("retry").with_status(503))
            }
        },
        RetryOptions {
            max_retries: 3,
            max_delay_ms: 10_000,
            cancel: Some(cancel),
            on_retry: Some(on_retry),
        },
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;

    assert_eq!(result.unwrap_err().message, "Request aborted");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(callback_count.load(Ordering::SeqCst), 0);
    assert!(slept.lock().unwrap().is_empty());
}

#[tokio::test]
async fn callback_cancellation_prevents_sleeping() {
    let cancel = CancellationToken::new();
    let cancel_in_callback = cancel.clone();
    let callback_count = Arc::new(AtomicUsize::new(0));
    let callback_count_clone = Arc::clone(&callback_count);
    let on_retry: RetryCallback = Arc::new(move |_, _, _| {
        callback_count_clone.fetch_add(1, Ordering::SeqCst);
        cancel_in_callback.cancel();
    });
    let calls = AtomicUsize::new(0);
    let slept = Arc::new(Mutex::new(Vec::new()));
    let result: Result<(), ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Err(ProviderError::new("retry").with_status(503)) }
        },
        RetryOptions {
            max_retries: 1,
            max_delay_ms: 10_000,
            cancel: Some(cancel),
            on_retry: Some(on_retry),
        },
        fixed_runtime(0, 0.5, Arc::clone(&slept)),
    )
    .await;

    assert_eq!(result.unwrap_err().message, "Request aborted");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(callback_count.load(Ordering::SeqCst), 1);
    assert!(slept.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_interrupts_injected_sleep() {
    let cancel = CancellationToken::new();
    let cancel_in_sleep = cancel.clone();
    let sleep_calls = Arc::new(AtomicUsize::new(0));
    let sleep_calls_clone = Arc::clone(&sleep_calls);
    let sleep: RetrySleep = Arc::new(move |_| -> Pin<Box<dyn Future<Output = ()> + Send>> {
        sleep_calls_clone.fetch_add(1, Ordering::SeqCst);
        let cancel = cancel_in_sleep.clone();
        Box::pin(async move {
            cancel.cancel();
            std::future::pending::<()>().await;
        })
    });
    let calls = AtomicUsize::new(0);
    let result: Result<(), ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Err(ProviderError::new("retry").with_status(503)) }
        },
        RetryOptions {
            max_retries: 1,
            max_delay_ms: 1_000,
            cancel: Some(cancel),
            on_retry: None,
        },
        RetryRuntime {
            sleep: Some(sleep),
            ..RetryRuntime::default()
        },
    )
    .await;

    assert_eq!(result.unwrap_err().message, "Request aborted");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(sleep_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancellation_interrupts_default_tokio_sleep() {
    let cancel = CancellationToken::new();
    let cancel_task = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        cancel_task.cancel();
    });
    let calls = AtomicUsize::new(0);
    let started = Instant::now();
    let result: Result<(), ProviderError> = with_retry(
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Err(ProviderError::new("retry").with_status(503)) }
        },
        RetryOptions {
            max_retries: 1,
            max_delay_ms: 500,
            cancel: Some(cancel),
            on_retry: None,
        },
        RetryRuntime {
            now: Some(Arc::new(|| 0)),
            random: Some(Arc::new(|| 0.5)),
            sleep: None,
        },
    )
    .await;

    assert_eq!(result.unwrap_err().message, "Request aborted");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(started.elapsed() < Duration::from_millis(300));
}

#[tokio::test]
async fn success_during_cancellation_still_returns_value() {
    let cancel = CancellationToken::new();
    let cancel_in_operation = cancel.clone();
    let result: Result<u32, ProviderError> = with_retry(
        || {
            let cancel = cancel_in_operation.clone();
            async move {
                cancel.cancel();
                Ok(5)
            }
        },
        RetryOptions {
            cancel: Some(cancel),
            ..RetryOptions::default()
        },
        RetryRuntime::default(),
    )
    .await;

    assert_eq!(result.unwrap(), 5);
}
