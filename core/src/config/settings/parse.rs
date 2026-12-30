use super::*;

/// 解析 `SettingsPatchSchema` 形状的 JSON 为写回补丁。
pub fn parse_settings_patch(value: &Value) -> Result<SettingsPatch, String> {
    let Some(object) = value.as_object() else {
        return Err("Invalid input: expected object".to_string());
    };
    let unknown: Vec<String> = object
        .keys()
        .filter(|key| !SETTINGS_PATCH_KEYS.contains(&key.as_str()))
        .map(|key| format!("\"{key}\""))
        .collect();
    if !unknown.is_empty() {
        return Err(format!("Unrecognized key: {}", unknown.join(", ")));
    }

    let patch = SettingsPatch {
        provider: parse_nonempty_string_value(object, "provider", "provider")?,
        model: parse_nonempty_string_value(object, "model", "model")?,
        reasoning_effort: parse_enum_value(
            object,
            "reasoningEffort",
            "reasoningEffort",
            REASONING_EFFORTS,
        )?,
        approval: parse_enum_value(object, "approval", "approval", APPROVAL_POLICIES)?,
        client_identity: parse_enum_value(
            object,
            "clientIdentity",
            "clientIdentity",
            CLIENT_IDENTITIES,
        )?,
        shell_path: parse_nullable_string_value(object, "shellPath", "shellPath", false)?,
        proxy_mode: parse_enum_value(object, "proxyMode", "proxyMode", PROXY_MODES)?,
        http_proxy: parse_nullable_string_value(object, "httpProxy", "httpProxy", true)?,
        limits: parse_section(object, "limits", parse_limits_patch)?,
        retry: parse_section(object, "retry", parse_retry_patch)?,
        memory: parse_section(object, "memory", parse_memory_patch)?,
        lsp: parse_section(object, "lsp", parse_lsp_patch)?,
        compaction: parse_section(object, "compaction", parse_compaction_patch)?,
        ui: parse_section(object, "ui", parse_ui_patch)?,
    };
    validate_settings_patch(&patch)?;
    Ok(patch)
}

/// 解析 `ProviderDraftSchema` 形状的 JSON 为供应商草稿。
pub fn parse_provider_draft(value: &Value) -> Result<ProviderDraft, String> {
    let Some(object) = value.as_object() else {
        return Err("Invalid input: expected object".to_string());
    };
    let unknown: Vec<String> = object
        .keys()
        .filter(|key| !PROVIDER_DRAFT_KEYS.contains(&key.as_str()))
        .map(|key| format!("\"{key}\""))
        .collect();
    if !unknown.is_empty() {
        return Err(format!("Unrecognized key: {}", unknown.join(", ")));
    }

    let api = match object.get("api") {
        None => None,
        Some(Value::String(api)) => Some(parse_provider_api(api).ok_or_else(|| {
            "Invalid option at api: expected one of \"anthropic-messages\"|\"chat-completions\"|\"responses\"|\"google-generative-ai\""
                .to_string()
        })?),
        Some(_) => return Err("Invalid input at api: expected string".to_string()),
    };
    let base_url = match object.get("baseUrl") {
        None => None,
        Some(Value::String(base_url)) => {
            check_http_url(base_url, "baseUrl")?;
            Some(base_url.clone())
        }
        Some(_) => return Err("Invalid input at baseUrl: expected string".to_string()),
    };
    let api_key = match object.get("apiKey") {
        None => None,
        Some(Value::String(api_key)) => Some(api_key.clone()),
        Some(_) => return Err("Invalid input at apiKey: expected string".to_string()),
    };
    let headers = match object.get("headers") {
        None => None,
        Some(value) => Some(parse_headers_value(value, "headers")?),
    };
    let timeout_ms = Some(match object.get("timeoutMs") {
        None => DEFAULT_TIMEOUT_MS,
        Some(value) => {
            let Some(timeout) = json_safe_u64(value) else {
                return Err("Invalid input at timeoutMs: expected int".to_string());
            };
            if timeout == 0 {
                return Err("Too small at timeoutMs: expected number to be >0".to_string());
            }
            timeout
        }
    });
    let models = match object.get("models") {
        None => None,
        Some(Value::Array(items)) => {
            let mut models = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let model = parse_model(item)
                    .map_err(|reason| format!("Invalid model at models[{index}]: {reason}"))?;
                models.push(model);
            }
            Some(models)
        }
        Some(_) => return Err("Invalid input at models: expected array".to_string()),
    };

    let draft = ProviderDraft {
        api,
        base_url,
        api_key,
        headers,
        timeout_ms,
        models,
    };
    validate_provider_draft(&draft)?;
    Ok(draft)
}

