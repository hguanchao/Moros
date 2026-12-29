use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::fs;

use moros_core::events::{Event, FileChangeOp, Mode};
use moros_core::harness::{
    ApprovalMode, PipelineOptions, SnapshotPhase as HarnessSnapshotPhase,
    SnapshotRecord as HarnessSnapshotRecord, SnapshotStore as HarnessSnapshotStore, ToolPipeline,
};
use moros_core::session::{
    EventStore, FileSnapshotStore, SnapshotClock, SnapshotFile, SnapshotPhase, SnapshotRecord,
    SnapshotStoreError, SnapshotStoreOptions,
};
use moros_core::tools::{Tool, ToolContext, ToolError, ToolFuture, ToolResource, ToolResult};

const SHA256_EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn sha256_hex(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    let mut output = String::with_capacity(64);
    for byte in digest {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

fn object_path(root: &Path, hash: &str) -> PathBuf {
    root.join("objects").join(&hash[..2]).join(&hash[2..])
}

fn index_path(root: &Path, session_id: &str) -> PathBuf {
    root.join("idx").join(format!("{session_id}.jsonl"))
}

fn sample_record(id: &str, phase: SnapshotPhase, seq: u64) -> SnapshotRecord {
    SnapshotRecord {
        id: id.to_owned(),
        phase,
        seq,
        files: vec![SnapshotFile {
            path: "a.txt".to_owned(),
            op: FileChangeOp::Modify,
            before: Some("a".repeat(64)),
            after: None,
        }],
        ts: None,
    }
}

fn decode_hex(input: &str) -> Vec<u8> {
    (0..input.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&input[index..index + 2], 16).unwrap())
        .collect()
}

fn is_zlib_stream(bytes: &[u8]) -> bool {
    bytes.len() >= 6
        && bytes[0] & 0x0f == 8
        && u16::from_be_bytes([bytes[0], bytes[1]]).is_multiple_of(31)
}

fn collect_files(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(directory) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(collect_files(&path));
        } else {
            files.push(path);
        }
    }
    files
}

#[tokio::test]
async fn put_get_round_trip_uses_sha256_zlib_and_known_vectors() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let store = FileSnapshotStore::new(&root);

    let hash = store.put(b"abc").await.unwrap();
    assert_eq!(hash, SHA256_ABC);
    let path = object_path(&root, &hash);
    assert_eq!(
        path,
        root.join("objects")
            .join("ba")
            .join("7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    let compressed = fs::read(&path).await.unwrap();
    assert!(is_zlib_stream(&compressed), "object must be a zlib stream");
    assert_eq!(store.get(&hash).await.unwrap(), b"abc");

    let empty_hash = store.put(b"").await.unwrap();
    assert_eq!(empty_hash, SHA256_EMPTY);
    assert!(is_zlib_stream(
        &fs::read(object_path(&root, &empty_hash)).await.unwrap()
    ));
    assert_eq!(store.get(&empty_hash).await.unwrap(), b"");

    let binary: Vec<u8> = (0..=255u8).cycle().take(1024).collect();
    let binary_hash = store.put(&binary).await.unwrap();
    assert_eq!(binary_hash, sha256_hex(&binary));
    let repeated = store.put(&binary).await.unwrap();
    assert_eq!(repeated, binary_hash);
    assert_eq!(store.get(&binary_hash).await.unwrap(), binary);
    assert_eq!(collect_files(&root.join("objects")).len(), 3);
}

#[tokio::test]
async fn put_existing_object_returns_hash_without_reading_or_rewriting_it() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let store = FileSnapshotStore::new(&root);
    let content = b"already stored".repeat(32);
    let hash = store.put(&content).await.unwrap();
    let path = object_path(&root, &hash);
    fs::write(&path, b"sentinel-not-zlib").await.unwrap();

    assert_eq!(store.put(&content).await.unwrap(), hash);
    assert_eq!(fs::read(&path).await.unwrap(), b"sentinel-not-zlib");
}

