//! LLM 协议适配器接口。
//!
//! 对应原 `llm/protocol.ts`：把一组规范请求转换为供应商协议请求，并把 SSE 流解析回规范响应。

use std::future::Future;

use reqwest::header::HeaderMap;
use tokio_util::sync::CancellationToken;

use super::json::JsonObject;
use super::retry::ProviderError;
use super::sse::SseChunkSource;
use super::types::{ModelRequest, ModelResponse, ProviderApi};

/// 流式解析过程中的增量回调；借用调用方闭包，不分配、不装箱。
#[derive(Default)]
pub struct StreamCallbacks<'a> {
    pub on_text: Option<&'a mut (dyn FnMut(&str) + Send)>,
    pub on_reasoning: Option<&'a mut (dyn FnMut(&str) + Send)>,
}

impl StreamCallbacks<'_> {
    pub fn text(&mut self, piece: &str) {
        if let Some(callback) = self.on_text.as_deref_mut() {
            callback(piece);
        }
    }

    pub fn reasoning(&mut self, piece: &str) {
        if let Some(callback) = self.on_reasoning.as_deref_mut() {
            callback(piece);
        }
    }
}

/// 单个供应商协议的适配器。
pub trait ProtocolAdapter: Send + Sync {
    fn id(&self) -> ProviderApi;

    fn endpoint(&self, base_url: &str, request: &ModelRequest) -> String;

    fn headers(&self, request: &ModelRequest) -> Result<HeaderMap, ProviderError>;

    fn body(&self, request: &ModelRequest) -> JsonObject;

    fn parse<'a, S>(
        &'a self,
        source: S,
        request: &'a ModelRequest,
        callbacks: StreamCallbacks<'a>,
        cancel: Option<&'a CancellationToken>,
    ) -> impl Future<Output = Result<ModelResponse, ProviderError>> + Send + 'a
    where
        S: SseChunkSource + Send + 'a;
}
