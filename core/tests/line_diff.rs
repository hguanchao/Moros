//! `diff::line_diff` 的公开行为测试（对应原 `change-stats.test.ts`，并补齐 diff 展示契约）。

use std::collections::HashMap;
use std::io;

use moros_core::diff::{
    ChangeSummary, DiffHunk, DiffLineKind, DiffOptions, FileChangeEntry, decode_diff_text,
    diff_lines, looks_binary, summarize_change_stats,
};

async fn summarize(entries: &[FileChangeEntry], store: &HashMap<String, Vec<u8>>) -> ChangeSummary {
    summarize_change_stats(entries, |hash| {
        Box::pin(async move {
            store.get(hash).cloned().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Snapshot not found: {hash}"),
                )
            })
        })
    })
    .await
}

fn entry(path: &str, before: Option<&str>, after: Option<&str>) -> FileChangeEntry {
    FileChangeEntry {
        path: path.to_string(),
        before: before.map(str::to_string),
        after: after.map(str::to_string),
    }
}

fn line_rows(hunk: &DiffHunk) -> Vec<(DiffLineKind, Option<usize>, Option<usize>, &str)> {
    hunk.lines
        .iter()
        .map(|line| (line.kind, line.old_line, line.new_line, line.text.as_str()))
        .collect()
}

#[tokio::test]
async fn change_stats_dedupe_paths_uses_first_before_and_last_after() {
    let mut store = HashMap::new();
    store.insert("v0".into(), b"a\nb\n".to_vec());
    store.insert("v1".into(), b"a\nb\nc\n".to_vec());
    store.insert("v2".into(), b"a\nb\nc\nd\n".to_vec());
    let entries = [
        entry("f.txt", Some("v0"), Some("v1")),
        entry("f.txt", Some("v1"), Some("v2")),
    ];

    let summary = summarize(&entries, &store).await;

    assert_eq!(
        summary,
        ChangeSummary {
            files: 1,
            added: 2,
            removed: 0
        }
    );
}

#[tokio::test]
async fn change_stats_skips_new_then_deleted_file() {
    let store = HashMap::new();
    let entries = [entry("tmp.txt", None, None)];
    assert_eq!(
        summarize(&entries, &store).await,
        ChangeSummary {
            files: 0,
            added: 0,
            removed: 0
        }
    );
}

#[tokio::test]
async fn change_stats_new_file_counts_all_lines_added() {
    let mut store = HashMap::new();
    store.insert("content".into(), b"line1\nline2\n".to_vec());
    let entries = [entry("new.txt", None, Some("content"))];
    assert_eq!(
        summarize(&entries, &store).await,
        ChangeSummary {
            files: 1,
            added: 2,
            removed: 0
        }
    );
}

#[tokio::test]
async fn change_stats_deleted_file_counts_all_lines_removed() {
    let mut store = HashMap::new();
    store.insert("content".into(), b"line1\nline2\n".to_vec());
    let entries = [entry("old.txt", Some("content"), None)];
    assert_eq!(
        summarize(&entries, &store).await,
        ChangeSummary {
            files: 1,
            added: 0,
            removed: 2
        }
    );
}

#[tokio::test]
async fn change_stats_keeps_blank_lines_as_real_changes() {
    let mut store = HashMap::new();
    store.insert("before".into(), b"a\n\n\nb".to_vec());
    store.insert("after".into(), b"a\nb".to_vec());
    let entries = [entry("blank.txt", Some("before"), Some("after"))];
    assert_eq!(
        summarize(&entries, &store).await,
        ChangeSummary {
            files: 1,
            added: 0,
            removed: 2
        }
    );
}

#[tokio::test]
async fn change_stats_accumulates_across_files() {
    let mut store = HashMap::new();
    store.insert("a0".into(), b"x\n".to_vec());
    store.insert("a1".into(), b"x\ny\n".to_vec());
    store.insert("b0".into(), b"p\nq\n".to_vec());
    store.insert("b1".into(), b"p\n".to_vec());
    let entries = [
        entry("a.txt", Some("a0"), Some("a1")),
        entry("b.txt", Some("b0"), Some("b1")),
    ];
    assert_eq!(
        summarize(&entries, &store).await,
        ChangeSummary {
            files: 2,
            added: 1,
            removed: 1
        }
    );
}

#[tokio::test]
async fn change_stats_skips_missing_snapshots() {
    let mut store = HashMap::new();
    store.insert("good".into(), b"ok\n".to_vec());
    let entries = [
        entry("broken.txt", Some(&"0".repeat(64)), Some("good")),
        entry("good.txt", None, Some("good")),
    ];
    assert_eq!(
        summarize(&entries, &store).await,
        ChangeSummary {
            files: 1,
            added: 1,
            removed: 0
        }
    );
}