#[tokio::test]
async fn get_rejects_invalid_missing_corrupt_and_tampered_objects() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let store = FileSnapshotStore::new(&root);

    for bad in [
        "",
        "abc",
        &"A".repeat(64),
        &"g".repeat(64),
        "../0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd",
    ] {
        let error = store.get(bad).await.unwrap_err();
        assert!(matches!(error, SnapshotStoreError::InvalidHash), "{bad}");
        assert_eq!(error.to_string(), "Invalid snapshot hash");
    }

    let missing = "b".repeat(64);
    let error = store.get(&missing).await.unwrap_err();
    assert!(matches!(
        &error,
        SnapshotStoreError::Io(io) if io.kind() == std::io::ErrorKind::NotFound
    ));

    let corrupt_hash = format!("cc{}", "d".repeat(62));
    let corrupt_path = object_path(&root, &corrupt_hash);
    fs::create_dir_all(corrupt_path.parent().unwrap())
        .await
        .unwrap();
    fs::write(&corrupt_path, b"not a zlib stream")
        .await
        .unwrap();
    let error = store.get(&corrupt_hash).await.unwrap_err();
    assert!(matches!(
        &error,
        SnapshotStoreError::Decompress { hash, .. } if hash == &corrupt_hash
    ));
    assert!(error.to_string().starts_with(&format!(
        "Failed to decompress snapshot object {corrupt_hash}: "
    )));

    let actual_hash = store.put(b"actual bytes").await.unwrap();
    let tampered_hash = sha256_hex(b"expected bytes");
    assert_ne!(actual_hash, tampered_hash);
    let tampered_path = object_path(&root, &tampered_hash);
    fs::create_dir_all(tampered_path.parent().unwrap())
        .await
        .unwrap();
    fs::copy(object_path(&root, &actual_hash), &tampered_path)
        .await
        .unwrap();
    let error = store.get(&tampered_hash).await.unwrap_err();
    assert!(matches!(
        &error,
        SnapshotStoreError::Integrity(hash) if hash == &tampered_hash
    ));
    assert_eq!(
        error.to_string(),
        format!("Snapshot object integrity check failed: {tampered_hash}")
    );
}

#[tokio::test]
async fn get_decodes_zlib_streams_generated_by_python_zlib() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let store = FileSnapshotStore::new(&root);
    let fixture = decode_hex(
        "789ccb48cdc9c95728ce4b2c28cec82f51a8cac94c5248cbac28292d4a55482bcacf5528a82cc9c8cf5378b263edb369ed00a9f7139f",
    );
    let expected = "hello snapshot zlib fixture from python 中文".as_bytes();
    let hash = "3a15c1dbed967e0eb32917fa63da8253f6ae1275a53c8a2792731efdc0495f47";
    let path = object_path(&root, hash);
    fs::create_dir_all(path.parent().unwrap()).await.unwrap();
    fs::write(&path, fixture).await.unwrap();
    assert_eq!(store.get(hash).await.unwrap(), expected);
    assert_eq!(sha256_hex(expected), hash);

    let empty_path = object_path(&root, SHA256_EMPTY);
    fs::create_dir_all(empty_path.parent().unwrap())
        .await
        .unwrap();
    fs::write(&empty_path, decode_hex("789c030000000001"))
        .await
        .unwrap();
    assert_eq!(store.get(SHA256_EMPTY).await.unwrap(), b"");
}