pub(super) fn parse_nonempty_string_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<SettingEdit<String>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => {
            Ok(Some(SettingEdit::Set(value.clone())))
        }
        Some(Value::String(_)) => Err(format!(
            "Too small at {path}: expected string to have >=1 characters"
        )),
        Some(_) => Err(format!("Invalid input at {path}: expected string")),
    }
}

pub(super) fn parse_enum_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    allowed: &[&str],
) -> Result<Option<SettingEdit<String>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => {
            if allowed.contains(&value.as_str()) {
                Ok(Some(SettingEdit::Set(value.clone())))
            } else {
                Err(format!(
                    "Invalid option at {path}: expected one of {}",
                    allowed.join("|")
                ))
            }
        }
        Some(_) => Err(format!("Invalid input at {path}: expected string")),
    }
}

pub(super) fn parse_nullable_string_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    require_http_url: bool,
) -> Result<Option<SettingEdit<String>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(SettingEdit::Delete)),
        Some(Value::String(value)) => {
            if require_http_url {
                check_http_url(value, path)?;
            }
            Ok(Some(SettingEdit::Set(value.clone())))
        }
        Some(_) => Err(format!("Invalid input at {path}: expected string or null")),
    }
}

pub(super) fn parse_section<T, F>(
    object: &Map<String, Value>,
    key: &str,
    parser: F,
) -> Result<Option<T>, String>
where
    F: FnOnce(&Map<String, Value>) -> Result<T, String>,
{
    match object.get(key) {
        None => Ok(None),
        Some(Value::Object(section)) => parser(section).map(Some),
        Some(_) => Err(format!("Invalid input at {key}: expected object")),
    }
}

pub(super) fn parse_integer_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    min: u64,
    max: Option<u64>,
) -> Result<Option<SettingEdit<u64>>, String> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Some(number) = json_safe_u64(value) else {
        return Err(format!("Invalid input at {path}: expected int"));
    };
    if number < min {
        return Err(format!(
            "Too small at {path}: expected number to be >={min}"
        ));
    }
    if let Some(limit) = max
        && number > limit
    {
        return Err(format!(
            "Too big at {path}: expected number to be <={limit}"
        ));
    }
    Ok(Some(SettingEdit::Set(number)))
}

pub(super) fn parse_float_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    min: f64,
    max: Option<f64>,
) -> Result<Option<SettingEdit<f64>>, String> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Some(number) = value.as_f64() else {
        return Err(format!("Invalid input at {path}: expected number"));
    };
    if !number.is_finite() {
        return Err(format!("Invalid input at {path}: expected finite number"));
    }
    if number < min {
        return Err(format!(
            "Too small at {path}: expected number to be >={min}"
        ));
    }
    if let Some(limit) = max
        && number > limit
    {
        return Err(format!(
            "Too big at {path}: expected number to be <={limit}"
        ));
    }
    Ok(Some(SettingEdit::Set(number)))
}

pub(super) fn parse_bool_value(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<SettingEdit<bool>>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(SettingEdit::Set(*value))),
        Some(_) => Err(format!("Invalid input at {path}: expected boolean")),
    }
}

pub(super) fn parse_limits_patch(
    object: &Map<String, Value>,
) -> Result<LimitsSettingsPatch, String> {
    Ok(LimitsSettingsPatch {
        max_turns: parse_integer_value(object, "maxTurns", "limits.maxTurns", 0, None)?,
        spill_threshold: parse_integer_value(
            object,
            "spillThreshold",
            "limits.spillThreshold",
            0,
            None,
        )?,
        stream_idle_timeout_sec: parse_float_value(
            object,
            "streamIdleTimeoutSec",
            "limits.streamIdleTimeoutSec",
            0.0,
            None,
        )?,
        max_parallel_tool_calls: parse_integer_value(
            object,
            "maxParallelToolCalls",
            "limits.maxParallelToolCalls",
            1,
            Some(32),
        )?,
    })
}

