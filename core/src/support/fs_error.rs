//! 文件系统错误分类：区分「目标不存在」与真正的 I/O 失败。

use std::io::{Error, ErrorKind};

/// 目标文件或目录不存在（ENOENT）。
#[inline]
pub fn is_missing_path(error: &Error) -> bool {
    error.kind() == ErrorKind::NotFound
}

/// 路径不存在，或路径中间有一段是文件（ENOENT / ENOTDIR）。
#[inline]
pub fn is_not_found(error: &Error) -> bool {
    is_missing_path(error) || error.kind() == ErrorKind::NotADirectory
}

/// 目标是目录，而调用方按文件读写（EISDIR）。
#[inline]
pub fn is_directory_error(error: &Error) -> bool {
    error.kind() == ErrorKind::IsADirectory
}

/// 排他创建时目标已存在（EEXIST）。
#[inline]
pub fn is_exists(error: &Error) -> bool {
    error.kind() == ErrorKind::AlreadyExists
}
