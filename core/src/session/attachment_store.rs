//! 会话附件存储：将会话附件以原子写入方式保存到会话目录的 `attachments/` 下。
//!
//! 附件 ID 由调用方生成，仅允许 `[A-Za-z0-9_-]+`；写入复用 `atomic_write_file`，
//! 读者只会看到完整的新内容或旧内容。事件日志只记录附件元数据，不保存原始字节。

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::support::atomic_file::atomic_write_file;

/// 附件存取错误。
#[derive(Debug)]
pub enum AttachmentStoreError {
    /// 附件 ID 为空或包含 `[A-Za-z0-9_-]` 之外的字符。
    InvalidAttachmentId,
    /// 读写附件文件失败。
    Io(io::Error),
}

impl fmt::Display for AttachmentStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAttachmentId => f.write_str("Invalid attachment id"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for AttachmentStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidAttachmentId => None,
            Self::Io(error) => Some(error),
        }
    }
}

impl From<io::Error> for AttachmentStoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// 保存与读取会话附件字节；无运行时状态，可自由共享。
#[derive(Debug, Clone, Copy, Default)]
pub struct AttachmentStore;

impl AttachmentStore {
    /// 创建附件存储句柄。
    pub const fn new() -> Self {
        Self
    }

    /// 保存附件字节；`attachments/` 不存在时自动创建。
    pub async fn put(
        &self,
        session_directory: &Path,
        attachment_id: &str,
        content: impl AsRef<[u8]>,
    ) -> Result<(), AttachmentStoreError> {
        let path = attachment_path(session_directory, attachment_id)?;
        atomic_write_file(&path, content).await?;
        Ok(())
    }

    /// 读取会话附件；缺失时返回 `AttachmentStoreError::Io`。
    pub async fn get(
        &self,
        session_directory: &Path,
        attachment_id: &str,
    ) -> Result<Vec<u8>, AttachmentStoreError> {
        let path = attachment_path(session_directory, attachment_id)?;
        Ok(tokio::fs::read(path).await?)
    }
}

fn attachment_path(
    session_directory: &Path,
    attachment_id: &str,
) -> Result<PathBuf, AttachmentStoreError> {
    if !is_valid_attachment_id(attachment_id) {
        return Err(AttachmentStoreError::InvalidAttachmentId);
    }
    Ok(session_directory.join("attachments").join(attachment_id))
}

fn is_valid_attachment_id(attachment_id: &str) -> bool {
    !attachment_id.is_empty()
        && attachment_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_attachment_ids() {
        for valid in ["a", "0123456789abcdef0123456789abcdef", "A-b_C9", "-", "_"] {
            assert!(is_valid_attachment_id(valid), "{valid}");
        }
        for invalid in [
            "", "a/b", "a\\b", "../a", "..", ".", "a b", "a\n", "a.b", "é", "中文", "a\0b",
        ] {
            assert!(!is_valid_attachment_id(invalid), "{invalid:?}");
        }
    }

    #[test]
    fn builds_attachment_path_under_attachments_directory() {
        let session = Path::new("sessions").join("s1");
        assert_eq!(
            attachment_path(&session, "abc-1").unwrap(),
            session.join("attachments").join("abc-1")
        );
    }

    #[test]
    fn rejects_invalid_attachment_ids_before_touching_disk() {
        let error = attachment_path(Path::new("session"), "../escape").unwrap_err();
        assert!(matches!(&error, AttachmentStoreError::InvalidAttachmentId));
        assert_eq!(error.to_string(), "Invalid attachment id");
    }

    #[test]
    fn io_error_exposes_source_and_display() {
        let error = AttachmentStoreError::from(io::Error::new(io::ErrorKind::NotFound, "missing"));
        assert_eq!(error.to_string(), "missing");
        assert!(std::error::Error::source(&error).is_some());
    }
}
