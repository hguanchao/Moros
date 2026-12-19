//! 图片进入模型请求的体积预算与稳定省略占位。
//!
//! 对应原 `llm/image-limits.ts`：集中给出单张与单次请求两级预算，供输入校验、
//! 会话存储与请求裁剪共用，避免各处散落魔法数字。Base64 在原始字节上膨胀约 4/3
//! 且每轮请求都会重发，这里只做计数与文本格式化，不解码、不分配图片缓冲区。

use super::adapter::shared::image_media_type_mime;
use super::types::ImageMediaType;

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

/// 单张图片的原始字节上限。
pub const MAX_IMAGE_BYTES: usize = 8 * MIB;
/// 一次请求里所有图片的原始字节预算。
pub const MAX_IMAGE_BYTES_PER_REQUEST: usize = 20 * MIB;
/// 一次请求里保留的图片张数上限。
pub const MAX_IMAGES_PER_REQUEST: usize = 8;

/// 按 Base64 字符数还原原始字节数。
///
/// 对齐 Node `Buffer.byteLength(data, "base64")` 的行为：只按 UTF-16 字符数计数，
/// 最多去掉末尾两个 `=` padding，然后 `floor(units * 3 / 4)`；不校验 Base64
/// 字母表，也不分配解码缓冲区。
pub fn image_byte_length(data: &str) -> usize {
    // JS 字符串长度按 UTF-16 code unit 计；ASCII 时直接取字节长度，避免多余遍历。
    let mut units = if data.is_ascii() {
        data.len()
    } else {
        data.encode_utf16().count()
    };
    if units > 0 && data.ends_with('=') {
        units -= 1;
        // 末尾字符必为 ASCII '='（单字节），切片边界安全；再检查倒数第二个 code unit。
        if units > 1 && data[..data.len() - 1].ends_with('=') {
            units -= 1;
        }
    }
    units * 3 / 4
}

/// 人类可读的体积，用于错误信息与省略占位。
///
/// `KB` / `MB` 用整数 tenths 做 half-up 舍入，对齐 JS `Number.prototype.toFixed(1)`
///（Rust `{:.1}` 的 ties-to-even 会把 `1.25` 输出成 `1.2`，与 JS 的 `1.3` 不同）。
pub fn format_image_bytes(bytes: usize) -> String {
    if bytes < KIB {
        return format!("{bytes} B");
    }
    let (divisor, unit) = if bytes < MIB {
        (KIB, "KB")
    } else {
        (MIB, "MB")
    };
    let tenths = ((bytes as u128) * 10 + (divisor as u128) / 2) / divisor as u128;
    format!("{}.{} {unit}", tenths / 10, tenths % 10)
}

/// 被预算挤掉的图片在上下文里的替身。
///
/// 措辞固定、不含时间戳与序号：同一张图在后续每一轮都产生完全相同的文本，提示缓存
/// 的前缀才不会因为占位文案抖动而失效。
pub fn image_omitted_placeholder(media_type: ImageMediaType, bytes: usize) -> String {
    format!(
        "[image omitted: {}, {} — dropped to keep the request within the image budget]",
        image_media_type_mime(media_type),
        format_image_bytes(bytes)
    )
}
