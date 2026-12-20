use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use process_alive::{Pid, state as process_state};
use serde::Serialize;
use serde_json::Value;
use tokio::fs::{self, OpenOptions};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::session::event_store::format_iso8601;

pub const LEASE_FILENAME: &str = "session.lock";
pub const DEFAULT_HEARTBEAT_MS: u64 = 5_000;
pub const DEFAULT_STALE_MS: u64 = 30_000;

pub type SessionLeaseClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;
pub type HeartbeatErrorCallback = Arc<dyn Fn(&str) + Send + Sync>;
pub type ProcessAliveChecker = Arc<dyn Fn(u32) -> bool + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionLeaseOwner {
    pub pid: u32,
    pub token: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "heartbeatAt")]
    pub heartbeat_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

#[derive(Clone)]
pub struct SessionLeaseOptions {
    pub pid: Option<u32>,
    pub token: Option<String>,
    pub now: Option<SessionLeaseClock>,
    pub heartbeat_ms: u64,
    pub stale_ms: u64,
    pub host: Option<String>,
    pub force: bool,
    pub process_alive: Option<ProcessAliveChecker>,
    pub on_heartbeat_error: Option<HeartbeatErrorCallback>,
}

impl Default for SessionLeaseOptions {
    fn default() -> Self {
        Self {
            pid: None,
            token: None,
            now: None,
            heartbeat_ms: DEFAULT_HEARTBEAT_MS,
            stale_ms: DEFAULT_STALE_MS,
            host: None,
            force: false,
            process_alive: None,
            on_heartbeat_error: None,
        }
    }
}

impl SessionLeaseOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBusyError {
    pub session_id: String,
    pub owner: SessionLeaseOwner,
}

impl std::fmt::Display for SessionBusyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Session {} is in use by {} (pid {})",
            self.session_id,
            self.owner.host.as_deref().unwrap_or("another process"),
            self.owner.pid
        )
    }
}

impl std::error::Error for SessionBusyError {}

#[derive(Debug)]
pub enum SessionLeaseError {
    Io(io::Error),
    Serialize(serde_json::Error),
    Busy(Box<SessionBusyError>),
}

impl SessionLeaseError {
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Busy(_))
    }

    pub fn busy_owner(&self) -> Option<&SessionLeaseOwner> {
        match self {
            Self::Busy(error) => Some(&error.owner),
            _ => None,
        }
    }
}

impl std::fmt::Display for SessionLeaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Serialize(error) => write!(f, "{error}"),
            Self::Busy(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SessionLeaseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Serialize(error) => Some(error),
            Self::Busy(error) => Some(error.as_ref()),
        }
    }
}

impl From<io::Error> for SessionLeaseError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for SessionLeaseError {
    fn from(error: serde_json::Error) -> Self {
        Self::Serialize(error)
    }
}

impl From<SessionBusyError> for SessionLeaseError {
    fn from(error: SessionBusyError) -> Self {
        Self::Busy(Box::new(error))
    }
}

struct LeaseState {
    owner: SessionLeaseOwner,
    heartbeat_error_reported: bool,
}

struct LeaseInner {
    path: PathBuf,
    now: SessionLeaseClock,
    on_heartbeat_error: Option<HeartbeatErrorCallback>,
    write_lock: AsyncMutex<()>,
    state: StdMutex<LeaseState>,
    released: AtomicBool,
    cancel: CancellationToken,
    task: StdMutex<Option<JoinHandle<()>>>,
}

pub struct SessionLease {
    inner: Arc<LeaseInner>,
}

impl SessionLease {
    pub async fn acquire(
        directory: impl AsRef<Path>,
        session_id: impl Into<String>,
    ) -> Result<Self, SessionLeaseError> {
        Self::acquire_with_options(directory, session_id, SessionLeaseOptions::default()).await
    }

