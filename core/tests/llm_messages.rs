use std::error::Error;

use moros_core::llm::{
    CanonicalMessage, CanonicalPart, CanonicalToolCall, ImageMediaType, JsonObject,
    MessageValidationError, UserContent, validate_image_part, validate_messages,
};

fn image(media_type: ImageMediaType, data: &str) -> CanonicalPart {
    CanonicalPart::Image {
        media_type,
        data: data.to_string(),
    }
}

fn user_parts(parts: Vec<CanonicalPart>) -> CanonicalMessage {
    CanonicalMessage::User {
        content: UserContent::Parts(parts),
    }
}

#[test]
fn base64_syntax_matches_strict_regex_contract() {
    let valid = [
        "", "AAAA", "AA==", "AAA=", "QUJDRA==", "+/+/", "AAAAAA==", "AB==", "//==", "aGVsbG8=",
    ];
    for data in valid {
        assert!(
            validate_image_part(&image(ImageMediaType::Png, data)).is_ok(),
            "{data:?} should be valid Base64"
        );
    }

    let invalid = [
        "A", "AA", "AAA", "AAAAA", "A===", "AA=", "AAA==", "AAAA===", "====", "AA=A", "AAA=AAAA",
        "AAAA====", "AA==\n", " AA==", "AA== ", "AA-_", "AA~/", "数据==", "AA\0=",
    ];
    for data in invalid {
        assert_eq!(
            validate_image_part(&image(ImageMediaType::Png, data)),
            Err(MessageValidationError::InvalidBase64),
            "{data:?} should be rejected"
        );
    }
}

#[test]
fn validate_image_part_checks_only_images_and_keeps_error_message() {
    assert!(
        validate_image_part(&CanonicalPart::Text {
            text: "not base64!!!".to_string(),
        })
        .is_ok()
    );

    for media_type in [
        ImageMediaType::Png,
        ImageMediaType::Jpeg,
        ImageMediaType::Webp,
        ImageMediaType::Gif,
    ] {
        assert!(validate_image_part(&image(media_type, "AAAA")).is_ok());
        assert_eq!(
            validate_image_part(&image(media_type, "invalid!")),
            Err(MessageValidationError::InvalidBase64)
        );
    }

    let error = MessageValidationError::InvalidBase64;
    assert_eq!(error.to_string(), "Image data must be valid Base64");
    let boxed: Box<dyn Error> = Box::new(error.clone());
    assert_eq!(boxed.to_string(), "Image data must be valid Base64");
    assert_eq!(error.clone(), MessageValidationError::InvalidBase64);
}

#[test]
fn validate_messages_skips_non_user_and_text_content() {
    let arguments: JsonObject = JsonObject::new();
    let messages = vec![
        CanonicalMessage::System {
            content: "not base64!!!".to_string(),
        },
        CanonicalMessage::User {
            content: UserContent::Text("not base64!!!".to_string()),
        },
        CanonicalMessage::Assistant {
            content: "not base64!!!".to_string(),
            tool_calls: Some(vec![CanonicalToolCall {
                id: "call_1".to_string(),
                name: "read".to_string(),
                arguments,
                item_id: None,
            }]),
        },
        CanonicalMessage::Tool {
            tool_call_id: "call_1".to_string(),
            content: "not base64!!!".to_string(),
            is_error: Some(true),
        },
    ];

    assert_eq!(validate_messages(&messages), Ok(()));
}

#[test]
fn validate_messages_checks_user_part_images_in_order() {
    let messages = vec![
        user_parts(vec![]),
        user_parts(vec![
            CanonicalPart::Text {
                text: "look".to_string(),
            },
            image(ImageMediaType::Jpeg, "QUJDRA=="),
        ]),
    ];
    assert_eq!(validate_messages(&messages), Ok(()));

    let with_bad_image = vec![
        user_parts(vec![image(ImageMediaType::Png, "AAAA")]),
        CanonicalMessage::System {
            content: "system".to_string(),
        },
        user_parts(vec![
            CanonicalPart::Text {
                text: "later".to_string(),
            },
            image(ImageMediaType::Webp, "bad!"),
        ]),
    ];
    assert_eq!(
        validate_messages(&with_bad_image),
        Err(MessageValidationError::InvalidBase64)
    );
}
