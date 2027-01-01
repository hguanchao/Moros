use super::*;

/// 可恢复检查点摘要（对应 TS `latestCheckpoint` / `listCheckpoints` 返回项）；
/// `latestCheckpoint` 不含 `phase`，`listCheckpoints` 带 `phase`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointInfo {
    pub id: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<SnapshotPhase>,
    pub files: Vec<SnapshotFile>,
}

/// 一次文件变更快照的完整内容（对应 TS `FileChangeContent`）；文件新建时 `before` 为 `None`，
/// 被删除时 `after` 为 `None`。字节以 `Vec<u8>` 返回，经 JSON 序列化时是字节数组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeContent {
    pub seq: u64,
    pub path: String,
    pub op: FileChangeOp,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// 一次文件变更的行级 Diff（对应 TS `FileChangeDiff extends DiffResult`），JSON 与 `DiffResult`
/// 顶层字段平铺合并。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeDiff {
    pub seq: u64,
    pub path: String,
    pub op: FileChangeOp,
    #[serde(flatten)]
    pub diff: DiffResult,
}

/// 历史图片附件内容（对应 TS `readAttachment` 返回对象）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentContent {
    pub attachment_id: String,
    pub media_type: ImageMediaType,
    pub width: u32,
    pub height: u32,
    pub data: String,
}

/// 工作区信任状态（对应 TS `getWorkspaceTrust` 返回对象）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustStatus {
    pub required: bool,
    /// `Some(true)` 已信任、`Some(false)` 明确拒绝、`None` 待询问。
    pub decision: Option<bool>,
    /// 信任页展示的项目配置、`AGENTS.md` 与技能 `SKILL.md` 清单。
    pub files: Vec<PathBuf>,
    /// 各根存在的 `.moros/skills` 目录。
    pub skill_directories: Vec<PathBuf>,
}

/// 技能目录信息（对应 TS `skillsDirectories` 返回对象）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsDirectories {
    pub user: PathBuf,
    pub all_user: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
}

/// 会话用量指标（对应 TS `SessionMetrics`，供页脚直接展示）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMetrics {
    /// 最近一次请求的输入 token，近似当前上下文占用。
    pub context_used: u64,
    /// 累计缓存读取 / 累计总输入，范围 0.0–1.0。
    pub cache_hit_rate: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

/// 项目审计记录（对应 TS `readAudit` 返回项 `{ sid, seq, type, summary }`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub sid: String,
    pub seq: u64,
    #[serde(rename = "type")]
    pub event_type: String,
    pub summary: JsonValue,
}

/// 配置中的供应商及各启用状态诊断（不含密钥、请求头或 baseUrl）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticProvider {
    pub name: String,
    pub available: bool,
    pub model_count: usize,
}

/// 配置中的 MCP server 开关状态（不含 command、url、headers 与环境变量）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticMcpServer {
    pub name: String,
    #[serde(rename = "type")]
    pub server_type: McpServerType,
    pub enabled: bool,
}

/// 环境诊断报告（对齐 TS `DiagnosticReport`；`coreVersion` 取代 Node 专属的 `nodeVersion`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub core_version: String,
    pub config_loaded: bool,
    pub providers: Vec<DiagnosticProvider>,
    pub mcp_servers: Vec<DiagnosticMcpServer>,
    pub environment: BTreeMap<String, EnvironmentTool>,
    pub errors: Vec<String>,
}

/// 截取字符串前 `max_units` 个 UTF-16 码元（对齐 JS `slice(0, 200)`），不追加省略号。
pub(super) fn truncate_utf16(text: &str, max_units: usize) -> String {
    if text.encode_utf16().count() <= max_units {
        return text.to_owned();
    }
    let units: Vec<u16> = text.encode_utf16().take(max_units).collect();
    String::from_utf16_lossy(&units)
}

/// 非空字符串才写入摘要字段（对齐 TS truthy 条件展开）。
pub(super) fn insert_non_empty(map: &mut JsonMap<String, JsonValue>, key: &str, value: &str) {
    if !value.is_empty() {
        map.insert(key.to_owned(), JsonValue::String(value.to_owned()));
    }
}