#[tokio::test]
async fn append_record_overwrites_ts_and_writes_compact_ordered_lines() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let counter = Arc::new(AtomicUsize::new(0));
    let now_counter = Arc::clone(&counter);
    let now: SnapshotClock = Arc::new(move || {
        format!(
            "2026-12-20T00:00:{:02}.000Z",
            now_counter.fetch_add(1, Ordering::SeqCst)
        )
    });
    let store = FileSnapshotStore::with_options(&root, SnapshotStoreOptions::new().with_now(now));
    let hash_a = "a".repeat(64);
    let hash_b = "b".repeat(64);

    let first = SnapshotRecord {
        id: "snap-1".to_owned(),
        phase: SnapshotPhase::Before,
        seq: 1,
        files: vec![SnapshotFile {
            path: "a.txt".to_owned(),
            op: FileChangeOp::Modify,
            before: Some(hash_a.clone()),
            after: None,
        }],
        ts: Some("stale-timestamp".to_owned()),
    };
    let second = SnapshotRecord {
        id: "snap-2".to_owned(),
        phase: SnapshotPhase::After,
        seq: 2,
        files: vec![SnapshotFile {
            path: "b.txt".to_owned(),
            op: FileChangeOp::Create,
            before: None,
            after: Some(hash_b.clone()),
        }],
        ts: None,
    };
    let third = SnapshotRecord {
        id: "snap-3".to_owned(),
        phase: SnapshotPhase::Rollback,
        seq: 3,
        files: Vec::new(),
        ts: None,
    };
    store.append_record("session_A-1", first).await.unwrap();
    store.append_record("session_A-1", second).await.unwrap();
    store.append_record("session_A-1", third).await.unwrap();

    let raw = fs::read_to_string(index_path(&root, "session_A-1"))
        .await
        .unwrap();
    assert!(raw.ends_with('\n'));
    let lines: Vec<&str> = raw.trim_end_matches('\n').split('\n').collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[0],
        format!(
            "{{\"id\":\"snap-1\",\"phase\":\"before\",\"seq\":1,\"files\":[{{\"path\":\"a.txt\",\"op\":\"modify\",\"before\":\"{hash_a}\",\"after\":null}}],\"ts\":\"2026-12-20T00:00:00.000Z\"}}"
        )
    );
    assert_eq!(
        lines[1],
        format!(
            "{{\"id\":\"snap-2\",\"phase\":\"after\",\"seq\":2,\"files\":[{{\"path\":\"b.txt\",\"op\":\"create\",\"before\":null,\"after\":\"{hash_b}\"}}],\"ts\":\"2026-12-20T00:00:01.000Z\"}}"
        )
    );
    assert_eq!(
        lines[2],
        "{\"id\":\"snap-3\",\"phase\":\"rollback\",\"seq\":3,\"files\":[],\"ts\":\"2026-12-20T00:00:02.000Z\"}"
    );

    let records = store.read_records("session_A-1").await.unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].ts.as_deref(), Some("2026-12-20T00:00:00.000Z"));
    assert_eq!(records[0].phase, SnapshotPhase::Before);
    assert_eq!(records[0].files[0].op, FileChangeOp::Modify);
    assert_eq!(records[1].ts.as_deref(), Some("2026-12-20T00:00:01.000Z"));
    assert_eq!(records[1].files[0].op, FileChangeOp::Create);
    assert_eq!(records[2].ts.as_deref(), Some("2026-12-20T00:00:02.000Z"));
    assert_eq!(records[2].phase, SnapshotPhase::Rollback);
    assert!(records[2].files.is_empty());
    assert_eq!(counter.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn read_records_skips_bad_lines_warns_exactly_and_never_rewrites_index() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&warnings);
    let store = FileSnapshotStore::with_options(
        &root,
        SnapshotStoreOptions::new().with_recovery_warning(Arc::new(move |message: &str| {
            captured.lock().unwrap().push(message.to_owned());
        })),
    );
    let path = index_path(&root, "sess");
    fs::create_dir_all(path.parent().unwrap()).await.unwrap();
    let raw = concat!(
        "{\"id\":\"ok-1\",\"phase\":\"before\",\"seq\":1,\"files\":[{\"path\":\"a.txt\",\"op\":\"create\",\"before\":null,\"after\":null}],\"ts\":\"2026-12-20T00:00:00.000Z\"}\n",
        "\n",
        "{\"id\":\"bad-phase\",\"phase\":\"weird\",\"seq\":2,\"files\":[]}\n",
        "\n",
        "not-json\n",
        "{\"id\":\"ok-2\",\"phase\":\"after\",\"seq\":3,\"files\":[],\"ts\":42,\"extra\":\"ignored\"}\n",
        "{\"id\":\"tail\",\"seq\":5,\"files\":[]}\n",
    );
    fs::write(&path, raw).await.unwrap();
    let before = fs::read(&path).await.unwrap();

    let records = store.read_records("sess").await.unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].id, "ok-1");
    assert_eq!(records[0].phase, SnapshotPhase::Before);
    assert_eq!(records[0].ts.as_deref(), Some("2026-12-20T00:00:00.000Z"));
    assert_eq!(records[1].id, "ok-2");
    assert_eq!(records[1].phase, SnapshotPhase::After);
    assert_eq!(records[1].seq, 3);
    assert_eq!(records[1].ts, None);
    assert!(records[1].files.is_empty());

    let warnings = warnings.lock().unwrap().clone();
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert_eq!(
        warnings[0],
        "Skipped invalid snapshot record at line 2 of sess index: Invalid snapshot phase"
    );
    assert!(
        warnings[1].starts_with("Skipped invalid snapshot record at line 3 of sess index: "),
        "{}",
        warnings[1]
    );
    assert!(!warnings[1].contains("(truncated tail)"));
    assert!(warnings[1].len() > "Skipped invalid snapshot record at line 3 of sess index: ".len());
    assert_eq!(
        warnings[2],
        "Skipped invalid snapshot record at line 5 of sess index (truncated tail): Invalid snapshot phase"
    );
    assert_eq!(fs::read(&path).await.unwrap(), before);

    // 无告警回调时静默跳过，行为一致。
    let silent = FileSnapshotStore::new(&root);
    assert_eq!(silent.read_records("sess").await.unwrap(), records);
}

