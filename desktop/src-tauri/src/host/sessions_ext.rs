//! 会话生命周期、控制选项、检查点、规格/计划、技能、信任与诊断命令的宿主实现。

use std::path::{Path, PathBuf};

use moros_core::config::model_discovery::TestModelRequest;
use moros_core::config::schema::{ApprovalPolicy, ProviderApi, ReasoningEffort};
use moros_core::events::{Event, ModelChangedPayload};
use moros_core::harness::ApprovalMode;
use moros_core::services::session::{
    ModelCatalog, ReviewSessionOptions, SelectedModel, SessionListPageOptions, SessionService,
    SessionServiceError,
};
use moros_core::session::{CreateSessionOptions, NewEvent, Session};
use moros_core::skills::{SkillDocument, SkillDraft, SkillSummary};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::RpcError;
use crate::events::PushMessage;
use crate::host::app::{AppHost, WorkspaceTarget};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionCreateInput {
    target: WorkspaceTarget,
    #[serde(default)]
    model: Option<ModelRef>,
    #[serde(default)]
    effort: Option<ReasoningEffort>,
    #[serde(default)]
    approval: Option<ApprovalMode>,
    #[serde(default)]
    plan: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelRef {
    provider: String,
    model: String,
}

fn error_text(error: moros_core::services::session::SessionServiceError) -> RpcError {
    RpcError::new(error.to_string())
}

fn parse_effort(value: &str) -> Result<ReasoningEffort, RpcError> {
    match value {
        "off" => Ok(ReasoningEffort::Off),
        "minimal" => Ok(ReasoningEffort::Minimal),
        "low" => Ok(ReasoningEffort::Low),
        "medium" => Ok(ReasoningEffort::Medium),
        "high" => Ok(ReasoningEffort::High),
        "xhigh" => Ok(ReasoningEffort::Xhigh),
        "max" => Ok(ReasoningEffort::Max),
        _ => Err(RpcError::invalid_request("Invalid reasoning effort")),
    }
}

fn parse_approval(value: &str) -> Result<ApprovalMode, RpcError> {
    match value {
        "ask" => Ok(ApprovalMode::Ask),
        "auto" => Ok(ApprovalMode::Auto),
        "yolo" => Ok(ApprovalMode::Yolo),
        _ => Err(RpcError::invalid_request("Invalid approval mode")),
    }
}

fn approval_mode(policy: ApprovalPolicy) -> ApprovalMode {
    match policy {
        ApprovalPolicy::Ask => ApprovalMode::Ask,
        ApprovalPolicy::Auto => ApprovalMode::Auto,
        ApprovalPolicy::Yolo => ApprovalMode::Yolo,
    }
}

fn model_label(catalog: &ModelCatalog, selected: &SelectedModel) -> String {
    catalog
        .providers
        .iter()
        .find(|provider| provider.name == selected.provider)
        .and_then(|provider| {
            provider
                .models
                .iter()
                .find(|model| model.id == selected.model)
        })
        .and_then(|model| model.name.clone())
        .unwrap_or_else(|| selected.model.clone())
}

fn skill_path(value: &str) -> PathBuf {
    PathBuf::from(value)
}

mod app_host;

fn approval_name(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Ask => "ask",
        ApprovalMode::Auto => "auto",
        ApprovalMode::Yolo => "yolo",
    }
}

