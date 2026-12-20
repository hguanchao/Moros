use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use moros_core::harness::{
    HookDecision, HookDecisionKind, HookEventName, HookInput, HookManager, HookManagerOptions,
    HookOutcome, HookRunFuture, HookRunner, HookTriggerInput, HookTrustChecker,
    HookWarningCallback,
};

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    project: PathBuf,
    scripts: PathBuf,
    warnings: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let project = temp.path().join("project");
        let scripts = temp.path().join("scripts");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&scripts).unwrap();
        Self {
            _temp: temp,
            home,
            project,
            scripts,
            warnings: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn manager(&self) -> HookManager {
        self.manager_with(None, None)
    }

    fn manager_with(
        &self,
        env: Option<HashMap<String, String>>,
        is_trusted: Option<HookTrustChecker>,
    ) -> HookManager {
        let warnings = Arc::clone(&self.warnings);
        let on_warning: HookWarningCallback = Arc::new(move |message| {
            warnings.lock().unwrap().push(message);
        });
        HookManager::new(HookManagerOptions {
            home_dir: self.home.clone(),
            on_warning: Some(on_warning),
            env,
            is_trusted,
        })
    }

    fn write_user_hooks(&self, raw: &str) {
        write_hooks_json(&self.home, raw);
    }

    fn write_project_hooks(&self, raw: &str) {
        write_hooks_json(&self.project, raw);
    }

    fn warnings(&self) -> Vec<String> {
        self.warnings.lock().unwrap().clone()
    }

    fn clear_warnings(&self) {
        self.warnings.lock().unwrap().clear();
    }

    fn input(&self, event: HookEventName) -> HookInput {
        HookInput::new(
            event,
            "sess-1",
            self.project.as_path(),
            self.project.as_path(),
            "2026-12-20T00:00:00.000Z",
        )
    }

    fn script(
        &self,
        name: &str,
        setup: &[&str],
        stdout: &[&str],
        stderr: &[&str],
        exit: i32,
    ) -> String {
        #[cfg(windows)]
        let (file_name, body) = {
            let mut lines = vec!["@echo off".to_owned()];
            lines.extend(setup.iter().map(|line| (*line).to_owned()));
            for line in stdout {
                lines.push(format!("echo {line}"));
            }
            for line in stderr {
                lines.push(format!("echo {line} 1>&2"));
            }
            lines.push(format!("exit /b {exit}"));
            (format!("{name}.cmd"), lines.join("\r\n"))
        };
        #[cfg(unix)]
        let (file_name, body) = {
            let mut lines = vec!["#!/bin/sh".to_owned()];
            lines.extend(setup.iter().map(|line| (*line).to_owned()));
            for line in stdout {
                lines.push(format!("printf '%s\\n' {}", sh_quote(line)));
            }
            for line in stderr {
                lines.push(format!("printf '%s\\n' {} >&2", sh_quote(line)));
            }
            lines.push(format!("exit {exit}"));
            (format!("{name}.sh"), lines.join("\n"))
        };
        self.write_script_file(&file_name, &body)
    }

    fn raw_script(&self, name: &str, windows_body: &str, unix_body: &str) -> String {
        #[cfg(windows)]
        {
            let _ = unix_body;
            self.write_script_file(&format!("{name}.cmd"), windows_body)
        }
        #[cfg(unix)]
        {
            let _ = windows_body;
            self.write_script_file(&format!("{name}.sh"), unix_body)
        }
    }

    fn write_script_file(&self, file_name: &str, body: &str) -> String {
        let path = self.scripts.join(file_name);
        fs::write(&path, body).unwrap();
        #[cfg(windows)]
        {
            format!("\"{}\"", path.display())
        }
        #[cfg(unix)]
        {
            format!("sh {}", sh_quote(&path.to_string_lossy()))
        }
    }

    fn delayed_script(&self, name: &str, stdout: &[&str], exit: i32) -> String {
        self.script(name, &[delay_setup()], stdout, &[], exit)
    }

    fn slow_script(&self, name: &str) -> String {
        self.raw_script(
            name,
            "@echo off\r\nping -n 6 127.0.0.1 >nul\r\necho {\"decision\":\"allow\"}\r\nexit /b 0",
            "sleep 5\nprintf '%s\\n' '{\"decision\":\"allow\"}'\nexit 0\n",
        )
    }
}

