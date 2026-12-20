use moros_core::events::{EventRecord, Mode};
use moros_core::session::{
    SessionExportFormat, SessionExportMeta, SessionExportResult, render_session_export,
    render_session_export_at,
};

const EXPORTED_AT: &str = "2026-12-20T12:00:00.000Z";
const EVENTS_JSON: &str = include_str!("fixtures/session_export/events.json");
const EXPECTED_JSON: &str = include_str!("fixtures/session_export/expected.json");
const EXPECTED_MARKDOWN: &str = include_str!("fixtures/session_export/expected.md");
const EXPECTED_HTML: &str = include_str!("fixtures/session_export/expected.html");

fn meta() -> SessionExportMeta {
    SessionExportMeta {
        id: "01hxyz".to_owned(),
        title: "Refactor <plan> & \"demo\"".to_owned(),
        project_root: "E:\\Projects\\Moros".to_owned(),
        mode: Mode::Standard,
        created_at: "2026-12-20T01:02:03.456Z".to_owned(),
    }
}

fn events() -> Vec<EventRecord> {
    serde_json::from_str(EVENTS_JSON).expect("fixture events are valid EventRecord array")
}

#[test]
fn renders_golden_json_exactly_like_typescript() {
    let rendered =
        render_session_export_at(&meta(), &events(), SessionExportFormat::Json, EXPORTED_AT);
    assert_eq!(rendered.as_bytes(), EXPECTED_JSON.as_bytes());
}

#[test]
fn renders_golden_markdown_exactly_like_typescript() {
    let rendered = render_session_export_at(
        &meta(),
        &events(),
        SessionExportFormat::Markdown,
        EXPORTED_AT,
    );
    assert_eq!(rendered.as_bytes(), EXPECTED_MARKDOWN.as_bytes());
}

#[test]
fn renders_golden_html_exactly_like_typescript() {
    let rendered =
        render_session_export_at(&meta(), &events(), SessionExportFormat::Html, EXPORTED_AT);
    assert_eq!(rendered.as_bytes(), EXPECTED_HTML.as_bytes());
}

#[test]
fn renders_empty_session_contract() {
    let meta = meta();
    let json = render_session_export_at(&meta, &[], SessionExportFormat::Json, EXPORTED_AT);
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["eventCount"], 0);
    assert_eq!(parsed["lastSeq"], 0);
    assert_eq!(parsed["events"], serde_json::json!([]));
    assert_eq!(parsed["exportedAt"], EXPORTED_AT);

    let markdown = render_session_export_at(&meta, &[], SessionExportFormat::Markdown, EXPORTED_AT);
    assert!(markdown.starts_with("# Moros Harness session 01hxyz\n"));
    assert!(markdown.contains("- Mode: standard\n"));
    assert!(markdown.contains("- Events: 0 (last seq 0)\n"));
    assert!(markdown.ends_with("_No events yet._\n"));

    let html = render_session_export_at(&meta, &[], SessionExportFormat::Html, EXPORTED_AT);
    assert!(html.starts_with("<!doctype html>\n<html lang=\"en\">\n"));
    assert!(
        html.contains("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">")
    );
    assert!(html.contains("<title>Moros Harness session 01hxyz</title>"));
    assert!(html.contains("<dt>Events</dt><dd>0 (last seq 0)</dd>"));
    assert!(html.contains("<main>\n<p>No events yet.</p>\n</main>"));
    assert!(!html.contains("http://") && !html.contains("https://"));
    assert!(html.ends_with("</html>\n"));
}

#[test]
fn default_entry_uses_single_utc_iso8601_timestamp() {
    let rendered = render_session_export(&meta(), &[], SessionExportFormat::Json);
    let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    let exported_at = parsed["exportedAt"].as_str().unwrap();
    assert_eq!(exported_at.len(), 24);
    assert!(exported_at.ends_with('Z'));
    assert_eq!(&exported_at[4..5], "-");
    assert_eq!(&exported_at[10..11], "T");

    let markdown = render_session_export(&meta(), &[], SessionExportFormat::Markdown);
    let markdown_stamp = markdown
        .lines()
        .find_map(|line| line.strip_prefix("- Exported: "))
        .expect("markdown header should contain exported timestamp");
    assert_eq!(markdown_stamp.len(), 24);
    assert!(markdown_stamp.ends_with('Z'));
    assert_eq!(&markdown_stamp[4..5], "-");
    assert_eq!(&markdown_stamp[10..11], "T");

    // 公开结果契约可被下游 Core 编排使用。
    let result = SessionExportResult {
        path: "moros-01hxyz.md".to_owned(),
        format: SessionExportFormat::Markdown,
        bytes: markdown.len(),
        created: true,
    };
    assert_eq!(result.format, SessionExportFormat::Markdown);
    assert_eq!(result.bytes, markdown.len());
}