fn parse_test_model_request(input: &Value) -> Result<TestModelRequest, RpcError> {
    let object = input
        .as_object()
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected object"))?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "api" | "baseUrl" | "modelId" | "apiKey" | "providerName" | "timeoutMs" | "httpProxy"
        ) {
            return Err(RpcError::invalid_request(format!(
                "Unrecognized key: \"{key}\""
            )));
        }
    }
    let api = match object.get("api").and_then(Value::as_str) {
        Some("anthropic-messages") => ProviderApi::AnthropicMessages,
        Some("chat-completions") => ProviderApi::ChatCompletions,
        Some("responses") => ProviderApi::Responses,
        Some("google-generative-ai") => ProviderApi::GoogleGenerativeAi,
        Some(_) => return Err(RpcError::invalid_request("Invalid option at api")),
        None => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at api",
            ));
        }
    };
    let base_url = object
        .get("baseUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at baseUrl"))?;
    if base_url.is_empty() {
        return Err(RpcError::invalid_request("Base URL must not be empty"));
    }
    if base_url.encode_utf16().count() > 4096 {
        return Err(RpcError::invalid_request(
            "Base URL must be at most 4096 characters",
        ));
    }
    let model_id = object
        .get("modelId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at modelId"))?;
    if model_id.is_empty() {
        return Err(RpcError::invalid_request("Model ID must not be empty"));
    }
    if model_id.encode_utf16().count() > 500 {
        return Err(RpcError::invalid_request(
            "Model ID must be at most 500 characters",
        ));
    }
    let api_key = match object.get("apiKey") {
        None => None,
        Some(Value::String(value)) if value.encode_utf16().count() <= 8192 => Some(value.clone()),
        Some(Value::String(_)) => {
            return Err(RpcError::invalid_request(
                "API key must be at most 8192 characters",
            ));
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at apiKey",
            ));
        }
    };
    let provider_name = match object.get("providerName") {
        None => None,
        Some(Value::String(value)) if value.is_empty() => {
            return Err(RpcError::invalid_request("Provider name must not be empty"));
        }
        Some(Value::String(value)) if value.encode_utf16().count() <= 100 => Some(value.clone()),
        Some(Value::String(_)) => {
            return Err(RpcError::invalid_request(
                "Provider name must be at most 100 characters",
            ));
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at providerName",
            ));
        }
    };
    let timeout_ms = match object.get("timeoutMs") {
        None => None,
        Some(Value::Number(value)) => {
            let Some(number) = value.as_u64() else {
                return Err(RpcError::invalid_request(
                    "Invalid input: expected integer at timeoutMs",
                ));
            };
            if !(1000..=300_000).contains(&number) {
                return Err(RpcError::invalid_request(
                    "Timeout must be between 1000 and 300000 milliseconds",
                ));
            }
            Some(number)
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected number at timeoutMs",
            ));
        }
    };
    let http_proxy = match object.get("httpProxy") {
        None => None,
        Some(Value::String(value)) if value.encode_utf16().count() <= 2048 => Some(value.clone()),
        Some(Value::String(_)) => {
            return Err(RpcError::invalid_request(
                "HTTP proxy must be at most 2048 characters",
            ));
        }
        Some(_) => {
            return Err(RpcError::invalid_request(
                "Invalid input: expected string at httpProxy",
            ));
        }
    };
    Ok(TestModelRequest {
        api,
        base_url: base_url.to_owned(),
        model_id: model_id.to_owned(),
        api_key,
        provider_name,
        timeout_ms,
        http_proxy,
    })
}

fn truncate_detail(text: &str) -> String {
    if text.chars().count() <= 4000 {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(4000).collect::<String>())
    }
}

fn event_value(event: &moros_core::events::EventRecord) -> Value {
    serde_json::to_value(&event.event).unwrap_or(Value::Null)
}

