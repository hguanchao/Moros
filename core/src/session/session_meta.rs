//! 会话元数据模型与列表投影（对应原 `session/session-manager.ts` 的元数据/列表部分）。
//!
//! 事件流 `stream.jsonl` 是唯一事实源：完整流派生元数据用于 `open`/`refresh`，
//! 列表投影只读头部 16KB、尾部 8KB 与 `session.state.json` 旁路文件，避免全量扫描。
//! 本模块只负责读取与派生，不包含会话生命周期写入操作。

use std::fmt;
use std::io::SeekFrom;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::Value as JsonValue;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::event_store::format_iso8601;
use super::session_title::{first_user_text_from_lines, resolve_session_title};
use crate::events::{Event, EventRecord, Mode};
use crate::support::fs_error::is_missing_path;

/// 会话目录内的事件流文件名。
pub const STREAM_FILENAME: &str = "stream.jsonl";
/// 列表投影的旁路状态文件名；改名与归档只需要更新它。
pub const STATE_FILENAME: &str = "session.state.json";
/// 头部窗口：首行 `session.created` 与首条 `user.input` 都在这里。
pub const HEAD_WINDOW_BYTES: usize = 16 * 1024;
/// 尾部窗口：取末条事件的时间戳，通常只需读最后几行。
pub const TAIL_WINDOW_BYTES: usize = 8 * 1024;

/// 会话列表与打开操作共享的元数据视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub project_root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<String>>,
    pub created_at: String,
    /// 最后活动时间：末条事件的 `ts`，列表排序与菜单时间列都使用它。
    pub updated_at: String,
    pub mode: Mode,
    /// 归档标记：事件流仍是唯一事实源，它只是列表侧车覆盖值。
    pub archived: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<String>,
}

/// 列表投影的可变覆盖项；缺失字段回退到事件流派生。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SessionState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

/// 元数据读取/派生错误。Display 文案对齐原 TS 关键报错。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionMetaError {
    InvalidSessionId,
    MissingSessionCreated { id: String },
    InvalidMetadata { field: &'static str },
}

impl fmt::Display for SessionMetaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSessionId => write!(formatter, "Invalid session id"),
            Self::MissingSessionCreated { id } => {
                write!(formatter, "Session {id} is missing a session.created event")
            }
            Self::InvalidMetadata { field } => {
                write!(formatter, "Invalid session metadata: {field}")
            }
        }
    }
}

impl std::error::Error for SessionMetaError {}

/// 会话 ID 合法字符：ASCII 字母、数字、下划线与连字符，且非空。
pub fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// 从完整事件流派生会话元数据；缺少 `session.created` 视为存储损坏。
pub fn derive_session_meta(
    id: &str,
    events: &[EventRecord],
) -> Result<SessionMeta, SessionMetaError> {
    let Some((created_record, created)) = events.iter().find_map(|record| match &record.event {
        Event::SessionCreated { payload } => Some((record, payload)),
        _ => None,
    }) else {
        return Err(SessionMetaError::MissingSessionCreated { id: id.to_owned() });
    };
    let first_user_text = events.iter().find_map(|record| match &record.event {
        Event::UserInput { payload } => Some(payload.text.as_str()),
        _ => None,
    });
    let mut title = resolve_session_title(&created.title, first_user_text);
    let mut mode = created.mode;
    let mut archived = false;
    for record in events {
        match &record.event {
            Event::ModeSwitched { payload } => mode = payload.to,
            Event::SessionRenamed { payload } => title = payload.title.clone(),
            Event::SessionArchived { payload } => archived = payload.archived,
            _ => {}
        }
    }
    let updated_at = events
        .last()
        .map_or(created_record.ts.as_str(), |record| record.ts.as_str());
    let meta = SessionMeta {
        id: id.to_owned(),
        title,
        project_root: created.project_root.clone(),
        workspace_root: created.workspace_root.clone(),
        roots: created.roots.clone(),
        created_at: created_record.ts.clone(),
        updated_at: updated_at.to_owned(),
        mode,
        archived,
        forked_from: created.forked_from.clone(),
    };
    validate_session_meta(&meta)?;
    Ok(meta)
}

/// 从事件流尾部字节里找最后一条完整记录的 `ts`。
///
/// 尾部窗口从任意字节位置截取，首行可能是半条记录；崩溃残留的不完整尾行也会跳过。
fn last_event_timestamp(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    for line in text.split('\n').rev() {
        if line.is_empty() {
            continue;
        }
        let Ok(JsonValue::Object(object)) = serde_json::from_str::<JsonValue>(line) else {
            continue;
        };
        if let Some(JsonValue::String(ts)) = object.get("ts") {
            return Some(ts.clone());
        }
    }
    None
}