/// 从事件 payload 派生精简审计摘要：保留路径、命令、审批结果与耗时等可 grep 字段，
/// 不把工具输出全文、图片数据或上下文消息带进查询目标。
pub(super) fn audit_summary(event: &Event) -> JsonValue {
    match event {
        Event::SessionCreated { payload } => json!({
            "title": payload.title,
            "mode": payload.mode,
        }),
        Event::ModeSwitched { payload } => json!({
            "from": payload.from,
            "to": payload.to,
        }),
        Event::MessageFeedback { payload } => json!({
            "targetSeq": payload.target_seq,
            "rating": payload.rating,
        }),
        Event::ModelChanged { payload } => json!({
            "from": payload.from_model,
            "to": payload.to_model,
            "appliesNextTurn": payload.applies_next_turn,
        }),
        Event::SessionRenamed { payload } => json!({ "title": payload.title }),
        Event::SessionArchived { payload } => json!({ "archived": payload.archived }),
        Event::UserInput { payload } => {
            let mut map = JsonMap::new();
            map.insert(
                "text".to_owned(),
                JsonValue::String(truncate_utf16(&payload.text, 200)),
            );
            if let Some(images) = &payload.images {
                map.insert("images".to_owned(), json!(images.len()));
            }
            JsonValue::Object(map)
        }
        Event::LlmRequest { payload } => json!({
            "endpoint": payload.endpoint,
            "model": payload.model,
            "messageCount": payload.message_count,
        }),
        Event::LlmResponse { payload } => json!({
            "stopReason": payload.stop_reason,
            "toolCalls": payload.tool_calls.len(),
        }),
        Event::ToolCall { payload } => {
            let mut map = JsonMap::new();
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("args".to_owned(), payload.args.clone());
            insert_non_empty(&mut map, "toolCallId", &payload.tool_call_id);
            JsonValue::Object(map)
        }
        Event::ToolResult { payload } => {
            let mut map = JsonMap::new();
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("isError".to_owned(), json!(payload.is_error));
            if let Some(elapsed_ms) = payload.elapsed_ms {
                map.insert("elapsedMs".to_owned(), json!(elapsed_ms));
            }
            insert_non_empty(&mut map, "toolCallId", &payload.tool_call_id);
            JsonValue::Object(map)
        }
        Event::ApprovalRequested { payload } => json!({
            "id": payload.id,
            "tool": payload.tool,
            "args": payload.args,
            "reason": payload.reason,
        }),
        Event::ApprovalGranted { payload } => {
            let mut map = JsonMap::new();
            if let Some(id) = &payload.id {
                insert_non_empty(&mut map, "id", id);
            }
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("decisionMs".to_owned(), json!(payload.decision_ms));
            if payload.automatic == Some(true) {
                map.insert("automatic".to_owned(), JsonValue::Bool(true));
            }
            if payload.session_approved == Some(true) {
                map.insert("sessionApproved".to_owned(), JsonValue::Bool(true));
            }
            JsonValue::Object(map)
        }
        Event::ApprovalDenied { payload } => json!({
            "id": payload.id,
            "tool": payload.tool,
            "decisionMs": payload.decision_ms,
        }),
        Event::ApprovalReviewed { payload } => {
            let mut map = JsonMap::new();
            map.insert("tool".to_owned(), json!(payload.tool));
            map.insert("risk".to_owned(), json!(payload.risk));
            map.insert("decision".to_owned(), json!(payload.decision));
            map.insert("reason".to_owned(), json!(payload.reason));
            if let Some(model) = &payload.model {
                insert_non_empty(&mut map, "model", model);
            }
            JsonValue::Object(map)
        }
        Event::QuestionAsked { payload } => json!({
            "id": payload.id,
            "toolCallId": payload.tool_call_id,
            "questions": payload.questions.len(),
        }),
        Event::QuestionAnswered { payload } => json!({
            "id": payload.id,
            "outcome": payload.outcome,
            "durationMs": payload.duration_ms,
        }),
        Event::PlanApproved { payload } => json!({
            "toolCallId": payload.tool_call_id,
            "path": payload.path,
        }),
        Event::FileChanged { payload } => json!({
            "path": payload.path,
            "op": payload.op,
            "snapshotId": payload.snapshot_id,
        }),
        Event::RollbackDone { payload } => json!({
            "scope": payload.scope,
            "files": payload.files,
        }),
        Event::BreakpointPaused { payload } => json!({ "reason": payload.reason }),
        Event::BreakpointResumed { payload } => json!({ "reason": payload.reason }),
        Event::RunAborted { payload } => {
            let mut map = JsonMap::new();
            if let Some(reason) = payload.reason {
                map.insert("reason".to_owned(), json!(reason));
            }
            JsonValue::Object(map)
        }
        Event::CompactionStart { payload } => json!({ "messageCount": payload.message_count }),
        Event::CompactionDone { payload } => json!({
            "fromSeq": payload.from_seq,
            "toSeq": payload.to_seq,
            "summaryChars": payload.summary_chars,
        }),
        Event::SubagentStarted { payload } => json!({
            "toolCallId": payload.tool_call_id,
            "task": payload.task,
        }),
        Event::SubagentFinished { payload } => json!({
            "toolCallId": payload.tool_call_id,
            "steps": payload.steps,
            "totalTokens": payload.total_tokens,
            "durationMs": payload.duration_ms,
            "ok": payload.ok,
        }),
        Event::SubagentEvent { payload } => json!({
            "toolCallId": payload.tool_call_id,
            "eventType": payload.event.get("type").and_then(JsonValue::as_str).unwrap_or(""),
        }),
        Event::BackgroundTaskStarted { payload } => json!(payload),
        Event::BackgroundTaskFinished { payload } => json!(payload),
        Event::LimitBlocked { payload } => {
            let mut map = JsonMap::new();
            if let Some(rule) = payload.rule {
                map.insert("rule".to_owned(), json!(rule));
            }
            if let Some(kind) = &payload.kind {
                insert_non_empty(&mut map, "kind", kind);
            }
            if let Some(message) = &payload.message {
                insert_non_empty(&mut map, "message", message);
            }
            if let Some(command) = &payload.command {
                insert_non_empty(&mut map, "command", command);
            }
            JsonValue::Object(map)
        }
        Event::Error { payload } => json!({
            "kind": payload.kind,
            "message": payload.message,
            "recoverable": payload.recoverable,
        }),
    }
}

