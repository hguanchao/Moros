use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use moros_core::llm::{
    ProviderError, SseChunkSource, SseMessage, SseOptions, SseStream, is_retryable,
};
use tokio_util::sync::CancellationToken;

struct ChunkSource {
    chunks: VecDeque<Result<Option<Vec<u8>>, ProviderError>>,
}

impl ChunkSource {
    fn from_text(chunks: &[&str]) -> Self {
        Self {
            chunks: chunks
                .iter()
                .map(|chunk| Ok(Some(chunk.as_bytes().to_vec())))
                .collect(),
        }
    }

    fn from_bytes(chunks: &[&[u8]]) -> Self {
        Self {
            chunks: chunks
                .iter()
                .map(|chunk| Ok(Some(chunk.to_vec())))
                .collect(),
        }
    }
}

impl SseChunkSource for ChunkSource {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        self.chunks.pop_front().unwrap_or(Ok(None))
    }
}

fn message(data: &str, event: Option<&str>, id: Option<&str>) -> SseMessage {
    SseMessage {
        data: data.to_string(),
        event: event.map(str::to_string),
        id: id.map(str::to_string),
    }
}

async fn collect_chunks(chunks: &[&str]) -> Vec<SseMessage> {
    collect_source(ChunkSource::from_text(chunks)).await
}

async fn collect_source<S: SseChunkSource>(source: S) -> Vec<SseMessage> {
    let mut stream = SseStream::new(source, SseOptions::default());
    let mut messages = Vec::new();
    while let Some(message) = stream.next_message().await.unwrap() {
        messages.push(message);
    }
    messages
}

#[test]
fn sse_messages_keep_expected_shape() {
    let message = message("a\nb", Some("delta"), Some("7"));
    assert_eq!(message.data, "a\nb");
    assert_eq!(message.event.as_deref(), Some("delta"));
    assert_eq!(message.id.as_deref(), Some("7"));
}

#[tokio::test]
async fn multiple_events_in_one_chunk_keep_order() {
    assert_eq!(
        collect_chunks(&["data: a\n\ndata: b\n\n"]).await,
        vec![message("a", None, None), message("b", None, None)]
    );
}

#[tokio::test]
async fn crlf_and_lone_cr_are_line_separators() {
    assert_eq!(
        collect_chunks(&["data: a\r\n\r\n"]).await,
        vec![message("a", None, None)]
    );
    assert_eq!(
        collect_chunks(&["data: b\r\r"]).await,
        vec![message("b", None, None)]
    );
}

#[tokio::test]
async fn lines_split_across_chunks_are_reassembled() {
    assert_eq!(
        collect_chunks(&["da", "ta: he", "llo\n", "\n"]).await,
        vec![message("hello", None, None)]
    );
}

#[tokio::test]
async fn trailing_cr_waits_for_next_chunk_lf() {
    assert_eq!(
        collect_chunks(&["data: a\r", "\n\r\n"]).await,
        vec![message("a", None, None)]
    );
    assert_eq!(
        collect_chunks(&["data: a\r", "data: b\n\n"]).await,
        vec![message("a\nb", None, None)]
    );
}

#[tokio::test]
async fn multiline_data_and_event_id_fields() {
    assert_eq!(
        collect_chunks(&["event: delta\nid: 7\ndata: a\ndata: b\n\n"]).await,
        vec![message("a\nb", Some("delta"), Some("7"))]
    );
}

#[tokio::test]
async fn leading_bom_is_stripped_and_comments_ignored() {
    assert_eq!(
        collect_chunks(&["\u{feff}: keepalive\n\ndata: x\n\n"]).await,
        vec![message("x", None, None)]
    );
}

#[tokio::test]
async fn event_without_data_yields_nothing_and_resets_event() {
    assert_eq!(
        collect_chunks(&["event: ping\n\ndata: z\n\n"]).await,
        vec![message("z", None, None)]
    );
}

