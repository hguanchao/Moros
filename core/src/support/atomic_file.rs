//! 以同目录临时文件 + rename 原子替换目标文件。
//!
//! 直接写目标文件在崩溃或断电时会留下半截内容；先写临时名、`sync_all` 落盘再 rename，
//! 读者要么看到旧内容，要么看到完整的新内容。临时文件以排他标志创建，避免并发互相覆盖。
//!
//! Windows 上 rename 覆盖目标不是原子操作：目标正被其他句柄读取（并发读投影、杀软扫描）
//! 时会短暂返回 EPERM / EACCES / EBUSY。这类失败按退避重试即可，直接抛出去会让一次正常的
//! 列表读取变成写入失败。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::fs;
use tokio::io::AsyncWriteExt;

/// 替换目标文件的最大尝试次数。
const REPLACE_ATTEMPTS: u32 = 5;
/// 退避基数：第 n 次重试等 n × 20ms，总等待不超过 300ms。
const REPLACE_BACKOFF_MS: u64 = 20;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 原子写入 `path`（父目录不存在时递归创建）；内容可以是字符串或字节。
pub async fn atomic_write_file(path: &Path, content: impl AsRef<[u8]>) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).await?;

    let temporary = temporary_path(path);
    let result = write_temp_and_replace(&temporary, path, content.as_ref()).await;
    if result.is_err() {
        let _ = fs::remove_file(&temporary).await;
    }
    result
}

async fn write_temp_and_replace(temporary: &Path, path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary)
        .await?;
    file.write_all(content).await?;
    file.sync_all().await?;
    drop(file);
    replace_file(temporary, path).await
}

/// 与目标同目录的临时文件名：进程号 + 进程内自增计数 + 纳秒时间戳，免去 uuid 依赖。
fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    name.push(format!(".{}.{counter}.{nanos}.tmp", std::process::id()));
    PathBuf::from(name)
}

async fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    replace_file_with(from, to, REPLACE_BACKOFF_MS, |from, to| async move {
        fs::rename(from, to).await
    })
    .await
}

/// rename 覆盖目标；遇到瞬时的占用错误按 `backoff_ms × attempt` 退避重试。
async fn replace_file_with<F, Fut>(
    from: &Path,
    to: &Path,
    backoff_ms: u64,
    mut rename: F,
) -> io::Result<()>
where
    F: FnMut(PathBuf, PathBuf) -> Fut,
    Fut: std::future::Future<Output = io::Result<()>>,
{
    let mut attempt: u32 = 1;
    loop {
        match rename(from.to_path_buf(), to.to_path_buf()).await {
            Ok(()) => return Ok(()),
            Err(error) if attempt < REPLACE_ATTEMPTS && is_transient_replace_error(&error) => {
                let delay = backoff_ms * u64::from(attempt);
                tokio::time::sleep(Duration::from_millis(delay)).await;
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// 目标文件被其他句柄占用时的瞬时错误，重试通常能成功。
fn is_transient_replace_error(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(windows)]
    const TRANSIENT_CODES: &[i32] = &[5, 32, 33]; // ERROR_ACCESS_DENIED / SHARING_VIOLATION / LOCK_VIOLATION
    #[cfg(unix)]
    const TRANSIENT_CODES: &[i32] = &[16]; // EBUSY
    #[cfg(not(any(windows, unix)))]
    const TRANSIENT_CODES: &[i32] = &[];
    error
        .raw_os_error()
        .is_some_and(|code| TRANSIENT_CODES.contains(&code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[tokio::test]
    async fn retries_transient_rename_errors_then_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("temp.tmp");
        let to = dir.path().join("target.txt");
        std::fs::write(&from, "data").unwrap();

        let attempts = AtomicU32::new(0);
        replace_file_with(&from, &to, 0, |from, to| {
            let attempt = attempts.fetch_add(1, Ordering::Relaxed) + 1;
            async move {
                if attempt < 3 {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "busy"));
                }
                fs::rename(from, to).await
            }
        })
        .await
        .unwrap();

        assert_eq!(attempts.load(Ordering::Relaxed), 3);
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "data");
        assert!(!from.exists());
    }

    #[tokio::test]
    async fn gives_up_after_max_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("temp.tmp");
        let to = dir.path().join("target.txt");

        let attempts = AtomicU32::new(0);
        let error = replace_file_with(&from, &to, 0, |_from, _to| {
            attempts.fetch_add(1, Ordering::Relaxed);
            async { Err(io::Error::new(io::ErrorKind::PermissionDenied, "EPERM")) }
        })
        .await
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(attempts.load(Ordering::Relaxed), REPLACE_ATTEMPTS);
    }

    #[tokio::test]
    async fn does_not_retry_non_transient_errors() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("temp.tmp");
        let to = dir.path().join("target.txt");

        let attempts = AtomicU32::new(0);
        let error = replace_file_with(&from, &to, 0, |_from, _to| {
            attempts.fetch_add(1, Ordering::Relaxed);
            async { Err(io::Error::new(io::ErrorKind::NotFound, "missing")) }
        })
        .await
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn classifies_transient_replace_errors() {
        assert!(is_transient_replace_error(&io::Error::new(
            io::ErrorKind::PermissionDenied,
            "busy"
        )));
        assert!(!is_transient_replace_error(&io::Error::new(
            io::ErrorKind::NotFound,
            "missing"
        )));
    }
}