fn elapsed_ms(start: Option<&str>, end: &str) -> Option<u64> {
    let start = start?;
    let parse = |value: &str| -> Option<i64> {
        // 仅支持事件流实际使用的 ISO-8601 UTC 格式 `YYYY-MM-DDTHH:MM:SS.mmmZ`。
        if value.len() < 20 || !value.ends_with('Z') {
            return None;
        }
        let year: i64 = value[0..4].parse().ok()?;
        let month: i64 = value[5..7].parse().ok()?;
        let day: i64 = value[8..10].parse().ok()?;
        let hour: i64 = value[11..13].parse().ok()?;
        let minute: i64 = value[14..16].parse().ok()?;
        let second: i64 = value[17..19].parse().ok()?;
        let millis: i64 = value[20..value.len() - 1].parse().unwrap_or(0);
        let z = if month <= 2 { year - 1 } else { year };
        let era = if z >= 0 { z } else { z - 399 } / 400;
        let yoe = z - era * 400;
        let mp = if month > 2 { month - 3 } else { month + 9 };
        let doy = (153 * mp + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
    };
    let start = parse(start)?;
    let end = parse(end)?;
    if end < start {
        None
    } else {
        Some((end - start) as u64)
    }
}

/// 把会话事件投影为回合 → 步骤轨迹（对齐 TS `buildTrace`）。
pub fn build_trace(events: &[moros_core::events::EventRecord]) -> Value {
    let mut turns: Vec<Value> = Vec::new();
    let mut current: Option<usize> = None;
    let mut sequence = 0u64;
    let mut last_llm: Option<(usize, usize)> = None;
    let mut llm_steps: std::collections::HashMap<String, (usize, usize)> = Default::default();
    let mut tool_steps: std::collections::HashMap<String, (usize, usize)> = Default::default();
    let mut background_steps: std::collections::HashMap<String, (usize, usize)> =
        Default::default();

    let ensure_turn = |turns: &mut Vec<Value>, current: &mut Option<usize>| -> usize {
        if let Some(index) = *current {
            return index;
        }
        let index = turns.len();
        turns.push(json!({
            "id": format!("turn-{}", index + 1),
            "index": index + 1,
            "prompt": "Session",
            "steps": [],
        }));
        *current = Some(index);
        index
    };
    let add_step =
        |turns: &mut Vec<Value>, current: &mut Option<usize>, step: Value| -> (usize, usize) {
            let turn = ensure_turn(turns, current);
            let steps = turns[turn]["steps"].as_array_mut().expect("steps array");
            let index = steps.len();
            steps.push(step);
            (turn, index)
        };
    let next_id = |sequence: &mut u64, prefix: &str| -> String {
        *sequence += 1;
        format!("{prefix}-{sequence}")
    };

    for record in events {
        let event = event_value(record);
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            continue;
        };
        let payload = event.get("payload").cloned().unwrap_or(Value::Null);
        match kind {
            "user.input" => {
                let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
                let prompt = if text.trim().is_empty() {
                    "[image]"
                } else {
                    text
                };
                let index = turns.len();
                turns.push(json!({
                    "id": format!("turn-{}", index + 1),
                    "index": index + 1,
                    "prompt": prompt,
                    "startedAt": record.ts,
                    "anchorSeq": record.seq,
                    "steps": [],
                }));
                current = Some(index);
                last_llm = None;
                tool_steps.clear();
            }
            "llm.request" => {
                let corr = event.get("corr").and_then(Value::as_str).unwrap_or("");
                let id = if corr.is_empty() {
                    format!("llm-{}", next_id(&mut sequence, "request"))
                } else {
                    format!("llm-{corr}")
                };
                let model = payload.get("model").and_then(Value::as_str).unwrap_or("");
                let endpoint = payload
                    .get("endpoint")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let message_count = payload
                    .get("messageCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let step = json!({
                    "id": id,
                    "kind": "llm",
                    "title": format!("Model {model}"),
                    "status": "running",
                    "startedAt": record.ts,
                    "args": format!("{endpoint} · {message_count} messages"),
                });
                let pos = add_step(&mut turns, &mut current, step);
                let key = if corr.is_empty() { id } else { corr.to_owned() };
                llm_steps.insert(key, pos);
                last_llm = Some(pos);
            }
            "llm.response" => {
                let corr = event.get("corr").and_then(Value::as_str).unwrap_or("");
                let pos = if !corr.is_empty() {
                    llm_steps.get(corr).copied()
                } else {
                    last_llm
                }
                .unwrap_or_else(|| {
                    add_step(
                        &mut turns,
                        &mut current,
                        json!({ "id": next_id(&mut sequence, "llm"), "kind": "llm", "title": "Model response", "status": "running" }),
                    )
                });
                let stop_reason = payload
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let usage = payload.get("usage").cloned().unwrap_or(json!({}));
                let input_tokens = usage
                    .get("inputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let output_tokens = usage
                    .get("outputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let text =
                    truncate_detail(payload.get("text").and_then(Value::as_str).unwrap_or(""));
                let parts: Vec<String> = [
                    format!("stop={stop_reason}"),
                    format!("{input_tokens} in / {output_tokens} out"),
                    text,
                ]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
                let step = &mut turns[pos.0]["steps"][pos.1];
                step["status"] = json!(if stop_reason == "error" {
                    "error"
                } else {
                    "ok"
                });
                let started = step
                    .get("startedAt")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(duration) = elapsed_ms(started.as_deref(), &record.ts) {
                    step["durationMs"] = json!(duration);
                }
                step["result"] = json!(parts.join("\n"));
            }
            "tool.call" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let args = payload.get("args").cloned().unwrap_or(Value::Null);
                let args_text = args
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| serde_json::to_string_pretty(&args).unwrap_or_default());
                let step = json!({
                    "id": format!("tool-{call_id}"),
                    "kind": "tool",
                    "title": tool,
                    "tool": tool,
                    "status": "running",
                    "startedAt": record.ts,
                    "args": truncate_detail(&args_text),
                    "argsObject": args,
                });
                let pos = add_step(&mut turns, &mut current, step);
                tool_steps.insert(call_id.to_owned(), pos);
            }
            "tool.result" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let pos = tool_steps.get(call_id).copied().unwrap_or_else(|| {
                    add_step(
                        &mut turns,
                        &mut current,
                        json!({ "id": format!("tool-{call_id}"), "kind": "tool", "title": tool, "status": "running" }),
                    )
                });
                let is_error = payload
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let result =
                    truncate_detail(payload.get("result").and_then(Value::as_str).unwrap_or(""));
                let spill = payload.get("spillPath").and_then(Value::as_str);
                let truncated = payload
                    .get("truncated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut parts = vec![result];
                if let Some(spill) = spill {
                    parts.push(format!("spill: {spill}"));
                }
                if truncated {
                    parts.push("result truncated".to_owned());
                }
                let step = &mut turns[pos.0]["steps"][pos.1];
                step["status"] = json!(if is_error { "error" } else { "ok" });
                if let Some(duration) = payload.get("elapsedMs").and_then(Value::as_u64) {
                    step["durationMs"] = json!(duration);
                }
                step["result"] = json!(parts.join("\n"));
            }
            "approval.requested" => {
                let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let mut step = json!({
                    "id": format!("approval-{id}"),
                    "kind": "approval",
                    "title": format!("Approval · {tool}"),
                    "status": "pending",
                    "startedAt": record.ts,
                    "tool": tool,
                    "args": truncate_detail(payload.get("reason").and_then(Value::as_str).unwrap_or("")),
                });
                if let Some(risk) = payload.get("risk").and_then(Value::as_str) {
                    step["risk"] = json!(risk);
                }
                add_step(&mut turns, &mut current, step);
            }
            "approval.granted" | "approval.denied" => {
                let id_opt = payload.get("id").and_then(Value::as_str);
                if kind == "approval.granted" && id_opt.is_none() {
                    let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                    let mut step = json!({
                        "id": format!("approval-{}", next_id(&mut sequence, "approval")),
                        "kind": "approval",
                        "title": format!("Approval · {tool}"),
                        "status": "ok",
                    });
                    if let Some(duration) = payload.get("decisionMs").and_then(Value::as_u64) {
                        step["durationMs"] = json!(duration);
                    }
                    step["result"] = json!(granted_result(&payload));
                    add_step(&mut turns, &mut current, step);
                } else {
                    let id = id_opt.unwrap_or("");
                    let turn = ensure_turn(&mut turns, &mut current);
                    let existing = turns[turn]["steps"]
                        .as_array()
                        .and_then(|steps| {
                            steps.iter().position(|step| {
                                step.get("kind").and_then(Value::as_str) == Some("approval")
                                    && step.get("id").and_then(Value::as_str)
                                        == Some(&format!("approval-{id}"))
                            })
                        })
                        .map(|index| (turn, index));
                    let pos = existing.unwrap_or_else(|| {
                        let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                        add_step(
                            &mut turns,
                            &mut current,
                            json!({
                                "id": format!("approval-{id}"),
                                "kind": "approval",
                                "title": format!("Approval · {tool}"),
                                "status": if kind == "approval.granted" { "ok" } else { "blocked" },
                            }),
                        )
                    });
                    let step = &mut turns[pos.0]["steps"][pos.1];
                    if kind == "approval.granted" {
                        step["status"] = json!("ok");
                        step["result"] = json!(granted_result(&payload));
                    } else {
                        step["status"] = json!("blocked");
                        step["result"] = json!("Denied");
                    }
                    if let Some(duration) = payload.get("decisionMs").and_then(Value::as_u64) {
                        step["durationMs"] = json!(duration);
                    }
                }
            }
            "approval.reviewed" => {
                let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
                let decision = payload
                    .get("decision")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let risk = payload.get("risk").and_then(Value::as_str).unwrap_or("");
                let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("review-{}", record.seq),
                    "kind": "approval",
                    "title": format!("Model review · {tool}"),
                    "status": if decision == "allow" { "ok" } else { "blocked" },
                    "startedAt": record.ts,
                    "risk": risk,
                    "result": format!("{decision}: {reason}"),
                });
                add_step(&mut turns, &mut current, step);
            }
            "background-task.started" | "background-task.finished" => {
                let task_id = payload.get("taskId").and_then(Value::as_str).unwrap_or("");
                let existing = background_steps.get(task_id).copied();
                if kind == "background-task.started" {
                    let pos = existing.unwrap_or_else(|| {
                        add_step(
                            &mut turns,
                            &mut current,
                            json!({
                                "id": format!("background-{task_id}"),
                                "kind": "system",
                                "title": format!("Background task · {task_id}"),
                                "status": "running",
                                "startedAt": record.ts,
                            }),
                        )
                    });
                    background_steps.insert(task_id.to_owned(), pos);
                } else {
                    let pos = existing.unwrap_or_else(|| {
                        add_step(
                            &mut turns,
                            &mut current,
                            json!({
                                "id": format!("background-{task_id}"),
                                "kind": "system",
                                "title": format!("Background task · {task_id}"),
                                "status": "running",
                                "startedAt": record.ts,
                            }),
                        )
                    });
                    let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
                    let exit_code = payload
                        .get("exitCode")
                        .and_then(Value::as_i64)
                        .unwrap_or(-1);
                    let step = &mut turns[pos.0]["steps"][pos.1];
                    step["status"] = json!(if status == "stopped" {
                        "blocked"
                    } else if status == "exited" && exit_code == 0 {
                        "ok"
                    } else {
                        "error"
                    });
                    step["result"] = json!(format!("{status} · exit {exit_code}"));
                    let started = step
                        .get("startedAt")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    if let Some(duration) = elapsed_ms(started.as_deref(), &record.ts) {
                        step["durationMs"] = json!(duration);
                    }
                    background_steps.remove(task_id);
                }
            }
            "subagent.started" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let task =
                    truncate_detail(payload.get("task").and_then(Value::as_str).unwrap_or(""));
                if let Some(pos) = tool_steps.get(call_id).copied() {
                    let step = &mut turns[pos.0]["steps"][pos.1];
                    step["kind"] = json!("subagent");
                    step["title"] = json!("Subagent task");
                    step["args"] = json!(task);
                } else {
                    let pos = add_step(
                        &mut turns,
                        &mut current,
                        json!({
                            "id": format!("subagent-{call_id}"),
                            "kind": "subagent",
                            "title": "Subagent task",
                            "status": "running",
                            "startedAt": record.ts,
                            "args": task,
                        }),
                    );
                    tool_steps.insert(call_id.to_owned(), pos);
                }
            }
            "subagent.finished" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let pos = tool_steps.get(call_id).copied().unwrap_or_else(|| {
                    add_step(
                        &mut turns,
                        &mut current,
                        json!({ "id": format!("subagent-{call_id}"), "kind": "subagent", "title": "Subagent task", "status": "running" }),
                    )
                });
                let ok = payload.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let paused = payload
                    .get("paused")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let steps = payload.get("steps").and_then(Value::as_u64).unwrap_or(0);
                let tokens = payload
                    .get("totalTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let preview =
                    truncate_detail(payload.get("preview").and_then(Value::as_str).unwrap_or(""));
                let step = &mut turns[pos.0]["steps"][pos.1];
                step["status"] = json!(if ok {
                    if paused { "blocked" } else { "ok" }
                } else {
                    "error"
                });
                if let Some(duration) = payload.get("durationMs").and_then(Value::as_u64) {
                    step["durationMs"] = json!(duration);
                }
                step["result"] = json!(format!("{steps} steps · {tokens} tokens\n{preview}"));
            }
            "plan.approved" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let path = payload.get("path").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("plan-{call_id}"),
                    "kind": "approval",
                    "title": "Plan approved",
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": path,
                });
                add_step(&mut turns, &mut current, step);
            }
            "file.changed" => {
                let path = payload
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .replace('\\', "/");
                let op = payload.get("op").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("file-{}", record.seq),
                    "kind": "file",
                    "title": format!("{op} · {path}"),
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": path,
                });
                add_step(&mut turns, &mut current, step);
            }
            "rollback.done" => {
                let scope = payload.get("scope").and_then(Value::as_str).unwrap_or("");
                let files = payload
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|file| file.replace('\\', "/"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let step = json!({
                    "id": format!("rollback-{}", record.seq),
                    "kind": "file",
                    "title": format!("Rollback {scope}"),
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": files,
                });
                add_step(&mut turns, &mut current, step);
            }
            "compaction.done" => {
                let summary_chars = payload
                    .get("summaryChars")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let from_seq = payload.get("fromSeq").and_then(Value::as_u64).unwrap_or(0);
                let to_seq = payload.get("toSeq").and_then(Value::as_u64).unwrap_or(0);
                let step = json!({
                    "id": format!("compact-{}", record.seq),
                    "kind": "compaction",
                    "title": "Context compacted",
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": format!("{summary_chars} chars · events {from_seq}–{to_seq}"),
                });
                add_step(&mut turns, &mut current, step);
            }
            "breakpoint.paused" | "breakpoint.resumed" => {
                let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("breakpoint-{}", record.seq),
                    "kind": "system",
                    "title": if kind == "breakpoint.paused" { "Paused" } else { "Resumed" },
                    "status": "ok",
                    "startedAt": record.ts,
                    "result": reason,
                });
                add_step(&mut turns, &mut current, step);
            }
            "limit.blocked" => {
                let message = payload
                    .get("message")
                    .and_then(Value::as_str)
                    .or_else(|| payload.get("command").and_then(Value::as_str))
                    .or_else(|| payload.get("kind").and_then(Value::as_str))
                    .unwrap_or("");
                let step = json!({
                    "id": format!("limit-{}", record.seq),
                    "kind": "error",
                    "title": "Blocked by policy",
                    "status": "blocked",
                    "startedAt": record.ts,
                    "result": message,
                });
                add_step(&mut turns, &mut current, step);
            }
            "error" => {
                let kind = payload.get("kind").and_then(Value::as_str).unwrap_or("");
                let message = payload.get("message").and_then(Value::as_str).unwrap_or("");
                let step = json!({
                    "id": format!("error-{}", record.seq),
                    "kind": "error",
                    "title": format!("Error · {kind}"),
                    "status": "error",
                    "startedAt": record.ts,
                    "result": message,
                });
                add_step(&mut turns, &mut current, step);
            }
            _ => {}
        }
    }

    let filtered: Vec<Value> = turns
        .into_iter()
        .filter(|turn| {
            let prompt = turn
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("Session");
            let has_steps = turn
                .get("steps")
                .and_then(Value::as_array)
                .is_some_and(|steps| !steps.is_empty());
            has_steps || prompt != "Session"
        })
        .map(|mut turn| {
            if let Some(steps) = turn.get_mut("steps").and_then(Value::as_array_mut) {
                for step in steps {
                    if let Some(obj) = step.as_object_mut()
                        && let Some(started) = obj.remove("startedAt")
                    {
                        obj.insert("ts".into(), started);
                    }
                }
            }
            turn
        })
        .collect();
    Value::Array(filtered)
}