#[tokio::test]
async fn eof_flushes_last_event_without_blank_line() {
    assert_eq!(
        collect_chunks(&["data: tail"]).await,
        vec![message("tail", None, None)]
    );
    assert_eq!(
        collect_chunks(&["event: late\ndata: tail"]).await,
        vec![message("tail", Some("late"), None)]
    );
    assert_eq!(
        collect_chunks(&["data: a\n\nid: ignored"]).await,
        vec![message("a", None, None)]
    );
    assert!(collect_chunks(&["data"]).await.is_empty());
    assert!(collect_chunks(&["id: tail"]).await.is_empty());
}

#[tokio::test]
async fn many_events_in_one_chunk_are_not_dropped() {
    let chunks = (0..200)
        .map(|index| format!("data: {index}\n\n"))
        .collect::<String>();
    let messages = collect_chunks(&[chunks.as_str()]).await;
    assert_eq!(messages.len(), 200);
    assert_eq!(messages[0], message("0", None, None));
    assert_eq!(messages[199], message("199", None, None));
}

#[tokio::test]
async fn id_persists_and_event_resets_between_dispatches() {
    assert_eq!(
        collect_chunks(&["id: 7\ndata: a\n\ndata: b\n\nevent: e\ndata: c\n\n"]).await,
        vec![
            message("a", None, Some("7")),
            message("b", None, Some("7")),
            message("c", Some("e"), Some("7")),
        ]
    );
    assert_eq!(
        collect_chunks(&["id:\ndata: a\n\n"]).await,
        vec![message("a", None, Some(""))]
    );
    assert_eq!(
        collect_chunks(&["id: 7\ndata: a\n\nid: bad\0x\ndata: b\n\n"]).await,
        vec![message("a", None, Some("7")), message("b", None, Some("7")),]
    );
    assert_eq!(
        collect_chunks(&["id: bad\0x\ndata: a\n\n"]).await,
        vec![message("a", None, None)]
    );
    assert_eq!(
        collect_chunks(&["event:\ndata: a\n\n"]).await,
        vec![message("a", None, None)]
    );
}

#[tokio::test]
async fn field_parsing_strips_only_one_space_and_keeps_empty_data() {
    assert_eq!(
        collect_chunks(&["data:  x\n\n"]).await,
        vec![message(" x", None, None)]
    );
    assert_eq!(
        collect_chunks(&["data:x\n\n"]).await,
        vec![message("x", None, None)]
    );
    assert_eq!(
        collect_chunks(&["data:\n\n"]).await,
        vec![message("", None, None)]
    );
    assert_eq!(
        collect_chunks(&["data: a\ndata:\ndata: b\n\n"]).await,
        vec![message("a\n\nb", None, None)]
    );
    assert_eq!(
        collect_chunks(&["data\ndata: x\n\n"]).await,
        vec![message("\nx", None, None)]
    );
    assert_eq!(
        collect_chunks(&[": data: nope\nfoo: bar\ndata: x\n\n"]).await,
        vec![message("x", None, None)]
    );
    assert_eq!(
        collect_chunks(&["data: a:b\n\n"]).await,
        vec![message("a:b", None, None)]
    );
    assert_eq!(
        collect_chunks(&["event\nid\ndata: x\n\n"]).await,
        vec![message("x", None, Some(""))]
    );
}

#[tokio::test]
async fn utf8_streaming_handles_bom_splits_multibyte_and_invalid_bytes() {
    let text = "data: 你好\n\n".as_bytes();
    let split = 3 + 1 + 2;
    let source = ChunkSource::from_bytes(&[&text[..split], &text[split..]]);
    assert_eq!(
        collect_source(source).await,
        vec![message("你好", None, None)]
    );

    let source = ChunkSource::from_bytes(&[
        &[0xef],
        &[0xbb],
        &[0xbf, b'd', b'a', b't', b'a', b':', b' ', b'x', b'\n', b'\n'],
    ]);
    assert_eq!(collect_source(source).await, vec![message("x", None, None)]);

    let source = ChunkSource::from_bytes(&[b"data: \xff\n\n"]);
    assert_eq!(
        collect_source(source).await,
        vec![message("\u{fffd}", None, None)]
    );

    let source = ChunkSource::from_bytes(&[b"data: x\xe4"]);
    assert_eq!(
        collect_source(source).await,
        vec![message("x\u{fffd}", None, None)]
    );

    let source = ChunkSource::from_bytes(&[b"", b"data: y\n\n"]);
    assert_eq!(collect_source(source).await, vec![message("y", None, None)]);
}