#[tokio::test]
async fn read_records_reports_each_schema_error_in_ts_order() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&warnings);
    let store = FileSnapshotStore::with_options(
        &root,
        SnapshotStoreOptions::new().with_recovery_warning(Arc::new(move |message: &str| {
            captured.lock().unwrap().push(message.to_owned());
        })),
    );
    let path = index_path(&root, "schema");
    fs::create_dir_all(path.parent().unwrap()).await.unwrap();
    let lines = [
        "[]",
        "{\"phase\":\"before\",\"seq\":1,\"files\":[]}",
        "{\"id\":\"x\",\"seq\":1,\"files\":[]}",
        "{\"id\":\"x\",\"phase\":\"before\",\"seq\":1,\"files\":[null]}",
        "{\"id\":\"x\",\"phase\":\"before\",\"seq\":1,\"files\":[{\"path\":\"a\",\"op\":\"rename\",\"before\":null,\"after\":null}]}",
        "{\"id\":\"x\",\"phase\":\"before\",\"seq\":1,\"files\":[{\"path\":\"a\",\"op\":\"create\",\"after\":null}]}",
        "{\"id\":\"x\",\"phase\":\"before\",\"seq\":1,\"files\":[{\"path\":\"a\",\"op\":\"create\",\"before\":null}]}",
        "{\"id\":\"ok\",\"phase\":\"before\",\"seq\":1,\"files\":[]}",
    ];
    fs::write(&path, format!("{}\n", lines.join("\n")))
        .await
        .unwrap();

    let records = store.read_records("schema").await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, "ok");
    let warnings = warnings.lock().unwrap().clone();
    let expected_messages = [
        "Expected snapshot object",
        "Invalid snapshot record",
        "Invalid snapshot phase",
        "Invalid snapshot file entry",
        "Invalid snapshot file path or operation",
        "Invalid snapshot before hash",
        "Invalid snapshot after hash",
    ];
    assert_eq!(warnings.len(), expected_messages.len(), "{warnings:?}");
    for (index, message) in expected_messages.iter().enumerate() {
        assert_eq!(
            warnings[index],
            format!(
                "Skipped invalid snapshot record at line {} of schema index: {message}",
                index + 1
            )
        );
    }
}

#[tokio::test]
async fn missing_index_returns_empty_without_creating_dirs_and_bad_session_ids_fail_closed() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots-not-created");
    let store = FileSnapshotStore::new(&root);

    assert_eq!(store.read_records("missing").await.unwrap(), Vec::new());
    assert!(!root.exists());

    for bad in ["", "a b", "a/b", "a\\b", "a.b", "../evil", "会话"] {
        let error = store
            .append_record(bad, sample_record("snap", SnapshotPhase::Before, 1))
            .await
            .unwrap_err();
        assert!(
            matches!(error, SnapshotStoreError::InvalidSessionId),
            "{bad}"
        );
        assert_eq!(error.to_string(), "Invalid session id");
        let error = store.read_records(bad).await.unwrap_err();
        assert!(
            matches!(error, SnapshotStoreError::InvalidSessionId),
            "{bad}"
        );
    }
    let error = store.get("../bad").await.unwrap_err();
    assert!(matches!(error, SnapshotStoreError::InvalidHash));
    assert!(!root.exists());

    for valid in ["s", "Session-1_A"] {
        store
            .append_record(valid, sample_record("snap", SnapshotPhase::Before, 1))
            .await
            .unwrap();
        let records = store.read_records(valid).await.unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, "snap");
        assert!(index_path(&root, valid).exists());
    }
}

