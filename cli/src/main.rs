//! Moros 命令行入口：默认启动交互式 TUI，另提供非交互 `exec`、诊断与会话列表。
//!
//! 默认交互界面由独立二进制 `moros-tui` 提供，`moros` 透明拉起同目录或 PATH 中的该二进制。

#![forbid(unsafe_code)]

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use moros_core::events::Mode;
use moros_core::harness::{
    ApprovalDecision, ApprovalMode, ApprovalRequest, HookEventName, HookTriggerInput,
    RequestApproval,
};
use moros_core::llm::CanonicalMessage;
use moros_core::services::session::{SessionService, SessionServiceError, SessionServiceOptions};
use moros_core::session::{CreateSessionOptions, SessionManager};
use moros_core::tools::RequestUserInput;
use tokio_util::sync::CancellationToken;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP_TEXT: &str = "\
Usage: moros [command] [options]

Commands:
  exec, -p, --print <prompt>   非交互执行一次提示词
  doctor                       输出环境诊断
  sessions                     列出当前项目的会话
  (默认)                       启动交互式终端 TUI

Options:
  -h, --help                   显示帮助
  -v, --version                显示版本
  --session <id>               指定会话 ID 或唯一前缀
  --resume [id]                恢复指定会话；无值等价 --last
  --last                       恢复当前项目最近会话
  --format text|json           exec 输出格式（默认 text）
  --approval ask|auto|yolo     exec 工具审批模式
  --                           其后的参数作为字面提示词
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliApproval {
    Ask,
    Auto,
    Yolo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Doctor,
    Sessions,
    Tui,
    Exec {
        prompt: Option<String>,
        format: OutputFormat,
        approval: Option<CliApproval>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliArguments {
    pub command: Command,
    pub session_id: Option<String>,
    pub resume: Option<Option<String>>,
    pub last: bool,
}

impl CliArguments {
    fn new(command: Command) -> Self {
        Self {
            command,
            session_id: None,
            resume: None,
            last: false,
        }
    }
}

/// 解析命令行参数；错误文案对齐原 TypeScript 实现。
pub fn parse_cli_arguments(args: &[String]) -> Result<CliArguments, String> {
    let mut result = CliArguments::new(Command::Tui);
    let mut explicit_command: Option<&'static str> = None;
    let mut prompt_parts: Vec<String> = Vec::new();
    let mut format = OutputFormat::Text;
    let mut format_seen = false;
    let mut approval: Option<CliApproval> = None;
    let mut approval_seen = false;
    let mut prompt_only = false;
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        index += 1;
        if prompt_only {
            prompt_parts.push(arg.clone());
            continue;
        }
        match arg.as_str() {
            "--" => prompt_only = true,
            "-h" | "--help" => return Ok(CliArguments::new(Command::Help)),
            "-v" | "--version" => return Ok(CliArguments::new(Command::Version)),
            "exec" | "-p" | "--print" => {
                set_command(&mut explicit_command, "exec")?;
            }
            "doctor" => set_command(&mut explicit_command, "doctor")?,
            "sessions" => set_command(&mut explicit_command, "sessions")?,
            "--session" => {
                let value = args
                    .get(index)
                    .filter(|value| !value.starts_with("--") && !value.is_empty())
                    .ok_or_else(|| "Missing value for --session".to_owned())?;
                index += 1;
                if result.session_id.is_some() || result.resume.is_some() || result.last {
                    return Err(
                        "Options --session/--resume/--last cannot be combined or repeated"
                            .to_owned(),
                    );
                }
                result.session_id = Some(value.clone());
            }
            "--resume" => {
                if result.resume.is_some() || result.session_id.is_some() || result.last {
                    return Err(
                        "Options --session/--resume/--last cannot be combined or repeated"
                            .to_owned(),
                    );
                }
                let value = args
                    .get(index)
                    .filter(|value| !value.starts_with("--") && !value.is_empty())
                    .cloned();
                if value.is_some() {
                    index += 1;
                }
                result.resume = Some(value);
            }
            "--last" => {
                if result.last || result.resume.is_some() || result.session_id.is_some() {
                    return Err(
                        "Options --session/--resume/--last cannot be combined or repeated"
                            .to_owned(),
                    );
                }
                result.last = true;
            }
            "--format" => {
                let value = args
                    .get(index)
                    .ok_or_else(|| "Missing value for --format".to_owned())?;
                index += 1;
                format = match value.as_str() {
                    "text" => OutputFormat::Text,
                    "json" => OutputFormat::Json,
                    other => return Err(format!("Invalid format: {other}")),
                };
                format_seen = true;
            }
            "--approval" => {
                let value = args
                    .get(index)
                    .ok_or_else(|| "Missing value for --approval".to_owned())?;
                index += 1;
                approval = Some(match value.as_str() {
                    "ask" => CliApproval::Ask,
                    "auto" => CliApproval::Auto,
                    "yolo" => CliApproval::Yolo,
                    other => return Err(format!("Invalid approval mode: {other}")),
                });
                approval_seen = true;
            }
            other if other.starts_with('-') => return Err(format!("Unknown option: {other}")),
            value => {
                if explicit_command == Some("exec") {
                    prompt_parts.push(value.to_owned());
                } else {
                    return Err(format!("Unexpected argument: {value}"));
                }
            }
        }
    }

    let command = match explicit_command.unwrap_or("tui") {
        "doctor" => Command::Doctor,
        "sessions" => Command::Sessions,
        "exec" => Command::Exec {
            prompt: (!prompt_parts.is_empty()).then(|| prompt_parts.join(" ")),
            format,
            approval,
        },
        _ => Command::Tui,
    };

    if !matches!(command, Command::Exec { .. }) && (format_seen || approval_seen) {
        return Err("Options --format/--approval can only be used with exec".to_owned());
    }

    result.command = command;
    Ok(result)
}

fn set_command(slot: &mut Option<&'static str>, name: &'static str) -> Result<(), String> {
    if slot.is_some() {
        return Err("Only one command can be specified".to_owned());
    }
    *slot = Some(name);
    Ok(())
}

fn resolve_home() -> PathBuf {
    if let Some(value) = std::env::var_os("MOROS_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn approval_callback() -> RequestApproval {
    RequestApproval::new(
        |request: ApprovalRequest, _session_id: String, _signal| async move {
            eprintln!(
                "Approve {} ({:?})? {}",
                request.tool, request.risk, request.reason
            );
            eprint!("[y] allow once  [s] allow session  [n] deny: ");
            let _ = io::stderr().flush();
            let mut line = String::new();
            io::stdin()
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            Ok(match line.trim().to_ascii_lowercase().as_str() {
                "y" | "yes" => ApprovalDecision::Allow,
                "s" | "session" => ApprovalDecision::AllowSession,
                _ => ApprovalDecision::Deny,
            })
        },
    )
}

fn question_callback() -> RequestUserInput {
    RequestUserInput::new(|request, _session_id, _signal| async move {
        let mut answers = Vec::new();
        for question in &request.questions {
            eprintln!("{} — {}", question.header, question.question);
            for (index, option) in question.options.iter().enumerate() {
                eprintln!("  {}. {}", index + 1, option.label);
            }
            eprint!("Answer (option number, comma-separated, or free text): ");
            let _ = io::stderr().flush();
            let mut line = String::new();
            io::stdin()
                .read_line(&mut line)
                .map_err(|error| moros_core::tools::ToolError::new(error.to_string()))?;
            let raw = line.trim().to_owned();
            let mut selected = Vec::new();
            let mut custom = None;
            let picked: Vec<&str> = raw
                .split(',')
                .filter_map(|part| part.trim().parse::<usize>().ok())
                .filter_map(|number| {
                    question
                        .options
                        .get(number.saturating_sub(1))
                        .map(|option| option.label.as_str())
                })
                .collect();
            if !picked.is_empty() {
                selected = picked.into_iter().map(str::to_owned).collect();
            } else if !raw.is_empty() {
                selected.push("Other".to_owned());
                custom = Some(raw);
            }
            answers.push(moros_core::harness::QuestionAnswer {
                question: question.question.clone(),
                selected,
                custom,
            });
        }
        Ok(moros_core::harness::QuestionResult {
            id: request.id,
            outcome: moros_core::events::QuestionOutcome::Answered,
            answers,
        })
    })
}

fn build_service(home: &Path) -> SessionService {
    SessionService::with_options(
        SessionManager::new(home.join(".moros")),
        SessionServiceOptions {
            host_kind: Some("cli".to_owned()),
            home_dir: Some(home.to_path_buf()),
            request_approval: Some(approval_callback()),
            request_user_input: Some(question_callback()),
            ..Default::default()
        },
    )
}

async fn read_stdin() -> String {
    let mut stdin = tokio::io::stdin();
    let mut buffer = Vec::new();
    if tokio::io::AsyncReadExt::read_to_end(&mut stdin, &mut buffer)
        .await
        .is_ok()
    {
        String::from_utf8_lossy(&buffer).into_owned()
    } else {
        String::new()
    }
}

async fn resolve_prompt(prompt: Option<String>) -> Result<String, String> {
    if let Some(text) = prompt.filter(|text| !text.trim().is_empty()) {
        return Ok(text);
    }
    if io::stdin().is_terminal() {
        return Err("No prompt provided; pass a prompt or pipe it to stdin".to_owned());
    }
    let text = read_stdin().await;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No prompt provided; pass a prompt or pipe it to stdin".to_owned());
    }
    Ok(trimmed.to_owned())
}

fn print_progress(event: &moros_core::events::EventRecord) {
    let value = serde_json::to_value(&event.event).ok();
    let kind = value
        .as_ref()
        .and_then(|value| value.get("type"))
        .and_then(|value| value.as_str());
    let payload = value.as_ref().and_then(|value| value.get("payload"));
    let text = |key: &str| {
        payload
            .and_then(|payload| payload.get(key))
            .and_then(|value| value.as_str())
            .map(str::to_owned)
    };
    let line = match kind {
        Some("tool.call") => format!(
            "tool: {}",
            text("tool").unwrap_or_else(|| "unknown".to_owned())
        ),
        Some("tool.result") => {
            let is_error = payload
                .and_then(|payload| payload.get("isError"))
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            format!(
                "tool done: {} ({})",
                text("tool").unwrap_or_else(|| "unknown".to_owned()),
                if is_error { "error" } else { "ok" }
            )
        }
        Some("approval.denied") => format!(
            "approval denied: {}",
            text("tool").unwrap_or_else(|| "tool".to_owned())
        ),
        Some("limit.blocked") => format!(
            "blocked: {}",
            text("message")
                .or_else(|| text("kind"))
                .unwrap_or_else(|| "policy".to_owned())
        ),
        Some("error") => format!(
            "error: {}",
            text("message").unwrap_or_else(|| "unknown".to_owned())
        ),
        Some("background-task.finished") => format!(
            "background task {}: {}",
            text("taskId").unwrap_or_default(),
            text("status").unwrap_or_else(|| "finished".to_owned())
        ),
        Some("subagent.finished") => format!(
            "subagent finished: {}",
            text("taskId").unwrap_or_else(|| "unknown".to_owned())
        ),
        _ => return,
    };
    eprintln!("{line}");
}

fn last_assistant_text(messages: &[CanonicalMessage]) -> String {
    for message in messages.iter().rev() {
        if let CanonicalMessage::Assistant { content, .. } = message {
            return content.clone();
        }
    }
    String::new()
}

fn hook_input(
    session_id: &str,
    project_root: &Path,
    prompt: Option<String>,
    reason: Option<String>,
) -> HookTriggerInput {
    HookTriggerInput {
        session_id: session_id.to_owned(),
        project_root: project_root.to_path_buf(),
        cwd: None,
        timestamp: None,
        prompt,
        tool: None,
        tool_input: None,
        tool_result: None,
        is_error: None,
        reason,
        final_text: None,
    }
}

async fn run_exec(
    args: &CliArguments,
    service: &SessionService,
    cwd: &Path,
    signal: Option<CancellationToken>,
) -> Result<i32, String> {
    let (prompt_opt, format, approval) = match &args.command {
        Command::Exec {
            prompt,
            format,
            approval,
        } => (prompt.clone(), *format, *approval),
        _ => unreachable!(),
    };
    let prompt = resolve_prompt(prompt_opt).await?;
    let mut session = if let Some(id) = &args.session_id {
        service.open_session(id).await.map_err(error_text)?
    } else if args.last || matches!(args.resume, Some(None)) {
        let latest = service
            .latest_session_id(cwd)
            .await
            .ok_or_else(|| "No session to resume in this project".to_owned())?;
        service.open_session(&latest).await.map_err(error_text)?
    } else if let Some(Some(id)) = &args.resume {
        service.open_session(id).await.map_err(error_text)?
    } else {
        service
            .create_session(
                cwd,
                CreateSessionOptions {
                    mode: Some(Mode::Creator),
                    ..Default::default()
                },
            )
            .await
            .map_err(error_text)?
    };
    let session_id = session.meta().id.clone();
    let project_root = PathBuf::from(&session.meta().project_root);
    service
        .acquire_session_lease(&session, false)
        .await
        .map_err(error_text)?;
    if let Some(mode) = approval {
        service.set_session_approval(
            &session,
            match mode {
                CliApproval::Ask => ApprovalMode::Ask,
                CliApproval::Auto => ApprovalMode::Auto,
                CliApproval::Yolo => ApprovalMode::Yolo,
            },
        );
    }
    let subscription = service.subscribe_events(&session, print_progress);
    let mut start_denied = false;
    let outcome = async {
        let start = service
            .run_hooks(
                HookEventName::SessionStart,
                hook_input(&session_id, &project_root, Some(prompt.clone()), None),
                signal.clone(),
            )
            .await;
        if start.denied {
            start_denied = true;
            eprintln!(
                "SessionStart hook blocked the run: {}",
                start.reason.unwrap_or_else(|| "blocked".to_owned())
            );
            return Ok(1);
        }
        let warn: moros_core::services::session::ServiceWarningCallback = Arc::new(|message| {
            eprintln!("Warning: {message}");
        });
        let options = moros_core::services::session::RunSessionOptions {
            signal: signal.clone(),
            on_warning: Some(warn),
            ..Default::default()
        };
        let result = match service.run_session(&mut session, &prompt, options).await {
            Ok(result) => result,
            Err(SessionServiceError::Runtime(message))
                if message == "Operation aborted"
                    || signal.as_ref().is_some_and(CancellationToken::is_cancelled) =>
            {
                return Ok(130);
            }
            Err(error) => return Err(error_text(error)),
        };
        let text = last_assistant_text(&result.messages);
        if !text.is_empty() || format == OutputFormat::Json {
            match format {
                OutputFormat::Text => println!("{text}"),
                OutputFormat::Json => {
                    let mut value = serde_json::json!({
                        "sessionId": session_id,
                        "text": text,
                        "turns": result.turns,
                        "paused": result.paused,
                    });
                    if let Some(error) = &result.error {
                        value["error"] = serde_json::Value::String(error.clone());
                    }
                    println!("{value}");
                }
            }
        }
        if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return Ok(130);
        }
        Ok(if result.error.is_some() { 1 } else { 0 })
    }
    .await;
    let end_reason = start_denied.then(|| "hook-blocked".to_owned());
    let _ = service
        .run_hooks(
            HookEventName::SessionEnd,
            hook_input(&session_id, &project_root, None, end_reason),
            signal,
        )
        .await;
    drop(subscription);
    service.release_session_lease(&session_id).await;
    outcome
}

