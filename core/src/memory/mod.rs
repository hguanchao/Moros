//! 持久记忆领域契约与文件存储实现。
//!
//! 对应原 `packages/core/src/memory.ts`：`mod.rs` 保留工具层依赖的数据类型与
//! `MemoryStore` trait，`store.rs` 提供人类可编辑的 Markdown 文件存储
//! （脱敏、裁剪、索引、搜索、历史、软删除与状态游标）。

mod store;

pub use store::{FileMemoryStore, MAX_INDEX_BYTES, redact_for_memory};

use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

/// 记忆分类，名称与 TS `MemoryType` 一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryType {
    User,
    Feedback,
    Project,
    Reference,
}

impl MemoryType {
    /// 全部合法分类，顺序与 TS schema 枚举一致。
    pub const ALL: [Self; 4] = [Self::User, Self::Feedback, Self::Project, Self::Reference];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Feedback => "feedback",
            Self::Project => "project",
            Self::Reference => "reference",
        }
    }

    pub fn from_name(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "feedback" => Some(Self::Feedback),
            "project" => Some(Self::Project),
            "reference" => Some(Self::Reference),
            _ => None,
        }
    }
}

/// 一条持久记忆，字段与 TS `MemoryEntry` 对齐。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub memory_type: MemoryType,
    pub title: String,
    pub summary: String,
    pub body: String,
    pub history: Vec<String>,
    pub related: Vec<String>,
    pub updated_at: String,
}

/// `remember` 工具的写入输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryWriteInput {
    pub id: Option<String>,
    pub memory_type: MemoryType,
    pub title: String,
    pub summary: String,
    pub body: String,
    pub related: Option<Vec<String>>,
}

/// `update_memory` 工具的局部更新输入。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryUpdateInput {
    pub memory_type: Option<MemoryType>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub body: Option<String>,
    pub related: Option<Vec<String>>,
}

/// 记忆存储异步操作的 boxed future 别名；错误为面向用户的消息文本。
pub type MemoryFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

/// 记忆存储后端；工具层只依赖这五个方法，具体文件/内存实现由调用方注入。
pub trait MemoryStore: Send + Sync {
    fn read<'a>(&'a self, project_root: &'a str, id: &'a str) -> MemoryFuture<'a, MemoryEntry>;

    fn search<'a>(
        &'a self,
        project_root: &'a str,
        query: &'a str,
        limit: usize,
    ) -> MemoryFuture<'a, Vec<MemoryEntry>>;

    fn write<'a>(
        &'a self,
        project_root: &'a str,
        input: MemoryWriteInput,
    ) -> MemoryFuture<'a, MemoryEntry>;

    fn update<'a>(
        &'a self,
        project_root: &'a str,
        id: &'a str,
        input: MemoryUpdateInput,
    ) -> MemoryFuture<'a, MemoryEntry>;

    fn forget<'a>(&'a self, project_root: &'a str, id: &'a str) -> MemoryFuture<'a, ()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_types_round_trip_names() {
        for memory_type in MemoryType::ALL {
            assert_eq!(
                MemoryType::from_name(memory_type.as_str()),
                Some(memory_type)
            );
            assert_eq!(
                serde_json::to_string(&memory_type).unwrap(),
                format!("\"{}\"", memory_type.as_str())
            );
        }
        assert_eq!(MemoryType::from_name("other"), None);
    }
}