    pub async fn acquire_with_options(
        directory: impl AsRef<Path>,
        session_id: impl Into<String>,
        options: SessionLeaseOptions,
    ) -> Result<Self, SessionLeaseError> {
        let path = directory.as_ref().join(LEASE_FILENAME);
        let session_id = session_id.into();
        let pid = options.pid.unwrap_or_else(std::process::id);
        let token = options
            .token
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let now_fn: SessionLeaseClock = options
            .now
            .clone()
            .unwrap_or_else(|| Arc::new(SystemTime::now));
        let process_alive: ProcessAliveChecker = options
            .process_alive
            .clone()
            .unwrap_or_else(|| Arc::new(default_process_alive));
        let started_at = format_iso8601(now_fn());
        let owner = SessionLeaseOwner {
            pid,
            token,
            started_at: started_at.clone(),
            heartbeat_at: started_at,
            host: options.host.clone(),
        };
        let serialized = serialize_owner(&owner)?;

        if !publish_lock(&path, &serialized).await? {
            let raw = read_raw(&path).await;
            let existing = raw.as_deref().and_then(parse_owner);
            let stale = match &existing {
                None => true,
                Some(existing) => is_stale(existing, now_fn(), options.stale_ms, |pid| {
                    process_alive(pid)
                }),
            };
            if !options.force && !stale {
                return Err(SessionBusyError {
                    session_id,
                    owner: existing.expect("non-stale lock must have a parsed owner"),
                }
                .into());
            }

            takeover_lock(&path, raw.as_deref()).await;
            if !publish_lock(&path, &serialized).await? {
                let winner = read_raw(&path).await.as_deref().and_then(parse_owner);
                return Err(SessionBusyError {
                    session_id,
                    owner: winner.unwrap_or(owner),
                }
                .into());
            }
        }

        let inner = Arc::new(LeaseInner {
            path,
            now: now_fn,
            on_heartbeat_error: options.on_heartbeat_error,
            write_lock: AsyncMutex::new(()),
            state: StdMutex::new(LeaseState {
                owner,
                heartbeat_error_reported: false,
            }),
            released: AtomicBool::new(false),
            cancel: CancellationToken::new(),
            task: StdMutex::new(None),
        });
        if options.heartbeat_ms > 0 {
            let weak = Arc::downgrade(&inner);
            let cancel = inner.cancel.clone();
            let handle = tokio::spawn(heartbeat_loop(weak, cancel, options.heartbeat_ms));
            *lock_unpoisoned(&inner.task) = Some(handle);
        }
        Ok(Self { inner })
    }

    pub fn owner(&self) -> SessionLeaseOwner {
        lock_unpoisoned(&self.inner.state).owner.clone()
    }

    pub async fn release(&self) {
        if self.inner.released.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inner.cancel.cancel();
        {
            let _guard = self.inner.write_lock.lock().await;
        }
        let task = lock_unpoisoned(&self.inner.task).take();
        if let Some(handle) = task {
            let _ = handle.await;
        }
        let token = lock_unpoisoned(&self.inner.state).owner.token.clone();
        release_owned_lock(&self.inner.path, &token).await;
    }
}

impl LeaseInner {
    async fn heartbeat_once(&self) -> bool {
        let token = lock_unpoisoned(&self.state).owner.token.clone();
        let current = read_raw(&self.path).await.as_deref().and_then(parse_owner);
        if !current.is_some_and(|owner| owner.token == token) {
            self.report_heartbeat_error("Session lock is missing or owned by another process");
            return false;
        }

        let heartbeat_at = format_iso8601((self.now)());
        let updated_owner = {
            let mut state = lock_unpoisoned(&self.state);
            state.owner.heartbeat_at = heartbeat_at;
            state.owner.clone()
        };
        let serialized = match serialize_owner(&updated_owner) {
            Ok(serialized) => serialized,
            Err(error) => {
                self.report_heartbeat_error(&error.to_string());
                return true;
            }
        };
        match write_owner_in_place(&self.path, &serialized).await {
            Ok(()) => {
                lock_unpoisoned(&self.state).heartbeat_error_reported = false;
                true
            }
            Err(error) => {
                self.report_heartbeat_error(&error.to_string());
                true
            }
        }
    }

    fn report_heartbeat_error(&self, message: &str) {
        let should_report = {
            let mut state = lock_unpoisoned(&self.state);
            if state.heartbeat_error_reported {
                false
            } else {
                state.heartbeat_error_reported = true;
                true
            }
        };
        if should_report && let Some(callback) = &self.on_heartbeat_error {
            callback(message);
        }
    }
}

async fn heartbeat_loop(weak: Weak<LeaseInner>, cancel: CancellationToken, heartbeat_ms: u64) {
    let period = Duration::from_millis(heartbeat_ms);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(period) => {}
        }
        let Some(inner) = weak.upgrade() else {
            break;
        };
        if inner.released.load(Ordering::SeqCst) {
            break;
        }
        let _guard = inner.write_lock.lock().await;
        if inner.released.load(Ordering::SeqCst) {
            break;
        }
        if !inner.heartbeat_once().await {
            break;
        }
    }
}

