//! 内容寻址快照对象库与每会话快照索引（对应原 `packages/core/src/session/snapshot-store.ts`）。
//!
//! 对象按明文 SHA-256 寻址，zlib 压缩后存到 `objects/<哈希前 2 位>/<其余>`；先写临时文件并
//! `sync_all`，再原子改名发布，目标已存在直接去重。每会话一份 `idx/<sessionId>.jsonl`
//! append-only 索引，写入时覆盖 `ts` 并刷盘；读取逐行容错，坏行跳过告警但绝不改写文件。
//! 同时定义管线使用的 [`SnapshotStore`] 端口与快照记录类型，真实实现为 [`FileSnapshotStore`]。

use std::fmt;
use std::future::Future;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::events::FileChangeOp;
use crate::session::event_store::{EventClock, EventWarningCallback, current_iso8601};
use crate::support::fs_error::is_missing_path;

/// 快照时间戳来源：返回形如 `2026-12-20T00:00:00.000Z` 的 ISO8601 字符串。
pub type SnapshotClock = EventClock;
/// 快照索引坏行告警回调。
pub type SnapshotWarningCallback = EventWarningCallback;

/// 快照仓库操作的 future（借用 store；`put` 同时借用内容）。
pub type SnapshotFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

/// 快照对象库 + 记录日志端口（对应 TS `SnapshotStore` 在管线中的用法）。
pub trait SnapshotStore: Send + Sync {
    /// 内容寻址写入，返回内容哈希。
    fn put<'a>(&'a self, content: &'a [u8]) -> SnapshotFuture<'a, String>;
    /// 按哈希读取原始字节。
    fn get<'a>(&'a self, hash: &'a str) -> SnapshotFuture<'a, Vec<u8>>;
    /// 追加一条快照记录。
    fn append_record<'a>(
        &'a self,
        session_id: &'a str,
        record: SnapshotRecord,
    ) -> SnapshotFuture<'a, ()>;
    /// 读取会话全部快照记录（按写入顺序）。
    fn read_records<'a>(&'a self, session_id: &'a str) -> SnapshotFuture<'a, Vec<SnapshotRecord>>;
}

/// 快照记录阶段：写入前、写入后、回滚。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SnapshotPhase {
    Before,
    After,
    Rollback,
}

/// 快照中单个文件的变更描述。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFile {
    pub path: String,
    pub op: FileChangeOp,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// 一次快照记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRecord {
    pub id: String,
    pub phase: SnapshotPhase,
    pub seq: u64,
    pub files: Vec<SnapshotFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<String>,
}

/// 快照存储选项（对应 TS `SnapshotStore` 构造参数的可选部分）。
#[derive(Clone, Default)]
pub struct SnapshotStoreOptions {
    /// 缺省为系统 UTC 时间（毫秒精度）。
    pub now: Option<SnapshotClock>,
    /// 索引坏行告警；缺省静默。
    pub on_recovery_warning: Option<SnapshotWarningCallback>,
}

impl SnapshotStoreOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置索引记录时间戳来源。
    pub fn with_now(mut self, now: SnapshotClock) -> Self {
        self.now = Some(now);
        self
    }

    /// 设置坏行恢复告警回调。
    pub fn with_recovery_warning(mut self, on_recovery_warning: SnapshotWarningCallback) -> Self {
        self.on_recovery_warning = Some(on_recovery_warning);
        self
    }
}

/// 快照对象库与索引操作错误。
#[derive(Debug)]
pub enum SnapshotStoreError {
    Io(std::io::Error),
    Serialize(serde_json::Error),
    InvalidHash,
    InvalidSessionId,
    Integrity(String),
    Decompress { hash: String, message: String },
    Blocking(String),
}

