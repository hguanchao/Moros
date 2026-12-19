//! 工具返回图片的落盘与元数据生成（对应原 `tools/tool-images.ts`）。
//!
//! 工具结果里的图片先解码、按真实字节校验，再把原始字节原子写入会话附件目录；
//! 事件流只返回可审计的元数据（不包含 Base64）。

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::events::{ImageMediaType, UserInputImage};
use crate::session::{
    AttachmentStore, AttachmentStoreError, ImageFileError, validate_image_buffer,
};

static ATTACHMENT_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 工具返回的一张图片；`data` 为 Base64 字符串。
///
/// `media_type`、`width`、`height` 是工具声明的值，入库时会重新按真实字节嗅探，
/// 输出元数据以嗅探结果为准。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolImageInput {
    pub media_type: ImageMediaType,
    pub data: String,
    pub width: u32,
    pub height: u32,
}

/// `store_tool_images` 的失败类型。
#[derive(Debug)]
pub enum ToolImageError {
    /// 有图片但未同时提供附件存储与会话目录。
    StorageNotConfigured,
    /// 图片格式不受支持、头部损坏、边长或体积超限。
    Image(ImageFileError),
    /// 写入会话附件失败。
    Attachment(AttachmentStoreError),
}

impl fmt::Display for ToolImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StorageNotConfigured => {
                formatter.write_str("Tool image storage is not configured")
            }
            Self::Image(error) => error.fmt(formatter),
            Self::Attachment(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ToolImageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::StorageNotConfigured => None,
            Self::Image(error) => Some(error),
            Self::Attachment(error) => Some(error),
        }
    }
}

impl From<ImageFileError> for ToolImageError {
    fn from(error: ImageFileError) -> Self {
        Self::Image(error)
    }
}

impl From<AttachmentStoreError> for ToolImageError {
    fn from(error: AttachmentStoreError) -> Self {
        Self::Attachment(error)
    }
}

/// 工具返回的图片先落到会话附件目录，事件流只保存可审计的元数据。
pub async fn store_tool_images(
    images: &[ToolImageInput],
    attachments: Option<&AttachmentStore>,
    session_directory: Option<&Path>,
) -> Result<Vec<UserInputImage>, ToolImageError> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let (Some(attachments), Some(session_directory)) = (attachments, session_directory) else {
        return Err(ToolImageError::StorageNotConfigured);
    };

    let mut stored = Vec::with_capacity(images.len());
    for image in images {
        let bytes = decode_base64(&image.data);
        let metadata = validate_image_buffer(&bytes)?;
        let attachment_id = new_attachment_id();
        attachments
            .put(session_directory, &attachment_id, &bytes)
            .await?;
        stored.push(UserInputImage {
            attachment_id,
            media_type: metadata.media_type,
            width: metadata.width,
            height: metadata.height,
            bytes: bytes.len() as u32,
            source_url: None,
        });
    }
    Ok(stored)
}

/// 等价 Node `Buffer.from(data, "base64")` 的宽松解码：
/// 跳过空白与非法字符，`-`/`_` 等价 `+`/`/`，遇到 `=` 停止，容忍缺失填充并丢弃尾部余位。
fn decode_base64(data: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len() / 4 * 3);
    let mut accumulator: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in data.as_bytes() {
        if byte == b'=' {
            break;
        }
        let Some(value) = base64_value(byte) else {
            continue;
        };
        accumulator = (accumulator << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((accumulator >> bits) & 0xff) as u8);
        }
    }
    output
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// 生成 32 位小写 hex 附件 ID，形状对齐 `randomUUID().replaceAll("-", "")`。
fn new_attachment_id() -> String {
    let counter = ATTACHMENT_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos() as u64);
    let pid = u64::from(std::process::id());
    let high = mix64(nanos.rotate_left(17) ^ pid.rotate_left(32) ^ counter);
    let low = mix64(high ^ counter.rotate_left(23) ^ nanos.rotate_left(41));
    format!("{high:016x}{low:016x}")
}

fn mix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64_like_node_buffer() {
        let cases: &[(&str, &[u8])] = &[
            ("", &[]),
            ("AQID", &[1, 2, 3]),
            ("AQID====", &[1, 2, 3]),
            ("AQIDBA==", &[1, 2, 3, 4]),
            ("AQIDBA", &[1, 2, 3, 4]),
            ("AQI", &[1, 2]),
            ("AQ", &[1]),
            ("A", &[]),
            ("!!!!", &[]),
            ("AQ==AQ", &[1]),
            ("AQID=BA==", &[1, 2, 3]),
            ("AA=A", &[0]),
            ("A=A=", &[]),
            ("AQID\nBA==", &[1, 2, 3, 4]),
            ("AQID BA==", &[1, 2, 3, 4]),
            ("*AQID", &[1, 2, 3]),
            ("AQID*BA==", &[1, 2, 3, 4]),
            ("AQI=BA==", &[1, 2]),
            ("AQIDBA==extra", &[1, 2, 3, 4]),
            ("AQID-BA==", &[1, 2, 3, 0xf8, 0x10]),
            ("AQID_BA==", &[1, 2, 3, 0xfc, 0x10]),
            ("SGVsbG8=garbage", b"Hello"),
            ("SGVsbG8", b"Hello"),
            ("-_", &[0xfb]),
            ("+/", &[0xfb]),
            ("A+/BA==", &[0x03, 0xef, 0xc1]),
            ("A-_BA==", &[0x03, 0xef, 0xc1]),
            ("中", &[]),
            ("AQIDéBA==", &[1, 2, 3, 4]),
        ];
        for (input, expected) in cases {
            assert_eq!(decode_base64(input), *expected, "input: {input:?}");
        }
    }

    #[test]
    fn generates_unique_32_hex_attachment_ids() {
        let mut ids = std::collections::HashSet::new();
        for _ in 0..1000 {
            let id = new_attachment_id();
            assert_eq!(id.len(), 32, "{id}");
            assert!(
                id.bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
                "{id}"
            );
            assert!(ids.insert(id.clone()), "duplicate id: {id}");
        }
    }

    #[test]
    fn storage_not_configured_error_has_exact_message() {
        assert_eq!(
            ToolImageError::StorageNotConfigured.to_string(),
            "Tool image storage is not configured"
        );
        assert!(std::error::Error::source(&ToolImageError::StorageNotConfigured).is_none());
    }
}
