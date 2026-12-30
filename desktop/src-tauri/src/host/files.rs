//! 文件选择与外部文件读取白名单；对应旧 Electron `filesPick` / `#pickedFiles`。

use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use moros_core::config::UiLanguage;
use serde::{Deserialize, Serialize};

use crate::host::images::PreparedImage;

/// 与旧 IPC `fileReadPicked` 参数校验 `z.string().max(4096)` 对齐（按 UTF-16 码元计数）。
pub const MAX_PICKED_PATH_UTF16_UNITS: usize = 4096;

/// 未通过系统对话框挑选过的外部文件拒绝文案。
pub const NOT_PICKED_FILE_MESSAGE: &str =
    "File was not picked in this session; pick it again to attach it";

/// 「本地文件 / 本地文件夹」的挑选结果：图片已预处理成附件，其余文件/文件夹返回路径供引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PickedAttachment {
    Image { image: PreparedImage },
    File { path: String, name: String },
    Directory { path: String, name: String },
}

/// 本次运行内通过系统对话框挑过的外部文件（归一化绝对路径）；读取白名单的唯一来源。
#[derive(Default)]
pub struct PickedFiles {
    paths: HashSet<String>,
}

impl PickedFiles {
    /// 归一化并登记路径，返回存储的归一化字符串。
    pub fn remember(&mut self, path: &Path) -> io::Result<String> {
        let normalized = normalize_absolute_path(path)?;
        let key = normalized.to_string_lossy().into_owned();
        self.paths.insert(key.clone());
        Ok(key)
    }

    /// 判断路径（归一化后）是否在本次运行的白名单中。
    pub fn contains(&self, path: &Path) -> bool {
        normalize_absolute_path(path)
            .map(|normalized| self.paths.contains(normalized.to_string_lossy().as_ref()))
            .unwrap_or(false)
    }
}

/// 与 Electron `/\.(png|jpe?g|webp|gif)$/i` 对齐的图片扩展名判断。
pub fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

/// 与 Node `path.basename` 对齐的显示文件名；没有文件名段时回落整个路径。
pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_owned()
}

/// 与 Electron `#english()` 对齐的文件对话框标题。
pub fn file_dialog_title_for(language: UiLanguage, system_prefers_chinese: bool) -> &'static str {
    match language {
        UiLanguage::En => "Add file",
        UiLanguage::ZhCn => "添加文件",
        UiLanguage::Auto if system_prefers_chinese => "添加文件",
        UiLanguage::Auto => "Add file",
    }
}

/// 把路径变为绝对路径并按 Node `path.resolve` 的词法规则消解 `.` 与 `..`（不访问文件系统）。
fn normalize_absolute_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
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
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moros_core::events::ImageMediaType;

    #[test]
    fn picked_attachment_serializes_contract_shape() {
        let image = PickedAttachment::Image {
            image: PreparedImage {
                id: "image-1".to_owned(),
                media_type: ImageMediaType::Png,
                width: 10,
                height: 20,
                bytes: 1,
                data_url: "data:image/png;base64,AA==".to_owned(),
            },
        };
        assert_eq!(
            serde_json::to_value(image).unwrap(),
            serde_json::json!({
                "kind": "image",
                "image": {
                    "id": "image-1",
                    "mediaType": "image/png",
                    "width": 10,
                    "height": 20,
                    "bytes": 1,
                    "dataUrl": "data:image/png;base64,AA=="
                }
            })
        );
        let file = PickedAttachment::File {
            path: "C:/tmp/notes.txt".to_owned(),
            name: "notes.txt".to_owned(),
        };
        let directory = PickedAttachment::Directory {
            path: "C:/tmp/docs".to_owned(),
            name: "docs".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(directory).unwrap(),
            serde_json::json!({
                "kind": "directory",
                "path": "C:/tmp/docs",
                "name": "docs"
            })
        );
        assert_eq!(
            serde_json::to_value(file).unwrap(),
            serde_json::json!({
                "kind": "file",
                "path": "C:/tmp/notes.txt",
                "name": "notes.txt"
            })
        );
    }

    #[test]
    fn image_extension_matches_electron_regex() {
        assert!(is_image_path("/tmp/a.PNG"));
        assert!(is_image_path(r"C:\tmp\b.JPG"));
        assert!(is_image_path("c.jpeg"));
        assert!(is_image_path("/tmp/d.WebP"));
        assert!(is_image_path("e.gif"));
        assert!(!is_image_path("/tmp/f.svg"));
        assert!(!is_image_path("/tmp/g.txt"));
        assert!(!is_image_path("/tmp/h.png.bak"));
        assert!(!is_image_path("/tmp/noext"));
        assert_eq!(file_name(r"C:\tmp\notes.txt"), "notes.txt");
        assert_eq!(file_name("/tmp/photo.png"), "photo.png");
    }

    #[test]
    fn picked_files_tracks_normalized_paths() {
        let base = std::env::temp_dir().join("moros-picked-files-test");
        let direct = base.join("sub").join("..").join("notes.txt");
        let equivalent = base.join("notes.txt");
        let mut picked = PickedFiles::default();

        let stored = picked.remember(&direct).unwrap();
        assert_eq!(stored, equivalent.to_string_lossy());
        assert!(picked.contains(&equivalent));
        assert!(picked.contains(&base.join(".").join("notes.txt")));
        assert!(!picked.contains(&base.join("other.txt")));
    }

    #[test]
    fn file_dialog_title_matches_language_choice() {
        assert_eq!(file_dialog_title_for(UiLanguage::En, true), "Add file");
        assert_eq!(file_dialog_title_for(UiLanguage::ZhCn, false), "添加文件");
        assert_eq!(file_dialog_title_for(UiLanguage::Auto, true), "添加文件");
        assert_eq!(file_dialog_title_for(UiLanguage::Auto, false), "Add file");
    }
}