impl fmt::Display for SnapshotStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Serialize(error) => error.fmt(formatter),
            Self::InvalidHash => formatter.write_str("Invalid snapshot hash"),
            Self::InvalidSessionId => formatter.write_str("Invalid session id"),
            Self::Integrity(hash) => {
                write!(formatter, "Snapshot object integrity check failed: {hash}")
            }
            Self::Decompress { hash, message } => {
                write!(
                    formatter,
                    "Failed to decompress snapshot object {hash}: {message}"
                )
            }
            Self::Blocking(message) => {
                write!(formatter, "Snapshot blocking task failed: {message}")
            }
        }
    }
}

impl std::error::Error for SnapshotStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Serialize(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for SnapshotStoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for SnapshotStoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Serialize(error)
    }
}

struct Inner {
    root: PathBuf,
    now: SnapshotClock,
    on_recovery_warning: Option<SnapshotWarningCallback>,
}

/// 磁盘上的内容寻址快照仓库（`Clone` 共享同一配置，无内存状态）。
#[derive(Clone)]
pub struct FileSnapshotStore {
    inner: Arc<Inner>,
}

impl fmt::Debug for FileSnapshotStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileSnapshotStore")
            .field("root", &self.inner.root)
            .finish_non_exhaustive()
    }
}