fn error_text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

async fn run_doctor(service: &SessionService, cwd: &Path) -> i32 {
    let report = service.doctor(Some(cwd)).await;
    println!("moros-core: {}", report.core_version);
    println!(
        "Configuration: {}",
        if report.config_loaded {
            "loaded"
        } else {
            "not loaded"
        }
    );
    println!("Providers:");
    for provider in &report.providers {
        println!(
            "  {} — {} ({} models)",
            provider.name,
            if provider.available {
                "available"
            } else {
                "unavailable"
            },
            provider.model_count
        );
    }
    println!("MCP servers:");
    for server in &report.mcp_servers {
        println!(
            "  {} — {}",
            server.name,
            if server.enabled {
                "enabled"
            } else {
                "disabled"
            }
        );
    }
    println!("Environment:");
    for (name, tool) in &report.environment {
        println!("  {} — {:?}", name, tool);
    }
    for error in &report.errors {
        eprintln!("Error: {error}");
    }
    if report.errors.is_empty() { 0 } else { 1 }
}

async fn run_sessions(service: &SessionService, cwd: &Path) -> i32 {
    let sessions = service.list_sessions(Some(cwd)).await;
    if sessions.is_empty() {
        println!("No sessions in this project");
        return 0;
    }
    for session in sessions {
        println!(
            "{}\t{}\t{}",
            session.id,
            session.updated_at,
            if session.title.is_empty() {
                "New session"
            } else {
                &session.title
            }
        );
    }
    0
}

