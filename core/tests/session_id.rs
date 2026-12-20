use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moros_core::session::{
    RandomBytes, SESSION_ID_LENGTH, SESSION_ID_MAX_TIMESTAMP, SessionIdError, create_session_id,
    create_session_id_at,
};

const ALLOWED_ALPHABET: &str = "0123456789abcdefghjkmnpqrstvwxyz";

fn timestamp(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

fn source(bytes: &'static [u8]) -> RandomBytes {
    Arc::new(move |_| bytes.to_vec())
}

#[test]
fn public_vectors_match_typescript_implementation() {
    let zero = source(&[0; 10]);
    let cases = [
        (0, &zero, "00000000000000000000000000"),
        (1, &zero, "00000000010000000000000000"),
        (
            1_700_000_000_000,
            &source(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
            "01hf7yat00000g40r40m30e209",
        ),
        (
            SESSION_ID_MAX_TIMESTAMP,
            &source(&[255; 10]),
            "7zzzzzzzzzzzzzzzzzzzzzzzzz",
        ),
    ];
    for (millis, random, expected) in cases {
        let id = create_session_id_at(timestamp(millis), Some(random)).unwrap();
        assert_eq!(id, expected);
        assert_eq!(id.len(), SESSION_ID_LENGTH);
    }
}

#[test]
fn default_ids_are_valid_lowercase_ulids_and_unique() {
    let mut seen = HashSet::new();
    for _ in 0..20 {
        let id = create_session_id().unwrap();
        assert_eq!(id.len(), SESSION_ID_LENGTH);
        assert!(
            id.bytes()
                .all(|byte| ALLOWED_ALPHABET.as_bytes().contains(&byte)),
            "unexpected character in id: {id}"
        );
        assert!(seen.insert(id), "default ids must not collide");
    }
}

#[test]
fn injected_random_source_is_called_once_with_ten_bytes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let requested = Arc::new(AtomicUsize::new(0));
    let random: RandomBytes = {
        let calls = Arc::clone(&calls);
        let requested = Arc::clone(&requested);
        Arc::new(move |size| {
            calls.fetch_add(1, Ordering::SeqCst);
            requested.store(size, Ordering::SeqCst);
            vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
        })
    };
    let id = create_session_id_at(timestamp(1_700_000_000_000), Some(&random)).unwrap();
    assert_eq!(id, "01hf7yat00000g40r40m30e209");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(requested.load(Ordering::SeqCst), 10);
}

#[test]
fn public_errors_match_typescript_messages() {
    let zero = source(&[0; 10]);

    let before_epoch = UNIX_EPOCH - Duration::from_millis(1);
    let error = create_session_id_at(before_epoch, Some(&zero)).unwrap_err();
    assert_eq!(error, SessionIdError::InvalidTimestamp);
    assert_eq!(
        error.to_string(),
        "Session ID timestamp must be a non-negative 48-bit millisecond value"
    );

    let too_large = timestamp(SESSION_ID_MAX_TIMESTAMP + 1);
    assert_eq!(
        create_session_id_at(too_large, Some(&zero)).unwrap_err(),
        SessionIdError::InvalidTimestamp
    );

    let bad_random: RandomBytes = Arc::new(|_| vec![0; 9]);
    let error = create_session_id_at(timestamp(0), Some(&bad_random)).unwrap_err();
    assert_eq!(error, SessionIdError::InvalidRandomLength { actual: 9 });
    assert_eq!(
        error.to_string(),
        "Random source must return exactly 10 bytes"
    );

    let id = create_session_id_at(timestamp(SESSION_ID_MAX_TIMESTAMP), Some(&zero)).unwrap();
    assert_eq!(id, "7zzzzzzzzz0000000000000000");
}