#[cfg(windows)]
fn delay_setup() -> &'static str {
    "ping -n 2 127.0.0.1 >nul"
}

#[cfg(unix)]
fn delay_setup() -> &'static str {
    "sleep 0.8"
}

#[cfg(windows)]
const CONCURRENT_LIMIT: Duration = Duration::from_millis(1800);

#[cfg(unix)]
const CONCURRENT_LIMIT: Duration = Duration::from_millis(1350);

#[cfg(unix)]
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn write_hooks_json(root: &Path, raw: &str) {
    let directory = root.join(".moros");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("hooks.json"), raw).unwrap();
}

fn hooks_file(entries: &[(HookEventName, Vec<Value>)]) -> String {
    let mut hooks = serde_json::Map::new();
    for (event, handlers) in entries {
        hooks.insert(event.as_str().to_owned(), Value::Array(handlers.clone()));
    }
    json!({ "hooks": Value::Object(hooks) }).to_string()
}

fn handler(command: &str) -> Value {
    json!({ "command": command })
}

fn handler_with_matcher(command: &str, matcher: &str) -> Value {
    json!({ "command": command, "matcher": matcher })
}

fn handler_with_timeout(command: &str, timeout_ms: u64) -> Value {
    json!({ "command": command, "timeoutMs": timeout_ms })
}

fn trust_checker(result: Result<bool, String>) -> (HookTrustChecker, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let checker: HookTrustChecker = Arc::new(move |_root: PathBuf| {
        counter.fetch_add(1, Ordering::SeqCst);
        let result = result.clone();
        Box::pin(async move { result })
            as Pin<Box<dyn Future<Output = Result<bool, String>> + Send>>
    });
    (checker, calls)
}

