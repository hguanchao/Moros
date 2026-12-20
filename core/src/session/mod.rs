//! 会话图片校验与附件存储（逐步迁移原 `packages/core/src/session/`）。

pub mod attachment_store;
pub mod image_file;
pub(crate) mod project_dir;

pub use attachment_store::{AttachmentStore, AttachmentStoreError};
pub(crate) use image_file::validate_image_buffer;
pub use image_file::{ImageFileError, SessionImageInput, prepare_image_buffer, prepare_image_file};
pub use project_dir::{normalize_project_root, project_dir_name};
