//! 消息图片数据校验。
//!
//! 对应原 `llm/messages.ts`：只对用户消息部件中的图片校验标准 Base64 语法。
//! 支持的四种图片 MIME 已由 [`crate::events::ImageMediaType`] 在类型边界保证。

use std::fmt;

use super::types::{CanonicalMessage, CanonicalPart, UserContent};

/// 消息校验失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageValidationError {
    /// 图片数据不是合法的标准 Base64 字符串。
    InvalidBase64,
}

impl fmt::Display for MessageValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBase64 => formatter.write_str("Image data must be valid Base64"),
        }
    }
}

impl std::error::Error for MessageValidationError {}

/// 校验单个规范部件；文本部件直接通过，图片部件校验 Base64 数据。
pub fn validate_image_part(part: &CanonicalPart) -> Result<(), MessageValidationError> {
    if let CanonicalPart::Image { data, .. } = part
        && !is_valid_base64(data)
    {
        return Err(MessageValidationError::InvalidBase64);
    }
    Ok(())
}

/// 校验消息列表；只检查用户消息内容数组中的部件，其余消息和纯文本直接跳过。
pub fn validate_messages(messages: &[CanonicalMessage]) -> Result<(), MessageValidationError> {
    for message in messages {
        let CanonicalMessage::User {
            content: UserContent::Parts(parts),
        } = message
        else {
            continue;
        };
        for part in parts {
            validate_image_part(part)?;
        }
    }
    Ok(())
}

/// 与 `^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$` 等价。
fn is_valid_base64(data: &str) -> bool {
    let bytes = data.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return false;
    }
    if bytes.is_empty() {
        return true;
    }

    let last = bytes.len() - 4;
    if !bytes[..last].iter().copied().all(is_base64_char) {
        return false;
    }

    let (a, b, c, d) = (
        bytes[last],
        bytes[last + 1],
        bytes[last + 2],
        bytes[last + 3],
    );
    if !is_base64_char(a) || !is_base64_char(b) {
        return false;
    }
    match (c, d) {
        (b'=', b'=') => true,
        (c, b'=') => is_base64_char(c),
        (c, d) => is_base64_char(c) && is_base64_char(d),
    }
}

fn is_base64_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/')
}