#[tokio::test]
async fn missing_configs_return_empty_outcome_without_warnings() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert_eq!(outcome, HookOutcome::default());
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn merges_user_and_project_hooks_and_takes_first_deny_reason() {
    let fixture = Fixture::new();
    let user_command = fixture.script(
        "user_bash",
        &[],
        &[r#"{"decision":"deny","reason":"user bash"}"#],
        &[],
        0,
    );
    let project_edit = fixture.script(
        "project_edit",
        &[],
        &[r#"{"decision":"deny","reason":"project edit"}"#],
        &[],
        0,
    );
    let project_write = fixture.script(
        "project_write",
        &[],
        &[r#"{"decision":"deny","reason":"project write"}"#],
        &[],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler_with_matcher(&user_command, "bash,edit")],
    )]));
    fixture.write_project_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![
            handler_with_matcher(&project_edit, "edit"),
            handler_with_matcher(&project_write, "write"),
        ],
    )]));

    let manager = fixture.manager();
    let mut edit = fixture.input(HookEventName::PreToolUse);
    edit.tool = Some("edit".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, edit, None).await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("user bash"));
    assert_eq!(outcome.decisions.len(), 2);
    assert!(
        outcome
            .decisions
            .iter()
            .all(|decision| decision.decision == Some(HookDecisionKind::Deny))
    );

    let mut write = fixture.input(HookEventName::PreToolUse);
    write.tool = Some("write".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, write, None).await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("project write"));
    assert_eq!(outcome.decisions.len(), 1);

    let mut read = fixture.input(HookEventName::PreToolUse);
    read.tool = Some("read".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, read, None).await;
    assert_eq!(outcome, HookOutcome::default());
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn matcher_star_matches_without_tool_and_exact_miss_skips() {
    let fixture = Fixture::new();
    let matched = fixture.script(
        "matcher_hit",
        &[],
        &[r#"{"decision":"deny","reason":"matched"}"#],
        &[],
        0,
    );
    let wildcard = fixture.script(
        "matcher_star",
        &[],
        &[r#"{"decision":"allow","reason":"wildcard"}"#],
        &[],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![
            handler_with_matcher(&matched, "bash, edit"),
            handler_with_matcher(&wildcard, "*"),
        ],
    )]));
    let manager = fixture.manager();

    let mut edit = fixture.input(HookEventName::PreToolUse);
    edit.tool = Some("edit".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, edit, None).await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("matched"));
    assert_eq!(outcome.decisions.len(), 2);

    let no_tool = fixture.input(HookEventName::PreToolUse);
    let outcome = manager.run(HookEventName::PreToolUse, no_tool, None).await;
    assert!(!outcome.denied);
    assert_eq!(outcome.decisions.len(), 1);
    assert_eq!(outcome.decisions[0].decision, Some(HookDecisionKind::Allow));
    assert_eq!(outcome.decisions[0].reason.as_deref(), Some("wildcard"));
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn user_prompt_submit_plain_stdout_is_context_and_invalid_project_config_warns() {
    let fixture = Fixture::new();
    let context = fixture.script("context", &[], &["plain injection context"], &[], 0);
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::UserPromptSubmit,
        vec![handler(&context)],
    )]));
    fixture
        .write_project_hooks(r#"{"hooks":{"UserPromptSubmit":[{"command":"x","timeoutMs":99}]}}"#);

    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::UserPromptSubmit);
    input.prompt = Some("hello".to_owned());
    let outcome = manager
        .run(HookEventName::UserPromptSubmit, input, None)
        .await;
    assert!(!outcome.denied);
    assert_eq!(outcome.additional_context, "plain injection context");
    assert_eq!(outcome.decisions.len(), 1);
    assert_eq!(outcome.decisions[0].decision, None);
    assert_eq!(
        outcome.decisions[0].additional_context.as_deref(),
        Some("plain injection context")
    );
    let warnings = fixture.warnings();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("Invalid hooks config "));
    assert!(warnings[0].contains("timeoutMs must be between 100 and 600000"));
}

