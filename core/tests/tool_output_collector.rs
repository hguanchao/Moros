use std::fs;
use std::path::PathBuf;

use moros_core::tools::{
    DEFAULT_SPILL_THRESHOLD, OutputCollector, OutputCollectorOptions, READ_RESULT_MAX_BYTES,
    SPILL_READBACK_MAX_BYTES,
};
use tempfile::tempdir;

fn options(
    threshold: usize,
    directory: Option<PathBuf>,
    name: &str,
    max_bytes: Option<usize>,
) -> OutputCollectorOptions {
    OutputCollectorOptions {
        threshold,
        directory,
        name: name.to_string(),
        max_bytes,
    }
}

fn numbered_lines(count: usize, width: usize) -> String {
    (1..=count)
        .map(|index| format!("line-{index} {}", "x".repeat(width)))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn collector_constants_match_ts_contract() {
    assert_eq!(DEFAULT_SPILL_THRESHOLD, 32 * 1024);
    assert_eq!(SPILL_READBACK_MAX_BYTES, 64 * 1024);
    assert_eq!(READ_RESULT_MAX_BYTES, 16 * 1024);
}

#[tokio::test]
async fn inline_output_below_threshold_is_returned_unchanged() {
    let dir = tempdir().unwrap();
    let mut collector = OutputCollector::new(options(
        4096,
        Some(dir.path().to_path_buf()),
        "1-bash",
        None,
    ));

    collector.write("hello\nworld\n").await.unwrap();
    let collected = collector.finish().await.unwrap();

    assert_eq!(collected.text, "hello\nworld\n");
    assert_eq!(collected.spill_path, None);
    assert!(!collected.truncated);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn output_above_threshold_spills_with_preview_and_read_hint() {
    let dir = tempdir().unwrap();
    let body = numbered_lines(200, 40);
    let bytes = body.len();
    let mut collector = OutputCollector::new(options(
        1024,
        Some(dir.path().to_path_buf()),
        "7-web_fetch",
        None,
    ));

    collector.write(&body).await.unwrap();
    let collected = collector.finish().await.unwrap();

    let spill_path = collected.spill_path.expect("spill path");
    assert!(spill_path.exists());
    assert_eq!(fs::read_to_string(&spill_path).unwrap(), body);
    assert!(!collected.truncated);
    assert!(collected.text.contains(&format!(
        "Full output saved to {} (200 lines, {bytes} bytes)",
        spill_path.display()
    )));
    assert!(
        collected
            .text
            .contains("Preview (first 2 KB, then last 1 KB):")
    );
    assert!(collected.text.contains("line-1 "));
    assert!(collected.text.contains("line-200 "));
    assert!(!collected.text.contains("line-100 "));
    assert!(collected.text.contains(
        "[Read the file with the read tool when the preview is not enough; offset is a line number and one read returns at most 16 KiB.]"
    ));
    let file_name = spill_path.file_name().unwrap().to_string_lossy();
    assert!(file_name.starts_with("7-web_fetch-"), "{file_name}");
    assert!(file_name.ends_with(".log"), "{file_name}");
}

#[tokio::test]
async fn spills_append_multiple_chunks_in_order() {
    let dir = tempdir().unwrap();
    let mut collector =
        OutputCollector::new(options(10, Some(dir.path().to_path_buf()), "chunks", None));

    collector.write("alpha\n").await.unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

    collector.write("beta\n").await.unwrap();
    collector.write("gamma\n").await.unwrap();
    let collected = collector.finish().await.unwrap();

    let spill_path = collected.spill_path.expect("spill path");
    assert_eq!(
        fs::read_to_string(&spill_path).unwrap(),
        "alpha\nbeta\ngamma\n"
    );
    assert!(collected.text.contains("(3 lines, 17 bytes)"));
    assert!(collected.text.contains("alpha"));
    assert!(collected.text.contains("gamma"));
    assert!(!collected.truncated);
}

#[tokio::test]
async fn line_count_handles_trailing_newline() {
    let dir = tempdir().unwrap();
    for (name, body, expected) in [
        ("no-trailing", "a\nb\nc", "(3 lines, 5 bytes)"),
        ("with-trailing", "a\nb\nc\n", "(3 lines, 6 bytes)"),
    ] {
        let mut collector =
            OutputCollector::new(options(1, Some(dir.path().to_path_buf()), name, None));
        collector.write(body).await.unwrap();
        let collected = collector.finish().await.unwrap();
        assert!(
            collected.text.contains(expected),
            "missing {expected:?} in {:?}",
            collected.text
        );
        assert_eq!(
            fs::read_to_string(collected.spill_path.unwrap()).unwrap(),
            body
        );
    }
}

#[tokio::test]
async fn threshold_zero_disables_spill_and_truncates_at_max_bytes() {
    let dir = tempdir().unwrap();
    let mut collector = OutputCollector::new(options(
        0,
        Some(dir.path().to_path_buf()),
        "3-read",
        Some(2048),
    ));

    collector.write(&"y".repeat(8192)).await.unwrap();
    let collected = collector.finish().await.unwrap();

    assert_eq!(collected.spill_path, None);
    assert!(collected.truncated);
    assert!(collected.text.contains("Output truncated"));
    assert_eq!(
        collected.text,
        format!(
            "{}\n[Output truncated at the configured safety limit.]",
            "y".repeat(2048)
        )
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn directory_none_disables_spill_even_above_threshold() {
    let mut collector = OutputCollector::new(options(1, None, "no-directory", None));
    collector.write("hello\nworld").await.unwrap();
    let collected = collector.finish().await.unwrap();

    assert_eq!(collected.text, "hello\nworld");
    assert_eq!(collected.spill_path, None);
    assert!(!collected.truncated);
}

#[tokio::test]
async fn truncation_respects_utf8_boundaries() {
    let mut collector = OutputCollector::new(options(0, None, "utf8-cut", Some(4)));
    collector.write("ab汉字").await.unwrap();
    let collected = collector.finish().await.unwrap();
    assert_eq!(
        collected.text,
        "ab\n[Output truncated at the configured safety limit.]"
    );
    assert!(collected.truncated);

    let mut collector = OutputCollector::new(options(0, None, "utf8-boundary", Some(5)));
    collector.write("ab汉字").await.unwrap();
    let collected = collector.finish().await.unwrap();
    assert_eq!(
        collected.text,
        "ab汉\n[Output truncated at the configured safety limit.]"
    );

    let mut collector = OutputCollector::new(options(0, None, "emoji-cut", Some(3)));
    collector.write("😀😀").await.unwrap();
    let collected = collector.finish().await.unwrap();
    assert_eq!(
        collected.text,
        "\n[Output truncated at the configured safety limit.]"
    );
    assert!(collected.truncated);
}

#[tokio::test]
async fn spill_previews_respect_utf8_boundaries() {
    let dir = tempdir().unwrap();
    let body = format!(
        "{}{}{}",
        "汉".repeat(800),
        "a".repeat(100),
        "汉".repeat(500)
    );
    let mut collector = OutputCollector::new(options(
        1024,
        Some(dir.path().to_path_buf()),
        "utf8-preview",
        None,
    ));

    collector.write(&body).await.unwrap();
    let collected = collector.finish().await.unwrap();
    let spill_path = collected.spill_path.expect("spill path");
    assert_eq!(fs::read_to_string(&spill_path).unwrap(), body);
    assert!(!collected.text.contains('\u{FFFD}'));
    assert!(collected.text.contains("(1 lines, 4000 bytes)"));

    let head_marker = "Preview (first 2 KB, then last 1 KB):\n";
    let head_start = collected.text.find(head_marker).unwrap() + head_marker.len();
    let middle = collected.text[head_start..].find("\n...\n").unwrap() + head_start;
    let tail_start = middle + "\n...\n".len();
    let tail_end = collected.text[tail_start..]
        .find("\n[Read the file")
        .unwrap()
        + tail_start;

    assert_eq!(&collected.text[head_start..middle], "汉".repeat(682));
    assert_eq!(&collected.text[tail_start..tail_end], "汉".repeat(341));
}

#[tokio::test]
async fn zero_max_bytes_marks_truncated_with_empty_prefix() {
    let mut collector = OutputCollector::new(options(0, None, "zero-max", Some(0)));
    collector.write("abc").await.unwrap();
    let collected = collector.finish().await.unwrap();

    assert_eq!(
        collected.text,
        "\n[Output truncated at the configured safety limit.]"
    );
    assert!(collected.truncated);
    assert_eq!(collected.spill_path, None);
}

#[tokio::test]
async fn spill_name_is_sanitized_and_directory_is_created_recursively() {
    let root = tempdir().unwrap();
    let directory = root.path().join("nested").join("spill");
    let name = "7-web fetch/测试😀";
    let mut collector = OutputCollector::new(options(1, Some(directory.clone()), name, None));

    collector.write("hello").await.unwrap();
    let collected = collector.finish().await.unwrap();

    let spill_path = collected.spill_path.expect("spill path");
    assert!(directory.is_dir());
    assert_eq!(spill_path.parent(), Some(directory.as_path()));
    let expected_prefix = format!("7-web_fetch{}-", "_".repeat(5));
    let file_name = spill_path.file_name().unwrap().to_string_lossy();
    assert!(
        file_name.starts_with(&expected_prefix),
        "unexpected file name {file_name:?}, expected prefix {expected_prefix:?}"
    );
    assert!(file_name.ends_with(".log"));
    assert_eq!(fs::read_to_string(&spill_path).unwrap(), "hello");
}

#[tokio::test]
async fn truncated_spill_notice_includes_safety_limit_and_ignores_late_chunks() {
    let dir = tempdir().unwrap();
    let mut collector = OutputCollector::new(options(
        10,
        Some(dir.path().to_path_buf()),
        "cap",
        Some(100),
    ));

    collector.write(&"z".repeat(500)).await.unwrap();
    collector.write("more").await.unwrap();
    let collected = collector.finish().await.unwrap();

    assert!(collected.truncated);
    let spill_path = collected.spill_path.expect("spill path");
    assert_eq!(fs::read_to_string(&spill_path).unwrap(), "z".repeat(100));
    assert!(collected.text.contains("(1 lines, 100 bytes)"));
    assert!(
        collected
            .text
            .contains("[Output truncated at the configured safety limit.]")
    );
    assert!(collected.text.contains("one read returns at most 16 KiB."));
}
