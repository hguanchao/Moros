//! 项目路径归一化（对应原 `session/project-dir.ts` 的 `normalizeProjectRoot`）。
//!
//! 仅做词法层面的路径解析，不访问文件系统、不解析符号链接；Windows 下统一
//! 转为小写，便于把不同大小写写法的同一目录映射到同一个信任/缓存键。

use std::path::{Component, Path, PathBuf};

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

#[cfg(test)]
mod tests {
    use super::*;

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
