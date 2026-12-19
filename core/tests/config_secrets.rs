//! `config::secrets` 的公开行为测试（原 TS 无独立测试，按 `secrets.ts` 行为补齐）。

use std::collections::HashMap;

use moros_core::config::secrets::{
    SecretCommandError, SecretError, SecretResolverOptions, redact_secrets, resolve_secret,
    run_secret_command,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn resolves_exact_env_placeholder_from_supplied_env() {
    let env = HashMap::from([("TEST_KEY".to_string(), "sk-secret".to_string())]);
    let options = SecretResolverOptions {
        env: Some(&env),
        cancel: None,
    };

    assert_eq!(
        resolve_secret("${TEST_KEY}", &options).await.unwrap(),
        "sk-secret"
    );
}

#[tokio::test]
async fn missing_or_empty_env_placeholder_reports_variable_name() {
    let env = HashMap::from([("EMPTY_KEY".to_string(), String::new())]);
    let options = SecretResolverOptions {
        env: Some(&env),
        cancel: None,
    };

    for value in ["${MISSING_KEY}", "${EMPTY_KEY}"] {
        let error = resolve_secret(value, &options).await.unwrap_err();
        match &error {
            SecretError::MissingEnv(name) => assert!(!name.is_empty()),
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(
            error
                .to_string()
                .starts_with("Secret environment variable ")
        );
        assert!(error.to_string().ends_with(" is not set"));
    }
}

#[tokio::test]
async fn leaves_non_placeholder_values_literal() {
    let options = SecretResolverOptions::default();
    for value in [
        "",
        "plain",
        "sk-123",
        "Bearer ${TOKEN}",
        "prefix${A}",
        "${BAD-NAME}",
        "${}",
        "${A}${B}",
    ] {
        assert_eq!(resolve_secret(value, &options).await.unwrap(), value);
    }
}

#[tokio::test]
async fn empty_command_is_rejected() {
    let options = SecretResolverOptions::default();
    for value in ["!", "!   ", "!\t\n"] {
        let error = resolve_secret(value, &options).await.unwrap_err();
        assert_eq!(error, SecretError::EmptyCommand);
        assert_eq!(error.to_string(), "Secret command is empty");
    }
}

#[tokio::test]
async fn runs_command_and_takes_trimmed_first_line() {
    let options = SecretResolverOptions::default();
    assert_eq!(
        resolve_secret("!echo hello", &options).await.unwrap(),
        "hello"
    );
}

#[tokio::test]
async fn command_errors_are_reported_without_leaking_output() {
    let options = SecretResolverOptions::default();
    let error = resolve_secret("!exit 7", &options).await.unwrap_err();
    assert_eq!(error, SecretError::CommandFailed);
    assert_eq!(error.to_string(), "Secret command failed");

    #[cfg(windows)]
    let empty_output_command = "ver > nul";
    #[cfg(not(windows))]
    let empty_output_command = "true";
    let error = resolve_secret(&format!("!{empty_output_command}"), &options)
        .await
        .unwrap_err();
    assert_eq!(error, SecretError::CommandFailed);
}

#[tokio::test]
async fn returning_non_zero_exit_code_is_reported() {
    #[cfg(windows)]
    let command = "exit /b 3";
    #[cfg(not(windows))]
    let command = "exit 3";

    let error = run_secret_command(command, None).await.unwrap_err();
    match error {
        SecretCommandError::Exited(Some(3)) => {}
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(error.to_string(), "Secret command exited with code 3");
}

#[tokio::test]
async fn pre_cancelled_token_aborts_before_spawning() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = run_secret_command("echo never", Some(&cancel))
        .await
        .unwrap_err();
    assert!(matches!(error, SecretCommandError::Aborted));
    assert_eq!(error.to_string(), "Secret resolution aborted");
}

#[tokio::test]
async fn cancelling_running_command_kills_child() {
    #[cfg(windows)]
    let command = "ping -n 6 127.0.0.1";
    #[cfg(not(windows))]
    let command = "sleep 5";

    let cancel = CancellationToken::new();
    let cancel_for_task = cancel.clone();
    let task = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        cancel_for_task.cancel();
    });
    let started = std::time::Instant::now();
    let error = run_secret_command(command, Some(&cancel))
        .await
        .unwrap_err();
    task.await.unwrap();

    assert!(matches!(error, SecretCommandError::Aborted));
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}

#[tokio::test]
async fn kills_command_whose_output_exceeds_limit() {
    #[cfg(windows)]
    let command = "for /L %i in (1,1,5000) do @echo xxxxxxxxxxxxxxxxxxxx";
    #[cfg(not(windows))]
    let command = "yes x | head -c 70000";

    let error = run_secret_command(command, None).await.unwrap_err();
    assert!(matches!(error, SecretCommandError::OutputTooLarge));
    assert_eq!(error.to_string(), "Secret command output exceeded 64 KiB");
}

#[test]
fn redacts_secret_like_string_fields_recursively() {
    let value = json!({
        "apiKey": "sk-1",
        "api_key": "sk-2",
        "api-key": "sk-3",
        "APIKEY": "sk-4",
        "apiXkey": "sk-5",
        "api__key": "keep",
        "headers": {
            "Authorization": "Bearer abc",
            "Cookie": "a=b",
            "X-Api-Token": "tok",
            "X-Secret": "s",
            "password": "pw",
            "Content-Type": "application/json"
        },
        "nested": { "value": "keep", "token": 123, "more": { "Secret": "hidden" } },
        "list": ["plain", { "apiKey": "x" }],
        "count": 3,
        "flag": true,
        "nothing": null
    });

    let expected = json!({
        "apiKey": "***",
        "api_key": "***",
        "api-key": "***",
        "APIKEY": "***",
        "apiXkey": "***",
        "api__key": "keep",
        "headers": {
            "Authorization": "***",
            "Cookie": "***",
            "X-Api-Token": "***",
            "X-Secret": "***",
            "password": "***",
            "Content-Type": "application/json"
        },
        "nested": { "value": "keep", "token": 123, "more": { "Secret": "***" } },
        "list": ["plain", { "apiKey": "***" }],
        "count": 3,
        "flag": true,
        "nothing": null
    });
    assert_eq!(redact_secrets(value), expected);
}

#[test]
fn redact_secrets_passes_through_non_containers() {
    assert_eq!(redact_secrets(json!("plain")), json!("plain"));
    assert_eq!(redact_secrets(json!(42)), json!(42));
    assert_eq!(redact_secrets(json!(null)), json!(null));
}