#[test]
fn replaces_line_and_normalizes_crlf() {
    let diff = diff_lines(
        Some("a\r\nb\r\n"),
        Some("a\r\nc\r\n"),
        DiffOptions::default(),
    );

    assert_eq!(diff.added, 1);
    assert_eq!(diff.removed, 1);
    assert!(!diff.binary);
    assert!(!diff.degraded);
    assert_eq!(diff.before_bytes, 6);
    assert_eq!(diff.after_bytes, 6);
    assert_eq!(diff.hunks.len(), 1);
    let hunk = &diff.hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (1, 2, 1, 2)
    );
    assert_eq!(
        line_rows(hunk),
        vec![
            (DiffLineKind::Equal, Some(1), Some(1), "a"),
            (DiffLineKind::Remove, Some(2), None, "b"),
            (DiffLineKind::Add, None, Some(2), "c"),
        ]
    );
}

#[test]
fn splits_hunks_with_three_lines_of_context() {
    let before: Vec<String> = (1..=20).map(|i| format!("line{i}")).collect();
    let mut after = before.clone();
    after[4] = "changed5".into();
    after[15] = "changed16".into();
    let before = format!("{}\n", before.join("\n"));
    let after = format!("{}\n", after.join("\n"));

    let diff = diff_lines(Some(&before), Some(&after), DiffOptions::default());

    assert_eq!(diff.added, 2);
    assert_eq!(diff.removed, 2);
    assert_eq!(diff.hunks.len(), 2);
    let first = &diff.hunks[0];
    assert_eq!(
        (
            first.old_start,
            first.old_count,
            first.new_start,
            first.new_count
        ),
        (2, 7, 2, 7)
    );
    assert_eq!(first.lines.len(), 8);
    assert_eq!(first.lines[0].text, "line2");
    assert_eq!(first.lines.last().unwrap().text, "line8");
    let second = &diff.hunks[1];
    assert_eq!(
        (
            second.old_start,
            second.old_count,
            second.new_start,
            second.new_count
        ),
        (13, 7, 13, 7)
    );
    assert_eq!(second.lines[0].text, "line13");
    assert_eq!(second.lines.last().unwrap().text, "line19");
}

#[test]
fn merges_nearby_changes_into_one_hunk() {
    let before: Vec<String> = (1..=20).map(|i| format!("line{i}")).collect();
    let mut after = before.clone();
    after[4] = "changed5".into();
    after[8] = "changed9".into();
    let before = format!("{}\n", before.join("\n"));
    let after = format!("{}\n", after.join("\n"));

    let diff = diff_lines(Some(&before), Some(&after), DiffOptions::default());

    assert_eq!(diff.hunks.len(), 1);
    let hunk = &diff.hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (2, 11, 2, 11)
    );
    assert_eq!(hunk.lines.first().unwrap().text, "line2");
    assert_eq!(hunk.lines.last().unwrap().text, "line12");
}

#[test]
fn new_file_starts_old_range_at_zero() {
    let diff = diff_lines(None, Some("line1\nline2\n"), DiffOptions::default());

    assert_eq!(diff.added, 2);
    assert_eq!(diff.removed, 0);
    assert_eq!(diff.hunks.len(), 1);
    let hunk = &diff.hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (0, 0, 1, 2)
    );
    assert_eq!(
        line_rows(hunk),
        vec![
            (DiffLineKind::Add, None, Some(1), "line1"),
            (DiffLineKind::Add, None, Some(2), "line2"),
        ]
    );
}

#[test]
fn deleted_file_starts_new_range_at_zero() {
    let diff = diff_lines(Some("line1\nline2\n"), None, DiffOptions::default());

    assert_eq!(diff.added, 0);
    assert_eq!(diff.removed, 2);
    let hunk = &diff.hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (1, 2, 0, 0)
    );
    assert_eq!(
        line_rows(hunk),
        vec![
            (DiffLineKind::Remove, Some(1), None, "line1"),
            (DiffLineKind::Remove, Some(2), None, "line2"),
        ]
    );
}

#[test]
fn identical_and_empty_texts_produce_no_hunks() {
    let same = diff_lines(Some("a\nb\n"), Some("a\nb\n"), DiffOptions::default());
    assert!(same.hunks.is_empty());
    assert_eq!((same.added, same.removed), (0, 0));
    assert!(!same.binary && !same.degraded);
    assert_eq!((same.before_bytes, same.after_bytes), (4, 4));

    let empty = diff_lines(Some(""), Some(""), DiffOptions::default());
    assert!(empty.hunks.is_empty());
    assert_eq!((empty.before_bytes, empty.after_bytes), (0, 0));
}