#[tokio::test]
async fn exit_code_two_blocks_and_uses_stderr_or_default_reason() {
    let fixture = Fixture::new();
    let stderr_script = fixture.script("exit_two_stderr", &[], &[], &["blocked by exit code"], 2);
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&stderr_script)],
    )]));
    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());
    let outcome = manager
        .run(HookEventName::PreToolUse, input.clone(), None)
        .await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("blocked by exit code"));
    assert_eq!(
        outcome.decisions,
        vec![HookDecision {
            decision: Some(HookDecisionKind::Deny),
            reason: Some("blocked by exit code".to_owned()),
            additional_context: None,
        }]
    );
    assert!(fixture.warnings().is_empty());

    let empty_stderr = fixture.script("exit_two_empty", &[], &[], &[], 2);
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&empty_stderr)],
    )]));
    let manager = fixture.manager();
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("Blocked by hook"));
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn json_outputs_merge_context_in_configuration_order() {
    let fixture = Fixture::new();
    let first = fixture.script(
        "json_first",
        &[],
        &[r#"{"decision":"allow","reason":"looks fine","additionalContext":"  first context  "}"#],
        &[],
        0,
    );
    let second = fixture.script(
        "json_second",
        &[],
        &[r#"{"additionalContext":"second context"}"#],
        &[],
        0,
    );
    let blank = fixture.script(
        "json_blank",
        &[],
        &[r#"{"additionalContext":"   "}"#],
        &[],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&first), handler(&second), handler(&blank)],
    )]));

    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert!(!outcome.denied);
    assert_eq!(outcome.reason, None);
    assert_eq!(
        outcome.additional_context,
        "first context\n\nsecond context"
    );
    assert_eq!(outcome.decisions.len(), 3);
    assert_eq!(
        outcome.decisions[0],
        HookDecision {
            decision: Some(HookDecisionKind::Allow),
            reason: Some("looks fine".to_owned()),
            additional_context: Some("  first context  ".to_owned()),
        }
    );
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn concurrent_execution_preserves_configuration_order() {
    let fixture = Fixture::new();
    let slow_first = fixture.delayed_script(
        "slow_first",
        &[r#"{"decision":"deny","reason":"first"}"#],
        0,
    );
    let slow_second = fixture.delayed_script(
        "slow_second",
        &[r#"{"decision":"deny","reason":"second"}"#],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&slow_first), handler(&slow_second)],
    )]));
    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());

    let started = Instant::now();
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    let elapsed = started.elapsed();
    assert!(
        elapsed < CONCURRENT_LIMIT,
        "hooks should run concurrently, elapsed={elapsed:?}"
    );
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("first"));
    assert_eq!(outcome.decisions.len(), 2);
    assert_eq!(outcome.decisions[0].reason.as_deref(), Some("first"));
    assert_eq!(outcome.decisions[1].reason.as_deref(), Some("second"));
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn disabled_hooks_file_is_skipped() {
    let fixture = Fixture::new();
    let user = fixture.script(
        "disabled_user",
        &[],
        &[r#"{"decision":"deny","reason":"user"}"#],
        &[],
        0,
    );
    let project = fixture.script(
        "active_project",
        &[],
        &[r#"{"decision":"deny","reason":"project active"}"#],
        &[],
        0,
    );
    let user_hooks = json!({
        "enabled": false,
        "hooks": {"PreToolUse": [{"command": user}]}
    })
    .to_string();
    fixture.write_user_hooks(&user_hooks);
    fixture.write_project_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&project)],
    )]));

    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("project active"));
    assert_eq!(outcome.decisions.len(), 1);
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn invalid_or_unreadable_config_warns_and_skips_file() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.home.join(".moros").join("hooks.json")).unwrap();
    fixture.write_project_hooks(r#"{"hooks":{"PreToolUse":[{"command":"x","timeoutMs":99}]}}"#);

    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert_eq!(outcome, HookOutcome::default());
    let warnings = fixture.warnings();
    assert_eq!(warnings.len(), 2, "warnings={warnings:?}");
    assert!(
        warnings
            .iter()
            .any(|message| message.starts_with("Could not read hooks config "))
    );
    assert!(
        warnings
            .iter()
            .any(|message| message.starts_with("Invalid hooks config "))
    );
}

