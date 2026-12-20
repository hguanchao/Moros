//! 会话持久化（事件流、快照对象库）与图片/附件存储（逐步迁移原 `packages/core/src/session/`）。

pub mod attachment_store;
pub mod event_store;
pub mod image_file;
pub(crate) mod project_dir;
pub mod session_lease;
pub mod snapshot_store;

pub use attachment_store::{AttachmentStore, AttachmentStoreError};
pub use event_store::{
    ConversationEventsPage, DURABLE_FLUSH_MS, EventClock, EventPageOptions, EventReadOptions,
    EventStore, EventStoreError, EventStoreOptions, EventSubscription, EventWarningCallback,
    HANDLE_IDLE_MS, NewEvent,
};
pub(crate) use image_file::validate_image_buffer;
pub use image_file::{ImageFileError, SessionImageInput, prepare_image_buffer, prepare_image_file};
pub use project_dir::{normalize_project_root, project_dir_name};
pub use session_lease::{
    DEFAULT_HEARTBEAT_MS, DEFAULT_STALE_MS, HeartbeatErrorCallback, LEASE_FILENAME,
    ProcessAliveChecker, SessionBusyError, SessionLease, SessionLeaseClock, SessionLeaseError,
    SessionLeaseOptions, SessionLeaseOwner,
};
pub use snapshot_store::{
    FileSnapshotStore, SnapshotClock, SnapshotFile, SnapshotFuture, SnapshotPhase, SnapshotRecord,
    SnapshotStore, SnapshotStoreError, SnapshotStoreOptions, SnapshotWarningCallback,
};
