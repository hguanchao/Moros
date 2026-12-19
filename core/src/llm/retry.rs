//! LLM 请求错误分类、重试与退避。
//!
//! 对应原 `llm/retry.ts`：`ProviderError`、`isRetryable`、`withRetry`，以及带取消的
//! 退避等待。延迟优先级为 `retry-after-ms` → `retry-after`（秒或 HTTP 日期）→
//! 指数退避 + 0.75–1.25 抖动。

use std::collections::hash_map::RandomState;
use std::error::Error;
use std::fmt;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::HeaderMap;
use tokio_util::sync::CancellationToken;

/// HTTP 响应错误及请求重试分类信息。
#[derive(Debug, Clone)]
pub struct ProviderError {
    pub message: String,
    pub status: Option<u16>,
    pub headers: Option<HeaderMap>,
    /// 显式覆盖默认的重试分类；`None` 时按 `status` 推断。
    pub retryable: Option<bool>,
    /// 上游 `error.type` / `error.code`（如 `insufficient_quota`）。
    pub error_type: Option<String>,
}

impl ProviderError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            headers: None,
            retryable: None,
            error_type: None,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn with_headers(mut self, headers: HeaderMap) -> Self {
        self.headers = Some(headers);
        self
    }

    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = Some(retryable);
        self
    }

    pub fn with_error_type(mut self, error_type: impl Into<String>) -> Self {
        self.error_type = Some(error_type.into());
        self
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for ProviderError {}

/// 根据显式标记或 HTTP 状态判断请求是否可重试。
///
/// 显式 `retryable` 优先；否则无状态（网络/流错误）或 408/409/429/5xx 可重试。
pub fn is_retryable(error: &ProviderError) -> bool {
    if let Some(retryable) = error.retryable {
        return retryable;
    }
    match error.status {
        None => true,
        Some(408 | 409 | 429) => true,
        Some(status) => status >= 500,
    }
}

/// 重试回调：`(error, 从 1 开始的重试序号, 延迟毫秒)`。
pub type RetryCallback = Arc<dyn Fn(&ProviderError, u32, u64) + Send + Sync>;
/// 时钟注入：返回 Unix 毫秒时间戳。
pub type RetryNow = Arc<dyn Fn() -> u64 + Send + Sync>;
/// 随机数注入：返回 `[0, 1)` 的随机数。
pub type RetryRandom = Arc<dyn Fn() -> f64 + Send + Sync>;
/// 等待注入：返回一个等待指定毫秒数的 future。
pub type RetrySleep = Arc<dyn Fn(u64) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// 可部分覆盖的重试上限；字段为 `None` 时沿用上一层默认值。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetryLimits {
    pub max_retries: Option<u32>,
    pub max_delay_ms: Option<u64>,
}

/// 重试策略与可选中止信号。
#[derive(Clone)]
pub struct RetryOptions {
    pub max_retries: u32,
    pub max_delay_ms: u64,
    pub cancel: Option<CancellationToken>,
    pub on_retry: Option<RetryCallback>,
}

impl Default for RetryOptions {
    fn default() -> Self {
        Self {
            max_retries: 3,
            max_delay_ms: 60_000,
            cancel: None,
            on_retry: None,
        }
    }
}

/// 可注入的时钟、随机数与等待实现；缺省分别使用系统时间、散列随机与 Tokio 定时器。
#[derive(Clone, Default)]
pub struct RetryRuntime {
    pub now: Option<RetryNow>,
    pub random: Option<RetryRandom>,
    pub sleep: Option<RetrySleep>,
}

/// 执行单次请求操作，按可重试策略重试与退避等待。
///
/// 初始调用不算重试；`max_retries: 0` 时失败直接返回。操作成功立即返回，即使此时
/// 取消令牌已经触发；失败后会先检查取消，再判断是否重试。
pub async fn with_retry<T, F, Fut>(
    mut operation: F,
    retry: RetryOptions,
    runtime: RetryRuntime,
) -> Result<T, ProviderError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ProviderError>>,
{
    let now_fn = runtime.now.as_ref();
    let random_fn = runtime.random.as_ref();
    let sleep_fn = runtime.sleep.as_ref();
    let cancel = retry.cancel.as_ref();
    let mut attempt = 0_u32;

    loop {
        if is_cancelled(cancel) {
            return Err(abort_error());
        }
        match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => {
                if is_cancelled(cancel) {
                    return Err(abort_error());
                }
                if attempt >= retry.max_retries || !is_retryable(&error) {
                    return Err(error);
                }
                let now = match now_fn {
                    Some(now) => now(),
                    None => current_time_ms(),
                };
                let random = match random_fn {
                    Some(random) => random(),
                    None => default_random(),
                };
                let delay = retry_delay_ms(Some(&error), attempt, retry.max_delay_ms, now, random);
                if let Some(on_retry) = &retry.on_retry {
                    on_retry(&error, attempt + 1, delay);
                }
                sleep_with_cancel(delay, cancel, sleep_fn).await?;
                attempt += 1;
            }
        }
    }
}

fn is_cancelled(cancel: Option<&CancellationToken>) -> bool {
    cancel.is_some_and(CancellationToken::is_cancelled)
}