pub(super) static DOCTOR_CREDENTIAL_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)authorization|api.?key|token|secret|password")
        .expect("credential header regex is valid")
});

pub(super) fn env_value(name: &str, env: Option<&HashMap<String, String>>) -> Option<String> {
    match env {
        Some(values) => values.get(name).cloned(),
        None => std::env::var(name).ok(),
    }
}

pub(super) fn env_truthy(name: &str, env: Option<&HashMap<String, String>>) -> bool {
    env_value(name, env).is_some_and(|value| !value.is_empty())
}

/// 对齐 TS `providerHasConfiguredCredential`：纯静态判断凭据是否已配置，
/// 不解析 `!command`、不发请求，也不透露密钥内容。
pub(super) fn provider_has_configured_credential(
    provider: &ProviderConfig,
    env: Option<&HashMap<String, String>>,
) -> bool {
    if !provider.api_key.is_empty() {
        return match parse_env_placeholder(&provider.api_key) {
            Some(name) => env_truthy(name, env),
            None => true,
        };
    }
    let fallback = match provider.api {
        ProviderApi::AnthropicMessages => env_truthy("ANTHROPIC_API_KEY", env),
        ProviderApi::GoogleGenerativeAi => match env_value("GEMINI_API_KEY", env) {
            Some(value) => !value.is_empty(),
            None => env_truthy("GOOGLE_API_KEY", env),
        },
        ProviderApi::ChatCompletions | ProviderApi::Responses => env_truthy("OPENAI_API_KEY", env),
    };
    if fallback || is_local_endpoint(&provider.base_url).unwrap_or(false) {
        return true;
    }
    provider.headers.as_ref().is_some_and(|headers| {
        headers.iter().any(|(name, value)| {
            DOCTOR_CREDENTIAL_HEADER.is_match(name)
                && match parse_env_placeholder(value) {
                    Some(env_name) => env_truthy(env_name, env),
                    None => !value.is_empty(),
                }
        })
    })
}

/// 目标路径是否按绝对路径处理（对齐 Node `path.isAbsolute` 的 Windows 盘符/根斜杠语义）。
pub(super) fn is_absolute_export_target(target: &str) -> bool {
    Path::new(target).is_absolute()
        || (cfg!(windows) && (target.starts_with('/') || target.starts_with('\\')))
}

/// 会话工作区根：优先会话 `workspace_root`，否则解析项目根（对齐 TS `workspaceRootOf`）。
pub(super) fn session_workspace_root(session: &Session) -> PathBuf {
    let meta = session.meta();
    resolve_project_path(Path::new(
        meta.workspace_root
            .as_deref()
            .unwrap_or(meta.project_root.as_str()),
    ))
}

/// 会话可用的工作区根：优先多根配置，旧会话回退到主工作区根（缺省为项目根）。
pub(super) fn session_workspace_roots(session: &Session) -> Vec<PathBuf> {
    let meta = session.meta();
    if let Some(roots) = &meta.roots {
        return roots.iter().map(PathBuf::from).collect();
    }
    let primary = meta
        .workspace_root
        .as_deref()
        .unwrap_or(meta.project_root.as_str());
    vec![resolve_project_path(Path::new(primary))]
}

/// 去重后的工作区根（主根在前，保留首次出现的词法绝对路径）。
pub(super) fn unique_workspace_roots(
    primary: Option<&Path>,
    extra: Option<&[PathBuf]>,
) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    let primary_roots = primary.map(Path::to_path_buf);
    let extra_roots = extra.into_iter().flatten().cloned();
    for root in primary_roots.into_iter().chain(extra_roots) {
        if seen.insert(normalize_project_root(&root)) {
            roots.push(resolve_project_path(&root));
        }
    }
    roots
}