pub(super) fn parse_retry_patch(object: &Map<String, Value>) -> Result<RetrySettingsPatch, String> {
    Ok(RetrySettingsPatch {
        max_retries: parse_integer_value(object, "maxRetries", "retry.maxRetries", 0, None)?,
        max_delay_ms: parse_integer_value(object, "maxDelayMs", "retry.maxDelayMs", 0, None)?,
    })
}

pub(super) fn parse_memory_patch(
    object: &Map<String, Value>,
) -> Result<MemorySettingsPatch, String> {
    Ok(MemorySettingsPatch {
        enabled: parse_bool_value(object, "enabled", "memory.enabled")?,
        mode: parse_enum_value(object, "mode", "memory.mode", MEMORY_MODES)?,
        window_messages: parse_integer_value(
            object,
            "windowMessages",
            "memory.windowMessages",
            1,
            Some(500),
        )?,
        max_inject_chars: parse_integer_value(
            object,
            "maxInjectChars",
            "memory.maxInjectChars",
            512,
            Some(25_000),
        )?,
    })
}

pub(super) fn parse_lsp_patch(object: &Map<String, Value>) -> Result<LspSettingsPatch, String> {
    Ok(LspSettingsPatch {
        enabled: parse_bool_value(object, "enabled", "lsp.enabled")?,
        request_timeout_ms: parse_integer_value(
            object,
            "requestTimeoutMs",
            "lsp.requestTimeoutMs",
            200,
            Some(30_000),
        )?,
        max_results: parse_integer_value(object, "maxResults", "lsp.maxResults", 1, Some(500))?,
    })
}

pub(super) fn parse_compaction_patch(
    object: &Map<String, Value>,
) -> Result<CompactionSettingsPatch, String> {
    Ok(CompactionSettingsPatch {
        compact_at: parse_float_value(object, "compactAt", "compaction.compactAt", 0.0, Some(1.0))?,
        keep_recent: parse_float_value(
            object,
            "keepRecent",
            "compaction.keepRecent",
            0.0,
            Some(1.0),
        )?,
        summary_timeout_sec: parse_float_value(
            object,
            "summaryTimeoutSec",
            "compaction.summaryTimeoutSec",
            0.0,
            None,
        )?,
    })
}

pub(super) fn parse_ui_patch(object: &Map<String, Value>) -> Result<UiSettingsPatch, String> {
    Ok(UiSettingsPatch {
        theme: parse_enum_value(object, "theme", "ui.theme", UI_THEMES)?,
        language: parse_enum_value(object, "language", "ui.language", UI_LANGUAGES)?,
        notify: parse_enum_value(object, "notify", "ui.notify", UI_NOTIFY_MODES)?,
        font_size: parse_integer_value(object, "fontSize", "ui.fontSize", 12, Some(20))?,
        work_step_detail: parse_enum_value(
            object,
            "workStepDetail",
            "ui.workStepDetail",
            WORK_STEP_DETAILS,
        )?,
        collapse_timing: parse_enum_value(
            object,
            "collapseTiming",
            "ui.collapseTiming",
            COLLAPSE_TIMINGS,
        )?,
        collapsed_replies: parse_enum_value(
            object,
            "collapsedReplies",
            "ui.collapsedReplies",
            COLLAPSED_REPLIES,
        )?,
        code_workspace: parse_bool_value(object, "codeWorkspace", "ui.codeWorkspace")?,
        code_theme_light: parse_enum_value(
            object,
            "codeThemeLight",
            "ui.codeThemeLight",
            CODE_THEME_LIGHTS,
        )?,
        code_theme_dark: parse_enum_value(
            object,
            "codeThemeDark",
            "ui.codeThemeDark",
            CODE_THEME_DARKS,
        )?,
        code_line_numbers: parse_bool_value(object, "codeLineNumbers", "ui.codeLineNumbers")?,
        code_wrap: parse_bool_value(object, "codeWrap", "ui.codeWrap")?,
        code_font_size: parse_integer_value(
            object,
            "codeFontSize",
            "ui.codeFontSize",
            11,
            Some(18),
        )?,
    })
}

