use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SESSION_ID_LENGTH: usize = 26;
pub const SESSION_ID_MAX_TIMESTAMP: u64 = 0xffff_ffff_ffff;

const STAMP_CHARS: usize = 10;
const RANDOM_BYTES: usize = 10;
const RANDOM_CHARS: usize = 16;
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

pub type RandomBytes = Arc<dyn Fn(usize) -> Vec<u8> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionIdError {
    InvalidTimestamp,
    InvalidRandomLength { actual: usize },
    RandomSource(String),
}

impl std::fmt::Display for SessionIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidTimestamp => write!(
                f,
                "Session ID timestamp must be a non-negative 48-bit millisecond value"
            ),
            Self::InvalidRandomLength { .. } => {
                write!(f, "Random source must return exactly {RANDOM_BYTES} bytes")
            }
            Self::RandomSource(message) => {
                write!(f, "Failed to generate session ID random bytes: {message}")
            }
        }
    }
}

impl std::error::Error for SessionIdError {}

pub fn create_session_id() -> Result<String, SessionIdError> {
    create_session_id_at(SystemTime::now(), None)
}

pub fn create_session_id_at(
    now: SystemTime,
    random: Option<&RandomBytes>,
) -> Result<String, SessionIdError> {
    let timestamp = timestamp_millis(now)?;
    match random {
        Some(source) => {
            let bytes = source(RANDOM_BYTES);
            encode_session_id(timestamp, &bytes)
        }
        None => {
            let mut bytes = [0u8; RANDOM_BYTES];
            getrandom::fill(&mut bytes)
                .map_err(|error| SessionIdError::RandomSource(error.to_string()))?;
            encode_session_id(timestamp, &bytes)
        }
    }
}

fn timestamp_millis(now: SystemTime) -> Result<u64, SessionIdError> {
    let duration = now
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SessionIdError::InvalidTimestamp)?;
    let millis = duration.as_millis();
    if millis > u128::from(SESSION_ID_MAX_TIMESTAMP) {
        return Err(SessionIdError::InvalidTimestamp);
    }
    Ok(millis as u64)
}

fn encode_session_id(timestamp: u64, random: &[u8]) -> Result<String, SessionIdError> {
    if random.len() != RANDOM_BYTES {
        return Err(SessionIdError::InvalidRandomLength {
            actual: random.len(),
        });
    }
    let mut encoded = [0u8; SESSION_ID_LENGTH];
    encode_into(u128::from(timestamp), &mut encoded[..STAMP_CHARS]);
    let mut entropy = 0u128;
    for byte in random {
        entropy = (entropy << 8) | u128::from(*byte);
    }
    encode_into(
        entropy,
        &mut encoded[STAMP_CHARS..STAMP_CHARS + RANDOM_CHARS],
    );
    Ok(std::str::from_utf8(&encoded)
        .expect("Crockford alphabet is ASCII")
        .to_owned())
}

fn encode_into(mut value: u128, output: &mut [u8]) {
    for index in (0..output.len()).rev() {
        output[index] = ALPHABET[(value & 31) as usize];
        value >>= 5;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    fn bytes_source(bytes: &'static [u8]) -> RandomBytes {
        Arc::new(move |_| bytes.to_vec())
    }

    fn timestamp(ms: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(ms)
    }

    #[test]
    fn known_vectors_match_typescript_implementation() {
        let zero = bytes_source(&[0; 10]);
        let cases = [
            (0, &zero, "00000000000000000000000000"),
            (1, &zero, "00000000010000000000000000"),
            (
                1_700_000_000_000,
                &bytes_source(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
                "01hf7yat00000g40r40m30e209",
            ),
            (
                SESSION_ID_MAX_TIMESTAMP,
                &bytes_source(&[255; 10]),
                "7zzzzzzzzzzzzzzzzzzzzzzzzz",
            ),
        ];
        for (millis, source, expected) in cases {
            let id = create_session_id_at(timestamp(millis), Some(source)).unwrap();
            assert_eq!(id, expected);
            assert_eq!(id.len(), SESSION_ID_LENGTH);
        }
    }

    #[test]
    fn alphabet_is_lowercase_crockford_without_ambiguous_letters() {
        assert_eq!(ALPHABET.len(), 32);
        assert!(
            ALPHABET
                .iter()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        );
        for ambiguous in *b"ilou" {
            assert!(!ALPHABET.contains(&ambiguous));
        }
    }

    #[test]
    fn timestamp_prefix_preserves_creation_order() {
        let zero = bytes_source(&[0; 10]);
        let earlier = create_session_id_at(timestamp(1_700_000_000_000), Some(&zero)).unwrap();
        let later = create_session_id_at(timestamp(1_700_000_000_001), Some(&zero)).unwrap();
        assert!(earlier < later);
        assert_eq!(&earlier[..9], &later[..9]);
        assert!(later.ends_with("0000000000000000"));
    }

    #[test]
    fn sub_millisecond_component_is_truncated() {
        let source = bytes_source(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let exact = create_session_id_at(timestamp(1_700_000_000_000), Some(&source)).unwrap();
        let with_nanos = timestamp(1_700_000_000_000) + Duration::from_nanos(999_999);
        assert_eq!(
            create_session_id_at(with_nanos, Some(&source)).unwrap(),
            exact
        );
    }

    #[test]
    fn invalid_timestamps_are_rejected_with_exact_message() {
        let zero = bytes_source(&[0; 10]);
        let before_epoch = UNIX_EPOCH - Duration::from_millis(1);
        let too_large = timestamp(SESSION_ID_MAX_TIMESTAMP + 1);
        for now in [before_epoch, too_large] {
            let error = create_session_id_at(now, Some(&zero)).unwrap_err();
            assert_eq!(error, SessionIdError::InvalidTimestamp);
            assert_eq!(
                error.to_string(),
                "Session ID timestamp must be a non-negative 48-bit millisecond value"
            );
        }
    }

    #[test]
    fn random_source_must_return_exactly_ten_bytes() {
        for actual in [0usize, 9, 11, 16] {
            let source: RandomBytes = Arc::new(move |_| vec![0u8; actual]);
            let error =
                create_session_id_at(timestamp(1_700_000_000_000), Some(&source)).unwrap_err();
            assert_eq!(error, SessionIdError::InvalidRandomLength { actual });
            assert_eq!(
                error.to_string(),
                "Random source must return exactly 10 bytes"
            );
        }
    }

    #[test]
    fn random_source_is_called_once_with_ten_bytes() {
        let requested = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let source: RandomBytes = {
            let requested = Arc::clone(&requested);
            let calls = Arc::clone(&calls);
            Arc::new(move |size| {
                requested.store(size, Ordering::SeqCst);
                calls.fetch_add(1, Ordering::SeqCst);
                vec![0xab; size]
            })
        };
        let id = create_session_id_at(timestamp(0), Some(&source)).unwrap();
        assert_eq!(requested.load(Ordering::SeqCst), 10);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(id.len(), SESSION_ID_LENGTH);
        assert!(id.starts_with("0000000000"));
    }

    #[test]
    fn errors_expose_typed_display_and_std_error() {
        let random_error = SessionIdError::RandomSource("rng unavailable".to_owned());
        assert_eq!(
            random_error.to_string(),
            "Failed to generate session ID random bytes: rng unavailable"
        );
        let dyn_error: &dyn std::error::Error = &random_error;
        assert_eq!(dyn_error.to_string(), random_error.to_string());
        assert_eq!(SESSION_ID_LENGTH, 26);
        assert_eq!(SESSION_ID_MAX_TIMESTAMP, 281_474_976_710_655);
    }
}
