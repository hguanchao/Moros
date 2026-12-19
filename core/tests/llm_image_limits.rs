use moros_core::llm::{
    ImageMediaType, MAX_IMAGE_BYTES, MAX_IMAGE_BYTES_PER_REQUEST, MAX_IMAGES_PER_REQUEST,
    format_image_bytes, image_byte_length, image_omitted_placeholder,
};

#[test]
fn image_constants_match_ts_contract() {
    assert_eq!(MAX_IMAGE_BYTES, 8 * 1024 * 1024);
    assert_eq!(MAX_IMAGE_BYTES_PER_REQUEST, 20 * 1024 * 1024);
    assert_eq!(MAX_IMAGES_PER_REQUEST, 8);
}

#[test]
fn image_byte_length_matches_base64_raw_sizes() {
    let cases = [
        ("", 0),
        ("QQ==", 1),
        ("QUI=", 2),
        ("QUJD", 3),
        ("QUJDRA==", 4),
        ("QUJDREU=", 5),
        ("QUJDREVG", 6),
    ];
    for (data, expected) in cases {
        assert_eq!(
            image_byte_length(data),
            expected,
            "unexpected decoded size for {data:?}"
        );
    }
}

#[test]
fn image_byte_length_matches_node_buffer_base64_semantics() {
    // Expected values verified against Node `Buffer.byteLength(data, "base64")`.
    let cases = [
        ("A", 0),
        ("AA", 1),
        ("AAA", 2),
        ("AAAA", 3),
        ("AA==", 1),
        ("AAA=", 2),
        ("AAAA=", 3),
        ("=", 0),
        ("==", 0),
        ("===", 0),
        ("====", 1),
        ("A===", 1),
        ("AA=A", 3),
        ("AA==AA==", 4),
        ("AB CD", 3),
        ("AA\nAA", 3),
        ("AA-AA", 3),
        ("AA_AA", 3),
        ("!!!", 2),
        ("AAA===", 3),
        ("é", 0),
        ("éé", 1),
        ("😀", 1),
        ("😀=", 1),
        ("😀==", 1),
    ];
    for (data, expected) in cases {
        assert_eq!(
            image_byte_length(data),
            expected,
            "unexpected Node parity result for {data:?}"
        );
    }
}

#[test]
fn format_image_bytes_uses_b_kb_mb_thresholds() {
    let cases = [
        (0, "0 B"),
        (1, "1 B"),
        (512, "512 B"),
        (1023, "1023 B"),
        (1024, "1.0 KB"),
        (1048575, "1024.0 KB"),
        (1048576, "1.0 MB"),
        (MAX_IMAGE_BYTES, "8.0 MB"),
        (MAX_IMAGE_BYTES_PER_REQUEST, "20.0 MB"),
    ];
    for (bytes, expected) in cases {
        assert_eq!(
            format_image_bytes(bytes),
            expected,
            "unexpected format for {bytes}"
        );
    }
}

#[test]
fn format_image_bytes_rounds_half_up_like_js_to_fixed() {
    // Expected values verified against Node `Number.prototype.toFixed(1)`.
    let cases = [
        (1025, "1.0 KB"),
        (1075, "1.0 KB"),
        (1076, "1.1 KB"),
        (1280, "1.3 KB"),
        (2304, "2.3 KB"),
        (3328, "3.3 KB"),
        (10240, "10.0 KB"),
        (1179648, "1.1 MB"),
        (1310720, "1.3 MB"),
        (1835008, "1.8 MB"),
    ];
    for (bytes, expected) in cases {
        assert_eq!(
            format_image_bytes(bytes),
            expected,
            "unexpected format for {bytes}"
        );
    }
}

#[test]
fn image_omitted_placeholder_matches_exact_text_for_every_media_type() {
    assert_eq!(
        image_omitted_placeholder(ImageMediaType::Png, 0),
        "[image omitted: image/png, 0 B — dropped to keep the request within the image budget]"
    );
    assert_eq!(
        image_omitted_placeholder(ImageMediaType::Jpeg, 1280),
        "[image omitted: image/jpeg, 1.3 KB — dropped to keep the request within the image budget]"
    );
    assert_eq!(
        image_omitted_placeholder(ImageMediaType::Webp, 1310720),
        "[image omitted: image/webp, 1.3 MB — dropped to keep the request within the image budget]"
    );
    assert_eq!(
        image_omitted_placeholder(ImageMediaType::Gif, MAX_IMAGE_BYTES),
        "[image omitted: image/gif, 8.0 MB — dropped to keep the request within the image budget]"
    );
}

#[test]
fn image_omitted_placeholder_uses_estimated_byte_length_and_stays_stable() {
    // 1280 raw bytes -> 1708 Base64 chars with one trailing '='.
    let data = format!("{}=", "A".repeat(1707));
    assert_eq!(data.len(), 1708);
    let bytes = image_byte_length(&data);
    assert_eq!(bytes, 1280);

    let first = image_omitted_placeholder(ImageMediaType::Png, bytes);
    let second = image_omitted_placeholder(ImageMediaType::Png, bytes);
    assert_eq!(first, second);
    assert_eq!(
        first,
        "[image omitted: image/png, 1.3 KB — dropped to keep the request within the image budget]"
    );
    assert!(first.contains('\u{2014}'));
}
