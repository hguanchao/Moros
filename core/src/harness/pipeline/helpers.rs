use super::*;

pub(super) async fn request_approval_with_timeout(
    callback: Option<&RequestApproval>,
    session_id: &str,
    request: ApprovalRequest,
    signal: Option<CancellationToken>,
) -> ApprovalDecision {
    let Some(callback) = callback else {
        return ApprovalDecision::Deny;
    };
    if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
        return ApprovalDecision::Deny;
    }
    let future = callback.request(request, session_id.to_owned(), signal.clone());
    tokio::pin!(future);
    let timeout = tokio::time::sleep(Duration::from_millis(DEFAULT_APPROVAL_TIMEOUT_MS));
    tokio::pin!(timeout);
    let cancelled = async {
        match signal {
            Some(token) => token.cancelled().await,
            None => pending::<()>().await,
        }
    };
    tokio::pin!(cancelled);
    tokio::select! {
        result = &mut future => result.unwrap_or(ApprovalDecision::Deny),
        () = &mut timeout => ApprovalDecision::Deny,
        () = &mut cancelled => ApprovalDecision::Deny,
    }
}

pub(super) async fn stage_rollback_file(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|error| error.to_string())?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let temporary = path.with_file_name(format!("{file_name}.{}.rollback", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .await
        .map_err(|error| error.to_string())?;
    if let Err(error) = file.write_all(bytes).await {
        drop(file);
        let _ = fs::remove_file(&temporary).await;
        return Err(error.to_string());
    }
    Ok(temporary)
}

pub(super) async fn cleanup_rollback_temporaries(prepared: &[PreparedRollback]) {
    for item in prepared {
        if let Some(temporary) = &item.temporary {
            let _ = fs::remove_file(temporary).await;
        }
    }
}

pub(super) fn tool_risk_level(level: ToolRiskLevel) -> RiskLevel {
    match level {
        ToolRiskLevel::Low => RiskLevel::Low,
        ToolRiskLevel::Medium => RiskLevel::Medium,
        ToolRiskLevel::High => RiskLevel::High,
    }
}

pub(super) fn risk_label(risk: RiskLevel) -> &'static str {
    match risk {
        RiskLevel::Low => "low",
        RiskLevel::Medium => "medium",
        RiskLevel::High => "high",
    }
}

pub(super) fn normalize_command(command: &str) -> String {
    let escaped = ESCAPED_BACKSLASHES.replace_all(command, " ");
    let continued = LINE_CONTINUATION.replace_all(&escaped, " ");
    SHELL_COMMENT.replace_all(&continued, " ").into_owned()
}

pub(super) fn is_denied_command(command: &str) -> bool {
    let normalized = normalize_command(command);
    split_command_segments(&normalized)
        .iter()
        .any(|segment| matches_denylist(segment))
}

pub(super) fn matches_denylist(segment: &str) -> bool {
    let tokens: Vec<String> = tokenize_command_segment(segment)
        .into_iter()
        .flat_map(|token| {
            token
                .split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        })
        .filter(|token| !token.is_empty())
        .collect();
    let patterns: &[Vec<String>] = &DENYLIST_TOKENS;
    patterns.iter().any(|pattern| {
        if pattern.is_empty() || pattern.len() > tokens.len() {
            return false;
        }
        (0..=tokens.len() - pattern.len()).any(|start| {
            if start > 0 && PRINT_COMMANDS.contains(&tokens[start - 1].as_str()) {
                return false;
            }
            pattern
                .iter()
                .enumerate()
                .all(|(offset, expected)| token_matches(&tokens[start + offset], expected))
        })
    })
}

pub(super) fn token_matches(token: &str, pattern: &str) -> bool {
    token == pattern || wildcard_match(token, pattern)
}

pub(super) fn wildcard_match(text: &str, pattern: &str) -> bool {
    let text_chars: Vec<char> = text.chars().collect();
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let (mut text_index, mut pattern_index) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut retry_text = 0usize;
    while text_index < text_chars.len() {
        if pattern_index < pattern_chars.len()
            && pattern_chars[pattern_index] == text_chars[text_index]
        {
            text_index += 1;
            pattern_index += 1;
        } else if pattern_index < pattern_chars.len() && pattern_chars[pattern_index] == '*' {
            star = Some(pattern_index);
            retry_text = text_index;
            pattern_index += 1;
        } else if let Some(star_index) = star {
            pattern_index = star_index + 1;
            retry_text += 1;
            text_index = retry_text;
        } else {
            return false;
        }
    }
    while pattern_index < pattern_chars.len() && pattern_chars[pattern_index] == '*' {
        pattern_index += 1;
    }
    pattern_index == pattern_chars.len()
}

pub(super) fn redact_command(command: &str) -> String {
    SECRET_ASSIGNMENT
        .replace_all(command, "${1}=***")
        .into_owned()
}

pub(super) fn redact_arguments(value: &Value, key: &str) -> Value {
    match value {
        Value::String(text) => {
            if SECRET_KEY.is_match(key) {
                Value::String("***".to_owned())
            } else {
                Value::String(redact_command(text))
            }
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_arguments(item, ""))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(child_key, child)| (child_key.clone(), redact_arguments(child, child_key)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub(super) fn current_iso8601() -> String {
    format_iso8601(SystemTime::now())
}

pub(super) fn format_iso8601(now: SystemTime) -> String {
    let elapsed = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = elapsed.as_secs();
    let milliseconds = elapsed.subsec_millis();
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milliseconds:03}Z")
}

pub(super) fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + i64::from(month <= 2), month, day)
}
