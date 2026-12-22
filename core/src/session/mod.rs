//! 会话持久化（事件流、快照对象库）与图片/附件存储（逐步迁移原 `packages/core/src/session/`）。

pub mod attachment_store;
pub mod event_store;
pub mod image_file;
pub mod image_url;
pub(crate) mod project_dir;
pub mod session_export;
pub mod session_id;
pub mod session_lease;
pub mod session_manager;
pub mod session_meta;
pub mod session_title;
pub mod snapshot_store;

pub use attachment_store::{AttachmentStore, AttachmentStoreError};
pub use event_store::{
    ConversationEventsPage, DURABLE_FLUSH_MS, EventClock, EventPageOptions, EventReadOptions,
    EventStore, EventStoreError, EventStoreOptions, EventSubscription, EventWarningCallback,
    HANDLE_IDLE_MS, NewEvent,
};
pub use image_file::{ImageFileError, SessionImageInput, prepare_image_buffer, prepare_image_file};
pub(crate) use image_file::{encode_base64, validate_image_buffer};
pub use image_url::{
    ImageUrlError, ImageUrlLookup, ImageUrlOptions, is_blocked_address, prepare_image_url,
    prepare_image_url_with_options,
};
pub use project_dir::{
    WorkspaceRootsError, normalize_project_root, normalize_workspace_roots, project_dir_name,
};
pub use session_export::{
    SessionExportFormat, SessionExportMeta, SessionExportResult, render_session_export,
    render_session_export_at,
};
pub use session_id::{
    RandomBytes, SESSION_ID_LENGTH, SESSION_ID_MAX_TIMESTAMP, SessionIdError, create_session_id,
    create_session_id_at,
};
pub use session_lease::{
    DEFAULT_HEARTBEAT_MS, DEFAULT_STALE_MS, HeartbeatErrorCallback, LEASE_FILENAME,
    ProcessAliveChecker, SessionBusyError, SessionLease, SessionLeaseClock, SessionLeaseError,
    SessionLeaseOptions, SessionLeaseOwner,
};
pub use session_manager::{
    CreateSessionOptions, ForkResult, Session, SessionManager, SessionManagerClock,
    SessionManagerError, SessionManagerOptions,
};
pub use session_meta::{
    HEAD_WINDOW_BYTES, STATE_FILENAME, STREAM_FILENAME, SessionMeta, SessionMetaError,
    SessionState, TAIL_WINDOW_BYTES, derive_session_meta, is_valid_session_id, read_session_meta,
    read_session_state,
};
pub use session_title::{
    DEFAULT_SESSION_TITLE, SESSION_TITLE_LIMIT, UNTITLED_SESSION_TITLE, first_line,
    first_user_text_from_lines, is_unnamed_session_title, resolve_session_title,
    sanitize_session_title,
};
pub use snapshot_store::{
    FileSnapshotStore, SnapshotClock, SnapshotFile, SnapshotFuture, SnapshotPhase, SnapshotRecord,
    SnapshotStore, SnapshotStoreError, SnapshotStoreOptions, SnapshotWarningCallback,
};