impl FileSnapshotStore {
    /// 用默认选项创建（系统 UTC 时钟、坏行静默跳过）。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_options(root, SnapshotStoreOptions::default())
    }

    /// 用指定时钟与告警回调创建。
    pub fn with_options(root: impl Into<PathBuf>, options: SnapshotStoreOptions) -> Self {
        let now = options
            .now
            .unwrap_or_else(|| Arc::new(current_iso8601) as SnapshotClock);
        Self {
            inner: Arc::new(Inner {
                root: root.into(),
                now,
                on_recovery_warning: options.on_recovery_warning,
            }),
        }
    }

    /// 内容寻址写入，返回内容的 SHA-256 十六进制哈希。
    pub async fn put(&self, content: &[u8]) -> Result<String, SnapshotStoreError> {
        let hash = sha256_hex(content);
        let target = self.object_path(&hash);
        let directory = target
            .parent()
            .expect("snapshot object path always has a shard directory");
        fs::create_dir_all(directory).await?;
        match fs::metadata(&target).await {
            Ok(_) => return Ok(hash),
            Err(error) if is_missing_path(&error) => {}
            Err(error) => return Err(error.into()),
        }
        let compressed = compress_zlib(content.to_vec()).await?;
        let file_name = target
            .file_name()
            .and_then(|name| name.to_str())
            .expect("snapshot object hash is valid UTF-8");
        let temporary = directory.join(format!("{file_name}.{}.tmp", Uuid::new_v4()));
        let publish = async {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .await?;
            file.write_all(&compressed).await?;
            file.flush().await?;
            file.sync_all().await?;
            drop(file);
            match fs::rename(&temporary, &target).await {
                Ok(()) => Ok(()),
                // 并发写入同一内容：对象已由另一写者发布。
                // Windows 在目标已存在时可能报 EEXIST 或 ERROR_ACCESS_DENIED（5）等，
                // 只有目标确实已存在才按去重成功处理，其他 rename 错误照常上抛。
                Err(error) => {
                    if fs::metadata(&target).await.is_ok() {
                        let _ = fs::remove_file(&temporary).await;
                        Ok(())
                    } else {
                        Err(error)
                    }
                }
            }
        }
        .await;
        if publish.is_err() {
            let _ = fs::remove_file(&temporary).await;
        }
        publish?;
        Ok(hash)
    }

    /// 按哈希读取并校验完整性，返回原始字节。
    pub async fn get(&self, hash: &str) -> Result<Vec<u8>, SnapshotStoreError> {
        if !is_valid_hash(hash) {
            return Err(SnapshotStoreError::InvalidHash);
        }
        let compressed = fs::read(self.object_path(hash)).await?;
        let owned_hash = hash.to_owned();
        let content = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
            let mut decoder = ZlibDecoder::new(compressed.as_slice());
            let mut output = Vec::new();
            decoder
                .read_to_end(&mut output)
                .map_err(|error| error.to_string())?;
            Ok(output)
        })
        .await
        .map_err(|error| SnapshotStoreError::Blocking(error.to_string()))?
        .map_err(|message| SnapshotStoreError::Decompress {
            hash: owned_hash.clone(),
            message,
        })?;
        if sha256_hex(&content) != hash {
            return Err(SnapshotStoreError::Integrity(hash.to_owned()));
        }
        Ok(content)
    }

    /// 追加一条快照索引记录（写入时间以当前时钟覆盖 `ts`）。
    pub async fn append_record(
        &self,
        session_id: &str,
        mut record: SnapshotRecord,
    ) -> Result<(), SnapshotStoreError> {
        let path = self.index_path(session_id)?;
        let directory = path.parent().expect("snapshot index path has idx dir");
        fs::create_dir_all(directory).await?;
        record.ts = Some((self.inner.now)());
        let mut line = serde_json::to_string(&record)?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .await?;
        let result = async {
            file.write_all(line.as_bytes()).await?;
            file.flush().await?;
            file.sync_all().await?;
            Ok::<(), std::io::Error>(())
        }
        .await;
        result?;
        Ok(())
    }

    /// 读取会话全部合法快照记录；坏行跳过并告警，缺失索引返回空。
    pub async fn read_records(
        &self,
        session_id: &str,
    ) -> Result<Vec<SnapshotRecord>, SnapshotStoreError> {
        let path = self.index_path(session_id)?;
        let text = match fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(error) if is_missing_path(&error) => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let lines: Vec<&str> = text.split('\n').filter(|line| !line.is_empty()).collect();
        let mut records = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            match parse_snapshot_record(line) {
                Ok(record) => records.push(record),
                Err(message) => {
                    if let Some(callback) = &self.inner.on_recovery_warning {
                        let truncated = if index + 1 == lines.len() {
                            " (truncated tail)"
                        } else {
                            ""
                        };
                        callback(&format!(
                            "Skipped invalid snapshot record at line {} of {session_id} index{truncated}: {message}",
                            index + 1
                        ));
                    }
                }
            }
        }
        Ok(records)
    }

    fn object_path(&self, hash: &str) -> PathBuf {
        self.inner
            .root
            .join("objects")
            .join(&hash[..2])
            .join(&hash[2..])
    }

    fn index_path(&self, session_id: &str) -> Result<PathBuf, SnapshotStoreError> {
        if !is_valid_session_id(session_id) {
            return Err(SnapshotStoreError::InvalidSessionId);
        }
        Ok(self
            .inner
            .root
            .join("idx")
            .join(format!("{session_id}.jsonl")))
    }
}

