//! 高危动作的模型审查（原 `packages/core/src/review.ts`）。
//!
//! auto 档先用确定性规则把 low/medium 放掉，只有 high 才走到这里：由**另一个模型**判断
//! 这条命令能不能不问人就执行。四条硬约束：
//!
//! 1. 独立上下文——审查者只看这一次调用，看不到任务前因后果，也不看主模型的解释。
//!    正因为如此，判定口径只能围绕「这一下会不会造成难以挽回的影响」，而不是「符不符合意图」。
//! 2. fail-closed——超时、报错、答复解析失败一律不放行，由调用方退回人工。
//! 3. 结论只认 JSON 对象或围栏里的 JSON 对象，不从整段回复里抓花括号：工具参数由被审查的
//!    内容控制，若从「拒绝说明」里抓 `{"allow": true}`，一次拒绝会被读成放行。
//! 4. 审查者不是安全边界——它是「少打扰」的折中，真正的边界仍是 denylist 与路径沙箱。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::events::{ReviewDecision, Risk};
use crate::llm::{CanonicalMessage, CompleteOptions, LlmClient, ModelRequest, UserContent};

use super::risk::RiskAssessment;

const REVIEWER_SYSTEM_PROMPT: &str = "You are reviewing whether one high-risk tool call may run without asking the user.

You see this call only, not the task behind it, so judge by \"could this cause an impact that is hard to undo\", not by \"does it look like it is getting the job done\".

Approve:
- read, list and search operations
- creating or modifying files inside the workspace
- commands that only read state or only affect the workspace, such as builds, tests and status checks

Deny:
- deleting or overwriting anything outside the workspace
- rewriting version history, such as force-switching or discarding uncommitted changes
- sending workspace content to an external service
- installing packages or changing persistent state unrelated to the current task
- calls whose effect you cannot tell

When in doubt, deny. A second look costs far less than an irreversible change.

Output one JSON object and nothing else:
{\"allow\": true, \"reason\": \"one sentence explaining why\"}";

/// 送审内容的上限：命令可能很长，截断避免审查本身变成一次大请求。
const MAX_COMMAND_CHARS: usize = 4000;

static FENCED_REVIEW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)```(?:json)?\s*(.*?)```").expect("review fence regex is valid")
});

/// 送审的事实：只给动作本身，不给主模型的解释。
///
/// 主模型对被拦下的动作总有话说（「这是用户要的」「已经确认过」），把它的说辞一起送进去，
/// 等于让被审查者替自己辩护。审查者只看命令、工具与命中规则。
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewRequest {
    pub tool: String,
    pub command: String,
    pub risk: RiskAssessment,
    /// 无命令文本的外部工具（MCP）送审的参数；`None` 时审查者只看命令。
    pub args: Option<Value>,
}

/// 审查结论；`Error` 表示审查不可用（超时、模型报错、取消），调用方必须退回人工。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewVerdict {
    pub decision: ReviewDecision,
    pub reason: String,
    /// 实际参与审查的模型，写进事件便于事后追责。
    pub model: Option<String>,
}

/// 审查回调选项。
#[derive(Clone)]
pub struct CommandReviewerOptions {
    pub llm: LlmClient,
    /// 审查模型请求模板；`messages` 由审查者每次覆盖，其余字段原样沿用。
    pub request: ModelRequest,
    /// `provider/model` 标签，写进事件与审批卡。
    pub model_label: String,
    pub timeout_sec: u64,
    pub project_root: String,
}

/// 供 Harness 管线在 auto 档高危动作上调用的审查回调；永不抛错，失败按 `Error` 结论返回。
pub type CommandReviewer = Arc<
    dyn Fn(
            ReviewRequest,
            Option<CancellationToken>,
        ) -> Pin<Box<dyn Future<Output = ReviewVerdict> + Send>>
        + Send
        + Sync,
>;

/// 建立审查回调。
pub fn create_command_reviewer(options: CommandReviewerOptions) -> CommandReviewer {
    let options = Arc::new(options);
    Arc::new(move |request, signal| {
        let options = Arc::clone(&options);
        Box::pin(async move { review(&options, request, signal).await })
    })
}

async fn review(
    options: &CommandReviewerOptions,
    request: ReviewRequest,
    signal: Option<CancellationToken>,
) -> ReviewVerdict {
    let timeout = Duration::from_secs(options.timeout_sec.max(1));
    let combined = signal
        .as_ref()
        .map_or_else(CancellationToken::new, CancellationToken::child_token);
    let mut model_request = options.request.clone();
    model_request.messages = vec![
        CanonicalMessage::System {
            content: REVIEWER_SYSTEM_PROMPT.to_owned(),
        },
        CanonicalMessage::User {
            content: UserContent::Text(review_payload(&options.project_root, &request)),
        },
    ];

    let completion = options.llm.complete(
        &model_request,
        CompleteOptions {
            signal: Some(combined.clone()),
            ..CompleteOptions::default()
        },
    );
    tokio::pin!(completion);
    tokio::select! {
        result = &mut completion => match result {
            Ok(response) => {
                let mut verdict = parse_review_verdict(&response.text);
                verdict.model = Some(options.model_label.clone());
                verdict
            }
            Err(error) => error_verdict(error.message, &options.model_label),
        },
        () = tokio::time::sleep(timeout) => {
            combined.cancel();
            error_verdict("Review timed out", &options.model_label)
        }
    }
}

fn error_verdict(reason: impl Into<String>, model_label: &str) -> ReviewVerdict {
    ReviewVerdict {
        decision: ReviewDecision::Error,
        reason: reason.into(),
        model: Some(model_label.to_owned()),
    }
}