#[tokio::test]
async fn untrusted_workspace_only_loads_user_hooks_and_caches_trust() {
    let fixture = Fixture::new();
    let user = fixture.script(
        "trust_user",
        &[],
        &[r#"{"decision":"deny","reason":"user hook"}"#],
        &[],
        0,
    );
    let project = fixture.script(
        "trust_project",
        &[],
        &[r#"{"decision":"deny","reason":"project hook"}"#],
        &[],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&user)],
    )]));
    fixture.write_project_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&project)],
    )]));
    let (checker, calls) = trust_checker(Ok(false));
    let manager = fixture.manager_with(None, Some(checker));
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());

    for _ in 0..2 {
        let outcome = manager
            .run(HookEventName::PreToolUse, input.clone(), None)
            .await;
        assert!(outcome.denied);
        assert_eq!(outcome.reason.as_deref(), Some("user hook"));
        assert_eq!(outcome.decisions.len(), 1);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn trust_check_error_warns_and_falls_back_to_user_hooks() {
    let fixture = Fixture::new();
    let user = fixture.script(
        "trust_error_user",
        &[],
        &[r#"{"decision":"allow","reason":"user allow"}"#],
        &[],
        0,
    );
    let project = fixture.script(
        "trust_error_project",
        &[],
        &[r#"{"decision":"deny","reason":"project deny"}"#],
        &[],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&user)],
    )]));
    fixture.write_project_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&project)],
    )]));
    let (checker, calls) = trust_checker(Err("trust store offline".to_owned()));
    let manager = fixture.manager_with(None, Some(checker));
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert!(!outcome.denied);
    assert_eq!(outcome.decisions.len(), 1);
    assert_eq!(outcome.decisions[0].decision, Some(HookDecisionKind::Allow));
    assert_eq!(outcome.decisions[0].reason.as_deref(), Some("user allow"));
    assert_eq!(
        fixture.warnings(),
        vec!["Could not verify workspace trust for hooks: trust store offline"]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn trusted_workspace_loads_project_hooks_and_cache_never_reloads() {
    let fixture = Fixture::new();
    let user = fixture.script(
        "reload_user",
        &[],
        &[r#"{"decision":"allow","reason":"user allow"}"#],
        &[],
        0,
    );
    let project_first = fixture.script(
        "reload_project_first",
        &[],
        &[r#"{"decision":"deny","reason":"project first"}"#],
        &[],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&user)],
    )]));
    fixture.write_project_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&project_first)],
    )]));
    let (checker, calls) = trust_checker(Ok(true));
    let manager = fixture.manager_with(None, Some(checker));
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());

    let outcome = manager
        .run(HookEventName::PreToolUse, input.clone(), None)
        .await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("project first"));
    assert_eq!(outcome.decisions.len(), 2);

    let project_second = fixture.script(
        "reload_project_second",
        &[],
        &[r#"{"decision":"deny","reason":"project second"}"#],
        &[],
        0,
    );
    fixture.write_project_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&project_second)],
    )]));
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("project first"));
    assert_eq!(outcome.decisions.len(), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn concurrent_first_runs_share_single_load() {
    let fixture = Fixture::new();
    let user = fixture.script(
        "single_flight",
        &[],
        &[r#"{"decision":"allow","reason":"ok"}"#],
        &[],
        0,
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&user)],
    )]));

    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let checker: HookTrustChecker = Arc::new(move |_root: PathBuf| {
        counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(80)).await;
            Ok(true)
        }) as Pin<Box<dyn Future<Output = Result<bool, String>> + Send>>
    });
    let manager = fixture.manager_with(None, Some(checker));
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());

    let (first, second) = tokio::join!(
        manager.run(HookEventName::PreToolUse, input.clone(), None),
        manager.run(HookEventName::PreToolUse, input, None)
    );
    for outcome in [first, second] {
        assert!(!outcome.denied);
        assert_eq!(outcome.decisions.len(), 1);
        assert_eq!(outcome.decisions[0].decision, Some(HookDecisionKind::Allow));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn stdin_payload_is_one_line_camel_case_json() {
    let fixture = Fixture::new();
    let command = fixture.raw_script(
        "echo_stdin",
        "@echo off\r\nset \"HOOK_LINE=\"\r\nset /p HOOK_LINE=\r\necho INPUT:%HOOK_LINE%\r\nexit /b 0\r\n",
        "IFS= read -r line\nprintf 'INPUT:%s\\n' \"$line\"\n",
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::UserPromptSubmit,
        vec![handler(&command)],
    )]));
    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::UserPromptSubmit);
    input.prompt = Some("check stdin".to_owned());
    let outcome = manager
        .run(HookEventName::UserPromptSubmit, input, None)
        .await;
    assert!(!outcome.denied);
    let echoed = outcome
        .additional_context
        .strip_prefix("INPUT:")
        .expect("stdin echo prefix");
    assert!(!echoed.contains('\n'));
    assert!(!echoed.contains('\r'));
    let parsed: HookInput = serde_json::from_str(echoed).unwrap();
    assert_eq!(parsed.event, HookEventName::UserPromptSubmit);
    assert_eq!(parsed.session_id, "sess-1");
    assert_eq!(parsed.project_root, fixture.project);
    assert_eq!(parsed.cwd, fixture.project);
    assert_eq!(parsed.timestamp, "2026-12-20T00:00:00.000Z");
    assert_eq!(parsed.prompt.as_deref(), Some("check stdin"));
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn plain_stdout_ignored_for_non_context_events() {
    let fixture = Fixture::new();
    let command = fixture.script("plain_text", &[], &["plain context"], &[], 0);
    fixture.write_user_hooks(&hooks_file(&[
        (HookEventName::PreToolUse, vec![handler(&command)]),
        (HookEventName::Stop, vec![handler(&command)]),
    ]));
    let manager = fixture.manager();

    let tool_input = fixture.input(HookEventName::PreToolUse);
    let outcome = manager
        .run(HookEventName::PreToolUse, tool_input, None)
        .await;
    assert_eq!(outcome, HookOutcome::default());

    let mut stop = fixture.input(HookEventName::Stop);
    stop.final_text = Some("done".to_owned());
    let outcome = manager.run(HookEventName::Stop, stop, None).await;
    assert_eq!(outcome.additional_context, "plain context");
    assert_eq!(outcome.decisions.len(), 1);
    assert_eq!(
        outcome.decisions[0].additional_context.as_deref(),
        Some("plain context")
    );
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn nonzero_exit_and_invalid_outputs_warn_and_fail_open() {
    let fixture = Fixture::new();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());

    let failing = fixture.script("exit_one", &[], &[], &["went wrong"], 1);
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&failing)],
    )]));
    let manager = fixture.manager();
    let outcome = manager
        .run(HookEventName::PreToolUse, input.clone(), None)
        .await;
    assert_eq!(outcome, HookOutcome::default());
    assert_eq!(
        fixture.warnings(),
        vec!["PreToolUse hook exited with 1: went wrong"]
    );

    fixture.clear_warnings();
    let invalid_json = fixture.script("invalid_json", &[], &["{bad"], &[], 0);
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&invalid_json)],
    )]));
    let manager = fixture.manager();
    let outcome = manager
        .run(HookEventName::PreToolUse, input.clone(), None)
        .await;
    assert_eq!(outcome, HookOutcome::default());
    assert_eq!(
        fixture.warnings(),
        vec!["PreToolUse hook returned invalid JSON"]
    );

    fixture.clear_warnings();
    let invalid_decision =
        fixture.script("invalid_decision", &[], &[r#"{"decision":"ask"}"#], &[], 0);
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&invalid_decision)],
    )]));
    let manager = fixture.manager();
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    assert_eq!(outcome, HookOutcome::default());
    assert_eq!(
        fixture.warnings(),
        vec!["PreToolUse hook returned invalid decision JSON"]
    );
}