#[tokio::test]
async fn concurrent_puts_dedupe_without_leaving_temp_files() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let store = FileSnapshotStore::new(&root);

    let mut handles = Vec::new();
    for _ in 0..12 {
        let store = store.clone();
        handles.push(tokio::spawn(async move {
            store.put(b"shared concurrent content").await
        }));
    }
    for index in 0..8 {
        let store = store.clone();
        handles.push(tokio::spawn(async move {
            let content = format!("unique concurrent content {index}");
            let hash = store.put(content.as_bytes()).await?;
            let decoded = store.get(&hash).await?;
            assert_eq!(decoded, content.as_bytes());
            Ok::<String, SnapshotStoreError>(hash)
        }));
    }
    let mut shared_hash = None;
    let mut unique_hashes = Vec::new();
    for (index, handle) in handles.into_iter().enumerate() {
        let hash = handle.await.unwrap().unwrap();
        if index < 12 {
            assert_eq!(shared_hash.get_or_insert_with(|| hash.clone()), &hash);
        } else {
            unique_hashes.push(hash);
        }
    }
    let shared_hash = shared_hash.unwrap();
    assert_eq!(shared_hash, sha256_hex(b"shared concurrent content"));
    assert_eq!(
        store.get(&shared_hash).await.unwrap(),
        b"shared concurrent content"
    );
    unique_hashes.sort();
    unique_hashes.dedup();
    assert_eq!(unique_hashes.len(), 8);

    let files = collect_files(&root.join("objects"));
    assert_eq!(files.len(), 9);
    assert!(
        files
            .iter()
            .all(|path| !path.to_string_lossy().ends_with(".tmp"))
    );
    for file in files {
        let name = file.file_name().unwrap().to_str().unwrap();
        assert_eq!(name.len(), 62);
        assert!(
            file.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .len()
                == 2
        );
    }
}

#[tokio::test]
async fn file_store_implements_trait_and_harness_reexports_are_identical() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let store: Arc<dyn HarnessSnapshotStore> = Arc::new(FileSnapshotStore::new(&root));

    let hash = store.put(b"via trait").await.unwrap();
    assert_eq!(hash, sha256_hex(b"via trait"));
    assert_eq!(store.get(&hash).await.unwrap(), b"via trait");
    let record = sample_record("snap-1", SnapshotPhase::Before, 1);
    let via_harness: HarnessSnapshotRecord = record.clone();
    let _: SnapshotRecord = via_harness.clone();
    let phase: HarnessSnapshotPhase = SnapshotPhase::Before;
    let _: SnapshotPhase = phase;
    assert_eq!(via_harness, record);
    store.append_record("session-1", via_harness).await.unwrap();
    let records = store.read_records("session-1").await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, "snap-1");
    assert_eq!(
        store.get("not-a-hash").await.unwrap_err(),
        "Invalid snapshot hash"
    );
    assert_eq!(
        store.read_records("bad id").await.unwrap_err(),
        "Invalid session id"
    );
}

struct WriteTool;

impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }

    fn description(&self) -> &str {
        "writes a file"
    }

    fn parameters(&self) -> Map<String, Value> {
        Map::new()
    }

    fn resource(&self) -> ToolResource {
        ToolResource::Write
    }

    fn paths(&self, arguments: &Map<String, Value>) -> Vec<String> {
        arguments
            .get("path")
            .and_then(Value::as_str)
            .map(|path| vec![path.to_owned()])
            .unwrap_or_default()
    }

    fn apply_resolved_paths(
        &self,
        arguments: &Map<String, Value>,
        resolved_paths: &[String],
    ) -> Map<String, Value> {
        let mut updated = arguments.clone();
        if let Some(path) = resolved_paths.first() {
            updated.insert("path".to_owned(), Value::String(path.clone()));
        }
        updated
    }

    fn execute<'a>(
        &'a self,
        arguments: Map<String, Value>,
        _context: &'a ToolContext,
    ) -> ToolFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            let path = arguments
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new("missing path"))?
                .to_owned();
            let content = arguments
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new("missing content"))?
                .to_owned();
            fs::write(&path, content)
                .await
                .map_err(|error| ToolError::new(error.to_string()))?;
            Ok(ToolResult {
                content: "done".to_owned(),
                changed_paths: vec![path],
                ..ToolResult::default()
            })
        })
    }
}

