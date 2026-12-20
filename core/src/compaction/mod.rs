//! 上下文压缩：在请求前按上下文预算把旧消息折叠为摘要或降级丢弃。
//!
//! 对应原 `compaction/compactor.ts`。

pub mod compactor;

pub use compactor::{
    CompactionEventFuture, CompactionEventSink, CompactionOptions, CompactionResult,
    ContextCompactor, SummaryGenerator, estimate_tokens,
};
