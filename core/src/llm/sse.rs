//! SSE 流解析。
//!
//! 对应原 `llm/sse.ts`：增量 UTF-8 解码、CRLF/CR/LF 行协议、多行 `data`、
//! EOF 尾帧、只覆盖等待读取的 idle 超时与取消。

use std::borrow::Cow;
use std::collections::VecDeque;
use std::future::Future;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::retry::ProviderError;

/// 一条 SSE 事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseMessage {
    pub data: String,
    pub event: Option<String>,
    pub id: Option<String>,
}

/// SSE 读取选项。
#[derive(Debug, Clone, Default)]
pub struct SseOptions {
    /// 等待下一块数据的空闲超时（毫秒）；0 表示不设超时。
    pub idle_timeout_ms: u64,
    /// 请求级取消令牌，触发后以 `Request aborted` 结束。
    pub cancel: Option<CancellationToken>,
}

/// SSE 字节块来源。
pub trait SseChunkSource {
    fn read_chunk(&mut self)
    -> impl Future<Output = Result<Option<Vec<u8>>, ProviderError>> + Send;
}

impl SseChunkSource for reqwest::Response {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        self.chunk()
            .await
            .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
            .map_err(|error| ProviderError::new(error.to_string()))
    }
}

/// 拉取式 SSE 解析流：每次 `next_message().await` 返回下一条完整事件。
pub struct SseStream<S> {
    source: S,
    options: SseOptions,
    decoder: Utf8StreamDecoder,
    line: String,
    pending_cr: bool,
    event: String,
    id: Option<String>,
    data: Vec<String>,
    queue: VecDeque<SseMessage>,
    ended: bool,
}

impl<S> SseStream<S> {
    pub fn new(source: S, options: SseOptions) -> Self {
        Self {
            source,
            options,
            decoder: Utf8StreamDecoder::default(),
            line: String::new(),
            pending_cr: false,
            event: String::new(),
            id: None,
            data: Vec::new(),
            queue: VecDeque::new(),
            ended: false,
        }
    }
}

impl<S: SseChunkSource> SseStream<S> {
    /// 读取下一条消息；流正常结束或已因错误终止后返回 `Ok(None)`。
    pub async fn next_message(&mut self) -> Result<Option<SseMessage>, ProviderError> {
        loop {
            if let Some(message) = self.queue.pop_front() {
                return Ok(Some(message));
            }
            if self.ended {
                return Ok(None);
            }
            match self.read_next_chunk().await {
                Ok(Some(chunk)) => {
                    let decoded = self.decoder.decode(&chunk, false);
                    self.feed_text(decoded.as_ref(), false);
                }
                Ok(None) => {
                    let tail = self.decoder.finish();
                    self.feed_text(&tail, true);
                    self.finish_eof();
                    self.ended = true;
                }
                Err(error) => {
                    self.ended = true;
                    return Err(error);
                }
            }
        }
    }

    async fn read_next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        if self
            .options
            .cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(abort_error());
        }
        let idle_timeout_ms = self.options.idle_timeout_ms;
        if idle_timeout_ms == 0 && self.options.cancel.is_none() {
            return self.source.read_chunk().await;
        }

        let cancel = self.options.cancel.clone();
        let read = self.source.read_chunk();
        tokio::pin!(read);
        tokio::select! {
            biased;
            _ = wait_cancel(cancel) => Err(abort_error()),
            _ = wait_idle(idle_timeout_ms) => Err(idle_timeout_error()),
            result = &mut read => result,
        }
    }

    fn feed_text(&mut self, mut text: &str, final_chunk: bool) {
        if self.pending_cr {
            self.pending_cr = false;
            if let Some(rest) = text.strip_prefix('\n') {
                text = rest;
            }
            self.end_line();
        }

        let bytes = text.as_bytes();
        let mut start = 0;
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'\r' => {
                    self.line.push_str(&text[start..index]);
                    if index + 1 == bytes.len() && !final_chunk {
                        self.pending_cr = true;
                        return;
                    }
                    self.end_line();
                    index += if bytes.get(index + 1) == Some(&b'\n') {
                        2
                    } else {
                        1
                    };
                    start = index;
                }
                b'\n' => {
                    self.line.push_str(&text[start..index]);
                    self.end_line();
                    index += 1;
                    start = index;
                }
                _ => index += 1,
            }
        }
        if start < text.len() {
            self.line.push_str(&text[start..]);
        }
    }

    fn end_line(&mut self) {
        if self.line.is_empty() {
            self.dispatch_to_queue();
            return;
        }
        if self.line.starts_with(':') {
            self.line.clear();
            return;
        }

        let line = std::mem::take(&mut self.line);
        let (field, value) = line.split_once(':').unwrap_or((line.as_str(), ""));
        let value = strip_one_space(value);
        match field {
            "data" => self.data.push(value.to_owned()),
            "event" => {
                self.event.clear();
                self.event.push_str(value);
            }
            "id" if !value.contains('\0') => self.id = Some(value.to_owned()),
            _ => {}
        }
        self.line = line;
        self.line.clear();
    }

    fn finish_eof(&mut self) {
        if !self.line.is_empty() {
            let mut line = std::mem::take(&mut self.line);
            if line.ends_with('\r') {
                line.pop();
            }
            if let Some(value) = line.strip_prefix("data:") {
                self.data.push(strip_one_space(value).to_owned());
            } else if let Some(value) = line.strip_prefix("event:") {
                self.event.clear();
                self.event.push_str(strip_one_space(value));
            }
            self.line = line;
            self.line.clear();
        }
        self.dispatch_to_queue();
    }

    fn dispatch_to_queue(&mut self) {
        if let Some(message) = self.dispatch() {
            self.queue.push_back(message);
        }
    }

    fn dispatch(&mut self) -> Option<SseMessage> {
        if self.data.is_empty() {
            self.event.clear();
            return None;
        }
        let message = SseMessage {
            data: self.data.join("\n"),
            event: (!self.event.is_empty()).then(|| self.event.clone()),
            id: self.id.clone(),
        };
        self.event.clear();
        self.data.clear();
        Some(message)
    }
}

