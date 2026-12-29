use super::*;
use crate::render::transcript::scroll::line_index_at_row;
use crate::term::text::strip_ansi;

fn plain_turn(prompt: &str, answers: &[&str]) -> TranscriptTurn {
    TranscriptTurn {
        prompt: prompt.to_string(),
        response: answers
            .iter()
            .map(|text| TranscriptLine::Plain((*text).to_string()))
            .collect(),
    }
}

fn plain_rows(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let plain = strip_ansi(line);
            let mut chars: Vec<char> = plain.chars().collect();
            if chars.len() >= 2 {
                chars.truncate(chars.len() - 2);
            }
            chars.into_iter().collect::<String>().trim_end().to_string()
        })
        .collect()
}

#[test]
fn sticky_header_keeps_full_prompt_rows_and_gap_while_scrolling() {
    let turns = vec![plain_turn(
        "line one\nline two\nline three",
        &[
            "answer one",
            "answer two",
            "answer three",
            "answer four",
            "answer five",
            "answer six",
        ],
    )];
    let view = build_transcript_view(40, &turns, None, 0.0);
    assert_eq!(view.prompts[0].height, 5);

    // top=1：5 行提示块整块吸顶（不再压缩成 2 行），随后保留 1 行间隔；
    // 正文从源行 7 开始，回复首行被吸顶区域覆盖。
    let rows = plain_rows(&render_transcript_view(&view, 8, 1, None, None));
    assert!(rows[0].is_empty(), "top padding: {:?}", rows[0]);
    assert!(rows[1].contains("line one"), "line1: {:?}", rows[1]);
    assert!(rows[2].contains("line two"), "line2: {:?}", rows[2]);
    assert!(rows[3].contains("line three"), "line3: {:?}", rows[3]);
    assert!(rows[4].is_empty(), "bottom padding: {:?}", rows[4]);
    assert!(rows[5].is_empty(), "header gap: {:?}", rows[5]);
    assert!(rows[6].contains("answer two"), "response: {:?}", rows[6]);
    assert!(rows[7].contains("answer three"), "response: {:?}", rows[7]);

    // top=3：pinned 头高度保持不变，只是下方正文随滚动上移。
    let rows3 = plain_rows(&render_transcript_view(&view, 8, 3, None, None));
    assert!(rows3[0].is_empty(), "top padding: {:?}", rows3[0]);
    assert!(rows3[1].contains("line one"), "line1: {:?}", rows3[1]);
    assert!(rows3[2].contains("line two"), "line2: {:?}", rows3[2]);
    assert!(rows3[3].contains("line three"), "line3: {:?}", rows3[3]);
    assert!(rows3[4].is_empty(), "bottom padding: {:?}", rows3[4]);
    assert!(rows3[5].is_empty(), "header gap: {:?}", rows3[5]);
    assert!(rows3[6].contains("answer four"), "response: {:?}", rows3[6]);
    assert!(rows3[7].contains("answer five"), "response: {:?}", rows3[7]);
}

#[test]
fn short_two_turn_session_pins_last_prompt_to_top() {
    let turns = vec![
        plain_turn("first prompt", &["first answer"]),
        plain_turn("second prompt", &["second answer"]),
    ];
    let view = build_transcript_view(40, &turns, None, 0.0);
    let rows = plain_rows(&render_transcript_view(&view, 22, usize::MAX, None, None));
    assert!(rows[0].is_empty(), "top padding: {:?}", rows[0]);
    assert!(rows[1].contains("second prompt"), "row1: {:?}", rows[1]);
    assert!(rows[3].is_empty(), "separator: {:?}", rows[3]);
    assert!(rows[4].contains("second answer"), "row4: {:?}", rows[4]);
    assert!(
        !rows.iter().any(|row| row.contains("first prompt")),
        "first prompt should be scrolled above the viewport: {:?}",
        rows
    );
}

#[test]
fn pushed_header_shows_bottom_rows_and_next_prompt_stays_inline() {
    let answers: Vec<String> = (1..=10).map(|i| format!("answer {i}")).collect();
    let refs: Vec<&str> = answers.iter().map(String::as_str).collect();
    let turns = vec![
        plain_turn("first prompt", &refs),
        plain_turn("second prompt", &["second answer 1", "second answer 2"]),
    ];
    let view = build_transcript_view(40, &turns, None, 0.0);
    let second = view.prompts[1].start;
    let top = second - 3;
    let raw = render_transcript_view(&view, 10, top, None, None);
    let rows = plain_rows(&raw);
    assert!(rows[0].contains("first prompt"), "row0: {:?}", rows[0]);
    assert!(rows[1].is_empty(), "clipped bottom padding: {:?}", rows[1]);
    assert!(rows[2].is_empty(), "separator: {:?}", rows[2]);
    assert!(rows[3].is_empty(), "next prompt top padding: {:?}", rows[3]);
    assert!(rows[4].contains("second prompt"), "row4: {:?}", rows[4]);
    assert_eq!(line_index_at_row(&view, 10, top, 1), None);
    assert_eq!(line_index_at_row(&view, 10, top, 4), Some(second));
    assert_eq!(line_index_at_row(&view, 10, top, 5), Some(second + 1));
}