/// 读取列表投影旁路文件；缺失、不可解码或任何字段不合法都回退为空状态。
pub async fn read_session_state(directory: &Path) -> SessionState {
    let Ok(bytes) = tokio::fs::read(directory.join(STATE_FILENAME)).await else {
        return SessionState::default();
    };
    parse_session_state(&String::from_utf8_lossy(&bytes))
}

/// 只读事件流头尾窗口与旁路状态，派生单个会话目录的列表元数据。
///
/// 文件缺失时静默返回 `None`；其余读取、解析或校验失败先调用
/// `on_recovery_warning` 留痕再跳过，避免一个坏目录拖垮整个列表。
pub async fn read_session_meta<F>(
    directory: &Path,
    id: &str,
    on_recovery_warning: F,
) -> Option<SessionMeta>
where
    F: Fn(&str),
{
    match try_read_session_meta(directory, id).await {
        Ok(meta) => Some(meta),
        Err(MetaReadFailure::Missing) => None,
        Err(MetaReadFailure::FirstEventNotCreated(kind)) => {
            on_recovery_warning(&format!(
                "Skipped session directory {}: first event is {kind}, not session.created",
                directory.display()
            ));
            None
        }
        Err(MetaReadFailure::Other(message)) => {
            on_recovery_warning(&format!(
                "Skipped session directory {}: {message}",
                directory.display()
            ));
            None
        }
    }
}

enum MetaReadFailure {
    Missing,
    FirstEventNotCreated(String),
    Other(String),
}

fn io_failure(error: std::io::Error) -> MetaReadFailure {
    if is_missing_path(&error) {
        MetaReadFailure::Missing
    } else {
        MetaReadFailure::Other(error.to_string())
    }
}

async fn try_read_session_meta(directory: &Path, id: &str) -> Result<SessionMeta, MetaReadFailure> {
    let mut file = File::open(directory.join(STREAM_FILENAME))
        .await
        .map_err(io_failure)?;
    let mut head_buffer = vec![0u8; HEAD_WINDOW_BYTES];
    let head_len = read_upto(&mut file, &mut head_buffer)
        .await
        .map_err(io_failure)?;
    let metadata = file.metadata().await.map_err(io_failure)?;
    let file_size = metadata.len();
    let tail_len = usize::try_from(file_size.min(TAIL_WINDOW_BYTES as u64)).unwrap_or(0);
    let mut tail_buffer = vec![0u8; tail_len];
    if tail_len > 0 {
        file.seek(SeekFrom::Start(file_size - tail_len as u64))
            .await
            .map_err(io_failure)?;
        let tail_read = read_upto(&mut file, &mut tail_buffer)
            .await
            .map_err(io_failure)?;
        tail_buffer.truncate(tail_read);
    }
    let updated_at = last_event_timestamp(&tail_buffer)
        .unwrap_or_else(|| format_iso8601(metadata.modified().unwrap_or(UNIX_EPOCH)));

    let head_text = String::from_utf8_lossy(&head_buffer[..head_len]);
    let lines: Vec<&str> = head_text.split('\n').collect();
    let first_line = lines.first().copied().unwrap_or_default();
    let record = serde_json::from_str::<EventRecord>(first_line)
        .map_err(|error| MetaReadFailure::Other(error.to_string()))?;
    let Event::SessionCreated { payload } = &record.event else {
        let kind = raw_event_type(first_line).unwrap_or_else(|| "invalid".to_owned());
        return Err(MetaReadFailure::FirstEventNotCreated(kind));
    };

    let SessionState {
        title: state_title,
        archived: state_archived,
    } = read_session_state(directory).await;
    let title = state_title.unwrap_or_else(|| {
        resolve_session_title(
            &payload.title,
            first_user_text_from_lines(&lines).as_deref(),
        )
    });
    let meta = SessionMeta {
        id: id.to_owned(),
        title,
        project_root: payload.project_root.clone(),
        workspace_root: payload.workspace_root.clone(),
        roots: payload.roots.clone(),
        created_at: record.ts,
        updated_at,
        mode: payload.mode,
        archived: state_archived.unwrap_or(false),
        forked_from: payload.forked_from.clone(),
    };
    validate_session_meta(&meta).map_err(|error| MetaReadFailure::Other(error.to_string()))?;
    Ok(meta)
}