#[tokio::test]
async fn output_capture_stays_bounded_at_16kb_for_large_stdout() {
    let fixture = Fixture::new();
    let command = fixture.raw_script(
        "large_output",
        "@echo off\r\nfor /l %%i in (1,1,2500) do @echo 0123456789\r\nexit /b 0\r\n",
        "i=0\nwhile [ \"$i\" -lt 2500 ]; do\n  echo 0123456789\n  i=$((i + 1))\ndone\nexit 0\n",
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::SessionStart,
        vec![handler_with_timeout(&command, 15_000)],
    )]));
    let manager = fixture.manager();
    let input = fixture.input(HookEventName::SessionStart);
    let outcome = manager.run(HookEventName::SessionStart, input, None).await;
    let captured = outcome.additional_context.len();
    assert!((16_000..=16_384).contains(&captured), "captured={captured}");
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn env_option_replaces_host_environment() {
    let fixture = Fixture::new();
    let command = fixture.raw_script(
        "echo_env",
        "@echo off\r\necho %HOOK_TEST_TOKEN%\r\nexit /b 0\r\n",
        "printf '%s\\n' \"$HOOK_TEST_TOKEN\"\n",
    );
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::SessionStart,
        vec![handler(&command)],
    )]));
    let env = HashMap::from([("HOOK_TEST_TOKEN".to_owned(), "from-options".to_owned())]);
    let manager = fixture.manager_with(Some(env), None);
    let input = fixture.input(HookEventName::SessionStart);
    let outcome = manager.run(HookEventName::SessionStart, input, None).await;
    assert_eq!(outcome.additional_context, "from-options");
    assert!(fixture.warnings().is_empty());
}

