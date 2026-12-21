//! 项目路径归一化（对应原 `session/project-dir.ts` 的 `normalizeProjectRoot`）。
//!
//! 仅做词法层面的路径解析，不访问文件系统、不解析符号链接；Windows 下统一
//! 转为小写，便于把不同大小写写法的同一目录映射到同一个信任/缓存键。

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// 多根工作区配置错误。文案对齐原 TS `normalizeWorkspaceRoots`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceRootsError {
    Empty,
    FirstRootNotPrimary,
}

impl std::fmt::Display for WorkspaceRootsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(formatter, "At least one workspace root is required"),
            Self::FirstRootNotPrimary => write!(
                formatter,
                "The first workspace root must be the primary workspace root"
            ),
        }
    }
}

impl std::error::Error for WorkspaceRootsError {}

/// 等价 Node `path.resolve(path)` 的词法绝对化：相对路径基于当前目录，
/// 消解 `.` / `..`，去掉重复与尾随分隔符，不读取文件系统。
pub(crate) fn resolve_project_path(path: &Path) -> PathBuf {
    let absolute = match std::path::absolute(path) {
        Ok(absolute) => absolute,
        Err(_) => match std::env::current_dir() {
            Ok(current_dir) => current_dir.join(path),
            Err(_) => path.to_path_buf(),
        },
    };

    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// 工作区根目录的规范化形式：词法绝对化后，Windows 整体转为小写，
/// 其他平台保留原有大小写。
pub fn normalize_project_root(root: &Path) -> PathBuf {
    let resolved = resolve_project_path(root);
    if cfg!(windows) {
        PathBuf::from(resolved.to_string_lossy().to_lowercase())
    } else {
        resolved
    }
}

/// 项目目录名：规范化项目路径的 SHA-256 前 16 位小写 hex。
///
/// 与 TS `projectDirName` 一致：哈希输入为 UTF-8 字节；刻意不可逆，
/// 同一项目的大小写/相对写法归一化后落到同一目录。
pub fn project_dir_name(root: &Path) -> String {
    let normalized = normalize_project_root(root);
    let digest = Sha256::digest(normalized.to_string_lossy().as_bytes());
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(16);
    for byte in &digest[..8] {
        name.push(HEX[usize::from(byte >> 4)] as char);
        name.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    name
}

/// 归一化全部可访问的沙箱根：保留原始大小写与路径写法，去重按平台规则。
///
/// 主根是会话的 `workspaceRoot`（缺省为 `projectRoot`），`roots[0]` 必须与之相同；
/// `roots` 为 `None` 时等价于只有主根；空列表或首根不一致返回错误。
pub fn normalize_workspace_roots(
    primary_root: &Path,
    roots: Option<&[PathBuf]>,
) -> Result<Vec<PathBuf>, WorkspaceRootsError> {
    let primary = resolve_project_path(primary_root);
    let configured: Vec<PathBuf> = match roots {
        Some(roots) => roots.to_vec(),
        None => vec![primary.clone()],
    };
    if configured.is_empty() {
        return Err(WorkspaceRootsError::Empty);
    }
    let normalized: Vec<PathBuf> = configured
        .iter()
        .map(|root| resolve_project_path(root))
        .collect();
    if normalize_project_root(&normalized[0]) != normalize_project_root(&primary) {
        return Err(WorkspaceRootsError::FirstRootNotPrimary);
    }
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(normalized.len());
    for root in normalized {
        let key = normalize_project_root(&root);
        if seen.insert(key) {
            result.push(root);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_short_lowercase_hex_project_dir_name() {
        let name = project_dir_name(Path::new(r"E:\Temp\MorosMemoryProject"));
        assert_eq!(name.len(), 16);
        assert!(
            name.chars()
                .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
        );
        if cfg!(windows) {
            assert_eq!(name, "f91ef6d21da6732c");
            assert_eq!(
                project_dir_name(Path::new(r"e:\temp\morosmemoryproject")),
                name
            );
        }
    }

    #[test]
    fn resolves_dot_and_parent_components_without_trailing_separators() {
        let base = std::env::temp_dir().join("MorosProjectDir");
        let resolved = resolve_project_path(&base.join("sub").join(".").join("inner"));
        assert_eq!(
            resolved,
            resolve_project_path(&base.join("sub").join("inner"))
        );
        assert!(
            !resolved
                .to_string_lossy()
                .ends_with(std::path::MAIN_SEPARATOR)
        );
    }

    #[test]
    fn defaults_workspace_roots_to_primary() {
        let primary = std::env::temp_dir().join("MorosRootsPrimary");
        let roots = normalize_workspace_roots(&primary, None).unwrap();
        assert_eq!(roots, vec![resolve_project_path(&primary)]);
    }

    #[test]
    fn rejects_empty_or_mismatched_workspace_roots() {
        let primary = std::env::temp_dir().join("MorosRootsPrimary");
        let other = std::env::temp_dir().join("MorosRootsOther");
        assert_eq!(
            normalize_workspace_roots(&primary, Some(&[])).unwrap_err(),
            WorkspaceRootsError::Empty
        );
        assert_eq!(
            normalize_workspace_roots(&primary, Some(std::slice::from_ref(&other))).unwrap_err(),
            WorkspaceRootsError::FirstRootNotPrimary
        );
        assert_eq!(
            normalize_workspace_roots(&primary, Some(&[other.clone(), primary.clone()]))
                .unwrap_err(),
            WorkspaceRootsError::FirstRootNotPrimary
        );
    }

    #[test]
    fn normalizes_deduplicates_and_preserves_first_spelling() {
        let base = std::env::temp_dir().join("MorosRootsPrimary");
        let secondary = std::env::temp_dir().join("MorosRootsSecondary");
        let duplicate = secondary.join("inner").join("..");
        let primary_duplicate = base.join(".");
        let roots = normalize_workspace_roots(
            &base,
            Some(&[primary_duplicate, secondary.clone(), duplicate]),
        )
        .unwrap();
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0], resolve_project_path(&base));
        assert_eq!(roots[1], resolve_project_path(&secondary));

        if cfg!(windows) {
            let upper_secondary = PathBuf::from(secondary.to_string_lossy().to_uppercase());
            let roots = normalize_workspace_roots(
                &base,
                Some(&[base.join("."), secondary.clone(), upper_secondary]),
            )
            .unwrap();
            assert_eq!(roots.len(), 2);
            assert_eq!(roots[1], resolve_project_path(&secondary));
        }
    }

    #[test]
    fn normalizes_case_only_on_windows() {
        let root = std::env::temp_dir().join("MorosProjectDirCase");
        let normalized = normalize_project_root(&root);
        if cfg!(windows) {
            assert_eq!(
                normalized.to_string_lossy(),
                normalized.to_string_lossy().to_lowercase()
            );
            let upper = root.to_string_lossy().to_uppercase();
            assert_eq!(normalize_project_root(Path::new(&upper)), normalized);
            assert_eq!(
                normalize_project_root(Path::new(r"C:\Foo\Bar\")),
                normalize_project_root(Path::new(r"C:\Foo\Bar"))
            );
        } else {
            assert_eq!(normalized, root);
        }
    }
}