impl SnapshotStore for FileSnapshotStore {
    fn put<'a>(&'a self, content: &'a [u8]) -> SnapshotFuture<'a, String> {
        Box::pin(async move {
            FileSnapshotStore::put(self, content)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn get<'a>(&'a self, hash: &'a str) -> SnapshotFuture<'a, Vec<u8>> {
        Box::pin(async move {
            FileSnapshotStore::get(self, hash)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn append_record<'a>(
        &'a self,
        session_id: &'a str,
        record: SnapshotRecord,
    ) -> SnapshotFuture<'a, ()> {
        Box::pin(async move {
            FileSnapshotStore::append_record(self, session_id, record)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn read_records<'a>(&'a self, session_id: &'a str) -> SnapshotFuture<'a, Vec<SnapshotRecord>> {
        Box::pin(async move {
            FileSnapshotStore::read_records(self, session_id)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

async fn compress_zlib(content: Vec<u8>) -> Result<Vec<u8>, SnapshotStoreError> {
    tokio::task::spawn_blocking(move || -> Result<Vec<u8>, std::io::Error> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&content)?;
        encoder.finish()
    })
    .await
    .map_err(|error| SnapshotStoreError::Blocking(error.to_string()))?
    .map_err(SnapshotStoreError::Io)
}

fn sha256_hex(content: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(content);
    let mut output = String::with_capacity(64);
    for byte in digest {
        output.push(HEX[usize::from(byte >> 4)] as char);
        output.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    output
}

fn is_valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn parse_snapshot_record(line: &str) -> Result<SnapshotRecord, String> {
    let value: Value = serde_json::from_str(line).map_err(|error| error.to_string())?;
    snapshot_record_schema(&value)
}

/// 按 TS `snapshotRecordSchema` 的校验顺序重建记录，保持精确错误文案。
fn snapshot_record_schema(value: &Value) -> Result<SnapshotRecord, String> {
    let Value::Object(record) = value else {
        return Err("Expected snapshot object".to_owned());
    };
    let id = record
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Invalid snapshot record".to_owned())?;
    let seq = record
        .get("seq")
        .and_then(integer_seq)
        .ok_or_else(|| "Invalid snapshot record".to_owned())?;
    let raw_files = record
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| "Invalid snapshot record".to_owned())?;
    let phase = match record.get("phase").and_then(Value::as_str) {
        Some("before") => SnapshotPhase::Before,
        Some("after") => SnapshotPhase::After,
        Some("rollback") => SnapshotPhase::Rollback,
        _ => return Err("Invalid snapshot phase".to_owned()),
    };
    let mut files = Vec::with_capacity(raw_files.len());
    for value in raw_files {
        let Value::Object(file) = value else {
            return Err("Invalid snapshot file entry".to_owned());
        };
        let path = file
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| "Invalid snapshot file path or operation".to_owned())?;
        let op = match file.get("op").and_then(Value::as_str) {
            Some("create") => FileChangeOp::Create,
            Some("modify") => FileChangeOp::Modify,
            Some("delete") => FileChangeOp::Delete,
            _ => return Err("Invalid snapshot file path or operation".to_owned()),
        };
        let before = optional_hash(file.get("before"), "Invalid snapshot before hash")?;
        let after = optional_hash(file.get("after"), "Invalid snapshot after hash")?;
        files.push(SnapshotFile {
            path: path.to_owned(),
            op,
            before,
            after,
        });
    }
    let ts = record.get("ts").and_then(Value::as_str).map(str::to_owned);
    Ok(SnapshotRecord {
        id: id.to_owned(),
        phase,
        seq,
        files,
        ts,
    })
}

/// JS `Number.isInteger` 接受 `1.0` / `1e2`；Rust 记录 `seq: u64` 只接受非负整数。
fn integer_seq(value: &Value) -> Option<u64> {
    let Value::Number(number) = value else {
        return None;
    };
    if let Some(seq) = number.as_u64() {
        return Some(seq);
    }
    let float = number.as_f64()?;
    const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0;
    if float.is_finite() && float.fract() == 0.0 && (0.0..TWO_POW_64).contains(&float) {
        Some(float as u64)
    } else {
        None
    }
}

fn optional_hash(value: Option<&Value>, error: &'static str) -> Result<Option<String>, String> {
    match value {
        Some(Value::String(hash)) => Ok(Some(hash.clone())),
        Some(Value::Null) => Ok(None),
        _ => Err(error.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn valid_value() -> Value {
        json!({
            "id": "snapshot-1",
            "phase": "after",
            "seq": 2,
            "files": [{
                "path": "a.txt",
                "op": "modify",
                "before": "a".repeat(64),
                "after": null
            }],
            "ts": "2026-12-20T00:00:00.000Z",
            "ignored": true
        })
    }

    #[test]
    fn schema_validates_in_ts_order_and_keeps_exact_messages() {
        for value in [json!(null), json!([]), json!(true), json!("x")] {
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Expected snapshot object"
            );
        }
        for mut value in [
            {
                let mut value = valid_value();
                value.as_object_mut().unwrap().remove("id");
                value
            },
            {
                let mut value = valid_value();
                value["id"] = json!(1);
                value
            },
            {
                let mut value = valid_value();
                value["seq"] = json!("2");
                value
            },
            {
                let mut value = valid_value();
                value["seq"] = json!(-1);
                value
            },
            {
                let mut value = valid_value();
                value["seq"] = json!(1.5);
                value
            },
            {
                let mut value = valid_value();
                value["files"] = json!({});
                value
            },
        ] {
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Invalid snapshot record"
            );
            // 校验顺序：record 校验先于 phase。
            value["phase"] = json!("bad");
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Invalid snapshot record"
            );
        }

        for phase in [json!("bad"), json!(null), json!(1)] {
            let mut value = valid_value();
            value["phase"] = phase;
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Invalid snapshot phase"
            );
        }
        let mut value = valid_value();
        value.as_object_mut().unwrap().remove("phase");
        assert_eq!(
            snapshot_record_schema(&value).unwrap_err(),
            "Invalid snapshot phase"
        );

        for entry in [json!(null), json!([]), json!("file")] {
            let mut value = valid_value();
            value["files"] = json!([entry]);
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Invalid snapshot file entry"
            );
        }

        for (field, bad) in [
            ("path", json!(1)),
            ("op", json!("rename")),
            ("op", json!(null)),
        ] {
            let mut value = valid_value();
            value["files"][0][field] = bad;
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Invalid snapshot file path or operation"
            );
        }
        let mut missing_path = valid_value();
        missing_path["files"][0]
            .as_object_mut()
            .unwrap()
            .remove("path");
        assert_eq!(
            snapshot_record_schema(&missing_path).unwrap_err(),
            "Invalid snapshot file path or operation"
        );

        for bad in [None, Some(json!(1)), Some(json!({}))] {
            let mut value = valid_value();
            match bad {
                None => {
                    value["files"][0].as_object_mut().unwrap().remove("before");
                }
                Some(bad) => value["files"][0]["before"] = bad,
            }
            // before 先于 after 校验：两者同时非法时仍报 before。
            value["files"][0]["after"] = json!(2);
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Invalid snapshot before hash"
            );
        }
        for bad in [None, Some(json!(2)), Some(json!(true))] {
            let mut value = valid_value();
            value["files"][0]["before"] = json!(null);
            match bad {
                None => {
                    value["files"][0].as_object_mut().unwrap().remove("after");
                }
                Some(bad) => value["files"][0]["after"] = bad,
            }
            assert_eq!(
                snapshot_record_schema(&value).unwrap_err(),
                "Invalid snapshot after hash"
            );
        }
    }

    #[test]
    fn schema_rebuilds_only_known_fields() {
        let record = snapshot_record_schema(&valid_value()).unwrap();
        assert_eq!(
            record,
            SnapshotRecord {
                id: "snapshot-1".to_owned(),
                phase: SnapshotPhase::After,
                seq: 2,
                files: vec![SnapshotFile {
                    path: "a.txt".to_owned(),
                    op: FileChangeOp::Modify,
                    before: Some("a".repeat(64)),
                    after: None,
                }],
                ts: Some("2026-12-20T00:00:00.000Z".to_owned()),
            }
        );

        let mut value = valid_value();
        value["ts"] = json!(123);
        value["seq"] = json!(2.0);
        value["files"][0]["op"] = json!("delete");
        value["files"][0]["before"] = json!(null);
        value["files"][0]["after"] = json!("b".repeat(64));
        let record = snapshot_record_schema(&value).unwrap();
        assert_eq!(record.seq, 2);
        assert_eq!(record.ts, None);
        assert_eq!(record.files[0].op, FileChangeOp::Delete);
        assert_eq!(record.files[0].before, None);
        assert_eq!(record.files[0].after, Some("b".repeat(64)));

        let mut scientific = valid_value();
        scientific["seq"] = json!(1e2);
        assert_eq!(snapshot_record_schema(&scientific).unwrap().seq, 100);
    }

    #[test]
    fn schema_serialization_matches_ts_shape() {
        let record = SnapshotRecord {
            id: "snapshot-1".to_owned(),
            phase: SnapshotPhase::Before,
            seq: 1,
            files: vec![SnapshotFile {
                path: "a.txt".to_owned(),
                op: FileChangeOp::Create,
                before: None,
                after: None,
            }],
            ts: None,
        };
        assert_eq!(
            serde_json::to_string(&record).unwrap(),
            r#"{"id":"snapshot-1","phase":"before","seq":1,"files":[{"path":"a.txt","op":"create","before":null,"after":null}]}"#
        );
        let with_ts = SnapshotRecord {
            ts: Some("2026-12-20T00:00:00.000Z".to_owned()),
            ..record
        };
        assert_eq!(
            serde_json::to_string(&with_ts).unwrap(),
            r#"{"id":"snapshot-1","phase":"before","seq":1,"files":[{"path":"a.txt","op":"create","before":null,"after":null}],"ts":"2026-12-20T00:00:00.000Z"}"#
        );
    }

    #[test]
    fn validators_and_sha256_vectors() {
        assert!(is_valid_hash(&"a".repeat(64)));
        assert!(is_valid_hash(&"0123456789abcdef".repeat(4)));
        assert!(!is_valid_hash(&"A".repeat(64)));
        assert!(!is_valid_hash(&"a".repeat(63)));
        assert!(!is_valid_hash(&"g".repeat(64)));
        assert!(!is_valid_hash(""));

        for session_id in ["s", "a-b_C9", "0"] {
            assert!(is_valid_session_id(session_id));
        }
        for session_id in ["", "a b", "a/b", "a\\b", "a.b", "会话", "../x"] {
            assert!(!is_valid_session_id(session_id));
        }

        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn options_builders_and_default_clock() {
        let options = SnapshotStoreOptions::new();
        assert!(options.now.is_none());
        assert!(options.on_recovery_warning.is_none());

        let clock: SnapshotClock = Arc::new(|| "fixed".to_owned());
        let warnings: SnapshotWarningCallback = Arc::new(|_| {});
        let options = SnapshotStoreOptions::new()
            .with_now(clock.clone())
            .with_recovery_warning(warnings.clone());
        assert!(Arc::ptr_eq(options.now.as_ref().unwrap(), &clock));
        assert!(Arc::ptr_eq(
            options.on_recovery_warning.as_ref().unwrap(),
            &warnings
        ));

        let store = FileSnapshotStore::new("snapshots-root");
        let timestamp = (store.inner.now)();
        assert_eq!(timestamp.len(), 24);
        assert!(timestamp.ends_with('Z'));
    }

    #[test]
    fn error_display_matches_contract() {
        assert_eq!(
            SnapshotStoreError::InvalidHash.to_string(),
            "Invalid snapshot hash"
        );
        assert_eq!(
            SnapshotStoreError::InvalidSessionId.to_string(),
            "Invalid session id"
        );
        assert_eq!(
            SnapshotStoreError::Integrity("f".repeat(64)).to_string(),
            format!("Snapshot object integrity check failed: {}", "f".repeat(64))
        );
        assert_eq!(
            SnapshotStoreError::Decompress {
                hash: "abc".to_owned(),
                message: "bad".to_owned(),
            }
            .to_string(),
            "Failed to decompress snapshot object abc: bad"
        );
        let json_error = serde_json::from_str::<Value>("{").unwrap_err();
        assert_eq!(
            SnapshotStoreError::Serialize(json_error).to_string(),
            "EOF while parsing an object at line 1 column 1"
        );
    }
}
