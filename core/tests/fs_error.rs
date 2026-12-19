//! `support::fs_error` 的公开行为测试（对应原 `fs-error.ts`）。

use std::io::{Error, ErrorKind};

use moros_core::support::fs_error::{is_directory_error, is_exists, is_missing_path, is_not_found};

fn error(kind: ErrorKind) -> Error {
    Error::new(kind, "test")
}

#[test]
fn missing_path_matches_not_found_only() {
    assert!(is_missing_path(&error(ErrorKind::NotFound)));
    assert!(!is_missing_path(&error(ErrorKind::NotADirectory)));
    assert!(!is_missing_path(&error(ErrorKind::PermissionDenied)));
}

#[test]
fn not_found_includes_not_a_directory() {
    assert!(is_not_found(&error(ErrorKind::NotFound)));
    assert!(is_not_found(&error(ErrorKind::NotADirectory)));
    assert!(!is_not_found(&error(ErrorKind::IsADirectory)));
}

#[test]
fn directory_error_matches_is_a_directory() {
    assert!(is_directory_error(&error(ErrorKind::IsADirectory)));
    assert!(!is_directory_error(&error(ErrorKind::NotFound)));
}

#[test]
fn exists_matches_already_exists() {
    assert!(is_exists(&error(ErrorKind::AlreadyExists)));
    assert!(!is_exists(&error(ErrorKind::NotFound)));
}

#[cfg(unix)]
#[test]
fn raw_unix_errno_codes_map_to_expected_classification() {
    // ENOENT=2, ENOTDIR=20, EISDIR=21, EEXIST=17
    assert!(is_missing_path(&Error::from_raw_os_error(2)));
    assert!(is_not_found(&Error::from_raw_os_error(20)));
    assert!(is_directory_error(&Error::from_raw_os_error(21)));
    assert!(is_exists(&Error::from_raw_os_error(17)));
}

#[cfg(windows)]
#[test]
fn raw_windows_error_codes_map_to_expected_classification() {
    // ERROR_FILE_NOT_FOUND=2, ERROR_PATH_NOT_FOUND=3, ERROR_ALREADY_EXISTS=183
    assert!(is_missing_path(&Error::from_raw_os_error(2)));
    assert!(is_missing_path(&Error::from_raw_os_error(3)));
    assert!(is_exists(&Error::from_raw_os_error(183)));
}
