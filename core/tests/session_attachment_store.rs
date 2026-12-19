use std::io::ErrorKind;

use moros_core::session::{AttachmentStore, AttachmentStoreError};

#[tokio::test]
async fn put_creates_attachments_directory_and_get_returns_exact_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let id = "0123456789abcdef0123456789abcdef";
    let content: Vec<u8> = (0..=255u8).chain([0, 255, 10, 13, 0]).collect();
    let store = AttachmentStore::new();

    store.put(&session, id, &content).await.unwrap();

    let stored = session.join("attachments").join(id);
    assert_eq!(std::fs::read(&stored).unwrap(), content);
    assert_eq!(store.get(&session, id).await.unwrap(), content);

    let mut entries: Vec<_> = std::fs::read_dir(session.join("attachments"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    assert_eq!(entries, vec![std::ffi::OsString::from(id)]);
}

#[tokio::test]
async fn put_replaces_existing_attachment_and_leaves_no_temporary_files() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let store = AttachmentStore;

    store.put(&session, "replace-me", b"old").await.unwrap();
    store
        .put(&session, "replace-me", b"new content")
        .await
        .unwrap();

    assert_eq!(
        store.get(&session, "replace-me").await.unwrap(),
        b"new content"
    );
    let entries: Vec<_> = std::fs::read_dir(session.join("attachments"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries.len(), 1);
    assert!(
        entries
            .iter()
            .all(|name| !name.to_string_lossy().ends_with(".tmp"))
    );
}

#[tokio::test]
async fn rejects_invalid_ids_and_reports_missing_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let store = AttachmentStore::new();

    for id in [
        "",
        "../escape",
        "a/b",
        "a\\b",
        "has space",
        "中文",
        "id.with.dot",
    ] {
        let put_error = store.put(&session, id, b"data").await.unwrap_err();
        assert!(matches!(
            &put_error,
            AttachmentStoreError::InvalidAttachmentId
        ));
        assert_eq!(put_error.to_string(), "Invalid attachment id");

        let get_error = store.get(&session, id).await.unwrap_err();
        assert!(matches!(
            &get_error,
            AttachmentStoreError::InvalidAttachmentId
        ));
        assert_eq!(get_error.to_string(), "Invalid attachment id");
    }
    assert!(!session.exists());

    let missing = store.get(&session, "missing").await.unwrap_err();
    match missing {
        AttachmentStoreError::Io(error) => assert_eq!(error.kind(), ErrorKind::NotFound),
        other => panic!("expected Io error, got {other:?}"),
    }
}

#[tokio::test]
async fn stores_attachments_per_session_and_copies_between_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let forked = dir.path().join("forked");
    let store = AttachmentStore::new();

    store
        .put(&source, "same-id", b"source-bytes")
        .await
        .unwrap();
    store.put(&forked, "same-id", b"fork-bytes").await.unwrap();
    assert_eq!(
        store.get(&source, "same-id").await.unwrap(),
        b"source-bytes"
    );
    assert_eq!(store.get(&forked, "same-id").await.unwrap(), b"fork-bytes");

    let bytes = store.get(&source, "same-id").await.unwrap();
    store.put(&forked, "copied-id", bytes).await.unwrap();
    assert_eq!(
        store.get(&forked, "copied-id").await.unwrap(),
        b"source-bytes"
    );
    assert!(matches!(
        store.get(&source, "copied-id").await.unwrap_err(),
        AttachmentStoreError::Io(_)
    ));
}

#[tokio::test]
async fn reports_io_errors_when_attachment_directory_cannot_be_created() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("attachments"), b"not a directory").unwrap();

    let error = AttachmentStore::new()
        .put(&session, "abc", b"data")
        .await
        .unwrap_err();
    assert!(matches!(error, AttachmentStoreError::Io(_)));
}