#[test]
fn pushed_header_fades_toward_background_like_grok() {
    let turns = vec![
        plain_turn(
            "line one\nline two\nline three",
            &[
                "answer one",
                "answer two",
                "answer three",
                "answer four",
                "answer five",
                "answer six",
            ],
        ),
        plain_turn("second prompt", &["second answer"]),
    ];
    let view = build_transcript_view(40, &turns, None, 0.0);
    let second = view.prompts[1].start;

    // 顶出 2 行：opacity = 2 / (5 + 1) = 1/3，提示文字与背景都向 #0C0C0C 混色。
    let top = second - 3;
    let raw = render_transcript_view(&view, 8, top, None, None);
    assert!(raw[0].contains("line three"), "row0: {:?}", raw[0]);
    assert!(
        raw[0].contains("\x1b[38;2;85;86;87m"),
        "faded fg: {:?}",
        raw[0]
    );
    assert!(
        raw[0].contains("\x1b[48;2;15;16;18m"),
        "faded bg: {:?}",
        raw[0]
    );
    assert!(
        !raw[0].contains("\x1b[38;2;230;233;237m") && !raw[0].contains("\x1b[48;2;22;25;29m"),
        "original colors must be blended: {:?}",
        raw[0]
    );

    // 顶出 1 行（只剩底部留白）：opacity = 1 / 6，底色几乎融入终端底色。
    let blank_raw = render_transcript_view(&view, 8, second - 2, None, None);
    assert!(
        blank_raw[0].contains("\x1b[48;2;14;14;15m"),
        "faded padding bg: {:?}",
        blank_raw[0]
    );
    assert!(plain_rows(&blank_raw)[0].is_empty());

    // pinned 阶段不淡出，保持原色。
    let pinned_raw = render_transcript_view(&view, 8, 1, None, None);
    assert!(
        pinned_raw[1].contains("line one"),
        "row1: {:?}",
        pinned_raw[1]
    );
    assert!(
        pinned_raw[1].contains("\x1b[38;2;230;233;237m")
            && pinned_raw[1].contains("\x1b[48;2;22;25;29m"),
        "pinned header keeps original colors: {:?}",
        pinned_raw[1]
    );
}

#[test]
fn fade_ansi_line_preserves_non_color_sgr_and_reset() {
    let line = "\x1b[1;38;2;230;233;237;48;2;22;25;29mX\x1b[0m";
    assert_eq!(fade_ansi_line(line, 1.0), line);
    let faded = fade_ansi_line(line, 1.0 / 3.0);
    assert_eq!(faded, "\x1b[1;38;2;85;86;87;48;2;15;16;18mX\x1b[0m");
}

#[test]
fn streaming_markdown_renders_like_final_across_frames() {
    let build = |text: &str, streaming: bool| {
        let turns = vec![TranscriptTurn {
            prompt: "q".to_string(),
            response: vec![TranscriptLine::Markdown(TranscriptMarkdown {
                text: text.to_string(),
                streaming,
            })],
        }];
        build_transcript_view(40, &turns, None, 0.0)
    };
    let first = "# 标题\n\n这是 **粗体** 和 `代码` 的流式内容，用来验证折行元数据在流式期间也生效。\n\n第二";
    let mut streaming_view = build(first, true);
    assert!(
        streaming_view
            .line_meta
            .iter()
            .any(|meta| meta.wrap_group.is_some()),
        "streaming markdown must fill wrap metadata"
    );
    let plain: Vec<String> = streaming_view
        .lines
        .iter()
        .map(|line| strip_ansi(line).trim_end().to_string())
        .collect();
    assert!(
        !plain.iter().any(|line| line.contains("# 标题")),
        "streaming markdown must not show raw heading markers: {plain:?}"
    );
    assert!(plain.iter().any(|line| line.contains("标题")));

    let full = "# 标题\n\n这是 **粗体** 和 `代码` 的流式内容，用来验证折行元数据在流式期间也生效。\n\n第二段继续输出。";
    streaming_view = build(full, true);
    let final_view = build(full, false);
    assert_eq!(streaming_view.lines, final_view.lines);
    assert_eq!(streaming_view.line_meta, final_view.line_meta);
}