fn lock_unpoisoned<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn default_process_alive(pid: u32) -> bool {
    process_state(Pid::from(pid)).is_alive()
}

fn serialize_owner(owner: &SessionLeaseOwner) -> Result<String, SessionLeaseError> {
    let mut raw = serde_json::to_string(owner)?;
    raw.push('\n');
    Ok(raw)
}

fn parse_owner(raw: &str) -> Option<SessionLeaseOwner> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let pid = u32::try_from(object.get("pid")?.as_u64()?).ok()?;
    if pid == 0 {
        return None;
    }
    let token = object.get("token")?.as_str()?.to_owned();
    let started_at = object.get("startedAt")?.as_str()?.to_owned();
    let heartbeat_at = object.get("heartbeatAt")?.as_str()?.to_owned();
    let host = object
        .get("host")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(SessionLeaseOwner {
        pid,
        token,
        started_at,
        heartbeat_at,
        host,
    })
}

async fn read_raw(path: &Path) -> Option<String> {
    fs::read(path)
        .await
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

async fn publish_lock(path: &Path, raw: &str) -> Result<bool, SessionLeaseError> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let temp_path = directory.join(format!(".session.lock.{}.tmp", Uuid::new_v4()));
    let result = publish_via_temp(path, &temp_path, raw).await;
    let _ = fs::remove_file(&temp_path).await;
    result
}

async fn publish_via_temp(
    path: &Path,
    temp_path: &Path,
    raw: &str,
) -> Result<bool, SessionLeaseError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp_path)
        .await?;
    file.write_all(raw.as_bytes()).await?;
    file.flush().await?;
    drop(file);

    match fs::hard_link(temp_path, path).await {
        Ok(()) => Ok(true),
        Err(error) => {
            if error.kind() == io::ErrorKind::AlreadyExists || fs::metadata(path).await.is_ok() {
                Ok(false)
            } else {
                Err(error.into())
            }
        }
    }
}

async fn takeover_lock(path: &Path, observed_raw: Option<&str>) {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let quarantine = directory.join(format!(".session.lock.takeover.{}.tmp", Uuid::new_v4()));
    if fs::rename(path, &quarantine).await.is_err() {
        return;
    }
    match read_raw(&quarantine).await {
        Some(actual) if observed_raw.is_some_and(|observed| observed != actual) => {
            restore_quarantine(path, &quarantine).await;
        }
        _ => {
            let _ = fs::remove_file(&quarantine).await;
        }
    }
}

async fn restore_quarantine(path: &Path, quarantine: &Path) {
    if fs::hard_link(quarantine, path).await.is_ok() {
        let _ = fs::remove_file(quarantine).await;
    }
}

async fn release_owned_lock(path: &Path, token: &str) {
    let current = read_raw(path).await.as_deref().and_then(parse_owner);
    if current.as_ref().is_some_and(|owner| owner.token != token) {
        return;
    }
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let quarantine = directory.join(format!(".session.lock.release.{}.tmp", Uuid::new_v4()));
    if fs::rename(path, &quarantine).await.is_err() {
        return;
    }
    match read_raw(&quarantine).await.as_deref().and_then(parse_owner) {
        Some(owner) if owner.token != token => restore_quarantine(path, &quarantine).await,
        _ => {
            let _ = fs::remove_file(&quarantine).await;
        }
    }
}

async fn write_owner_in_place(path: &Path, raw: &str) -> Result<(), SessionLeaseError> {
    let mut file = OpenOptions::new().write(true).open(path).await?;
    file.seek(io::SeekFrom::Start(0)).await?;
    file.write_all(raw.as_bytes()).await?;
    file.set_len(raw.len() as u64).await?;
    file.flush().await?;
    Ok(())
}

fn is_stale(
    owner: &SessionLeaseOwner,
    now: SystemTime,
    stale_ms: u64,
    alive: impl Fn(u32) -> bool,
) -> bool {
    let Some(heartbeat_ms) = parse_iso8601_millis(&owner.heartbeat_at) else {
        return true;
    };
    if system_time_millis(now) - i128::from(heartbeat_ms) > i128::from(stale_ms) {
        return true;
    }
    !alive(owner.pid)
}

fn system_time_millis(now: SystemTime) -> i128 {
    match now.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i128,
        Err(error) => -(error.duration().as_millis() as i128),
    }
}