fn strip_one_space(value: &str) -> &str {
    value.strip_prefix(' ').unwrap_or(value)
}

fn abort_error() -> ProviderError {
    ProviderError::new("Request aborted").with_retryable(false)
}

fn idle_timeout_error() -> ProviderError {
    ProviderError::new("Model stream idle timeout").with_retryable(true)
}

async fn wait_cancel(cancel: Option<CancellationToken>) {
    match cancel {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

async fn wait_idle(idle_timeout_ms: u64) {
    if idle_timeout_ms == 0 {
        std::future::pending().await
    } else {
        tokio::time::sleep(Duration::from_millis(idle_timeout_ms)).await;
    }
}

struct Utf8StreamDecoder {
    pending: Vec<u8>,
    check_bom: bool,
}

impl Default for Utf8StreamDecoder {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            check_bom: true,
        }
    }
}

impl Utf8StreamDecoder {
    fn decode<'a>(&mut self, chunk: &'a [u8], is_final: bool) -> Cow<'a, str> {
        if self.pending.is_empty() {
            return match std::str::from_utf8(chunk) {
                Ok(text) => self.after_decode(Cow::Borrowed(text)),
                Err(error) if error.error_len().is_none() && !is_final => {
                    let split = error.valid_up_to();
                    let valid = std::str::from_utf8(&chunk[..split]).expect("valid UTF-8 prefix");
                    self.pending.extend_from_slice(&chunk[split..]);
                    self.after_decode(Cow::Borrowed(valid))
                }
                Err(_) => {
                    let decoded = String::from_utf8_lossy(chunk).into_owned();
                    self.after_decode(Cow::Owned(decoded))
                }
            };
        }

        let mut combined = std::mem::take(&mut self.pending);
        combined.extend_from_slice(chunk);
        let result = match std::str::from_utf8(&combined) {
            Ok(_) => {
                let decoded = String::from_utf8(combined).expect("validated UTF-8");
                Cow::Owned(decoded)
            }
            Err(error) if error.error_len().is_none() && !is_final => {
                let split = error.valid_up_to();
                self.pending.extend_from_slice(&combined[split..]);
                combined.truncate(split);
                let decoded = String::from_utf8(combined).expect("valid UTF-8 prefix");
                Cow::Owned(decoded)
            }
            Err(_) => {
                let decoded = String::from_utf8_lossy(&combined).into_owned();
                Cow::Owned(decoded)
            }
        };
        self.after_decode(result)
    }

    fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let pending = std::mem::take(&mut self.pending);
        let decoded = String::from_utf8_lossy(&pending).into_owned();
        match self.after_decode(Cow::Owned(decoded)) {
            Cow::Owned(text) => text,
            Cow::Borrowed(text) => text.to_owned(),
        }
    }

    fn after_decode<'a>(&mut self, text: Cow<'a, str>) -> Cow<'a, str> {
        if self.check_bom && !text.is_empty() {
            self.check_bom = false;
            if text.starts_with('\u{feff}') {
                return match text {
                    Cow::Borrowed(borrowed) => Cow::Borrowed(
                        borrowed
                            .strip_prefix('\u{feff}')
                            .expect("prefix was just checked"),
                    ),
                    Cow::Owned(mut owned) => {
                        owned.drain(..'\u{feff}'.len_utf8());
                        Cow::Owned(owned)
                    }
                };
            }
        }
        text
    }
}