/// 读满 `buffer` 或遇到 EOF；常规文件单次 `read` 不保证读满，必须循环。
async fn read_upto(file: &mut File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        let read = file.read(&mut buffer[filled..]).await?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

fn raw_event_type(line: &str) -> Option<String> {
    serde_json::from_str::<JsonValue>(line)
        .ok()
        .and_then(|value| {
            value
                .get("type")
                .and_then(JsonValue::as_str)
                .map(str::to_owned)
        })
}

/// 严格解析旁路状态，复刻 Zod 对象的整对象校验语义：
/// 已知字段任一非法（含 `title: null`/空串）整个对象回退为空，未知字段忽略。
fn parse_session_state(raw: &str) -> SessionState {
    let Ok(JsonValue::Object(object)) = serde_json::from_str::<JsonValue>(raw) else {
        return SessionState::default();
    };
    let mut state = SessionState::default();
    if let Some(value) = object.get("title") {
        match value {
            JsonValue::String(title) if !title.is_empty() => {
                state.title = Some(title.clone());
            }
            _ => return SessionState::default(),
        }
    }
    if let Some(value) = object.get("archived") {
        match value {
            JsonValue::Bool(archived) => state.archived = Some(*archived),
            _ => return SessionState::default(),
        }
    }
    state
}

fn validate_session_meta(meta: &SessionMeta) -> Result<(), SessionMetaError> {
    if !is_valid_session_id(&meta.id) {
        return Err(SessionMetaError::InvalidSessionId);
    }
    if !is_iso8601_offset_datetime(&meta.created_at) {
        return Err(SessionMetaError::InvalidMetadata { field: "createdAt" });
    }
    if !is_iso8601_offset_datetime(&meta.updated_at) {
        return Err(SessionMetaError::InvalidMetadata { field: "updatedAt" });
    }
    if let Some(forked_from) = &meta.forked_from
        && !is_valid_session_id(forked_from)
    {
        return Err(SessionMetaError::InvalidMetadata {
            field: "forkedFrom",
        });
    }
    Ok(())
}

/// 匹配 Zod `z.string().datetime({ offset: true })`：
/// `YYYY-MM-DDTHH:MM:SS` + 可选小数秒（至少一位）+ `Z`/`±HH:MM`。
fn is_iso8601_offset_datetime(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return false;
    }
    let Some(year) = parse_digits(bytes, 0, 4) else {
        return false;
    };
    let Some(month) = parse_digits(bytes, 5, 2) else {
        return false;
    };
    let Some(day) = parse_digits(bytes, 8, 2) else {
        return false;
    };
    let Some(hour) = parse_digits(bytes, 11, 2) else {
        return false;
    };
    let Some(minute) = parse_digits(bytes, 14, 2) else {
        return false;
    };
    let Some(second) = parse_digits(bytes, 17, 2) else {
        return false;
    };
    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return false;
    }

    let mut index = 19;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let fraction_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == fraction_start {
            return false;
        }
    }
    match bytes.get(index) {
        Some(b'Z') => index + 1 == bytes.len(),
        Some(b'+' | b'-') => {
            if index + 6 != bytes.len() || bytes[index + 3] != b':' {
                return false;
            }
            let Some(offset_hour) = parse_digits(bytes, index + 1, 2) else {
                return false;
            };
            let Some(offset_minute) = parse_digits(bytes, index + 4, 2) else {
                return false;
            };
            offset_hour <= 23 && offset_minute <= 59
        }
        _ => false,
    }
}

