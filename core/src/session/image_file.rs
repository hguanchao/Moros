//! 会话图片文件校验与编码（对应原 `session/image-file.ts`）。
//!
//! 只从文件头识别 PNG / JPEG / WebP / GIF 与像素尺寸，并编码为标准 Base64；
//! 不缩放、不转码、不修改原始字节。格式不支持、头部损坏、边长超过 2000 或体积
//! 超过 8 MiB 时返回明确错误，由调用方先处理。

use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio::fs;

use crate::events::ImageMediaType;
use crate::llm::image_limits::{MAX_IMAGE_BYTES, format_image_bytes};
use crate::support::fs_error::is_missing_path;

/// 附件允许的最大像素边长；与模型输入约束一致，超出时要求调用方先缩放。
const MAX_IMAGE_DIMENSION: u32 = 2000;

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// 一张已完成缩放与格式转换、准备附加到会话输入的图片。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionImageInput {
    /// MIME 类型仅允许 PNG、JPEG、WebP 与 GIF。
    pub media_type: ImageMediaType,
    /// 已预处理图片的标准 Base64 内容。
    pub data: String,
    /// 图片像素宽度，最大 2000。
    pub width: u32,
    /// 图片像素高度，最大 2000。
    pub height: u32,
    /// 来源 URL；仅网络图片带此字段，用于事件审计。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

/// `prepare_image_file` 与 `prepare_image_buffer` 的失败类型；文案与原 TS 一致。
#[derive(Debug)]
pub enum ImageFileError {
    /// 目标文件不存在（仅 ENOENT）。
    FileNotFound(String),
    /// 格式不受支持或图片头部损坏。
    UnsupportedOrCorrupt,
    /// 宽或高超过 2000 像素。
    DimensionsTooLarge { width: u32, height: u32 },
    /// 原始字节数超过 8 MiB。
    BytesTooLarge(usize),
    /// 其他文件系统 I/O 错误。
    Io(io::Error),
}

impl fmt::Display for ImageFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileNotFound(path) => write!(formatter, "Image file not found: {path}"),
            Self::UnsupportedOrCorrupt => formatter
                .write_str("Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"),
            Self::DimensionsTooLarge { width, height } => write!(
                formatter,
                "Image is {width}x{height}; the maximum is {MAX_IMAGE_DIMENSION}x{MAX_IMAGE_DIMENSION}. Resize it before attaching."
            ),
            Self::BytesTooLarge(bytes) => write!(
                formatter,
                "Image is {}; the maximum is {}. Recompress or resize it before attaching.",
                format_image_bytes(*bytes),
                format_image_bytes(MAX_IMAGE_BYTES)
            ),
            Self::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ImageFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// 读取并校验本地图片，返回可直接交给会话输入的附件数据。
///
/// 相对路径基于 `project_root` 解析（等价 Node `path.resolve` 的词法归一化）；
/// 文件缺失、格式不支持、边长或体积超限时返回错误。
pub async fn prepare_image_file(
    project_root: &Path,
    path: &Path,
) -> Result<SessionImageInput, ImageFileError> {
    let target = resolve_image_path(project_root, path);
    let bytes = match fs::read(&target).await {
        Ok(bytes) => bytes,
        Err(error) if is_missing_path(&error) => {
            return Err(ImageFileError::FileNotFound(
                target.to_string_lossy().into_owned(),
            ));
        }
        Err(error) => return Err(ImageFileError::Io(error)),
    };
    prepare_image_buffer(&bytes)
}

/// 图片字节校验通过后的元数据；不包含 Base64 数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImageBufferMetadata {
    pub(crate) media_type: ImageMediaType,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// 只校验内存图片字节（格式、边长、体积），不编码 Base64。
pub(crate) fn validate_image_buffer(bytes: &[u8]) -> Result<ImageBufferMetadata, ImageFileError> {
    let sniffed = sniff_image_dimensions(bytes).ok_or(ImageFileError::UnsupportedOrCorrupt)?;
    if sniffed.width > MAX_IMAGE_DIMENSION || sniffed.height > MAX_IMAGE_DIMENSION {
        return Err(ImageFileError::DimensionsTooLarge {
            width: sniffed.width,
            height: sniffed.height,
        });
    }
    // 边长合规不代表体积合规：2000x2000 的高熵 PNG 仍可超过 8 MiB。
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(ImageFileError::BytesTooLarge(bytes.len()));
    }
    Ok(ImageBufferMetadata {
        media_type: sniffed.media_type,
        width: sniffed.width,
        height: sniffed.height,
    })
}

