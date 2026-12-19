//! 差异计算与展示数据。

pub mod line_diff;

pub use line_diff::{
    ChangeSummary, DecodedDiffText, DiffHunk, DiffLine, DiffLineKind, DiffOptions, DiffResult,
    FileChangeEntry, decode_diff_text, diff_lines, looks_binary, summarize_change_stats,
};
