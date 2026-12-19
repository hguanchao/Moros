use std::fs;
use std::path::Path;

use moros_core::events::ImageMediaType;
use moros_core::llm::MAX_IMAGE_BYTES;
use moros_core::session::{
    ImageFileError, SessionImageInput, prepare_image_buffer, prepare_image_file,
};
use serde_json::json;
use tempfile::tempdir;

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
    let mut bytes = b"GIF87a".to_vec();
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes
}

fn jpeg_header(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8];
    bytes.extend_from_slice(&[0xff, 0xe0, 0x00, 0x02]);
    bytes.extend_from_slice(&[0xff, 0xcf, 0x00, 0x11, 0x08]);
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes
}

fn webp_vp8x(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0_u8; 30];
    bytes[..4].copy_from_slice(b"RIFF");
    bytes[8..12].copy_from_slice(b"WEBP");
    bytes[12..16].copy_from_slice(b"VP8X");
    bytes[24..27].copy_from_slice(&(width - 1).to_le_bytes()[..3]);
    bytes[27..30].copy_from_slice(&(height - 1).to_le_bytes()[..3]);
    bytes
}

#[tokio::test]
async fn prepare_image_file_reads_relative_absolute_and_normalized_paths() {
    let root = tempdir().unwrap();
    let bytes = png_header(320, 240);
    let file_path = root.path().join("cat.png");
    fs::write(&file_path, &bytes).unwrap();

    let relative = prepare_image_file(root.path(), Path::new("nested/../cat.png"))
        .await
        .unwrap();
    assert_eq!(relative.media_type, ImageMediaType::Png);
    assert_eq!((relative.width, relative.height), (320, 240));
    assert_eq!(relative.source_url, None);
    assert!(!relative.data.is_empty());

    let other_root = tempdir().unwrap();
    fs::write(other_root.path().join("dog.gif"), gif_header(64, 32)).unwrap();
    let absolute = prepare_image_file(root.path(), &other_root.path().join("dog.gif"))
        .await
        .unwrap();
    assert_eq!(absolute.media_type, ImageMediaType::Gif);
    assert_eq!((absolute.width, absolute.height), (64, 32));

    let serialized = serde_json::to_value(&relative).unwrap();
    assert_eq!(
        serialized,
        json!({
            "mediaType": "image/png",
            "data": relative.data,
            "width": 320,
            "height": 240,
        })
    );
    assert!(serialized.get("sourceUrl").is_none());
}

#[tokio::test]
async fn prepare_image_file_maps_missing_unsupported_and_io_errors() {
    let root = tempdir().unwrap();

    let error = prepare_image_file(root.path(), Path::new("nested/../missing.png"))
        .await
        .unwrap_err();
    let expected_path = root.path().join("missing.png");
    match &error {
        ImageFileError::FileNotFound(path) => {
            assert_eq!(*path, expected_path.to_string_lossy());
        }
        other => panic!("expected FileNotFound, got {other:?}"),
    }
    assert_eq!(
        error.to_string(),
        format!("Image file not found: {}", expected_path.display())
    );

    let error = prepare_image_file(root.path(), Path::new("."))
        .await
        .unwrap_err();
    assert!(matches!(error, ImageFileError::Io(_)));
    assert!(std::error::Error::source(&error).is_some());

    fs::write(root.path().join("note.txt"), "hello").unwrap();
    let error = prepare_image_file(root.path(), Path::new("note.txt"))
        .await
        .unwrap_err();
    assert!(matches!(error, ImageFileError::UnsupportedOrCorrupt));
    assert_eq!(
        error.to_string(),
        "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
    );

    fs::write(root.path().join("big.png"), png_header(2001, 100)).unwrap();
    let error = prepare_image_file(root.path(), Path::new("big.png"))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Image is 2001x100; the maximum is 2000x2000. Resize it before attaching."
    );
}

#[test]
fn prepare_image_buffer_supports_all_four_formats_and_is_typed() {
    let png = prepare_image_buffer(&png_header(12, 34)).unwrap();
    assert_eq!(png.media_type, ImageMediaType::Png);
    assert_eq!((png.width, png.height), (12, 34));

    let jpeg = prepare_image_buffer(&jpeg_header(640, 480)).unwrap();
    assert_eq!(jpeg.media_type, ImageMediaType::Jpeg);
    assert_eq!((jpeg.width, jpeg.height), (640, 480));

    let gif = prepare_image_buffer(&gif_header(64, 32)).unwrap();
    assert_eq!(gif.media_type, ImageMediaType::Gif);
    assert_eq!((gif.width, gif.height), (64, 32));

    let webp = prepare_image_buffer(&webp_vp8x(800, 600)).unwrap();
    assert_eq!(webp.media_type, ImageMediaType::Webp);
    assert_eq!((webp.width, webp.height), (800, 600));

    let with_source = SessionImageInput {
        media_type: ImageMediaType::Jpeg,
        data: "abc".to_string(),
        width: 2,
        height: 3,
        source_url: Some("https://example.com/a.jpg".to_string()),
    };
    assert_eq!(
        serde_json::to_value(&with_source).unwrap(),
        json!({
            "mediaType": "image/jpeg",
            "data": "abc",
            "width": 2,
            "height": 3,
            "sourceUrl": "https://example.com/a.jpg",
        })
    );
    let decoded: SessionImageInput = serde_json::from_value(json!({
        "mediaType": "image/png",
        "data": "",
        "width": 1,
        "height": 1,
    }))
    .unwrap();
    assert_eq!(decoded.source_url, None);
}

#[test]
fn prepare_image_buffer_rejects_oversized_bytes_after_header_and_dimensions() {
    let mut bytes = png_header(1, 1);
    bytes.resize(MAX_IMAGE_BYTES + 1, 0);
    let error = prepare_image_buffer(&bytes).unwrap_err();
    assert!(matches!(
        error,
        ImageFileError::BytesTooLarge(len) if len == MAX_IMAGE_BYTES + 1
    ));
    assert_eq!(
        error.to_string(),
        "Image is 8.0 MB; the maximum is 8.0 MB. Recompress or resize it before attaching."
    );

    assert!(matches!(
        prepare_image_buffer(&[0_u8; 1]),
        Err(ImageFileError::UnsupportedOrCorrupt)
    ));
}
