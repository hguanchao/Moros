use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use moros_core::session::{
    LEASE_FILENAME, SessionLease, SessionLeaseClock, SessionLeaseError, SessionLeaseOptions,
};
use serde_json::Value;
use tempfile::tempdir;

const BASE_MS: u64 = 1_700_000_000_000;
const BASE_ISO: &str = "2023-11-14T22:13:20.000Z";
const SESSION_ID: &str = "session-1";

fn lease_path(directory: &Path) -> PathBuf {
    directory.join(LEASE_FILENAME)
}

fn fixed_clock(millis: u64) -> SessionLeaseClock {
    Arc::new(move || UNIX_EPOCH + Duration::from_millis(millis))
}

fn alive_checker() -> Arc<dyn Fn(u32) -> bool + Send + Sync> {
    Arc::new(|_| true)
}

fn dead_checker() -> Arc<dyn Fn(u32) -> bool + Send + Sync> {
    Arc::new(|_| false)
}

fn base_options(now_ms: u64) -> SessionLeaseOptions {
    let mut options = SessionLeaseOptions::new();
    options.now = Some(fixed_clock(now_ms));
    options.process_alive = Some(alive_checker());
    options.heartbeat_ms = 0;
    options
}

fn manual_owner_json(pid: u32, token: &str, heartbeat_at: &str, host: Option<&str>) -> String {
    let mut value = serde_json::json!({
        "pid": pid,
        "token": token,
        "startedAt": heartbeat_at,
        "heartbeatAt": heartbeat_at,
    });
    if let Some(host) = host {
        value["host"] = Value::String(host.to_owned());
    }
    format!("{value}\n")
}

async fn write_lock(directory: &Path, raw: &str) {
    tokio::fs::write(lease_path(directory), raw).await.unwrap();
}

