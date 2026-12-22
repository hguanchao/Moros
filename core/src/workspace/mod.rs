//! Workspace file listing, reading and recursive watching.

mod files;
mod watch;

pub use files::{
    IGNORED_DIRECTORIES, ListDirectoryOptions, ReadFileBytesResult, ReadTextFileOptions,
    ReadTextFileResult, WorkspaceEntry, WorkspaceEntryKind, WorkspaceError, assert_workspace_root,
    list_directory, read_file_bytes, read_text_file, read_text_file_at, to_posix_path,
};
pub use watch::{
    DEFAULT_DEBOUNCE_MS, MAX_BATCH, WorkspaceWatch, WorkspaceWatchErrorCallback,
    WorkspaceWatchOptions, watch_workspace,
};