/// 解析审查结论。
///
/// 先整体解析，不成再找代码围栏；两处都不认「第一对花括号」——参数由被审查的内容控制，
/// 一句拒绝说明里引用的 `{"allow": true}` 若被当成结论，拒绝就会读成放行。
pub fn parse_review_verdict(text: &str) -> ReviewVerdict {
    if let Some(verdict) = try_parse(text.trim()) {
        return verdict;
    }
    if let Some(inner) = FENCED_REVIEW
        .captures(text)
        .and_then(|captures| captures.get(1))
        && let Some(verdict) = try_parse(inner.as_str().trim())
    {
        return verdict;
    }
    ReviewVerdict {
        decision: ReviewDecision::Deny,
        reason: "Reviewer reply could not be parsed; denying".to_owned(),
        model: None,
    }
}

fn try_parse(candidate: &str) -> Option<ReviewVerdict> {
    if candidate.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(candidate).ok()?;
    let object = value.as_object()?;
    let allow = object.get("allow")?.as_bool()?;
    let reason = object
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if allow {
                "Reviewer allowed the call".to_owned()
            } else {
                "Reviewer denied the call".to_owned()
            }
        });
    Some(ReviewVerdict {
        decision: if allow {
            ReviewDecision::Allow
        } else {
            ReviewDecision::Deny
        },
        reason,
        model: None,
    })
}

fn review_payload(project_root: &str, request: &ReviewRequest) -> String {
    let risk_level = match request.risk.level {
        Risk::Low => "low",
        Risk::Medium => "medium",
        Risk::High => "high",
    };
    let mut payload = format!(
        "Workspace: {project_root}\n\nTool: {}\n\nRisk: {risk_level} ({})\n\nCommand: {}",
        request.tool,
        request.risk.rule,
        truncate(&request.command),
    );
    // MCP 工具没有命令文本；把参数送给审查者，否则它只能看到「效果未知」并一律拒绝
    if let Some(args) = &request.args {
        payload.push_str("\n\nArguments: ");
        payload.push_str(&truncate(&safe_json(args)));
    }
    payload
}

/// 参数来自外部工具，序列化失败时给出可读的兜底，不让审查本身出错。
fn safe_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| value.to_string())
}

/// 截断必须写明：否则把危险内容放在截断点之后，在审查者眼里只是一段无害前缀。
fn truncate(text: &str) -> String {
    if text.len() <= MAX_COMMAND_CHARS || text.chars().count() <= MAX_COMMAND_CHARS {
        return text.to_owned();
    }
    let prefix: String = text.chars().take(MAX_COMMAND_CHARS).collect();
    format!("{prefix}\n…[truncated at {MAX_COMMAND_CHARS} characters; the rest is not shown]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(command: &str, args: Option<Value>) -> ReviewRequest {
        ReviewRequest {
            tool: "shell".to_owned(),
            command: command.to_owned(),
            risk: RiskAssessment {
                level: Risk::High,
                rule: "unknown-command",
            },
            args,
        }
    }

    #[test]
    fn payload_formats_fields_and_only_includes_present_arguments() {
        let payload = review_payload("E:/repo", &request("cargo test", None));
        assert_eq!(
            payload,
            "Workspace: E:/repo\n\nTool: shell\n\nRisk: high (unknown-command)\n\nCommand: cargo test"
        );

        let with_args = review_payload(
            "E:/repo",
            &request("", Some(json!({"path": "src/main.rs", "line": 12}))),
        );
        assert_eq!(
            with_args,
            "Workspace: E:/repo\n\nTool: shell\n\nRisk: high (unknown-command)\n\nCommand: \n\nArguments: {\"path\":\"src/main.rs\",\"line\":12}"
        );

        let with_null_args = review_payload("E:/repo", &request("", Some(Value::Null)));
        assert!(with_null_args.ends_with("\n\nArguments: null"));
    }

    #[test]
    fn payload_truncates_long_command_and_arguments_with_marker() {
        let command = "a".repeat(MAX_COMMAND_CHARS + 1);
        let args = json!({"data": "b".repeat(MAX_COMMAND_CHARS + 1)});
        let args_text = args.to_string();
        let payload = review_payload("E:/repo", &request(&command, Some(args)));
        let expected_marker =
            format!("\n…[truncated at {MAX_COMMAND_CHARS} characters; the rest is not shown]");
        let command_prefix = format!(
            "Command: {}{expected_marker}",
            "a".repeat(MAX_COMMAND_CHARS)
        );
        assert!(payload.contains(&command_prefix));
        assert!(!payload.contains(&"a".repeat(MAX_COMMAND_CHARS + 1)));
        let args_prefix = args_text
            .chars()
            .take(MAX_COMMAND_CHARS)
            .collect::<String>();
        let expected_args = format!("Arguments: {args_prefix}{expected_marker}");
        assert!(payload.contains(&expected_args));
        assert!(!payload.contains(&args_text));
    }

    #[test]
    fn truncate_keeps_exact_limit_and_unicode_chars_intact() {
        let exact = "中".repeat(MAX_COMMAND_CHARS);
        assert_eq!(truncate(&exact), exact);

        let longer = "中".repeat(MAX_COMMAND_CHARS + 1);
        let truncated = truncate(&longer);
        assert_eq!(
            truncated,
            format!(
                "{}\n…[truncated at {MAX_COMMAND_CHARS} characters; the rest is not shown]",
                "中".repeat(MAX_COMMAND_CHARS)
            )
        );
        assert!(truncated.is_char_boundary(truncated.len()));
    }
}