fn abort_error() -> ProviderError {
    ProviderError::new("Request aborted").with_retryable(false)
}

async fn sleep_with_cancel(
    delay_ms: u64,
    cancel: Option<&CancellationToken>,
    sleep: Option<&RetrySleep>,
) -> Result<(), ProviderError> {
    if is_cancelled(cancel) {
        return Err(abort_error());
    }
    let delay = async move {
        match sleep {
            Some(sleep) => sleep(delay_ms).await,
            None => tokio::time::sleep(Duration::from_millis(delay_ms)).await,
        }
    };
    match cancel {
        Some(token) => tokio::select! {
            () = delay => Ok(()),
            () = token.cancelled() => Err(abort_error()),
        },
        None => {
            delay.await;
            Ok(())
        }
    }
}

fn retry_delay_ms(
    error: Option<&ProviderError>,
    attempt: u32,
    max_delay_ms: u64,
    now_ms: u64,
    random: f64,
) -> u64 {
    if let Some(headers) = error.and_then(|error| error.headers.as_ref()) {
        if let Some(value) = header_str(headers, "retry-after-ms")
            && !value.is_empty()
            && let Some(ms) = parse_number(value)
            && ms.is_finite()
        {
            return clamp_delay(ms, max_delay_ms);
        }
        if let Some(value) = header_str(headers, "retry-after")
            && !value.is_empty()
        {
            let delay = match parse_number(value) {
                Some(seconds) if seconds.is_finite() => seconds * 1000.0,
                _ => match parse_http_date_ms(value) {
                    Some(timestamp) => timestamp as f64 - now_ms as f64,
                    None => f64::NAN,
                },
            };
            if delay.is_finite() {
                return clamp_delay(delay, max_delay_ms);
            }
        }
    }

    let exponent = i32::try_from(attempt).unwrap_or(i32::MAX);
    let base = (500.0 * 2_f64.powi(exponent)).min(max_delay_ms as f64);
    let delay = (base * (0.75 + random * 0.5)).round();
    if delay > 0.0 { delay as u64 } else { 0 }
}

fn clamp_delay(value: f64, max_delay_ms: u64) -> u64 {
    let clamped = value.max(0.0).min(max_delay_ms as f64);
    clamped as u64
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn parse_number(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    trimmed.parse::<f64>().ok()
}

fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn default_random() -> f64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    (hasher.finish() >> 11) as f64 / (1_u64 << 53) as f64
}

/// 解析 HTTP-date（IMF-fixdate / RFC 850 / asctime）为 Unix 毫秒时间戳。
fn parse_http_date_ms(raw: &str) -> Option<i64> {
    let value = raw.trim();
    if let Some((weekday, rest)) = value.split_once(',') {
        if weekday.is_empty() || !weekday.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            return None;
        }
        let parts: Vec<&str> = rest.split_whitespace().collect();
        match parts.as_slice() {
            [day, month, year, time, zone] if zone.eq_ignore_ascii_case("GMT") => {
                if day.contains('-') {
                    return None;
                }
                let day: u32 = day.parse().ok()?;
                let month = parse_http_month(month)?;
                let year: i64 = year.parse().ok()?;
                let (hour, minute, second) = parse_http_time(time)?;
                http_date_to_ms(year, month, day, hour, minute, second)
            }
            [date, time, zone] if zone.eq_ignore_ascii_case("GMT") => {
                let date_parts: Vec<&str> = date.split('-').collect();
                let [day, month, short_year] = date_parts.as_slice() else {
                    return None;
                };
                if short_year.len() != 2 {
                    return None;
                }
                let day: u32 = day.parse().ok()?;
                let month = parse_http_month(month)?;
                let short_year: i64 = short_year.parse().ok()?;
                let year = if short_year > 50 {
                    1900 + short_year
                } else {
                    2000 + short_year
                };
                let (hour, minute, second) = parse_http_time(time)?;
                http_date_to_ms(year, month, day, hour, minute, second)
            }
            _ => None,
        }
    } else {
        let parts: Vec<&str> = value.split_whitespace().collect();
        let [weekday, month, day, time, year] = parts.as_slice() else {
            return None;
        };
        if weekday.is_empty() || !weekday.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            return None;
        }
        let month = parse_http_month(month)?;
        let day: u32 = day.parse().ok()?;
        let (hour, minute, second) = parse_http_time(time)?;
        let year: i64 = year.parse().ok()?;
        http_date_to_ms(year, month, day, hour, minute, second)
    }
}

fn parse_http_month(value: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    MONTHS
        .iter()
        .position(|month| value.eq_ignore_ascii_case(month))
        .map(|index| index as u32 + 1)
}

fn parse_http_time(value: &str) -> Option<(u32, u32, u32)> {
    let mut parts = value.split(':');
    let hour: u32 = parts.next()?.parse().ok()?;
    let minute: u32 = parts.next()?.parse().ok()?;
    let second: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some((hour, minute, second))
}

fn http_date_to_ms(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<i64> {
    if !(0..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => return None,
    };
    if day > max_day {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?;
    seconds.checked_mul(1000)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let month = i64::from(month);
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let adjusted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * adjusted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