/// 校验内存中的图片字节（粘贴、拖拽），返回标准 Base64 与像素尺寸。
///
/// 与文件入口共用格式、边长和体积规则，不缩放、不转码。
pub fn prepare_image_buffer(bytes: &[u8]) -> Result<SessionImageInput, ImageFileError> {
    let metadata = validate_image_buffer(bytes)?;
    Ok(SessionImageInput {
        media_type: metadata.media_type,
        data: encode_base64(bytes),
        width: metadata.width,
        height: metadata.height,
        source_url: None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SniffedImage {
    media_type: ImageMediaType,
    width: u32,
    height: u32,
}

/// 从文件头解析图片格式与像素尺寸，不解码像素数据。
fn sniff_image_dimensions(bytes: &[u8]) -> Option<SniffedImage> {
    const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.starts_with(&PNG_SIGNATURE) {
        if bytes.len() < 24 {
            return None;
        }
        return Some(SniffedImage {
            media_type: ImageMediaType::Png,
            width: read_u32_be(bytes, 16),
            height: read_u32_be(bytes, 20),
        });
    }
    if bytes.starts_with(b"GIF8") {
        if bytes.len() < 10 {
            return None;
        }
        return Some(SniffedImage {
            media_type: ImageMediaType::Gif,
            width: u32::from(read_u16_le(bytes, 6)),
            height: u32::from(read_u16_le(bytes, 8)),
        });
    }
    if matches!(bytes, [0xff, 0xd8, ..]) {
        return sniff_jpeg(bytes);
    }
    if bytes.starts_with(b"RIFF")
        && bytes
            .get(8..12)
            .is_some_and(|format| format == b"WEBP".as_slice())
    {
        return sniff_webp(bytes);
    }
    None
}

/// 扫描 JPEG 段序列，从 SOF 段读取尺寸；遇到损坏结构即放弃。
fn sniff_jpeg(bytes: &[u8]) -> Option<SniffedImage> {
    let length = bytes.len();
    let mut offset = 2_usize;
    while offset.checked_add(4).is_some_and(|end| end <= length) {
        if bytes[offset] != 0xff {
            return None;
        }
        let marker = bytes[offset + 1];
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            offset += 2;
            continue;
        }
        if marker == 0xd8 || marker == 0xd9 {
            return None;
        }
        let segment_length = usize::from(read_u16_be(bytes, offset + 2));
        if segment_length < 2 {
            return None;
        }
        let is_sof = (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if is_sof {
            if length - offset < 9 {
                return None;
            }
            return Some(SniffedImage {
                media_type: ImageMediaType::Jpeg,
                width: u32::from(read_u16_be(bytes, offset + 7)),
                height: u32::from(read_u16_be(bytes, offset + 5)),
            });
        }
        offset = offset.saturating_add(2 + segment_length);
    }
    None
}

/// 按 WebP 三种子格式（VP8X / VP8 / VP8L）解析画布尺寸。
fn sniff_webp(bytes: &[u8]) -> Option<SniffedImage> {
    if bytes.len() < 30 {
        return None;
    }
    let format = &bytes[12..16];
    if format == b"VP8X".as_slice() {
        // 画布尺寸为 24 位小端「宽-1 / 高-1」，位于标志位之后。
        let width = read_u24_le(bytes, 24) + 1;
        let height = read_u24_le(bytes, 27) + 1;
        return Some(SniffedImage {
            media_type: ImageMediaType::Webp,
            width,
            height,
        });
    }
    if format == b"VP8 ".as_slice() {
        // 有损帧：3 字节帧标签 + 固定同步码 9D 01 2A，随后为 14 位宽高。
        if bytes[23] != 0x9d || bytes[24] != 0x01 || bytes[25] != 0x2a {
            return None;
        }
        return Some(SniffedImage {
            media_type: ImageMediaType::Webp,
            width: u32::from(read_u16_le(bytes, 26) & 0x3fff),
            height: u32::from(read_u16_le(bytes, 28) & 0x3fff),
        });
    }
    if format == b"VP8L".as_slice() {
        if bytes[20] != 0x2f {
            return None;
        }
        let bits = read_u32_le(bytes, 21);
        return Some(SniffedImage {
            media_type: ImageMediaType::Webp,
            width: (bits & 0x3fff) + 1,
            height: ((bits >> 14) & 0x3fff) + 1,
        });
    }
    None
}

fn read_u16_be(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32_be(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u24_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from(bytes[offset])
        | (u32::from(bytes[offset + 1]) << 8)
        | (u32::from(bytes[offset + 2]) << 16)
}

/// 标准 Base64 编码（无换行、带 `=` padding），与 Node `Buffer.toString("base64")` 一致。
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for chunk in chunks {
        let triple = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        push_base64_chars(&mut encoded, triple, 4);
    }
    match remainder {
        [first] => {
            let triple = u32::from(*first) << 16;
            push_base64_chars(&mut encoded, triple, 2);
            encoded.push_str("==");
        }
        [first, second] => {
            let triple = (u32::from(*first) << 16) | (u32::from(*second) << 8);
            push_base64_chars(&mut encoded, triple, 3);
            encoded.push('=');
        }
        _ => {}
    }
    encoded
}

fn push_base64_chars(encoded: &mut String, value: u32, count: usize) {
    for index in 0..count {
        let shift = 18 - index * 6;
        encoded.push(char::from(
            BASE64_ALPHABET[((value >> shift) & 0x3f) as usize],
        ));
    }
}

/// 等价 Node `path.resolve(project_root, path)` 的词法路径解析（不解析符号链接）。
fn resolve_image_path(project_root: &Path, path: &Path) -> PathBuf {
    let combined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_root.join(path)
    };
    let absolute = if combined.is_absolute() {
        combined
    } else {
        match std::env::current_dir() {
            Ok(current_dir) => current_dir.join(combined),
            Err(_) => combined,
        }
    };
    normalize_path(&absolute)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    if normalized.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        normalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0_u8; 24];
        bytes[..8].copy_from_slice(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
        bytes[8..12].copy_from_slice(&13_u32.to_be_bytes());
        bytes[12..16].copy_from_slice(b"IHDR");
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        bytes
    }

    fn gif_header(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes
    }

    fn jpeg_header(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0x01, 0xff, 0xd0]; // SOI + TEM + RST0
        bytes.extend_from_slice(&[0xff, 0xe0, 0x00, 0x02]); // APP0：length=2，跳过 4 字节
        bytes.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 0x08]); // SOF0 + 精度
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes
    }

    fn riff_webp(format: &[u8; 4]) -> Vec<u8> {
        let mut bytes = vec![0_u8; 30];
        bytes[..4].copy_from_slice(b"RIFF");
        bytes[8..12].copy_from_slice(b"WEBP");
        bytes[12..16].copy_from_slice(format);
        bytes
    }

    fn webp_vp8x(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = riff_webp(b"VP8X");
        bytes[24..27].copy_from_slice(&(width - 1).to_le_bytes()[..3]);
        bytes[27..30].copy_from_slice(&(height - 1).to_le_bytes()[..3]);
        bytes
    }

    fn webp_vp8(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = riff_webp(b"VP8 ");
        bytes[23..26].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        bytes[26..28].copy_from_slice(&(0xc000 | width).to_le_bytes());
        bytes[28..30].copy_from_slice(&(0x8000 | height).to_le_bytes());
        bytes
    }

    fn webp_vp8l(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = riff_webp(b"VP8L");
        bytes[20] = 0x2f;
        let bits = (width - 1) | ((height - 1) << 14);
        bytes[21..25].copy_from_slice(&bits.to_le_bytes());
        bytes
    }

    #[test]
    fn encode_base64_matches_standard_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(&[0x00, 0xff, 0xfe, 0x80]), "AP/+gA==");
        assert_eq!(encode_base64(&[0xfb, 0xff, 0xbf]), "+/+/");
    }

    #[test]
    fn sniffs_supported_formats_and_dimensions() {
        let png = sniff_image_dimensions(&png_header(1200, 800)).unwrap();
        assert_eq!(
            png,
            SniffedImage {
                media_type: ImageMediaType::Png,
                width: 1200,
                height: 800,
            }
        );
        assert_eq!(png_header(0, 0).len(), 24);
        let gif = sniff_image_dimensions(&gif_header(640, 480)).unwrap();
        assert_eq!(
            gif,
            SniffedImage {
                media_type: ImageMediaType::Gif,
                width: 640,
                height: 480,
            }
        );
        let jpeg = sniff_image_dimensions(&jpeg_header(640, 480)).unwrap();
        assert_eq!(jpeg.media_type, ImageMediaType::Jpeg);
        assert_eq!((jpeg.width, jpeg.height), (640, 480));

        let vp8x = sniff_image_dimensions(&webp_vp8x(1200, 800)).unwrap();
        assert_eq!(vp8x.media_type, ImageMediaType::Webp);
        assert_eq!((vp8x.width, vp8x.height), (1200, 800));
        let vp8 = sniff_image_dimensions(&webp_vp8(640, 480)).unwrap();
        assert_eq!(vp8.media_type, ImageMediaType::Webp);
        assert_eq!((vp8.width, vp8.height), (640, 480));
        let vp8l = sniff_image_dimensions(&webp_vp8l(300, 200)).unwrap();
        assert_eq!(vp8l.media_type, ImageMediaType::Webp);
        assert_eq!((vp8l.width, vp8l.height), (300, 200));
    }

    #[test]
    fn rejects_unsupported_and_corrupt_headers() {
        assert_eq!(sniff_image_dimensions(b""), None);
        assert_eq!(sniff_image_dimensions(b"not an image"), None);
        assert_eq!(sniff_image_dimensions(&png_header(1, 1)[..23]), None);
        assert_eq!(sniff_image_dimensions(&gif_header(1, 1)[..9]), None);
        assert_eq!(sniff_image_dimensions(&[0xff, 0xd8]), None);
        assert_eq!(
            sniff_image_dimensions(&[0xff, 0xd8, 0x00, 0xff, 0xff, 0xff]),
            None
        );
        assert_eq!(
            sniff_image_dimensions(&[0xff, 0xd8, 0xff, 0xd9, 0x00, 0x00]),
            None
        );
        assert_eq!(
            sniff_image_dimensions(&[0xff, 0xd8, 0xff, 0xd8, 0x00, 0x00]),
            None
        );
        assert_eq!(
            sniff_image_dimensions(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01, 0x00, 0x00]),
            None
        );
        assert_eq!(
            sniff_image_dimensions(&[0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x02]),
            None
        );

        assert_eq!(sniff_image_dimensions(&webp_vp8x(1, 1)[..29]), None);
        assert_eq!(sniff_image_dimensions(&riff_webp(b"AV01")), None);
        let mut bad_vp8 = webp_vp8(10, 10);
        bad_vp8[23] = 0;
        assert_eq!(sniff_image_dimensions(&bad_vp8), None);
        let mut bad_vp8l = webp_vp8l(10, 10);
        bad_vp8l[20] = 0;
        assert_eq!(sniff_image_dimensions(&bad_vp8l), None);
    }

    #[test]
    fn prepare_image_buffer_enforces_limits_in_order() {
        let input = prepare_image_buffer(&png_header(10, 20)).unwrap();
        assert_eq!(input.media_type, ImageMediaType::Png);
        assert_eq!((input.width, input.height), (10, 20));
        assert_eq!(input.source_url, None);
        assert_eq!(input.data, encode_base64(&png_header(10, 20)));

        let error = prepare_image_buffer(&png_header(2001, 100)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Image is 2001x100; the maximum is 2000x2000. Resize it before attaching."
        );
        let error = prepare_image_buffer(&png_header(100, 2001)).unwrap_err();
        assert!(matches!(
            error,
            ImageFileError::DimensionsTooLarge {
                width: 100,
                height: 2001
            }
        ));

        let mut large = png_header(1, 1);
        large.resize(MAX_IMAGE_BYTES + 1, 0);
        let error = prepare_image_buffer(&large).unwrap_err();
        assert!(
            matches!(error, ImageFileError::BytesTooLarge(bytes) if bytes == MAX_IMAGE_BYTES + 1)
        );
        assert_eq!(
            error.to_string(),
            "Image is 8.0 MB; the maximum is 8.0 MB. Recompress or resize it before attaching."
        );

        // 头部损坏先于体积错误；边长超限先于体积错误。
        assert!(matches!(
            prepare_image_buffer(&vec![0_u8; MAX_IMAGE_BYTES + 1]),
            Err(ImageFileError::UnsupportedOrCorrupt)
        ));
        let mut too_wide = png_header(2001, 1);
        too_wide.resize(MAX_IMAGE_BYTES + 1, 0);
        assert!(matches!(
            prepare_image_buffer(&too_wide),
            Err(ImageFileError::DimensionsTooLarge { .. })
        ));
    }

    #[test]
    fn normalizes_paths_lexically() {
        assert_eq!(
            normalize_path(Path::new("a/./b/../c")),
            PathBuf::from("a/c")
        );
        assert_eq!(
            normalize_path(&Path::new("a").join("..").join("..")),
            PathBuf::from(".")
        );
    }
}