pub(super) fn parse_headers_value(
    value: &Value,
    path: &str,
) -> Result<BTreeMap<String, String>, String> {
    let Some(object) = value.as_object() else {
        return Err(format!("Invalid input at {path}: expected object"));
    };
    let mut headers = BTreeMap::new();
    for (key, value) in object {
        let Some(header) = value.as_str() else {
            return Err(format!(
                "Invalid input at {path}.{key}: expected string, received {}",
                json_type_name(value)
            ));
        };
        headers.insert(key.clone(), header.to_string());
    }
    Ok(headers)
}

pub(super) fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub(super) fn validate_settings_patch(patch: &SettingsPatch) -> Result<(), String> {
    check_nonempty_string(&patch.provider, "provider")?;
    check_nonempty_string(&patch.model, "model")?;
    check_enum_set(
        &patch.reasoning_effort,
        "reasoningEffort",
        REASONING_EFFORTS,
    )?;
    check_enum_set(&patch.approval, "approval", APPROVAL_POLICIES)?;
    check_enum_set(&patch.client_identity, "clientIdentity", CLIENT_IDENTITIES)?;
    check_nullable_string(&patch.shell_path, "shellPath", false)?;
    check_enum_set(&patch.proxy_mode, "proxyMode", PROXY_MODES)?;
    check_nullable_string(&patch.http_proxy, "httpProxy", true)?;

    if let Some(section) = &patch.limits {
        check_u64(&section.max_turns, "limits.maxTurns", 0, None)?;
        check_u64(&section.spill_threshold, "limits.spillThreshold", 0, None)?;
        check_f64(
            &section.stream_idle_timeout_sec,
            "limits.streamIdleTimeoutSec",
            0.0,
            None,
        )?;
        check_u64(
            &section.max_parallel_tool_calls,
            "limits.maxParallelToolCalls",
            1,
            Some(32),
        )?;
    }
    if let Some(section) = &patch.retry {
        check_u64(&section.max_retries, "retry.maxRetries", 0, None)?;
        check_u64(&section.max_delay_ms, "retry.maxDelayMs", 0, None)?;
    }
    if let Some(section) = &patch.memory {
        check_bool(&section.enabled, "memory.enabled")?;
        check_enum_set(&section.mode, "memory.mode", MEMORY_MODES)?;
        check_u64(
            &section.window_messages,
            "memory.windowMessages",
            1,
            Some(500),
        )?;
        check_u64(
            &section.max_inject_chars,
            "memory.maxInjectChars",
            512,
            Some(25_000),
        )?;
    }
    if let Some(section) = &patch.lsp {
        check_bool(&section.enabled, "lsp.enabled")?;
        check_u64(
            &section.request_timeout_ms,
            "lsp.requestTimeoutMs",
            200,
            Some(30_000),
        )?;
        check_u64(&section.max_results, "lsp.maxResults", 1, Some(500))?;
    }
    if let Some(section) = &patch.compaction {
        check_f64(&section.compact_at, "compaction.compactAt", 0.0, Some(1.0))?;
        check_f64(
            &section.keep_recent,
            "compaction.keepRecent",
            0.0,
            Some(1.0),
        )?;
        check_f64(
            &section.summary_timeout_sec,
            "compaction.summaryTimeoutSec",
            0.0,
            None,
        )?;
    }
    if let Some(section) = &patch.ui {
        check_enum_set(&section.theme, "ui.theme", UI_THEMES)?;
        check_enum_set(&section.language, "ui.language", UI_LANGUAGES)?;
        check_enum_set(&section.notify, "ui.notify", UI_NOTIFY_MODES)?;
        check_u64(&section.font_size, "ui.fontSize", 12, Some(20))?;
        check_enum_set(
            &section.work_step_detail,
            "ui.workStepDetail",
            WORK_STEP_DETAILS,
        )?;
        check_enum_set(
            &section.collapse_timing,
            "ui.collapseTiming",
            COLLAPSE_TIMINGS,
        )?;
        check_enum_set(
            &section.collapsed_replies,
            "ui.collapsedReplies",
            COLLAPSED_REPLIES,
        )?;
        check_bool(&section.code_workspace, "ui.codeWorkspace")?;
        check_enum_set(
            &section.code_theme_light,
            "ui.codeThemeLight",
            CODE_THEME_LIGHTS,
        )?;
        check_enum_set(
            &section.code_theme_dark,
            "ui.codeThemeDark",
            CODE_THEME_DARKS,
        )?;
        check_bool(&section.code_line_numbers, "ui.codeLineNumbers")?;
        check_bool(&section.code_wrap, "ui.codeWrap")?;
        check_u64(&section.code_font_size, "ui.codeFontSize", 11, Some(18))?;
    }
    Ok(())
}

