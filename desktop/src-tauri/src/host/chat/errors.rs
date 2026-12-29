use super::*;

pub(super) fn has_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

pub(super) fn classify_run_category(
    status: Option<u32>,
    error_type: Option<&str>,
    message: &str,
) -> &'static str {
    if let Some(status) = status {
        match status {
            402 => return "quota",
            401 | 403 => return "auth",
            404 => return "notFound",
            429 => return "rate",
            408 | 409 => return "transient",
            500..=599 => return "transient",
            400..=499 => return "invalid",
            _ => {}
        }
    }
    let type_lower = error_type.unwrap_or_default().to_lowercase();
    let category_from = |text: &str| -> Option<&'static str> {
        if has_any(
            text,
            &[
                "insufficient credits",
                "insufficient credit",
                "insufficient quota",
                "insufficient balance",
                "out of its allowance",
                "out of allowance",
                "billing",
                "quota",
                "余额",
                "额度",
            ],
        ) {
            Some("quota")
        } else if has_any(
            text,
            &[
                "invalid api key",
                "invalid_api_key",
                "unauthorized",
                "authentication",
                "permission",
                "401",
                "403",
            ],
        ) {
            Some("auth")
        } else if has_any(
            text,
            &[
                "not found",
                "not_found",
                "does not exist",
                "doesn't exist",
                "404",
            ],
        ) {
            Some("notFound")
        } else if has_any(
            text,
            &[
                "rate limit",
                "rate_limit",
                "too many requests",
                "overloaded",
                "429",
            ],
        ) {
            Some("rate")
        } else if has_any(
            text,
            &[
                "context length",
                "context_length",
                "context_window",
                "maximum context",
                "too many tokens",
                "prompt size",
                "上下文长度",
                "上下文超出",
                "上下文超限",
            ],
        ) {
            Some("context")
        } else if has_any(
            text,
            &[
                "http 408",
                "http 409",
                "http 500",
                "http 502",
                "http 503",
                "http 504",
                "timeout",
                "timed out",
                "fetch failed",
                "econn",
                "enotfound",
                "etimedout",
                "socket hang up",
                "network",
                "server error",
                "internal error",
                "unavailable",
            ],
        ) {
            Some("transient")
        } else if has_any(
            text,
            &["invalid request", "invalid_request", "bad request", "400"],
        ) {
            Some("invalid")
        } else {
            None
        }
    };
    if let Some(category) = category_from(&type_lower) {
        return category;
    }
    if let Some(category) = category_from(&message.to_lowercase()) {
        return category;
    }
    "unknown"
}

pub(super) fn classify_run_error_actions(
    message: &str,
    status: Option<u32>,
    error_type: Option<&str>,
) -> Value {
    let category = classify_run_category(status, error_type, message);
    json!({
        "retry": true,
        "switchModel": category != "unknown" || status.is_some(),
    })
}

/// 对齐桌面旧版错误文案映射：中文界面翻译已知技术错误，模型/网络错误保留原文。
pub(super) fn describe_user_error(raw: &str, chinese: bool) -> String {
    if !chinese {
        return raw.to_owned();
    }
    let lower = raw.to_lowercase();
    let exact_rules: &[(&str, &str)] = &[
        (
            "a turn is already running",
            "当前回合仍在运行，请等待完成后再试",
        ),
        ("a review is already running", "已有审查任务在运行，请稍候"),
        ("a review is running", "审查任务正在运行，请等待完成"),
        ("the active session changed", "当前会话已切换，请重新发送"),
        ("session is being updated", "会话正在更新，请稍后重试"),
        ("session is busy", "会话正忙，请稍后重试"),
        ("session is read-only", "会话为只读，可能正在另一个窗口使用"),
        ("message is empty", "消息内容为空"),
        ("no active user input at seq", "这条消息已不在当前对话中"),
        (
            "the conversation before this message contains unfinished tool calls",
            "这条消息之前还有未结束的工具调用，无法重发",
        ),
        ("workspace trust is required", "请先确认工作区信任"),
        ("no project is open", "当前没有打开的工作区"),
        ("no session is active", "当前没有活动会话"),
        ("the selected session is unavailable", "所选会话不可用"),
        (
            "session lease heartbeat failed",
            "会话心跳异常，写入已暂停；请重新打开会话后再继续",
        ),
        ("the review produced no report", "审查没有产出报告"),
        ("skipped empty instruction file", "指令文件为空，已跳过"),
        ("subagent event write failed", "子代理事件写入失败"),
        ("cannot load mcp configuration", "无法加载 MCP 配置"),
        (
            "cannot read sessions directory",
            "无法读取会话目录，部分会话可能未显示",
        ),
        (
            "cannot read project session directory",
            "无法读取工作区会话目录，部分会话可能未显示",
        ),
    ];
    for (prefix, label) in exact_rules {
        if lower.starts_with(prefix) {
            if (*prefix == "cannot load mcp configuration"
                || *prefix == "subagent event write failed")
                && let Some(detail) = raw.split_once(':').map(|(_, tail)| tail.trim())
            {
                return format!("{label}：{detail}");
            }
            return (*label).to_owned();
        }
    }
    if lower.starts_with("review failed:") {
        return format!(
            "审查失败：{}",
            raw.split_once(':')
                .map(|(_, tail)| tail.trim())
                .unwrap_or(raw)
        );
    }
    if lower.starts_with("session ") && lower.contains(" is not available in this project") {
        return "会话不属于当前工作区或已被删除".to_owned();
    }
    if lower.starts_with("skipped instruction file ") {
        return format!(
            "无法读取指令文件：{}",
            raw.trim_start_matches("Skipped instruction file ").trim()
        );
    }
    if lower.starts_with("reviewer model is unavailable:")
        || lower.starts_with("compactor model is unavailable:")
    {
        let label = if lower.starts_with("reviewer") {
            "审查"
        } else {
            "压缩"
        };
        let detail = raw
            .split_once(':')
            .map(|(_, tail)| tail.trim())
            .unwrap_or(raw);
        return format!("{label}模型不可用：{detail}");
    }
    const RAW_MARKERS: &[&str] = &[
        "http ",
        "invalid_request_error",
        "rate limit",
        "context length",
        "insufficient credits",
        "insufficient quota",
        "insufficient balance",
        "out of its allowance",
        "billing",
        "quota",
        "fetch failed",
        "econn",
        "enotfound",
        "etimedout",
        "socket hang up",
    ];
    if has_any(&lower, RAW_MARKERS)
        || raw
            .chars()
            .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
    {
        return raw.to_owned();
    }
    format!("操作失败：{raw}")
}

pub(super) fn prefers_chinese(language: UiLanguage) -> bool {
    match language {
        UiLanguage::ZhCn => true,
        UiLanguage::En => false,
        UiLanguage::Auto => crate::host::images::system_prefers_chinese(),
    }
}