#[test]
fn idle_timeout_error_matches_contract() {
    let error = ProviderError::new("Model stream idle timeout").with_retryable(true);
    assert_eq!(error.message, "Model stream idle timeout");
    assert_eq!(error.retryable, Some(true));
    assert_eq!(error.status, None);
    assert!(is_retryable(&error));
}

struct PendingSource;

impl SseChunkSource for PendingSource {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn idle_timeout_fires_while_waiting_for_chunk() {
    let mut stream = SseStream::new(
        PendingSource,
        SseOptions {
            idle_timeout_ms: 20,
            cancel: None,
        },
    );
    let error = stream.next_message().await.unwrap_err();
    assert_eq!(error.message, "Model stream idle timeout");
    assert_eq!(error.retryable, Some(true));
    assert_eq!(error.status, None);
    assert!(is_retryable(&error));
    assert!(stream.next_message().await.unwrap().is_none());
}

struct DelayedSource {
    chunks: VecDeque<(u64, String)>,
}

impl SseChunkSource for DelayedSource {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        match self.chunks.pop_front() {
            Some((delay_ms, chunk)) => {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                Ok(Some(chunk.into_bytes()))
            }
            None => Ok(None),
        }
    }
}

#[tokio::test]
async fn idle_timeout_resets_per_read_and_ignores_consumer_time() {
    let source = DelayedSource {
        chunks: VecDeque::from([
            (10, "data: a\n\n".to_string()),
            (10, "data: b\n\n".to_string()),
        ]),
    };
    let mut stream = SseStream::new(
        source,
        SseOptions {
            idle_timeout_ms: 100,
            cancel: None,
        },
    );
    assert_eq!(
        stream.next_message().await.unwrap(),
        Some(message("a", None, None))
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        stream.next_message().await.unwrap(),
        Some(message("b", None, None))
    );
    assert!(stream.next_message().await.unwrap().is_none());
}

struct CountingSource {
    calls: Arc<AtomicUsize>,
}

impl SseChunkSource for CountingSource {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }
}

#[tokio::test]
async fn aborted_token_cancels_before_reading_and_during_pending_read() {
    let calls = Arc::new(AtomicUsize::new(0));
    let token = CancellationToken::new();
    token.cancel();
    let mut stream = SseStream::new(
        CountingSource {
            calls: Arc::clone(&calls),
        },
        SseOptions {
            idle_timeout_ms: 0,
            cancel: Some(token),
        },
    );
    let error = stream.next_message().await.unwrap_err();
    assert_eq!(error.message, "Request aborted");
    assert_eq!(error.retryable, Some(false));
    assert!(!is_retryable(&error));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(stream.next_message().await.unwrap().is_none());

    let token = CancellationToken::new();
    let trigger = token.clone();
    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        trigger.cancel();
    });
    let mut stream = SseStream::new(
        PendingSource,
        SseOptions {
            idle_timeout_ms: 0,
            cancel: Some(token),
        },
    );
    let error = stream.next_message().await.unwrap_err();
    handle.await.unwrap();
    assert_eq!(error.message, "Request aborted");
    assert_eq!(error.retryable, Some(false));
}

struct ErrorSource;

impl SseChunkSource for ErrorSource {
    async fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        Err(ProviderError::new("network broke"))
    }
}

#[tokio::test]
async fn source_error_is_passed_through_and_ends_stream() {
    let mut stream = SseStream::new(ErrorSource, SseOptions::default());
    let error = stream.next_message().await.unwrap_err();
    assert_eq!(error.message, "network broke");
    assert_eq!(error.retryable, None);
    assert!(is_retryable(&error));
    assert!(stream.next_message().await.unwrap().is_none());
}