fn parse_iso8601_millis(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year = parse_digits(&bytes[0..4])?;
    let month = parse_digits(&bytes[5..7])?;
    let day = parse_digits(&bytes[8..10])?;
    let hour = parse_digits(&bytes[11..13])?;
    let minute = parse_digits(&bytes[14..16])?;
    let second = parse_digits(&bytes[17..19])?;
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }

    let mut index = 19;
    let mut millis = 0i64;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let start = index;
        let mut digits = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            if digits < 3 {
                millis = millis * 10 + i64::from(bytes[index] - b'0');
                digits += 1;
            }
            index += 1;
        }
        if index == start {
            return None;
        }
        while digits < 3 {
            millis *= 10;
            digits += 1;
        }
    }

    let offset_minutes = if index < bytes.len() && matches!(bytes[index], b'Z' | b'z') {
        index += 1;
        0i64
    } else if index < bytes.len() && matches!(bytes[index], b'+' | b'-') {
        let sign = if bytes[index] == b'+' { 1 } else { -1 };
        index += 1;
        if index + 5 > bytes.len() || bytes[index + 2] != b':' {
            return None;
        }
        let offset_hour = parse_digits(&bytes[index..index + 2])?;
        let offset_minute = parse_digits(&bytes[index + 3..index + 5])?;
        if offset_hour > 23 || offset_minute > 59 {
            return None;
        }
        index += 5;
        sign * (offset_hour * 60 + offset_minute)
    } else {
        return None;
    };
    if index != bytes.len() {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let total_seconds = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    total_seconds
        .checked_sub(offset_minutes * 60)?
        .checked_mul(1_000)?
        .checked_add(millis)
}