fn parse_digits(bytes: &[u8], start: usize, length: usize) -> Option<u32> {
    let slice = bytes.get(start..start + length)?;
    let mut value = 0u32;
    for &byte in slice {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(byte - b'0');
    }
    Some(value)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{
        ModeSwitchedPayload, SessionArchivedPayload, SessionCreatedPayload, SessionRenamedPayload,
        UserInputPayload,
    };

    fn record(seq: u64, ts: &str, event: Event) -> EventRecord {
        EventRecord {
            seq,
            ts: ts.to_owned(),
            corr: None,
            event,
        }
    }

    fn created(title: &str) -> Event {
        Event::SessionCreated {
            payload: SessionCreatedPayload {
                title: title.to_owned(),
                project_root: "/project".to_owned(),
                workspace_root: None,
                roots: None,
                mode: Mode::Creator,
                forked_from: None,
            },
        }
    }

    #[test]
    fn validates_session_ids() {
        for valid in ["a", "Session-1", "01hf7yat00000g40r40m30e209", "_", "-"] {
            assert!(is_valid_session_id(valid), "{valid} should be valid");
        }
        for invalid in ["", "bad id", "a/b", "a.b", "中文", "a\n", "a\tb"] {
            assert!(!is_valid_session_id(invalid), "{invalid} should be invalid");
        }
    }

    #[test]
    fn validates_iso8601_offset_datetimes() {
        for valid in [
            "2026-12-20T12:00:00.000Z",
            "2026-12-20T12:00:00Z",
            "2026-12-20T12:00:00.1+08:00",
            "2026-12-20T12:00:00-00:00",
            "2026-12-20T23:59:59+23:59",
            "2024-02-29T00:00:00Z",
            "0000-01-01T00:00:00Z",
            "9999-12-31T23:59:59.123456789Z",
        ] {
            assert!(is_iso8601_offset_datetime(valid), "{valid} should be valid");
        }
        for invalid in [
            "",
            "2026-12-20T12:00:00",
            "2026-12-20 12:00:00Z",
            "2026-12-20t12:00:00z",
            "2026-13-20T12:00:00Z",
            "2026-00-20T12:00:00Z",
            "2026-02-29T12:00:00Z",
            "2026-02-30T12:00:00Z",
            "2026-04-31T12:00:00Z",
            "2026-12-20T24:00:00Z",
            "2026-12-20T12:60:00Z",
            "2026-12-20T12:00:60Z",
            "2026-12-20T12:00:00+24:00",
            "2026-12-20T12:00:00+08:60",
            "2026-12-20T12:00:00+0800",
            "2026-12-20T12:00:00.Z",
            "2026-12-20T12:00:00Z ",
            "02026-12-20T12:00:00Z",
        ] {
            assert!(
                !is_iso8601_offset_datetime(invalid),
                "{invalid} should be invalid"
            );
        }
    }

    #[test]
    fn last_event_timestamp_skips_corrupt_and_truncated_lines() {
        let bytes = concat!(
            "{\"seq\":1,\"ts\":\"first\",\"type\":\"x\",\"payload\":{}}\n",
            "{\"ts\":\"not-object-ts\",\"seq\":2}\n",
            "{\"ts\":123}\n",
            "{\"ts\":\"earlier\"}\n",
            "{\"ts\":\"truncated\"\n",
            "\n",
        );
        assert_eq!(
            last_event_timestamp(bytes.as_bytes()).as_deref(),
            Some("earlier")
        );
        // 从任意字节位置截断，首行可能是半条记录。
        let tail = b"alf line\n{\"ts\":\"last\",\"seq\":9}\n";
        assert_eq!(last_event_timestamp(tail).as_deref(), Some("last"));
        assert_eq!(last_event_timestamp(b""), None);
        assert_eq!(last_event_timestamp(b"not json\n\x00"), None);
        assert_eq!(
            last_event_timestamp(b"{\"ts\":\"keep\"}\n\xff\xfe\n").as_deref(),
            Some("keep")
        );
    }

    #[test]
    fn parses_state_with_whole_object_validation() {
        assert_eq!(
            parse_session_state(r#"{"title":"T","archived":true,"extra":1}"#),
            SessionState {
                title: Some("T".to_owned()),
                archived: Some(true),
            }
        );
        assert_eq!(
            parse_session_state(r#"{"archived":false}"#),
            SessionState {
                title: None,
                archived: Some(false),
            }
        );
        assert_eq!(parse_session_state("{}"), SessionState::default());
        for invalid in [
            "[]",
            "null",
            "not json",
            r#"{"title":""}"#,
            r#"{"title":null}"#,
            r#"{"title":1}"#,
            r#"{"title":"ok","archived":"yes"}"#,
            r#"{"archived":null}"#,
        ] {
            assert_eq!(
                parse_session_state(invalid),
                SessionState::default(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn derives_meta_and_folds_later_events() {
        let events = vec![
            record(1, "2026-12-20T10:00:00.000Z", created("New session")),
            record(
                2,
                "2026-12-20T10:00:01.000Z",
                Event::UserInput {
                    payload: UserInputPayload {
                        text: "Fix login bug\nsecond line".to_owned(),
                        images: None,
                        replaces_input_seq: None,
                    },
                },
            ),
            record(
                3,
                "2026-12-20T10:00:02.000Z",
                Event::ModeSwitched {
                    payload: ModeSwitchedPayload {
                        from: Mode::Creator,
                        to: Mode::Standard,
                    },
                },
            ),
            record(
                4,
                "2026-12-20T10:00:03.000Z",
                Event::SessionRenamed {
                    payload: SessionRenamedPayload {
                        title: "Manual title".to_owned(),
                    },
                },
            ),
            record(
                5,
                "2026-12-20T10:00:04.000Z",
                Event::SessionArchived {
                    payload: SessionArchivedPayload { archived: true },
                },
            ),
        ];
        let meta = derive_session_meta("session-1", &events).unwrap();
        assert_eq!(meta.title, "Manual title");
        assert_eq!(meta.mode, Mode::Standard);
        assert!(meta.archived);
        assert_eq!(meta.project_root, "/project");
        assert_eq!(meta.created_at, "2026-12-20T10:00:00.000Z");
        assert_eq!(meta.updated_at, "2026-12-20T10:00:04.000Z");
        assert_eq!(meta.workspace_root, None);
        assert_eq!(meta.roots, None);
        assert_eq!(meta.forked_from, None);

        let title_only = derive_session_meta("session-1", &events[..2]).unwrap();
        assert_eq!(title_only.title, "Fix login bug");
        assert_eq!(title_only.mode, Mode::Creator);
        assert!(!title_only.archived);
        assert_eq!(title_only.updated_at, "2026-12-20T10:00:01.000Z");
    }

    #[test]
    fn derive_prefers_explicit_created_title_over_user_input() {
        let events = vec![
            record(1, "2026-12-20T10:00:00.000Z", created("  Code review  ")),
            record(
                2,
                "2026-12-20T10:00:01.000Z",
                Event::UserInput {
                    payload: UserInputPayload {
                        text: "should be ignored".to_owned(),
                        images: None,
                        replaces_input_seq: None,
                    },
                },
            ),
        ];
        let meta = derive_session_meta("session-1", &events).unwrap();
        assert_eq!(meta.title, "Code review");
    }

    #[test]
    fn derive_rejects_missing_created_and_invalid_metadata() {
        let empty: Vec<EventRecord> = Vec::new();
        assert_eq!(
            derive_session_meta("session-1", &empty).unwrap_err(),
            SessionMetaError::MissingSessionCreated {
                id: "session-1".to_owned()
            }
        );
        assert_eq!(
            derive_session_meta("bad id", &empty).unwrap_err(),
            SessionMetaError::MissingSessionCreated {
                id: "bad id".to_owned()
            }
        );

        let bad_id = vec![record(1, "2026-12-20T10:00:00.000Z", created("t"))];
        assert_eq!(
            derive_session_meta("bad id", &bad_id).unwrap_err(),
            SessionMetaError::InvalidSessionId
        );

        let bad_ts = vec![record(1, "not-a-time", created("t"))];
        assert_eq!(
            derive_session_meta("session-1", &bad_ts).unwrap_err(),
            SessionMetaError::InvalidMetadata { field: "createdAt" }
        );

        let mut bad_fork = created("t");
        if let Event::SessionCreated { payload } = &mut bad_fork {
            payload.forked_from = Some("bad id".to_owned());
        }
        let bad_fork = vec![record(1, "2026-12-20T10:00:00.000Z", bad_fork)];
        assert_eq!(
            derive_session_meta("session-1", &bad_fork).unwrap_err(),
            SessionMetaError::InvalidMetadata {
                field: "forkedFrom"
            }
        );
    }

    #[test]
    fn serializes_meta_in_camel_case_and_omits_absent_optionals() {
        let meta = SessionMeta {
            id: "session-1".to_owned(),
            title: "T".to_owned(),
            project_root: "/p".to_owned(),
            workspace_root: None,
            roots: Some(vec!["/p".to_owned(), "/q".to_owned()]),
            created_at: "2026-12-20T10:00:00.000Z".to_owned(),
            updated_at: "2026-12-20T10:00:01.000Z".to_owned(),
            mode: Mode::Standard,
            archived: false,
            forked_from: Some("session-0".to_owned()),
        };
        let value = serde_json::to_value(&meta).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "id": "session-1",
                "title": "T",
                "projectRoot": "/p",
                "roots": ["/p", "/q"],
                "createdAt": "2026-12-20T10:00:00.000Z",
                "updatedAt": "2026-12-20T10:00:01.000Z",
                "mode": "standard",
                "archived": false,
                "forkedFrom": "session-0"
            })
        );
        assert_eq!(
            serde_json::to_value(SessionState {
                title: Some("T".to_owned()),
                archived: None,
            })
            .unwrap(),
            serde_json::json!({ "title": "T" })
        );
    }
}
