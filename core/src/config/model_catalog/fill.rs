//! 模型目录元数据类型与表单回填（对应原 `config/model-catalog/fill.ts`）。
//!
//! 只包含纯数据类型与函数，不依赖网络、文件系统或 Node 能力，可供桌面端表单复用。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::schema::{ModelInputType, ModelReasoningEffort};

/// models.dev 可回填到本地模型表单的推理档位（不含 off）。
pub type ReasoningEffortLevel = ModelReasoningEffort;

/// 单个模型可从 models.dev 回填的元数据；字段缺省表示数据源未提供。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 上下文窗口 = models.dev `limit.context`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// 最大生成 Token = models.dev `limit.output`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<ModelInputType>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts: Option<Vec<ReasoningEffortLevel>>,
}

/// 紧凑查找表：模型 ID → 元数据。
pub type ModelCatalog = BTreeMap<String, ModelMetadata>;

/// 可被元数据回填的表单字段子集；fill 时逐字段比对默认值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFillable {
    pub name: String,
    pub context_window: String,
    pub max_tokens: String,
    pub input: Vec<ModelInputType>,
    pub reasoning_efforts: Vec<ReasoningEffortLevel>,
}

/// 把元数据填入表单，仅当字段仍等于默认值（即用户未修改）时才覆盖。
/// 返回新对象，不修改入参。
pub fn apply_model_metadata(
    current: &MetadataFillable,
    defaults: &MetadataFillable,
    metadata: &ModelMetadata,
) -> MetadataFillable {
    let mut next = current.clone();
    if current.name == defaults.name
        && let Some(name) = &metadata.name
    {
        next.name = name.clone();
    }
    if current.context_window == defaults.context_window
        && let Some(context_window) = metadata.context_window
    {
        next.context_window = context_window.to_string();
    }
    if current.max_tokens == defaults.max_tokens
        && let Some(max_tokens) = metadata.max_tokens
    {
        next.max_tokens = max_tokens.to_string();
    }
    if current.input == defaults.input
        && let Some(input) = &metadata.input
    {
        next.input = input.clone();
    }
    if current.reasoning_efforts == defaults.reasoning_efforts
        && let Some(reasoning_efforts) = &metadata.reasoning_efforts
    {
        next.reasoning_efforts = reasoning_efforts.clone();
    }
    next
}