#[tokio::test]
async fn timeout_kills_hook_process_and_warns() {
    let fixture = Fixture::new();
    let command = fixture.slow_script("timeout_hook");
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler_with_timeout(&command, 150)],
    )]));
    let manager = fixture.manager();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());

    let started = Instant::now();
    let outcome = manager.run(HookEventName::PreToolUse, input, None).await;
    let elapsed = started.elapsed();
    assert_eq!(outcome, HookOutcome::default());
    assert!(
        elapsed < Duration::from_secs(3),
        "timed out hook should be killed quickly, elapsed={elapsed:?}"
    );
    let warnings = fixture.warnings();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].starts_with("PreToolUse hook exited with signal"),
        "warnings={warnings:?}"
    );
}

#[tokio::test]
async fn cancellation_stops_hook_and_reports_cancelled() {
    let fixture = Fixture::new();
    let command = fixture.slow_script("cancel_hook");
    fixture.write_user_hooks(&hooks_file(&[(
        HookEventName::PreToolUse,
        vec![handler(&command)],
    )]));
    let manager = Arc::new(fixture.manager());
    let token = CancellationToken::new();
    let mut input = fixture.input(HookEventName::PreToolUse);
    input.tool = Some("bash".to_owned());

    let started = Instant::now();
    let task = tokio::spawn({
        let manager = Arc::clone(&manager);
        let token = token.clone();
        async move {
            manager
                .run(HookEventName::PreToolUse, input, Some(token))
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    token.cancel();
    let outcome = task.await.unwrap();
    let elapsed = started.elapsed();
    assert_eq!(outcome, HookOutcome::default());
    assert!(
        elapsed < Duration::from_secs(3),
        "cancelled hook should stop quickly, elapsed={elapsed:?}"
    );
    let warnings = fixture.warnings();
    assert_eq!(warnings.len(), 1, "warnings={warnings:?}");
    assert_eq!(warnings[0], "PreToolUse hook failed: hook was cancelled");
}

struct StaticRunner {
    outcome: HookOutcome,
}

impl HookRunner for StaticRunner {
    fn run(
        &self,
        _event: HookEventName,
        _input: HookInput,
        _signal: Option<CancellationToken>,
    ) -> HookRunFuture<'_> {
        let outcome = self.outcome.clone();
        Box::pin(async move { outcome })
    }
}

#[tokio::test]
async fn fake_runner_can_be_injected_as_dyn_hook_runner() {
    let fixture = Fixture::new();
    let runner: Arc<dyn HookRunner> = Arc::new(StaticRunner {
        outcome: HookOutcome {
            decisions: vec![HookDecision {
                decision: Some(HookDecisionKind::Deny),
                reason: Some("static".to_owned()),
                additional_context: None,
            }],
            additional_context: String::new(),
            denied: true,
            reason: Some("static".to_owned()),
        },
    });
    let outcome = runner
        .run(
            HookEventName::PreToolUse,
            fixture.input(HookEventName::PreToolUse),
            None,
        )
        .await;
    assert!(outcome.denied);
    assert_eq!(outcome.reason.as_deref(), Some("static"));
}

#[tokio::test]
async fn trigger_input_builds_hook_input_through_public_api() {
    let fixture = Fixture::new();
    let trigger = HookTriggerInput {
        session_id: "s9".to_owned(),
        project_root: fixture.project.clone(),
        cwd: None,
        timestamp: None,
        prompt: Some("go".to_owned()),
        tool: None,
        tool_input: None,
        tool_result: None,
        is_error: None,
        reason: None,
        final_text: None,
    };
    let input = trigger.into_input(HookEventName::UserPromptSubmit, "fixed-ts");
    assert_eq!(input.cwd, fixture.project);
    assert_eq!(input.timestamp, "fixed-ts");
    let _ = fixture;
}
