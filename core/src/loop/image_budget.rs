//! 历史图片的保留预算：优先保留最新图片，超限后旧图全部替换为稳定占位。
//!
//! 对应原 `loop/image-budget.ts`。保留决策只依赖每张图的元数据字节数，
//! 让重放可以在读取附件之前就决定哪些图值得解码。

use crate::llm::{
    CanonicalMessage, CanonicalPart, MAX_IMAGE_BYTES_PER_REQUEST, MAX_IMAGES_PER_REQUEST,
    UserContent, image_byte_length, image_omitted_placeholder,
};

/// 一次历史重放允许保留的图片预算；未设置时沿用全局请求上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageBudget {
    pub max_bytes: Option<usize>,
    pub max_images: Option<usize>,
}

/// 逆序扫描图片；第一张恒保留，一旦超限后续旧图不再保留。
struct RetentionScan {
    budget: ImageBudget,
    images: usize,
    bytes: usize,
    full: bool,
}

impl RetentionScan {
    fn new(budget: ImageBudget) -> Self {
        Self {
            budget,
            images: 0,
            bytes: 0,
            full: false,
        }
    }

    fn keep(&mut self, size: usize) -> bool {
        if self.images == 0 {
            self.images = 1;
            self.bytes = size;
            return true;
        }
        let max_images = self.budget.max_images.unwrap_or(MAX_IMAGES_PER_REQUEST);
        let max_bytes = self.budget.max_bytes.unwrap_or(MAX_IMAGE_BYTES_PER_REQUEST);
        if !self.full && self.images < max_images && self.bytes.saturating_add(size) <= max_bytes {
            self.images += 1;
            self.bytes += size;
            true
        } else {
            self.full = true;
            false
        }
    }
}

/// 按最近优先策略计算每张图片是否保留；`sizes` 按事件流先后排列。
pub fn plan_image_retention(sizes: &[usize], budget: ImageBudget) -> Vec<bool> {
    let mut keep = vec![false; sizes.len()];
    let mut scan = RetentionScan::new(budget);
    for index in (0..sizes.len()).rev() {
        keep[index] = scan.keep(sizes[index]);
    }
    keep
}

/// 裁剪消息列表中的历史图片；没有图片被替换时直接复制原消息。
pub fn apply_image_budget(
    messages: &[CanonicalMessage],
    budget: ImageBudget,
) -> Vec<CanonicalMessage> {
    let mut out = messages.to_vec();
    let mut scan = RetentionScan::new(budget);
    for message in out.iter_mut().rev() {
        let CanonicalMessage::User {
            content: UserContent::Parts(parts),
        } = message
        else {
            continue;
        };
        for part in parts.iter_mut().rev() {
            let CanonicalPart::Image { media_type, data } = part else {
                continue;
            };
            let bytes = image_byte_length(data);
            if scan.keep(bytes) {
                continue;
            }
            let placeholder = image_omitted_placeholder(*media_type, bytes);
            *part = CanonicalPart::Text { text: placeholder };
        }
    }
    out
}
