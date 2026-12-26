//! 图片附件预览与短时缓存；对应旧 Electron `#rememberImage` / `#prunePreparedImages`。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use moros_core::config::UiLanguage;
use moros_core::events::ImageMediaType;
use moros_core::llm::image_byte_length;
use moros_core::session::SessionImageInput;
use serde::{Deserialize, Serialize};

/// 与 Electron `MAX_PREPARED_IMAGES` 对齐。
pub const MAX_PREPARED_IMAGES: usize = 32;

/// 与 Electron `PREPARED_IMAGE_TTL_MS` 对齐。
pub const PREPARED_IMAGE_TTL: Duration = Duration::from_secs(30 * 60);

/// 渲染层展示与后续 `chatSend` 引用所需的图片预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedImage {
    pub id: String,
    pub media_type: ImageMediaType,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub data_url: String,
}

struct PreparedImageEntry {
    image: SessionImageInput,
    created_at: Instant,
    seq: u64,
}

/// 已完成预处理、等待发送时可被 `imageIds` 引用的图片缓存。
#[derive(Default)]
pub struct PreparedImageStore {
    entries: HashMap<String, PreparedImageEntry>,
    next_seq: u64,
}

impl PreparedImageStore {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            next_seq: 0,
        }
    }

    /// 生成预览并缓存图片；先清理过期项，超过容量时淘汰最旧的条目。
    pub fn remember(&mut self, image: SessionImageInput) -> PreparedImage {
        let now = Instant::now();
        self.prune(now);
        if self.entries.len() >= MAX_PREPARED_IMAGES
            && let Some(oldest_id) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| (entry.created_at, entry.seq))
                .map(|(id, _)| id.clone())
        {
            self.entries.remove(&oldest_id);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let media_type = image.media_type;
        let width = image.width;
        let height = image.height;
        let bytes = image_byte_length(&image.data);
        let data_url = format!("data:{};base64,{}", media_type_mime(media_type), image.data);
        self.next_seq += 1;
        self.entries.insert(
            id.clone(),
            PreparedImageEntry {
                image,
                created_at: now,
                seq: self.next_seq,
            },
        );
        PreparedImage {
            id,
            media_type,
            width,
            height,
            bytes,
            data_url,
        }
    }

    /// 取出并移除指定图片（供后续发送消息按 `imageIds` 解析）；过期或不存在返回 `None`。
    pub fn take(&mut self, id: &str) -> Option<SessionImageInput> {
        self.prune(Instant::now());
        self.entries.remove(id).map(|entry| entry.image)
    }

    /// 预检图片仍可用并返回副本，不消费；用于替换消息被拒绝时保留草稿图片。
    pub fn peek(&mut self, id: &str) -> Option<SessionImageInput> {
        self.prune(Instant::now());
        self.entries.get(id).map(|entry| entry.image.clone())
    }

    /// 把未提交的图片以原 id 放回缓存，使前端草稿中的 imageIds 继续可用。
    pub fn restore(&mut self, id: String, image: SessionImageInput) {
        let now = Instant::now();
        self.prune(now);
        self.next_seq += 1;
        self.entries.insert(
            id,
            PreparedImageEntry {
                image,
                created_at: now,
                seq: self.next_seq,
            },
        );
    }

    fn prune(&mut self, now: Instant) {
        if let Some(cutoff) = now.checked_sub(PREPARED_IMAGE_TTL) {
            self.entries.retain(|_, entry| entry.created_at >= cutoff);
        }
    }
}

/// 与 Electron `#english()` 对齐的对话框标题：`en` 英文、`zh-CN` 中文、`auto` 跟随系统 locale。
pub fn dialog_title_for(language: UiLanguage, system_prefers_chinese: bool) -> &'static str {
    match language {
        UiLanguage::En => "Attach image",
        UiLanguage::ZhCn => "附加图片",
        UiLanguage::Auto if system_prefers_chinese => "附加图片",
        UiLanguage::Auto => "Attach image",
    }
}

pub fn system_prefers_chinese() -> bool {
    sys_locale::get_locale().is_some_and(|locale| locale.to_ascii_lowercase().starts_with("zh"))
}

pub(crate) fn media_type_mime(media_type: ImageMediaType) -> &'static str {
    match media_type {
        ImageMediaType::Png => "image/png",
        ImageMediaType::Jpeg => "image/jpeg",
        ImageMediaType::Webp => "image/webp",
        ImageMediaType::Gif => "image/gif",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_image() -> SessionImageInput {
        SessionImageInput {
            media_type: ImageMediaType::Png,
            data: "AA==".to_owned(),
            width: 10,
            height: 20,
            source_url: None,
        }
    }

    #[test]
    fn prepared_image_serializes_contract_fields_without_extras() {
        let preview = PreparedImage {
            id: "image-1".to_owned(),
            media_type: ImageMediaType::Png,
            width: 10,
            height: 20,
            bytes: 1,
            data_url: "data:image/png;base64,AA==".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(preview).unwrap(),
            serde_json::json!({
                "id": "image-1",
                "mediaType": "image/png",
                "width": 10,
                "height": 20,
                "bytes": 1,
                "dataUrl": "data:image/png;base64,AA=="
            })
        );
    }

    #[test]
    fn store_remembers_preview_and_takes_once() {
        let mut store = PreparedImageStore::new();
        let image = sample_image();
        let preview = store.remember(image.clone());

        assert!(!preview.id.is_empty());
        assert_eq!(preview.media_type, ImageMediaType::Png);
        assert_eq!(preview.width, 10);
        assert_eq!(preview.height, 20);
        assert_eq!(preview.bytes, 1);
        assert_eq!(preview.data_url, "data:image/png;base64,AA==");
        assert_eq!(store.take(&preview.id), Some(image));
        assert_eq!(store.take(&preview.id), None);
    }

    #[test]
    fn store_evicts_oldest_when_capacity_is_reached() {
        let mut store = PreparedImageStore::new();
        let mut ids = Vec::new();
        for _ in 0..=MAX_PREPARED_IMAGES {
            ids.push(store.remember(sample_image()).id);
        }

        assert_eq!(store.entries.len(), MAX_PREPARED_IMAGES);
        assert!(!store.entries.contains_key(&ids[0]));
        assert!(store.entries.contains_key(&ids[MAX_PREPARED_IMAGES]));
        for id in ids.iter().skip(1) {
            assert!(store.take(id).is_some());
        }
        assert!(store.entries.is_empty());
    }

    #[test]
    fn dialog_title_matches_language_choice() {
        assert_eq!(dialog_title_for(UiLanguage::En, true), "Attach image");
        assert_eq!(dialog_title_for(UiLanguage::ZhCn, false), "附加图片");
        assert_eq!(dialog_title_for(UiLanguage::Auto, true), "附加图片");
        assert_eq!(dialog_title_for(UiLanguage::Auto, false), "Attach image");
    }
}