pub(super) fn check_nonempty_string(
    edit: &Option<SettingEdit<String>>,
    path: &str,
) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(value)) if value.is_empty() => Err(format!(
            "Too small at {path}: expected string to have >=1 characters"
        )),
        Some(SettingEdit::Set(_)) => Ok(()),
    }
}

pub(super) fn check_nullable_string(
    edit: &Option<SettingEdit<String>>,
    path: &str,
    require_http_url: bool,
) -> Result<(), String> {
    match edit {
        None | Some(SettingEdit::Delete) => Ok(()),
        Some(SettingEdit::Set(value)) => {
            if require_http_url {
                check_http_url(value, path)
            } else {
                Ok(())
            }
        }
    }
}

pub(super) fn check_enum_set(
    edit: &Option<SettingEdit<String>>,
    path: &str,
    allowed: &[&str],
) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(value)) if allowed.contains(&value.as_str()) => Ok(()),
        Some(SettingEdit::Set(_)) => Err(format!(
            "Invalid option at {path}: expected one of {}",
            allowed.join("|")
        )),
    }
}

pub(super) fn check_bool(edit: &Option<SettingEdit<bool>>, path: &str) -> Result<(), String> {
    match edit {
        None | Some(SettingEdit::Set(_)) => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
    }
}

pub(super) fn check_u64(
    edit: &Option<SettingEdit<u64>>,
    path: &str,
    min: u64,
    max: Option<u64>,
) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(number)) => {
            if *number > MAX_SAFE_INTEGER {
                return Err(format!("Invalid input at {path}: expected safe integer"));
            }
            if *number < min {
                return Err(format!(
                    "Too small at {path}: expected number to be >={min}"
                ));
            }
            if let Some(limit) = max
                && *number > limit
            {
                return Err(format!(
                    "Too big at {path}: expected number to be <={limit}"
                ));
            }
            Ok(())
        }
    }
}

pub(super) fn check_f64(
    edit: &Option<SettingEdit<f64>>,
    path: &str,
    min: f64,
    max: Option<f64>,
) -> Result<(), String> {
    match edit {
        None => Ok(()),
        Some(SettingEdit::Delete) => Err(format!("Invalid input at {path}: null is not allowed")),
        Some(SettingEdit::Set(number)) => {
            if !number.is_finite() {
                return Err(format!("Invalid input at {path}: expected finite number"));
            }
            if *number < min {
                return Err(format!(
                    "Too small at {path}: expected number to be >={min}"
                ));
            }
            if let Some(limit) = max
                && *number > limit
            {
                return Err(format!(
                    "Too big at {path}: expected number to be <={limit}"
                ));
            }
            Ok(())
        }
    }
}

pub(super) fn validate_provider_draft(draft: &ProviderDraft) -> Result<(), String> {
    if let Some(base_url) = &draft.base_url {
        check_http_url(base_url, "baseUrl")?;
    }
    if let Some(timeout_ms) = draft.timeout_ms
        && (timeout_ms == 0 || timeout_ms > MAX_SAFE_INTEGER)
    {
        return Err("timeoutMs must be a positive integer at timeoutMs".to_string());
    }
    if let Some(models) = &draft.models {
        for (index, model) in models.iter().enumerate() {
            let value = serde_json::to_value(model).map_err(|error| error.to_string())?;
            parse_model(&value).map_err(|reason| format!("models[{index}]: {reason}"))?;
        }
    }
    Ok(())
}