#[tokio::test]
async fn tool_pipeline_writes_before_after_records_and_objects_through_file_store() {
    let temp = TempDir::new().unwrap();
    let project = temp.path().join("project");
    fs::create_dir_all(&project).await.unwrap();
    let snapshots_root = temp.path().join("snapshots");
    let events_path = temp.path().join("events.jsonl");
    let events = EventStore::new(&events_path);
    let snapshots = FileSnapshotStore::new(&snapshots_root);
    let options = PipelineOptions::new(
        "session-1",
        project.clone(),
        Mode::Creator,
        ApprovalMode::Auto,
        Arc::new(events.clone()),
        Arc::new(snapshots.clone()),
        vec![Arc::new(WriteTool)],
    );
    let pipeline = ToolPipeline::new(options);
    let result = pipeline
        .run(
            "write",
            json!({"path": "notes.txt", "content": "hello snapshot"}),
            "corr-1",
            None,
            Some("call-1"),
        )
        .await
        .unwrap();
    assert!(!result.is_error, "{}", result.content);
    assert_eq!(
        fs::read_to_string(project.join("notes.txt")).await.unwrap(),
        "hello snapshot"
    );

    let records = snapshots.read_records("session-1").await.unwrap();
    assert_eq!(records.len(), 2, "{records:?}");
    assert_eq!(records[0].phase, SnapshotPhase::Before);
    assert_eq!(records[1].phase, SnapshotPhase::After);
    assert_eq!(records[0].id, records[1].id);
    assert!(records[0].seq >= 1);
    assert!(records[0].ts.is_some());
    assert!(records[1].ts.is_some());

    let before_file = &records[0].files[0];
    assert!(!Path::new(&before_file.path).is_absolute());
    assert!(before_file.path.ends_with("notes.txt"));
    assert_eq!(before_file.op, FileChangeOp::Create);
    assert_eq!(before_file.before, None);
    assert_eq!(before_file.after, None);

    let after_file = &records[1].files[0];
    assert_eq!(after_file.path, before_file.path);
    assert_eq!(after_file.op, FileChangeOp::Create);
    assert_eq!(after_file.before, None);
    let after_hash = after_file.after.clone().expect("after hash");
    assert_eq!(after_hash, sha256_hex(b"hello snapshot"));
    assert_eq!(snapshots.get(&after_hash).await.unwrap(), b"hello snapshot");
    assert!(object_path(&snapshots_root, &after_hash).exists());

    let stream = events.snapshot().await.unwrap();
    assert!(
        stream
            .iter()
            .any(|record| matches!(record.event, Event::ToolCall { .. }))
    );
    assert!(
        stream
            .iter()
            .any(|record| matches!(record.event, Event::ToolResult { .. }))
    );
    let raw_index = fs::read_to_string(index_path(&snapshots_root, "session-1"))
        .await
        .unwrap();
    assert_eq!(raw_index.lines().count(), 2);

    let plan = pipeline.rollback_step(false).await.unwrap();
    assert_eq!(plan.files, vec![before_file.path.clone()]);
    assert_eq!(plan.removed, 1);
    assert_eq!(plan.restored, 0);
    assert!(!project.join("notes.txt").exists());
    let records_after_rollback = snapshots.read_records("session-1").await.unwrap();
    assert_eq!(records_after_rollback.len(), 3);
    assert_eq!(records_after_rollback[2].phase, SnapshotPhase::Rollback);
    assert_eq!(
        fs::read_to_string(index_path(&snapshots_root, "session-1"))
            .await
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[tokio::test]
async fn concurrent_append_records_keep_all_lines_valid() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("snapshots");
    let store = Arc::new(FileSnapshotStore::new(&root));
    let mut handles = Vec::new();
    for worker in 0..8u64 {
        let store = Arc::clone(&store);
        handles.push(tokio::spawn(async move {
            for round in 0..10u64 {
                let seq = worker * 10 + round + 1;
                let record = sample_record(
                    &format!("worker-{worker}-round-{round}"),
                    SnapshotPhase::Before,
                    seq,
                );
                store.append_record("sess", record).await.unwrap();
            }
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }

    let records = store.read_records("sess").await.unwrap();
    assert_eq!(records.len(), 80);
    let ids: HashSet<String> = records.iter().map(|record| record.id.clone()).collect();
    assert_eq!(ids.len(), 80);
    let raw = fs::read_to_string(index_path(&root, "sess")).await.unwrap();
    assert_eq!(raw.lines().count(), 80);
}