fn parse_digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut value = 0i64;
    for byte in bytes {
        value = value.checked_mul(10)?.checked_add(i64::from(byte - b'0'))?;
    }
    Some(value)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::event_store::format_iso8601;
    use std::ffi::OsStr;

    const BASE_ISO: &str = "2023-11-14T22:13:20.000Z";
    const BASE_MS: u64 = 1_700_000_000_000;

    fn sample_owner(heartbeat_at: &str) -> SessionLeaseOwner {
        SessionLeaseOwner {
            pid: 42,
            token: "token-a".to_owned(),
            started_at: BASE_ISO.to_owned(),
            heartbeat_at: heartbeat_at.to_owned(),
            host: None,
        }
    }

    fn hidden_temp_names(directory: &Path) -> Vec<String> {
        std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".session.lock."))
            .collect()
    }

    #[test]
    fn serialize_owner_matches_ts_field_order_and_omits_absent_host() {
        let raw = serialize_owner(&sample_owner(BASE_ISO)).unwrap();
        assert_eq!(
            raw,
            "{\"pid\":42,\"token\":\"token-a\",\"startedAt\":\"2023-11-14T22:13:20.000Z\",\"heartbeatAt\":\"2023-11-14T22:13:20.000Z\"}\n"
        );

        let mut with_host = sample_owner(BASE_ISO);
        with_host.host = Some("tui".to_owned());
        let raw = serialize_owner(&with_host).unwrap();
        assert!(raw.ends_with("\"host\":\"tui\"}\n"));
    }

    #[test]
    fn parse_owner_accepts_valid_shape_and_ignores_extra_fields() {
        let owner = parse_owner(
            "{\"pid\":42,\"token\":\"t\",\"startedAt\":\"2023-11-14T22:13:20.000Z\",\"heartbeatAt\":\"2023-11-14T22:13:20.000Z\",\"host\":\"tui\",\"extra\":1}",
        )
        .unwrap();
        assert_eq!(owner.pid, 42);
        assert_eq!(owner.token, "t");
        assert_eq!(owner.started_at, BASE_ISO);
        assert_eq!(owner.heartbeat_at, BASE_ISO);
        assert_eq!(owner.host.as_deref(), Some("tui"));

        let owner = parse_owner(
            "{\"pid\":42,\"token\":\"t\",\"startedAt\":\"x\",\"heartbeatAt\":\"y\",\"host\":123}",
        )
        .unwrap();
        assert_eq!(owner.host, None);

        let owner = parse_owner(
            "{\"pid\":42,\"token\":\"\",\"startedAt\":\"\",\"heartbeatAt\":\"\",\"host\":\"\"}",
        )
        .unwrap();
        assert_eq!(owner.token, "");
        assert_eq!(owner.host.as_deref(), Some(""));
    }

    #[test]
    fn parse_owner_rejects_corrupt_or_invalid_shapes() {
        let invalid = [
            "",
            "not json",
            "[]",
            "null",
            "{}",
            "{\"pid\":42,\"token\":\"t\",\"startedAt\":\"x\"}",
            "{\"pid\":42,\"token\":1,\"startedAt\":\"x\",\"heartbeatAt\":\"y\"}",
            "{\"pid\":\"42\",\"token\":\"t\",\"startedAt\":\"x\",\"heartbeatAt\":\"y\"}",
            "{\"pid\":0,\"token\":\"t\",\"startedAt\":\"x\",\"heartbeatAt\":\"y\"}",
            "{\"pid\":-1,\"token\":\"t\",\"startedAt\":\"x\",\"heartbeatAt\":\"y\"}",
            "{\"pid\":1.5,\"token\":\"t\",\"startedAt\":\"x\",\"heartbeatAt\":\"y\"}",
            "{\"pid\":4294967296,\"token\":\"t\",\"startedAt\":\"x\",\"heartbeatAt\":\"y\"}",
            "{\"pid\":42,\"token\":\"t\",\"startedAt\":\"x\",\"heartbeatAt\":\"y\"} trailing",
        ];
        for raw in invalid {
            assert_eq!(parse_owner(raw), None, "raw should be rejected: {raw}");
        }
    }

    #[test]
    fn iso8601_parses_utc_fraction_and_offsets() {
        assert_eq!(parse_iso8601_millis(BASE_ISO), Some(BASE_MS as i64));
        assert_eq!(
            parse_iso8601_millis("2023-11-14T22:13:20Z"),
            Some(BASE_MS as i64)
        );
        assert_eq!(
            parse_iso8601_millis("2023-11-15T06:13:20.000+08:00"),
            Some(BASE_MS as i64)
        );
        assert_eq!(
            parse_iso8601_millis("2023-11-14T17:13:20.000-05:00"),
            Some(BASE_MS as i64)
        );
        assert_eq!(
            parse_iso8601_millis("2023-11-14T22:13:20.5Z"),
            Some(BASE_MS as i64 + 500)
        );
        assert_eq!(
            parse_iso8601_millis("2023-11-14T22:13:20.123456Z"),
            Some(BASE_MS as i64 + 123)
        );
        assert_eq!(
            parse_iso8601_millis("2024-02-29T00:00:00.000Z"),
            Some(1_709_164_800_000)
        );
        for invalid in [
            "",
            "2023-11-14",
            "2023-13-14T22:13:20Z",
            "2023-02-29T22:13:20Z",
            "2024-02-29T24:00:00Z",
            "2024-02-29T00:60:00Z",
            "2024-02-29T00:00:60Z",
            "2024-02-29T00:00:00",
            "2024-02-29T00:00:00.Z",
            "2024-02-29T00:00:00Z ",
            "2024-02-29T00:00:00+0800",
            "2024-02-29T00:00:00+24:00",
        ] {
            assert_eq!(
                parse_iso8601_millis(invalid),
                None,
                "invalid ISO8601 accepted: {invalid}"
            );
        }
    }

    #[test]
    fn format_and_parse_iso8601_roundtrip() {
        for millis in [0, 1, BASE_MS as i64, 1_797_667_200_123] {
            let time = UNIX_EPOCH + Duration::from_millis(millis as u64);
            let formatted = format_iso8601(time);
            assert_eq!(parse_iso8601_millis(&formatted), Some(millis));
        }
    }

    #[test]
    fn is_stale_uses_strict_timeout_then_process_liveness() {
        let now = UNIX_EPOCH + Duration::from_millis(BASE_MS);
        let owner = sample_owner("2023-11-14T22:03:20.000Z");
        assert!(!is_stale(&owner, now, 600_000, |_| true));
        assert!(is_stale(&owner, now, 600_000, |_| false));
        assert!(is_stale(&owner, now, 599_999, |_| true));
        assert!(is_stale(&owner, now, 599_999, |_| false));

        let future = sample_owner("2023-11-14T22:23:20.000Z");
        assert!(!is_stale(&future, now, 0, |_| true));
        assert!(is_stale(&future, now, 0, |_| false));

        let invalid = sample_owner("not-a-timestamp");
        assert!(is_stale(&invalid, now, u64::MAX, |_| true));
    }

    #[test]
    fn busy_error_and_error_display_match_ts() {
        let mut owner = sample_owner(BASE_ISO);
        owner.pid = 4242;
        let error = SessionBusyError {
            session_id: "session-1".to_owned(),
            owner: owner.clone(),
        };
        assert_eq!(
            error.to_string(),
            "Session session-1 is in use by another process (pid 4242)"
        );

        owner.host = Some("tui".to_owned());
        let error = SessionBusyError {
            session_id: "session-2".to_owned(),
            owner,
        };
        assert_eq!(
            error.to_string(),
            "Session session-2 is in use by tui (pid 4242)"
        );

        let wrapped: SessionLeaseError = error.clone().into();
        assert!(wrapped.is_busy());
        assert_eq!(wrapped.busy_owner(), Some(&error.owner));
        assert_eq!(wrapped.to_string(), error.to_string());
        let io_error: SessionLeaseError = io::Error::other("disk full").into();
        assert!(!io_error.is_busy());
        assert_eq!(io_error.busy_owner(), None);
    }

    #[test]
    fn options_defaults_match_ts_constants() {
        let options = SessionLeaseOptions::default();
        assert_eq!(options.pid, None);
        assert_eq!(options.token, None);
        assert_eq!(options.heartbeat_ms, 5_000);
        assert_eq!(options.stale_ms, 30_000);
        assert_eq!(options.host, None);
        assert!(!options.force);
        assert!(options.now.is_none());
        assert!(options.process_alive.is_none());
        assert!(options.on_heartbeat_error.is_none());
        assert_eq!(
            SessionLeaseOptions::new().heartbeat_ms,
            DEFAULT_HEARTBEAT_MS
        );
        assert_eq!(DEFAULT_STALE_MS, 30_000);
        assert_eq!(LEASE_FILENAME, "session.lock");
    }

    #[test]
    fn default_process_alive_sees_current_process() {
        assert!(default_process_alive(std::process::id()));
    }

    #[test]
    fn heartbeat_error_callback_runs_once_until_success_resets_it() {
        let reported = Arc::new(StdMutex::new(0u32));
        let callback_count = Arc::clone(&reported);
        let now: SessionLeaseClock = Arc::new(SystemTime::now);
        let inner = LeaseInner {
            path: PathBuf::from("unused"),
            now,
            on_heartbeat_error: Some(Arc::new(move |_| {
                *callback_count.lock().unwrap() += 1;
            })),
            write_lock: AsyncMutex::new(()),
            state: StdMutex::new(LeaseState {
                owner: sample_owner(BASE_ISO),
                heartbeat_error_reported: false,
            }),
            released: AtomicBool::new(false),
            cancel: CancellationToken::new(),
            task: StdMutex::new(None),
        };

        inner.report_heartbeat_error("first failure");
        inner.report_heartbeat_error("second failure");
        assert_eq!(*reported.lock().unwrap(), 1);

        inner.state.lock().unwrap().heartbeat_error_reported = false;
        inner.report_heartbeat_error("third failure");
        assert_eq!(*reported.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn publish_lock_is_atomic_and_cleans_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(LEASE_FILENAME);
        assert!(publish_lock(&path, "first\n").await.unwrap());
        assert_eq!(fs::read_to_string(&path).await.unwrap(), "first\n");
        assert!(!publish_lock(&path, "second\n").await.unwrap());
        assert_eq!(fs::read_to_string(&path).await.unwrap(), "first\n");
        assert!(hidden_temp_names(directory.path()).is_empty());
        assert_eq!(
            std::fs::read_dir(directory.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>(),
            vec![OsStr::new(LEASE_FILENAME)]
        );
    }

    #[tokio::test]
    async fn takeover_restores_a_freshly_replaced_lock() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(LEASE_FILENAME);
        fs::write(&path, "NEW\n").await.unwrap();

        takeover_lock(&path, Some("OLD\n")).await;

        assert_eq!(fs::read_to_string(&path).await.unwrap(), "NEW\n");
        assert!(hidden_temp_names(directory.path()).is_empty());
    }

    #[tokio::test]
    async fn takeover_removes_lock_when_observation_matches_or_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(LEASE_FILENAME);
        fs::write(&path, "OLD\n").await.unwrap();
        takeover_lock(&path, Some("OLD\n")).await;
        assert!(!path.exists());

        fs::write(&path, "CORRUPT\n").await.unwrap();
        takeover_lock(&path, None).await;
        assert!(!path.exists());
        assert!(hidden_temp_names(directory.path()).is_empty());
    }
}