fn tui_binary() -> PathBuf {
    let name = format!("moros-tui{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&name);
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(name)
}

fn tui_child_arguments(parsed: &CliArguments) -> Vec<String> {
    if let Some(session_id) = &parsed.session_id {
        vec!["--session".to_owned(), session_id.clone()]
    } else if let Some(resume) = &parsed.resume {
        match resume {
            Some(id) => vec!["--resume".to_owned(), id.clone()],
            None => vec!["--resume".to_owned()],
        }
    } else if parsed.last {
        vec!["--last".to_owned()]
    } else {
        Vec::new()
    }
}

async fn run_tui(parsed: &CliArguments) -> i32 {
    let binary = tui_binary();
    match tokio::process::Command::new(&binary)
        .args(tui_child_arguments(parsed))
        .status()
        .await
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("Error: Could not launch moros-tui: {error}");
            1
        }
    }
}

/// 执行 CLI 并返回进程退出码。
pub async fn run_cli(args: &[String], signal: Option<CancellationToken>) -> i32 {
    let parsed = match parse_cli_arguments(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("Error: {message}");
            return 1;
        }
    };
    match &parsed.command {
        Command::Help => {
            print!("{HELP_TEXT}");
            0
        }
        Command::Version => {
            println!("{VERSION}");
            0
        }
        Command::Tui => run_tui(&parsed).await,
        Command::Doctor | Command::Sessions | Command::Exec { .. } => {
            let home = resolve_home();
            let service = build_service(&home);
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let code = match &parsed.command {
                Command::Doctor => run_doctor(&service, &cwd).await,
                Command::Sessions => run_sessions(&service, &cwd).await,
                Command::Exec { .. } => match run_exec(&parsed, &service, &cwd, signal).await {
                    Ok(code) => code,
                    Err(message) => {
                        eprintln!("Error: {message}");
                        1
                    }
                },
                _ => 0,
            };
            service.dispose().await;
            code
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--help` / `--version` 与参数错误不依赖 Tokio 运行时，直接同步返回以减少进程启动开销。
    match parse_cli_arguments(&args) {
        Ok(parsed) => match parsed.command {
            Command::Help => {
                print!("{HELP_TEXT}");
                return ExitCode::SUCCESS;
            }
            Command::Version => {
                println!("{VERSION}");
                return ExitCode::SUCCESS;
            }
            _ => {}
        },
        Err(message) => {
            eprintln!("Error: {message}");
            return ExitCode::from(1);
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build Tokio runtime");
    runtime.block_on(async_main(args))
}

async fn async_main(args: Vec<String>) -> ExitCode {
    let signal = CancellationToken::new();
    let signal_holder = signal.clone();
    drop(tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal_holder.cancel();
        }
    }));
    ExitCode::from(run_cli(&args, Some(signal)).await as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn parses_exec_short_and_long_forms() {
        let parsed = parse_cli_arguments(&strings(&["-p", "hello"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::Exec {
                prompt: Some("hello".to_owned()),
                format: OutputFormat::Text,
                approval: None,
            }
        );
        let parsed =
            parse_cli_arguments(&strings(&["exec", "hello", "world", "--format", "json"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::Exec {
                prompt: Some("hello world".to_owned()),
                format: OutputFormat::Json,
                approval: None,
            }
        );
        let parsed = parse_cli_arguments(&strings(&["-p", "--approval", "yolo", "hi"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::Exec {
                prompt: Some("hi".to_owned()),
                format: OutputFormat::Text,
                approval: Some(CliApproval::Yolo),
            }
        );
    }

    #[test]
    fn rejects_unknown_options_and_invalid_values() {
        assert!(
            parse_cli_arguments(&strings(&["-p", "hi", "--sandbox", "off"]))
                .unwrap_err()
                .contains("Unknown option")
        );
        assert!(
            parse_cli_arguments(&strings(&["-p", "hi", "--format", "yaml"]))
                .unwrap_err()
                .contains("Invalid format")
        );
        assert!(
            parse_cli_arguments(&strings(&["--format", "json", "--session", "s1"]))
                .unwrap_err()
                .contains("only be used with exec")
        );
        assert!(
            parse_cli_arguments(&strings(&["-p", "hi", "--session", "s1", "--last"]))
                .unwrap_err()
                .contains("cannot be combined")
        );
    }

    #[test]
    fn default_tui_forwards_session_selection_to_moros_tui() {
        let parsed = parse_cli_arguments(&strings(&[])).unwrap();
        assert_eq!(parsed.command, Command::Tui);
        assert!(tui_child_arguments(&parsed).is_empty());

        let cases: [(&[&str], &[&str]); 6] = [
            (&["--session", "s1"], &["--session", "s1"]),
            (&["--session", "-x"], &["--session", "-x"]),
            (&["--resume", "s1"], &["--resume", "s1"]),
            (&["--resume", "-x"], &["--resume", "-x"]),
            (&["--resume"], &["--resume"]),
            (&["--last"], &["--last"]),
        ];
        for (args, expected) in cases {
            let parsed = parse_cli_arguments(&strings(args)).unwrap();
            assert_eq!(parsed.command, Command::Tui);
            assert_eq!(
                tui_child_arguments(&parsed),
                expected
                    .iter()
                    .map(|arg| (*arg).to_owned())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn parses_resume_last_and_literal_prompt() {
        let parsed =
            parse_cli_arguments(&strings(&["exec", "--resume", "--", "--literal"])).unwrap();
        assert_eq!(parsed.resume, Some(None));
        assert!(matches!(
            parsed.command,
            Command::Exec { prompt: Some(ref prompt), .. } if prompt == "--literal"
        ));
        let error = parse_cli_arguments(&strings(&["doctor", "exec"])).unwrap_err();
        assert!(error.contains("Only one command"));
        let parsed = parse_cli_arguments(&strings(&["--last", "--session", "s1"])).unwrap_err();
        assert!(parsed.contains("cannot be combined"));
        let parsed = parse_cli_arguments(&strings(&["sessions"])).unwrap();
        assert_eq!(parsed.command, Command::Sessions);
    }
}
