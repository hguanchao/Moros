//! `image_budget` 单元行为：移植 TS `image-budget.test.ts`。

use moros_core::agent_loop::{ImageBudget, apply_image_budget, plan_image_retention};
use moros_core::llm::{CanonicalMessage, CanonicalPart, ImageMediaType, UserContent};

fn data_with_bytes(bytes: usize) -> String {
    let full = bytes / 3;
    let rem = bytes % 3;
    let mut data = "A".repeat(full * 4);
    match rem {
        1 => data.push_str("AA=="),
        2 => data.push_str("AAA="),
        _ => {}
    }
    data
}

fn image(bytes: usize) -> CanonicalPart {
    CanonicalPart::Image {
        media_type: ImageMediaType::Png,
        data: data_with_bytes(bytes),
    }
}

fn user_message(parts: Vec<CanonicalPart>) -> CanonicalMessage {
    CanonicalMessage::User {
        content: UserContent::Parts(parts),
    }
}

fn placeholders(message: &CanonicalMessage) -> Vec<&str> {
    let CanonicalMessage::User {
        content: UserContent::Parts(parts),
    } = message
    else {
        return Vec::new();
    };
    parts
        .iter()
        .filter_map(|part| match part {
            CanonicalPart::Text { text } if text.starts_with("[image omitted") => {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect()
}

fn budget(max_bytes: usize, max_images: usize) -> ImageBudget {
    ImageBudget {
        max_bytes: Some(max_bytes),
        max_images: Some(max_images),
    }
}

#[test]
fn within_budget_keeps_all_images() {
    let messages = vec![user_message(vec![image(4)]), user_message(vec![image(4)])];
    let result = apply_image_budget(&messages, budget(100, 8));
    assert!(placeholders(&result[0]).is_empty());
    assert!(placeholders(&result[1]).is_empty());
}

#[test]
fn over_byte_budget_replaces_oldest_first() {
    let messages = vec![
        user_message(vec![image(8)]),
        user_message(vec![image(8)]),
        user_message(vec![image(8)]),
    ];
    let result = apply_image_budget(&messages, budget(20, 8));
    assert_eq!(placeholders(&result[0]).len(), 1);
    assert!(placeholders(&result[1]).is_empty());
    assert!(placeholders(&result[2]).is_empty());
}

#[test]
fn over_image_count_budget_keeps_newest() {
    let messages = vec![
        user_message(vec![image(1)]),
        user_message(vec![image(1)]),
        user_message(vec![image(1)]),
    ];
    let result = apply_image_budget(&messages, budget(100, 2));
    assert_eq!(placeholders(&result[0]).len(), 1);
    assert!(placeholders(&result[1]).is_empty());
    assert!(placeholders(&result[2]).is_empty());
}

#[test]
fn newest_image_is_always_kept_even_when_oversized() {
    let messages = vec![
        user_message(vec![image(4)]),
        user_message(vec![image(1000)]),
    ];
    let result = apply_image_budget(&messages, budget(10, 8));
    assert_eq!(placeholders(&result[0]).len(), 1);
    assert!(placeholders(&result[1]).is_empty());
}

#[test]
fn once_full_older_smaller_images_do_not_fill_gap() {
    let messages = vec![
        user_message(vec![image(2)]),
        user_message(vec![image(100)]),
        user_message(vec![image(4)]),
    ];
    let result = apply_image_budget(&messages, budget(10, 8));
    assert_eq!(placeholders(&result[0]).len(), 1);
    assert_eq!(placeholders(&result[1]).len(), 1);
    assert!(placeholders(&result[2]).is_empty());
}

#[test]
fn multiple_images_in_one_message_keep_original_order() {
    let messages = vec![user_message(vec![image(8), image(8)])];
    let result = apply_image_budget(&messages, budget(12, 8));
    let CanonicalMessage::User {
        content: UserContent::Parts(parts),
    } = &result[0]
    else {
        panic!("expected multimodal user message");
    };
    assert!(matches!(parts[0], CanonicalPart::Text { .. }));
    assert!(matches!(parts[1], CanonicalPart::Image { .. }));
}

#[test]
fn text_only_messages_are_untouched() {
    let messages = vec![
        CanonicalMessage::System {
            content: "sys".to_owned(),
        },
        CanonicalMessage::User {
            content: UserContent::Text("hello".to_owned()),
        },
        CanonicalMessage::Assistant {
            content: "ok".to_owned(),
            tool_calls: None,
        },
    ];
    assert_eq!(
        apply_image_budget(&messages, budget(0, 0)),
        messages.to_vec()
    );
}

#[test]
fn retention_plan_keeps_newest_and_respects_byte_budget() {
    assert_eq!(
        plan_image_retention(
            &[8, 8, 8],
            ImageBudget {
                max_bytes: Some(20),
                max_images: None
            }
        ),
        vec![false, true, true]
    );
}

#[test]
fn retention_plan_respects_image_count_budget() {
    assert_eq!(
        plan_image_retention(
            &[1, 1, 1],
            ImageBudget {
                max_bytes: None,
                max_images: Some(2)
            }
        ),
        vec![false, true, true]
    );
}

#[test]
fn retention_plan_does_not_backfill_after_gap() {
    assert_eq!(
        plan_image_retention(
            &[2, 100, 4],
            ImageBudget {
                max_bytes: Some(10),
                max_images: None
            }
        ),
        vec![false, false, true]
    );
}

#[test]
fn retention_plan_empty_input_returns_empty() {
    assert!(plan_image_retention(&[], ImageBudget::default()).is_empty());
}
