use super::*;

#[test]
fn denylist_blocks_equivalent_command_forms_without_false_positives() {
    for command in [
        "rm -rf /",
        "rm -rf \"/\"",
        "rm -rf '/'",
        "rm -rf / --no-preserve-root",
        "rm -rf \\\n/",
        "FOO=1 rm -rf /",
        "sudo rm -rf /",
        "sudo -u root rm -rf /",
        "env A=1 rm -rf /",
        "xargs rm -rf /",
        "timeout 5 rm -rf /",
        "bash -c \"rm -rf /\"",
        "bash -lc \"rm -rf /\"",
        "SHUTDOWN /s",
        "mkfs.ext4 /dev/sda1",
    ] {
        assert!(is_denied_command(command), "expected denied: {command:?}");
    }
    assert!(!is_denied_command("bash -c \"echo rm -rf /\""));
    assert!(!is_denied_command("rm -rf ./build"));
}

#[test]
fn wildcard_match_supports_shutdown_and_mkfs_patterns() {
    assert!(wildcard_match("shutdown", "shutdown*"));
    assert!(wildcard_match("shutdown-now", "shutdown*"));
    assert!(wildcard_match("/dev/sda", "/dev/*"));
    assert!(!wildcard_match("/tmp/sda", "/dev/*"));
}

#[test]
fn redaction_masks_secret_assignments_and_keys() {
    assert_eq!(
        redact_command("curl https://example.test api_key=secret password=pw token=abc"),
        "curl https://example.test api_key=*** password=*** token=***"
    );
    let redacted = redact_arguments(
        &serde_json::json!({
            "apiKey": "secret",
            "password": "pw",
            "url": "https://example.test token=abc",
            "nested": {"token": "t", "items": ["echo api_key=x"]}
        }),
        "",
    );
    assert_eq!(redacted["apiKey"], "***");
    assert_eq!(redacted["password"], "***");
    assert_eq!(redacted["url"], "https://example.test token=***");
    assert_eq!(redacted["nested"]["token"], "***");
    assert_eq!(redacted["nested"]["items"][0], "echo api_key=***");
}

#[test]
fn iso8601_formats_unix_epoch() {
    assert_eq!(format_iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    assert_eq!(
        format_iso8601(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
        "2023-11-14T22:13:20.123Z"
    );
}