async fn read_lock_json(directory: &Path) -> Value {
    let raw = tokio::fs::read_to_string(lease_path(directory))
        .await
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn directory_entries(directory: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn assert_only_lock_file(directory: &Path) {
    assert_eq!(
        directory_entries(directory),
        vec![LEASE_FILENAME.to_owned()]
    );
}

fn assert_directory_empty(directory: &Path) {
    assert!(directory_entries(directory).is_empty());
}

#[tokio::test]
async fn acquire_writes_owner_json_and_release_removes_lock() {
    let directory = tempdir().unwrap();
    let mut options = base_options(BASE_MS);
    options.pid = Some(4242);
    options.token = Some("token-a".to_owned());
    options.host = Some("tui".to_owned());

    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
        .await
        .unwrap();
    let owner = lease.owner();
    assert_eq!(owner.pid, 4242);
    assert_eq!(owner.token, "token-a");
    assert_eq!(owner.started_at, BASE_ISO);
    assert_eq!(owner.heartbeat_at, BASE_ISO);
    assert_eq!(owner.host.as_deref(), Some("tui"));

    let raw = tokio::fs::read_to_string(lease_path(directory.path()))
        .await
        .unwrap();
    assert!(raw.ends_with('\n'));
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["pid"].as_u64(), Some(4242));
    assert_eq!(value["token"].as_str(), Some("token-a"));
    assert_eq!(value["startedAt"].as_str(), Some(BASE_ISO));
    assert_eq!(value["heartbeatAt"].as_str(), Some(BASE_ISO));
    assert_eq!(value["host"].as_str(), Some("tui"));
    assert_only_lock_file(directory.path());

    lease.release().await;
    assert_directory_empty(directory.path());
    lease.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn second_acquire_returns_busy_with_owner_and_exact_message() {
    let directory = tempdir().unwrap();
    let mut first_options = base_options(BASE_MS);
    first_options.pid = Some(4242);
    first_options.token = Some("owner-1".to_owned());
    first_options.host = Some("tui".to_owned());
    let first = SessionLease::acquire_with_options(directory.path(), SESSION_ID, first_options)
        .await
        .unwrap();

    let mut second_options = base_options(BASE_MS + 1_000);
    second_options.pid = Some(5252);
    second_options.token = Some("token-2".to_owned());
    let error = match SessionLease::acquire_with_options(
        directory.path(),
        SESSION_ID,
        second_options,
    )
    .await
    {
        Ok(_) => panic!("second acquire must be busy"),
        Err(error) => error,
    };
    assert!(error.is_busy());
    let SessionLeaseError::Busy(busy) = &error else {
        panic!("expected Busy error, got {error:?}");
    };
    assert_eq!(busy.session_id, SESSION_ID);
    assert_eq!(busy.owner, first.owner());
    assert_eq!(
        busy.to_string(),
        "Session session-1 is in use by tui (pid 4242)"
    );
    assert_eq!(
        read_lock_json(directory.path()).await["token"].as_str(),
        Some("owner-1")
    );
    assert_only_lock_file(directory.path());

    first.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn busy_without_host_uses_another_process_label() {
    let directory = tempdir().unwrap();
    write_lock(
        directory.path(),
        &manual_owner_json(777, "old-owner", BASE_ISO, None),
    )
    .await;

    let error = match SessionLease::acquire_with_options(
        directory.path(),
        SESSION_ID,
        base_options(BASE_MS + 1_000),
    )
    .await
    {
        Ok(_) => panic!("manual lock is fresh and alive, acquire must be busy"),
        Err(error) => error,
    };
    assert!(error.is_busy());
    assert_eq!(
        error.to_string(),
        "Session session-1 is in use by another process (pid 777)"
    );
    assert_eq!(
        error.busy_owner().map(|owner| owner.token.as_str()),
        Some("old-owner")
    );
    assert_only_lock_file(directory.path());
    tokio::fs::remove_file(lease_path(directory.path()))
        .await
        .unwrap();
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn force_takes_over_fresh_lock_and_old_release_preserves_new_owner() {
    let directory = tempdir().unwrap();
    let mut first_options = base_options(BASE_MS);
    first_options.pid = Some(111);
    first_options.token = Some("old".to_owned());
    first_options.host = Some("old-host".to_owned());
    let first = SessionLease::acquire_with_options(directory.path(), SESSION_ID, first_options)
        .await
        .unwrap();

    let mut force_options = base_options(BASE_MS);
    force_options.force = true;
    force_options.pid = Some(222);
    force_options.token = Some("forced".to_owned());
    force_options.host = Some("new-host".to_owned());
    let forced = SessionLease::acquire_with_options(directory.path(), SESSION_ID, force_options)
        .await
        .unwrap();
    assert_eq!(forced.owner().token, "forced");
    assert_eq!(
        read_lock_json(directory.path()).await["token"].as_str(),
        Some("forced")
    );
    assert_only_lock_file(directory.path());

    first.release().await;
    assert_eq!(
        read_lock_json(directory.path()).await["token"].as_str(),
        Some("forced")
    );
    assert_only_lock_file(directory.path());

    forced.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn stale_timeout_boundary_and_dead_process_takeover() {
    let directory = tempdir().unwrap();
    write_lock(
        directory.path(),
        &manual_owner_json(777, "old", BASE_ISO, None),
    )
    .await;

    let mut boundary_options = base_options(BASE_MS + 30_000);
    boundary_options.pid = Some(888);
    boundary_options.token = Some("boundary".to_owned());
    let error =
        match SessionLease::acquire_with_options(directory.path(), SESSION_ID, boundary_options)
            .await
        {
            Ok(_) => panic!("difference equal to stale_ms must not expire"),
            Err(error) => error,
        };
    assert!(error.is_busy());
    assert_eq!(
        error.busy_owner().map(|owner| owner.token.as_str()),
        Some("old")
    );

    let mut dead_options = base_options(BASE_MS + 1_000);
    dead_options.pid = Some(999);
    dead_options.token = Some("after-dead".to_owned());
    dead_options.process_alive = Some(dead_checker());
    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, dead_options)
        .await
        .unwrap();
    assert_eq!(lease.owner().token, "after-dead");
    assert_eq!(
        read_lock_json(directory.path()).await["token"].as_str(),
        Some("after-dead")
    );
    assert_only_lock_file(directory.path());
    lease.release().await;
    assert_directory_empty(directory.path());

    write_lock(
        directory.path(),
        &manual_owner_json(777, "old", BASE_ISO, None),
    )
    .await;
    let mut stale_options = base_options(BASE_MS + 30_001);
    stale_options.pid = Some(1000);
    stale_options.token = Some("after-stale".to_owned());
    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, stale_options)
        .await
        .unwrap();
    assert_eq!(lease.owner().token, "after-stale");
    assert_eq!(
        read_lock_json(directory.path()).await["token"].as_str(),
        Some("after-stale")
    );
    assert_only_lock_file(directory.path());
    lease.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn invalid_or_unparseable_locks_are_taken_over() {
    let directory = tempdir().unwrap();
    let cases = vec![
        String::new(),
        "not-json".to_owned(),
        "{}\n".to_owned(),
        "{\"pid\":0,\"token\":\"x\",\"startedAt\":\"a\",\"heartbeatAt\":\"b\"}\n".to_owned(),
        "{\"pid\":42,\"token\":\"x\",\"startedAt\":\"a\"}\n".to_owned(),
        manual_owner_json(777, "old", "not-a-timestamp", Some("tui")),
    ];

    for (index, raw) in cases.into_iter().enumerate() {
        write_lock(directory.path(), &raw).await;
        let mut options = base_options(BASE_MS + index as u64);
        options.pid = Some(100 + index as u32);
        options.token = Some(format!("fresh-{index}"));
        let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
            .await
            .unwrap();
        assert_eq!(lease.owner().token, format!("fresh-{index}"));
        assert_eq!(
            read_lock_json(directory.path()).await["token"].as_str(),
            Some(lease.owner().token.as_str())
        );
        assert_only_lock_file(directory.path());
        lease.release().await;
        assert_directory_empty(directory.path());
    }
}

#[tokio::test]
async fn heartbeat_renews_owner_timestamp_with_injected_clock() {
    let directory = tempdir().unwrap();
    let calls = Arc::new(AtomicU64::new(0));
    let clock: SessionLeaseClock = {
        let calls = Arc::clone(&calls);
        Arc::new(move || {
            let step = calls.fetch_add(1, Ordering::SeqCst);
            UNIX_EPOCH + Duration::from_millis(BASE_MS + step * 1_000)
        })
    };
    let mut options = base_options(BASE_MS);
    options.now = Some(clock);
    options.heartbeat_ms = 5;
    options.pid = Some(4242);
    options.token = Some("heartbeat".to_owned());
    options.host = Some("tui".to_owned());
    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
        .await
        .unwrap();
    let initial = lease.owner();
    assert_eq!(initial.started_at, BASE_ISO);
    assert_eq!(initial.heartbeat_at, BASE_ISO);

    let mut renewed = None;
    for _ in 0..200 {
        let value = read_lock_json(directory.path()).await;
        let heartbeat = value["heartbeatAt"].as_str().unwrap().to_owned();
        if heartbeat != initial.heartbeat_at {
            renewed = Some(heartbeat);
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let renewed = renewed.expect("heartbeat must renew heartbeatAt");
    assert_ne!(renewed, BASE_ISO);

    let owner = lease.owner();
    assert_eq!(owner.started_at, BASE_ISO);
    assert_ne!(owner.heartbeat_at, BASE_ISO);
    assert_eq!(owner.pid, 4242);
    assert_eq!(owner.token, "heartbeat");
    assert_eq!(owner.host.as_deref(), Some("tui"));
    let value = read_lock_json(directory.path()).await;
    assert_eq!(value["startedAt"].as_str(), Some(BASE_ISO));
    assert_eq!(value["pid"].as_u64(), Some(4242));
    assert_eq!(value["token"].as_str(), Some("heartbeat"));
    assert_eq!(value["host"].as_str(), Some("tui"));

    lease.release().await;
    assert_directory_empty(directory.path());
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn zero_heartbeat_interval_disables_background_updates() {
    let directory = tempdir().unwrap();
    let mut options = base_options(BASE_MS);
    options.heartbeat_ms = 0;
    options.pid = Some(4242);
    options.token = Some("no-heartbeat".to_owned());
    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
        .await
        .unwrap();

    tokio::time::sleep(Duration::from_millis(30)).await;
    let owner = lease.owner();
    assert_eq!(owner.heartbeat_at, BASE_ISO);
    let value = read_lock_json(directory.path()).await;
    assert_eq!(value["heartbeatAt"].as_str(), Some(BASE_ISO));
    assert_only_lock_file(directory.path());

    lease.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn heartbeat_reports_replacement_once_and_never_overwrites_new_owner() {
    let directory = tempdir().unwrap();
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut options = base_options(BASE_MS);
    options.now = Some(fixed_clock(BASE_MS + 5_000));
    options.heartbeat_ms = 5;
    options.pid = Some(4242);
    options.token = Some("mine".to_owned());
    let callback_errors = Arc::clone(&errors);
    options.on_heartbeat_error = Some(Arc::new(move |message: &str| {
        callback_errors.lock().unwrap().push(message.to_owned());
    }));
    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
        .await
        .unwrap();

    let replacement = manual_owner_json(777, "other", BASE_ISO, Some("other"));
    write_lock(directory.path(), &replacement).await;

    let mut observed = false;
    for _ in 0..200 {
        if !errors.lock().unwrap().is_empty() {
            observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(observed, "heartbeat error callback must fire");
    assert!(!errors.lock().unwrap()[0].is_empty());

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(errors.lock().unwrap().len(), 1);
    assert_eq!(
        tokio::fs::read_to_string(lease_path(directory.path()))
            .await
            .unwrap(),
        replacement
    );

    lease.release().await;
    assert_eq!(
        tokio::fs::read_to_string(lease_path(directory.path()))
            .await
            .unwrap(),
        replacement
    );
    assert_only_lock_file(directory.path());
    tokio::fs::remove_file(lease_path(directory.path()))
        .await
        .unwrap();
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn heartbeat_reports_corrupt_lock_once_and_does_not_overwrite_it() {
    let directory = tempdir().unwrap();
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut options = base_options(BASE_MS);
    options.now = Some(fixed_clock(BASE_MS + 5_000));
    options.heartbeat_ms = 5;
    options.pid = Some(4242);
    options.token = Some("mine".to_owned());
    let callback_errors = Arc::clone(&errors);
    options.on_heartbeat_error = Some(Arc::new(move |message: &str| {
        callback_errors.lock().unwrap().push(message.to_owned());
    }));
    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
        .await
        .unwrap();

    let corrupt = "{not-valid-json\n";
    write_lock(directory.path(), corrupt).await;

    let mut observed = false;
    for _ in 0..200 {
        if !errors.lock().unwrap().is_empty() {
            observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        observed,
        "corrupt lock must trigger heartbeat error callback"
    );
    assert_eq!(errors.lock().unwrap().len(), 1);

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(errors.lock().unwrap().len(), 1);
    assert_eq!(
        tokio::fs::read_to_string(lease_path(directory.path()))
            .await
            .unwrap(),
        corrupt
    );

    lease.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn heartbeat_does_not_recreate_missing_lock() {
    let directory = tempdir().unwrap();
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut options = base_options(BASE_MS);
    options.now = Some(fixed_clock(BASE_MS + 5_000));
    options.heartbeat_ms = 5;
    options.pid = Some(4242);
    options.token = Some("mine".to_owned());
    let callback_errors = Arc::clone(&errors);
    options.on_heartbeat_error = Some(Arc::new(move |message: &str| {
        callback_errors.lock().unwrap().push(message.to_owned());
    }));
    let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
        .await
        .unwrap();

    tokio::fs::remove_file(lease_path(directory.path()))
        .await
        .unwrap();
    let mut observed = false;
    for _ in 0..200 {
        if !errors.lock().unwrap().is_empty() {
            observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(observed, "heartbeat error callback must fire");
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(errors.lock().unwrap().len(), 1);
    assert!(!lease_path(directory.path()).exists());
    assert_directory_empty(directory.path());

    lease.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn release_is_idempotent_and_rapid_release_never_resurrects_lock() {
    let directory = tempdir().unwrap();
    let calls = Arc::new(AtomicU64::new(0));
    let clock: SessionLeaseClock = {
        let calls = Arc::clone(&calls);
        Arc::new(move || {
            let step = calls.fetch_add(1, Ordering::SeqCst);
            UNIX_EPOCH + Duration::from_millis(BASE_MS + step * 1_000)
        })
    };

    for index in 0..12u32 {
        let mut options = base_options(BASE_MS);
        options.now = Some(clock.clone());
        options.heartbeat_ms = 1;
        options.pid = Some(4242);
        options.token = Some(format!("rapid-{index}"));
        options.host = Some("test".to_owned());
        let lease = SessionLease::acquire_with_options(directory.path(), SESSION_ID, options)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        lease.release().await;
        lease.release().await;
        assert!(
            !lease_path(directory.path()).exists(),
            "lock must be removed after release (iteration {index})"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert!(
            !lease_path(directory.path()).exists(),
            "heartbeat must not recreate released lock (iteration {index})"
        );
        assert_directory_empty(directory.path());
    }
}

#[tokio::test]
async fn concurrent_acquire_allows_exactly_one_owner() {
    let directory = tempdir().unwrap();
    let make_options = |index: u32| {
        let mut options = base_options(BASE_MS);
        options.pid = Some(4242);
        options.token = Some(format!("token-{index}"));
        options.host = Some("test".to_owned());
        options
    };

    let (r0, r1, r2, r3, r4, r5) = tokio::join!(
        SessionLease::acquire_with_options(directory.path(), SESSION_ID, make_options(0)),
        SessionLease::acquire_with_options(directory.path(), SESSION_ID, make_options(1)),
        SessionLease::acquire_with_options(directory.path(), SESSION_ID, make_options(2)),
        SessionLease::acquire_with_options(directory.path(), SESSION_ID, make_options(3)),
        SessionLease::acquire_with_options(directory.path(), SESSION_ID, make_options(4)),
        SessionLease::acquire_with_options(directory.path(), SESSION_ID, make_options(5)),
    );

    let mut winner = None;
    let mut errors = Vec::new();
    for result in [r0, r1, r2, r3, r4, r5] {
        match result {
            Ok(lease) => {
                assert!(winner.is_none(), "more than one acquire succeeded");
                winner = Some(lease);
            }
            Err(error) => errors.push(error),
        }
    }
    let lease = winner.expect("exactly one acquire must succeed");
    let winner_token = lease.owner().token;
    assert_eq!(errors.len(), 5);
    for error in errors {
        let SessionLeaseError::Busy(busy) = error else {
            panic!("losing acquire must return Busy, got {error:?}");
        };
        assert_eq!(busy.session_id, SESSION_ID);
        assert_eq!(busy.owner.token, winner_token);
        assert_eq!(busy.owner.pid, 4242);
        assert_eq!(
            busy.to_string(),
            "Session session-1 is in use by test (pid 4242)"
        );
    }
    assert_eq!(
        read_lock_json(directory.path()).await["token"].as_str(),
        Some(winner_token.as_str())
    );
    assert_only_lock_file(directory.path());

    lease.release().await;
    assert_directory_empty(directory.path());
}

#[tokio::test]
async fn acquire_missing_directory_returns_io_not_found_without_creating_it() {
    let root = tempdir().unwrap();
    let missing = root.path().join("missing-session");
    let error = SessionLease::acquire_with_options(&missing, SESSION_ID, base_options(BASE_MS))
        .await
        .err()
        .expect("missing directory must fail");
    match error {
        SessionLeaseError::Io(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
        other => panic!("expected Io NotFound, got {other:?}"),
    }
    assert!(!missing.exists());
}
