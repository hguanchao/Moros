//! 模型引用解析（对应原 `config/model-ref.ts`）。

use serde::Serialize;

/// 模型引用的解析结果；`provider` 缺省时由调用方补上会话当前供应商。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ModelRef<'a> {
    /// 仅当前缀确实存在于供应商注册表时才有值。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<&'a str>,
    /// 模型 id（未注册前缀时保留整串，含斜杠）。
    pub model: &'a str,
}

/// 解析 `provider/modelId` 或 `modelId` 两种写法。
///
/// 只有斜杠前的片段确实是注册表里的供应商时，才把前缀当供应商；否则整串视为模型 id——
/// 模型 id 本身常带斜杠（`meta-llama/llama-3-70b`），一刀切会把它们拆坏。
///
/// `is_registered_provider` 传入注册表查找逻辑（如 `|name| providers.providers.contains_key(name)`），
/// 不绑定尚未迁移的具体 `ProvidersFile` 类型，也避免为判定供应商分配集合。
pub fn parse_model_ref<'a>(
    value: &'a str,
    is_registered_provider: impl Fn(&str) -> bool,
) -> ModelRef<'a> {
    let trimmed = value.trim();
    let Some((candidate, model)) = trimmed.split_once('/') else {
        return ModelRef {
            provider: None,
            model: trimmed,
        };
    };
    // 前缀为空、后缀为空都不算“供应商/模型”，退回整串当模型 id。
    if !candidate.is_empty() && !model.is_empty() && is_registered_provider(candidate) {
        return ModelRef {
            provider: Some(candidate),
            model,
        };
    }
    ModelRef {
        provider: None,
        model: trimmed,
    }
}
