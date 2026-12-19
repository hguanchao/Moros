use std::collections::HashSet;

use moros_core::events::ImageMediaType;
use moros_core::session::{AttachmentStore, AttachmentStoreError, ImageFileError};
use moros_core::tools::{ToolImageError, ToolImageInput, store_tool_images};

const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const GIF_BASE64: &str = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
const OVERSIZED_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAB9EAAAfR";
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn tool_image(media_type: ImageMediaType, data: &str, width: u32, height: u32) -> ToolImageInput {
    ToolImageInput {
        media_type,
        data: data.to_string(),
        width,
        height,
    }
}

#[tokio::test]
async fn stores_png_as_attachment_and_returns_sniffed_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let store = AttachmentStore::new();
    let input = [tool_image(ImageMediaType::Jpeg, PNG_BASE64, 99, 99)];

    let stored = store_tool_images(&input, Some(&store), Some(&session))
        .await
        .unwrap();

    assert_eq!(stored.len(), 1);
    let image = &stored[0];
    assert_eq!(image.media_type, ImageMediaType::Png);
    assert_eq!(image.width, 1);
    assert_eq!(image.height, 1);
    assert_eq!(image.bytes, 70);
    assert!(image.source_url.is_none());
    assert_eq!(image.attachment_id.len(), 32);
    assert!(
        image
            .attachment_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );

    let bytes = store.get(&session, &image.attachment_id).await.unwrap();
    assert_eq!(bytes.len(), 70);
    assert!(bytes.starts_with(&PNG_SIGNATURE));

    let json = serde_json::to_value(image).unwrap();
    assert_eq!(json["mediaType"], "image/png");
    assert_eq!(json["width"], 1);
    assert_eq!(json["height"], 1);
    assert_eq!(json["bytes"], 70);
    assert!(json.get("sourceUrl").is_none());
    assert!(!serde_json::to_string(&stored).unwrap().contains(PNG_BASE64));
}

#[tokio::test]
async fn stores_multiple_images_in_order_with_distinct_ids() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let store = AttachmentStore::new();
    let input = [
        tool_image(ImageMediaType::Png, PNG_BASE64, 1, 1),
        tool_image(ImageMediaType::Gif, GIF_BASE64, 1, 1),
        tool_image(ImageMediaType::Png, PNG_BASE64, 1, 1),
    ];

    let stored = store_tool_images(&input, Some(&store), Some(&session))
        .await
        .unwrap();

    let media_types: Vec<_> = stored.iter().map(|image| image.media_type).collect();
    assert_eq!(
        media_types,
        vec![
            ImageMediaType::Png,
            ImageMediaType::Gif,
            ImageMediaType::Png
        ]
    );
    assert_eq!(
        stored.iter().map(|image| image.bytes).collect::<Vec<_>>(),
        vec![70, 34, 70]
    );
    let ids: HashSet<_> = stored
        .iter()
        .map(|image| image.attachment_id.clone())
        .collect();
    assert_eq!(ids.len(), 3);
    for image in &stored {
        let bytes = store.get(&session, &image.attachment_id).await.unwrap();
        assert_eq!(bytes.len(), image.bytes as usize);
    }
}

#[tokio::test]
async fn empty_images_returns_empty_even_without_storage() {
    let stored = store_tool_images(&[], None, None).await.unwrap();
    assert!(stored.is_empty());
}

#[tokio::test]
async fn requires_attachments_and_session_directory_for_non_empty_images() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let store = AttachmentStore::new();
    let input = [tool_image(ImageMediaType::Png, PNG_BASE64, 1, 1)];

    let neither = store_tool_images(&input, None, None).await.unwrap_err();
    let no_directory = store_tool_images(&input, Some(&store), None)
        .await
        .unwrap_err();
    let no_store = store_tool_images(&input, None, Some(&session))
        .await
        .unwrap_err();

    for error in [neither, no_directory, no_store] {
        assert!(matches!(error, ToolImageError::StorageNotConfigured));
        assert_eq!(error.to_string(), "Tool image storage is not configured");
    }
    assert!(!session.exists());
}

#[tokio::test]
async fn rejects_corrupt_and_oversized_images_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let store = AttachmentStore::new();

    let corrupt = store_tool_images(
        &[tool_image(ImageMediaType::Png, "!!!!", 1, 1)],
        Some(&store),
        Some(&session),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        &corrupt,
        ToolImageError::Image(ImageFileError::UnsupportedOrCorrupt)
    ));
    assert_eq!(
        corrupt.to_string(),
        "Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported"
    );
    assert!(!session.exists());

    let oversized = store_tool_images(
        &[tool_image(ImageMediaType::Png, OVERSIZED_PNG_BASE64, 1, 1)],
        Some(&store),
        Some(&session),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        &oversized,
        ToolImageError::Image(ImageFileError::DimensionsTooLarge {
            width: 2001,
            height: 2001
        })
    ));
    assert_eq!(
        oversized.to_string(),
        "Image is 2001x2001; the maximum is 2000x2000. Resize it before attaching."
    );
    assert!(!session.exists());
}

#[tokio::test]
async fn accepts_lenient_base64_with_whitespace_invalid_chars_and_missing_padding() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let store = AttachmentStore::new();
    let unpadded = PNG_BASE64.trim_end_matches('=');
    let noisy = format!("{}\n*{}", &unpadded[..24], &unpadded[24..]);

    let stored = store_tool_images(
        &[tool_image(ImageMediaType::Png, &noisy, 1, 1)],
        Some(&store),
        Some(&session),
    )
    .await
    .unwrap();

    assert_eq!(stored[0].bytes, 70);
    let bytes = store.get(&session, &stored[0].attachment_id).await.unwrap();
    assert_eq!(bytes.len(), 70);
    assert!(bytes.starts_with(&PNG_SIGNATURE));
}

#[tokio::test]
async fn propagates_attachment_storage_errors() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("attachments"), b"not a directory").unwrap();
    let store = AttachmentStore::new();

    let error = store_tool_images(
        &[tool_image(ImageMediaType::Png, PNG_BASE64, 1, 1)],
        Some(&store),
        Some(&session),
    )
    .await
    .unwrap_err();

    assert!(matches!(
        &error,
        ToolImageError::Attachment(AttachmentStoreError::Io(_))
    ));
    assert!(std::error::Error::source(&error).is_some());
}