fn granted_result(payload: &Value) -> &'static str {
    if payload.get("reviewed").and_then(Value::as_bool) == Some(true) {
        "Granted by model review"
    } else if payload.get("sessionApproved").and_then(Value::as_bool) == Some(true) {
        "Granted for this session"
    } else {
        "Granted"
    }
}

/// 共享会话视图投影：宿主动作与运行结束后的后台推送共用同一口径。
pub(crate) async fn build_session_view(
    service: &SessionService,
    session: &Session,
    running: bool,
    read_only: bool,
    live: Value,
    queued: usize,
) -> Result<Value, RpcError> {
    let meta = session.meta();
    let summary = service
        .get_config_summary(Some(Path::new(&meta.project_root)))
        .await
        .ok();
    let model = service
        .get_selected_model(session)
        .await
        .map_err(error_text)?;
    let effort = service
        .get_selected_effort(session)
        .or_else(|| summary.as_ref().map(|summary| summary.reasoning_effort))
        .unwrap_or(ReasoningEffort::Off);
    let approval = service.get_selected_approval(session).or_else(|| {
        summary
            .as_ref()
            .map(|summary| approval_mode(summary.approval))
    });
    let plan = service.is_session_plan(session);
    let plan_since = service.plan_since_seq(session);
    let spec = service
        .get_active_spec(session)
        .map(|spec| json!({ "slug": spec.slug, "stage": spec.stage.as_str() }));
    let metrics = service
        .get_session_metrics(session)
        .await
        .map_err(error_text)?;
    let mut object = Map::new();
    object.insert(
        "meta".into(),
        serde_json::to_value(meta).map_err(|e| RpcError::new(e.to_string()))?,
    );
    object.insert("readOnly".into(), json!(read_only));
    object.insert("running".into(), json!(running));
    if let Some(model) = model {
        object.insert(
            "model".into(),
            json!({ "provider": model.provider, "model": model.model }),
        );
    }
    object.insert("effort".into(), json!(effort.as_str()));
    object.insert(
        "approval".into(),
        json!(approval_name(approval.unwrap_or(ApprovalMode::Ask))),
    );
    object.insert("plan".into(), json!(plan));
    if let Some(seq) = plan_since {
        object.insert("planSinceSeq".into(), json!(seq));
    }
    object.insert("spec".into(), spec.unwrap_or(Value::Null));
    object.insert(
        "metrics".into(),
        serde_json::to_value(metrics).map_err(|e| RpcError::new(e.to_string()))?,
    );
    object.insert("live".into(), live);
    object.insert("queued".into(), json!(queued));
    Ok(Value::Object(object))
}
fn same_root_text_for_path(path: &Path, root: &str) -> bool {
    moros_core::session::normalize_project_root(path)
        == moros_core::session::normalize_project_root(Path::new(root))
}

#[cfg(test)]
#[path = "sessions_ext_tests.rs"]
mod tests;