#[test]
fn binary_option_returns_empty_hunks_and_keeps_byte_counts() {
    let diff = diff_lines(
        Some("ignored"),
        Some("also ignored"),
        DiffOptions {
            binary: true,
            before_bytes: Some(5),
            after_bytes: Some(7),
        },
    );

    assert!(diff.binary);
    assert!(!diff.degraded);
    assert!(diff.hunks.is_empty());
    assert_eq!((diff.added, diff.removed), (0, 0));
    assert_eq!((diff.before_bytes, diff.after_bytes), (5, 7));
}

#[test]
fn degrades_to_whole_replace_when_middle_exceeds_matrix_limit() {
    // 2001 × 2001 = 4,004,001 > 4,000,000：中间段退化为全删 + 全增。
    let before: Vec<String> = (0..2001).map(|i| format!("a{i}")).collect();
    let after: Vec<String> = (0..2001).map(|i| format!("b{i}")).collect();
    let before = before.join("\n");
    let after = after.join("\n");

    let diff = diff_lines(Some(&before), Some(&after), DiffOptions::default());

    assert!(diff.degraded);
    assert_eq!(diff.added, 2001);
    assert_eq!(diff.removed, 2001);
    assert_eq!(diff.hunks.len(), 1);
    let hunk = &diff.hunks[0];
    assert_eq!(hunk.lines.len(), 4002);
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (1, 2001, 1, 2001)
    );
    assert!(
        hunk.lines[..2001]
            .iter()
            .all(|line| line.kind == DiffLineKind::Remove)
    );
    assert!(
        hunk.lines[2001..]
            .iter()
            .all(|line| line.kind == DiffLineKind::Add)
    );
}

#[test]
fn result_serializes_with_camel_case_and_omits_missing_line_numbers() {
    let diff = diff_lines(None, Some("hello\n"), DiffOptions::default());
    let json = serde_json::to_value(&diff).unwrap();

    assert_eq!(json["added"], 1);
    assert_eq!(json["removed"], 0);
    assert_eq!(json["binary"], false);
    assert_eq!(json["degraded"], false);
    assert_eq!(json["beforeBytes"], 0);
    assert_eq!(json["afterBytes"], 6);
    let hunk = &json["hunks"][0];
    assert_eq!(hunk["oldStart"], 0);
    assert_eq!(hunk["oldCount"], 0);
    assert_eq!(hunk["newStart"], 1);
    assert_eq!(hunk["newCount"], 1);
    let line = &hunk["lines"][0];
    assert_eq!(line["kind"], "add");
    assert_eq!(line["newLine"], 1);
    assert_eq!(line["text"], "hello");
    assert!(line.get("oldLine").is_none());
}

#[test]
fn looks_binary_sniffs_only_first_8_kib_for_nul() {
    assert!(!looks_binary(None));
    assert!(!looks_binary(Some(b"")));
    assert!(!looks_binary(Some(b"hello")));
    assert!(looks_binary(Some(b"a\0b")));

    let mut boundary = vec![b'a'; 8 * 1024];
    boundary.push(0);
    assert!(!looks_binary(Some(&boundary)));

    let mut inside = vec![b'a'; 8 * 1024 - 1];
    inside.push(0);
    assert!(looks_binary(Some(&inside)));
}

#[test]
fn decode_diff_text_handles_null_binary_truncation_and_lossy_utf8() {
    let none = decode_diff_text(None, None);
    assert_eq!((none.text, none.binary, none.bytes), (None, false, 0));

    let empty = decode_diff_text(Some(b""), None);
    assert_eq!(empty.text.as_deref(), Some(""));
    assert!(!empty.binary);
    assert_eq!(empty.bytes, 0);

    let binary = decode_diff_text(Some(b"\0abc"), None);
    assert_eq!(binary.text, None);
    assert!(binary.binary);
    assert_eq!(binary.bytes, 4);

    let truncated = decode_diff_text(Some(b"abcdef"), Some(3));
    assert_eq!(truncated.text.as_deref(), Some("abc"));
    assert_eq!(truncated.bytes, 6);

    let split_utf8 = decode_diff_text(Some("héllo".as_bytes()), Some(2));
    assert_eq!(split_utf8.text.as_deref(), Some("h\u{FFFD}"));
    assert_eq!(split_utf8.bytes, 6);
}
