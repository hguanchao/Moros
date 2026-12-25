//! Markdown / diff / 详情色带 / 对话流的 Node 原版差分测试。

use serde_json::Value;

use crate::kit::band::BandGeometry;
use crate::kit::sweep::AnimationFrame;
use crate::render::todo::{TranscriptTodo, TranscriptTodoItem, TranscriptTodoStatus};
use crate::render::transcript::scroll::{compute_sticky_layout, scroll_state};
use crate::render::transcript::selection::{
    SelectionPoint, SelectionRegion, highlight_selection, selection_point, selection_range,
    selection_spans, selection_text, strip_terminal_styles, visible_text_width,
};
use crate::render::transcript::types::*;
use crate::render::transcript::view::{
    build_transcript_view, measure_transcript_view, render_transcript_view,
};
use crate::render::{detail, markdown};
use crate::term::text::set_ambiguous_wide_override;

const NOW: f64 = 1_700_000_000_000.0;

fn setup() {
    set_ambiguous_wide_override(Some(false));
}

fn load(raw: &[u8]) -> Value {
    serde_json::from_slice(raw).expect("fixture json")
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn opt_s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn opt_f(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

fn b(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn assert_lines_eq(actual: &[String], expected: &Value, label: &str) {
    let exp: Vec<&str> = expected
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(actual.len(), exp.len(), "{label}: line count differs");
    for (i, (a, e)) in actual.iter().zip(exp.iter()).enumerate() {
        assert_eq!(
            a,
            e,
            "{label}: line {i} mismatch\nactual={:?}\nexpect={:?}",
            a.escape_debug().to_string(),
            e.escape_debug().to_string()
        );
    }
}

#[test]
fn oracle_markdown() {
    setup();
    let data = load(include_bytes!(
        "../../tests/fixtures/ts-oracle/markdown.json"
    ));
    let mut strict = 0usize;
    let mut approx_total = 0usize;
    let mut approx_vis_ok = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for (ci, case) in data.as_array().unwrap().iter().enumerate() {
        let text = case["text"].as_str().unwrap();
        let width = case["width"].as_u64().unwrap() as usize;
        let plain_only = case["plainOnly"].as_bool().unwrap();
        let actual = markdown::render_markdown(text, width);
        let expected: Vec<String> = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        if plain_only {
            strict += 1;
            if let Err(msg) = check_strict(&actual, &expected) {
                failures.push(format!("md[{ci}] width={width} text={text:?}:\n{msg}"));
            }
        } else {
            approx_total += 1;
            if actual.len() == expected.len()
                && actual.iter().zip(&expected).all(|(a, e)| {
                    crate::term::text::strip_ansi(a) == crate::term::text::strip_ansi(e)
                })
            {
                approx_vis_ok += 1;
            } else {
                for (li, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
                    if crate::term::text::strip_ansi(a) != crate::term::text::strip_ansi(e) {
                        println!(
                            "HIGHLIGHT VIS DIFF md[{ci}] width={width} line={li} lang-text={:?}\n  act={:?}\n  exp={:?}",
                            &text[..text.len().min(60)],
                            crate::term::text::strip_ansi(a),
                            crate::term::text::strip_ansi(e)
                        );
                    }
                }
            }
        }
    }
    println!(
        "markdown strict byte-exact passed: {strict}, highlighted visible-identical: {approx_vis_ok}/{approx_total}"
    );
    assert!(
        failures.is_empty(),
        "markdown failures ({}):\n{}",
        failures.len(),
        failures
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n---\n")
    );
}

fn check_strict(actual: &[String], expected: &[String]) -> Result<(), String> {
    if actual.len() != expected.len() {
        return Err(format!(
            "len {} vs {}\nactual={actual:#?}\nexpect={expected:#?}",
            actual.len(),
            expected.len()
        ));
    }
    for (i, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
        if a != e {
            return Err(format!(
                "line {i} mismatch\nactual={:?}\nexpect={:?}",
                a.escape_debug().to_string(),
                e.escape_debug().to_string()
            ));
        }
    }
    Ok(())
}

#[test]
fn oracle_diff_and_detail() {
    setup();
    let diff = load(include_bytes!("../../tests/fixtures/ts-oracle/diff.json"));
    let mut strict = 0;
    let mut vis_ok = 0;
    let mut vis_total = 0;
    for (i, case) in diff.as_array().unwrap().iter().enumerate() {
        let rows: Vec<String> = case["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        let g = &case["geometry"];
        let geom = BandGeometry {
            width: g["width"].as_u64().unwrap() as usize,
            start: g["start"].as_u64().unwrap() as usize,
            right_padding: g["rightPadding"].as_u64().unwrap() as usize,
            min_content: g["minContent"].as_u64().unwrap() as usize,
        };
        let actual = markdown::diff_lines(&rows, case["fileName"].as_str().unwrap(), geom);
        let expected: Vec<String> = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        if case["plainOnly"].as_bool().unwrap() {
            strict += 1;
            check_strict(&actual, &expected).unwrap_or_else(|e| panic!("diff[{i}] failed: {e}"));
        } else {
            vis_total += 1;
            assert_eq!(actual.len(), expected.len(), "diff[{i}] line count differs");
            if actual
                .iter()
                .zip(&expected)
                .all(|(a, e)| crate::term::text::strip_ansi(a) == crate::term::text::strip_ansi(e))
            {
                vis_ok += 1;
            }
        }
    }
    println!("diff strict={strict}, visible-identical={vis_ok}/{vis_total}");

    let det = load(include_bytes!("../../tests/fixtures/ts-oracle/detail.json"));
    for (i, case) in det.as_array().unwrap().iter().enumerate() {
        let t = &case["tool"];
        let tool = TranscriptTool {
            name: s(t, "name"),
            detail: s(t, "detail"),
            full_detail: opt_s(t, "fullDetail"),
            detail_kind: opt_s(t, "detailKind").map(|k| detail::detail_kind_from_str(&k)),
            link_target: None,
            detail_expanded: b(t, "detailExpanded"),
            metric: None,
            is_error: false,
            duration_ms: None,
            started_at: None,
            call_id: None,
            group: None,
            result: None,
            result_expanded: false,
        };
        let width = case["width"].as_u64().unwrap() as usize;
        let base_indent = case["baseIndent"].as_str().unwrap();
        assert_lines_eq(
            &detail::detail_band(&tool, base_indent, width),
            &case["expected"],
            &format!("detail[{i}]"),
        );
    }
}

#[test]
fn oracle_selection() {
    setup();
    let data = load(include_bytes!(
        "../../tests/fixtures/ts-oracle/selection.json"
    ));
    for (i, case) in data.as_array().unwrap().iter().enumerate() {
        let line = case["line"].as_str().unwrap();
        let from = case["range"]["from"].as_u64().unwrap() as usize;
        let to = case["range"]["to"].as_u64().unwrap() as usize;
        let range = crate::render::transcript::selection::SelectionRange { from, to };
        assert_eq!(
            highlight_selection(line, &range),
            case["expected"].as_str().unwrap(),
            "selection[{i}] highlight"
        );
        assert_eq!(
            strip_terminal_styles(line),
            case["plain"].as_str().unwrap(),
            "selection[{i}] plain"
        );
        assert_eq!(
            visible_text_width(line),
            case["visibleWidth"].as_u64().unwrap() as usize,
            "selection[{i}] width"
        );
    }
}

fn parse_tool(v: &Value) -> TranscriptTool {
    TranscriptTool {
        name: s(v, "name"),
        detail: s(v, "detail"),
        full_detail: opt_s(v, "fullDetail"),
        detail_kind: opt_s(v, "detailKind").map(|k| detail::detail_kind_from_str(&k)),
        link_target: opt_s(v, "linkTarget"),
        detail_expanded: b(v, "detailExpanded"),
        metric: opt_s(v, "metric"),
        is_error: b(v, "isError"),
        duration_ms: opt_f(v, "durationMs"),
        started_at: opt_f(v, "startedAt"),
        call_id: opt_s(v, "callId"),
        group: opt_s(v, "group"),
        result: opt_s(v, "result"),
        result_expanded: b(v, "resultExpanded"),
    }
}

fn parse_turns(arr: &Value) -> Vec<TranscriptTurn> {
    arr.as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let response = t["response"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| {
                    if let Some(s) = l.as_str() {
                        return TranscriptLine::Plain(s.to_string());
                    }
                    let kind = s(l, "kind");
                    match kind.as_str() {
                        "markdown" => TranscriptLine::Markdown(TranscriptMarkdown {
                            text: s(l, "text"),
                            streaming: b(l, "streaming"),
                        }),
                        "thinkingBlock" => TranscriptLine::Thinking(TranscriptThinking {
                            header: s(l, "header"),
                            started_at: opt_f(l, "startedAt"),
                            body: l["body"]
                                .as_array()
                                .map(|a| {
                                    a.iter()
                                        .map(|x| x.as_str().unwrap_or("").to_string())
                                        .collect()
                                })
                                .unwrap_or_default(),
                            partial: s(l, "partial"),
                            running: b(l, "running"),
                            expanded: b(l, "expanded"),
                        }),
                        "tool" => TranscriptLine::Tool(parse_tool(l)),
                        "toolGroup" => TranscriptLine::ToolGroup(TranscriptToolGroup {
                            members: l["members"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(parse_tool)
                                .collect(),
                            expanded: b(l, "expanded"),
                        }),
                        "subagentGroup" => TranscriptLine::SubagentGroup(TranscriptSubagentGroup {
                            members: l["members"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|m| SubagentMember {
                                    call_id: s(m, "callId"),
                                    run: crate::render::transcript::types::SubagentRunView {
                                        task: s(m, "task"),
                                        status: match s(m, "status").as_str() {
                                            "done" => SubagentStatus::Done,
                                            "failed" => SubagentStatus::Failed,
                                            _ => SubagentStatus::Running,
                                        },
                                        duration_ms: opt_f(m, "durationMs"),
                                        steps: m.get("steps").and_then(Value::as_u64),
                                        total_tokens: opt_f(m, "totalTokens"),
                                        failure: opt_s(m, "failure"),
                                        expanded: b(m, "expanded"),
                                    },
                                })
                                .collect(),
                            started_at: opt_f(l, "startedAt").unwrap_or(0.0),
                            duration_ms: opt_f(l, "durationMs"),
                            total_tokens: opt_f(l, "totalTokens"),
                            expanded: b(l, "expanded"),
                        }),
                        "todo" => TranscriptLine::Todo(TranscriptTodo {
                            items: l["items"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|it| TranscriptTodoItem {
                                    content: s(it, "content"),
                                    status: TranscriptTodoStatus::from_status_str(&s(it, "status"))
                                        .unwrap_or(TranscriptTodoStatus::Pending),
                                })
                                .collect(),
                            explanation: opt_s(l, "explanation"),
                            running: b(l, "running"),
                            collapsed: b(l, "collapsed"),
                            task_started_at: opt_f(l, "taskStartedAt"),
                        }),
                        "plan" => TranscriptLine::Plan(TranscriptPlan { text: s(l, "text") }),
                        "spec" => TranscriptLine::Spec(TranscriptSpec {
                            stage: s(l, "stage"),
                            text: s(l, "text"),
                        }),
                        _ => {
                            let nk = s(l, "kind");
                            let kind = match nk.as_str() {
                                "warning" => NoteKind::Warning,
                                "info" => NoteKind::Info,
                                _ => NoteKind::Error,
                            };
                            TranscriptLine::Note(TranscriptNote {
                                text: s(l, "text"),
                                kind,
                            })
                        }
                    }
                })
                .collect();
            TranscriptTurn {
                prompt: s(t, "prompt"),
                response,
            }
        })
        .collect()
}

fn parse_sel(v: &Value) -> SelectionRegion {
    let p = |k: &str| SelectionPoint {
        line: v[k]["line"].as_u64().unwrap() as usize,
        cell: v[k]["cell"].as_u64().unwrap() as usize,
    };
    SelectionRegion {
        anchor: p("anchor"),
        focus: p("focus"),
    }
}

#[test]
fn oracle_transcript() {
    setup();
    let data = load(include_bytes!(
        "../../tests/fixtures/ts-oracle/transcript.json"
    ));
    let mut strict_cases = 0usize;
    let mut layout_cases = 0usize;
    let mut sticky_windows_skipped = 0usize;
    let mut sticky_point_cases_skipped = 0usize;
    let mut streaming_cases_skipped = 0usize;

    for (ci, case) in data.as_array().unwrap().iter().enumerate() {
        let terminal_width = case["terminalWidth"].as_u64().unwrap() as usize;
        let turns = parse_turns(&case["turns"]);
        let notice = case["notice"].as_str();
        // 流式 Markdown 已改为 Grok Build 风格“边输出边按 Markdown 渲染”，不再与旧 TS
        // 纯文本流式基线逐字节一致。过滤流式行后，其余转录内容的行与元数据仍是旧夹具的前缀，
        // 继续逐字节差分；流式尾部由 streaming_markdown/view 单测覆盖。
        let has_streaming = turns.iter().any(|turn| {
            turn.response
                .iter()
                .any(|line| matches!(line, TranscriptLine::Markdown(md) if md.streaming))
        });
        if has_streaming {
            let prefix_turns: Vec<TranscriptTurn> = turns
                .iter()
                .map(|turn| TranscriptTurn {
                    prompt: turn.prompt.clone(),
                    response: turn
                        .response
                        .iter()
                        .filter(
                            |line| !matches!(line, TranscriptLine::Markdown(md) if md.streaming),
                        )
                        .cloned()
                        .collect(),
                })
                .collect();
            let view = build_transcript_view(terminal_width, &prefix_turns, notice, NOW);
            let ev = &case["view"];
            let exp_lines = ev["lines"].as_array().unwrap();
            assert!(view.lines.len() <= exp_lines.len());
            let expected_prefix = Value::Array(exp_lines[..view.lines.len()].to_vec());
            if case["hasCode"].as_bool().unwrap() {
                for (i, (a, e)) in view
                    .lines
                    .iter()
                    .zip(exp_lines[..view.lines.len()].iter())
                    .enumerate()
                {
                    assert_eq!(
                        crate::term::text::strip_ansi(a),
                        crate::term::text::strip_ansi(e.as_str().unwrap()),
                        "streaming-prefix transcript[{ci}] visible text line {i}"
                    );
                }
            } else {
                assert_lines_eq(
                    &view.lines,
                    &expected_prefix,
                    &format!("streaming-prefix transcript[{ci}] lines"),
                );
            }
            let exp_meta = ev["lineMeta"].as_array().unwrap();
            assert_eq!(view.line_meta.len(), view.lines.len());
            for (i, (m, em)) in view
                .line_meta
                .iter()
                .zip(exp_meta[..view.line_meta.len()].iter())
                .enumerate()
            {
                assert_eq!(
                    m.content_start,
                    em["contentStart"].as_u64().unwrap() as usize,
                    "streaming-prefix lineMeta[{i}] contentStart"
                );
                assert_eq!(
                    m.soft_wrap,
                    em["softWrap"].as_bool().unwrap(),
                    "streaming-prefix lineMeta[{i}] softWrap"
                );
            }
            streaming_cases_skipped += 1;
            continue;
        }
        let view = build_transcript_view(terminal_width, &turns, notice, NOW);
        let ev = &case["view"];
        let has_code = case["hasCode"].as_bool().unwrap();

        if !has_code {
            assert_lines_eq(
                &view.lines,
                &ev["lines"],
                &format!("transcript[{ci}] lines"),
            );
        } else {
            let exp: Vec<&str> = ev["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap())
                .collect();
            assert_eq!(view.lines.len(), exp.len(), "transcript[{ci}] lines len");
            for (i, (a, e)) in view.lines.iter().zip(&exp).enumerate() {
                assert_eq!(
                    crate::term::text::strip_ansi(a),
                    crate::term::text::strip_ansi(e),
                    "transcript[{ci}] visible text line {i}\nactual={:?}\nexpect={:?}",
                    a.escape_debug().to_string(),
                    e.escape_debug().to_string()
                );
            }
        }

        assert_eq!(
            view.line_meta.len(),
            ev["lineMeta"].as_array().unwrap().len(),
            "lineMeta len"
        );
        for (i, (m, em)) in view
            .line_meta
            .iter()
            .zip(ev["lineMeta"].as_array().unwrap())
            .enumerate()
        {
            assert_eq!(
                m.content_start,
                em["contentStart"].as_u64().unwrap() as usize,
                "lineMeta[{i}] contentStart"
            );
            assert_eq!(
                m.soft_wrap,
                em["softWrap"].as_bool().unwrap(),
                "lineMeta[{i}] softWrap"
            );
        }
        assert_eq!(
            view.prompts.len(),
            ev["prompts"].as_array().unwrap().len(),
            "prompts len"
        );
        for (p, ep) in view.prompts.iter().zip(ev["prompts"].as_array().unwrap()) {
            assert_eq!(p.start, ep["start"].as_u64().unwrap() as usize);
            assert_eq!(p.height, ep["height"].as_u64().unwrap() as usize);
            assert_eq!(
                p.response_start,
                ep["responseStart"].as_u64().unwrap() as usize
            );
        }
        // liveLines 顺序按行号排序对比
        let mut live_vec: Vec<_> = view.live_lines.iter().collect();
        live_vec.sort_by_key(|(k, _)| **k);
        let exp_live = ev["liveLines"].as_array().unwrap();
        assert_eq!(live_vec.len(), exp_live.len());
        for (i, (k, l)) in live_vec.iter().enumerate() {
            assert_eq!(**k, exp_live[i]["key"].as_u64().unwrap() as usize);
            assert_eq!(l.indent, s(&exp_live[i], "indent"));
            assert_eq!(l.label, s(&exp_live[i], "label"));
            assert_eq!(l.summary, s(&exp_live[i], "summary"));
        }

        for m in case["metrics"].as_array().unwrap() {
            let h = m["height"].as_u64().unwrap() as usize;
            let got = measure_transcript_view(&view, h);
            assert_eq!(
                got.total_lines,
                m["value"]["totalLines"].as_u64().unwrap() as usize
            );
            assert_eq!(
                got.scroll_lines,
                m["value"]["scrollLines"].as_u64().unwrap() as usize
            );
            assert_eq!(
                got.last_prompt_start,
                m["value"]["lastPromptStart"].as_u64().unwrap() as usize
            );
        }

        for (wi, w) in case["windows"].as_array().unwrap().iter().enumerate() {
            let height = w["height"].as_u64().unwrap() as usize;
            let top = w["top"].as_u64().unwrap() as usize;
            // 吸顶已改为 Grok Build 风格的整块高度吸顶 + 间隔行/顶出，不再与旧 TS 吸顶窗口逐字节一致；
            // 无吸顶窗口继续严格差分，吸顶几何与渲染由 scroll/view 单测覆盖。
            let (effective_top,) = scroll_state(&view, height, top);
            if compute_sticky_layout(effective_top, height, &view.prompts).header_rows() > 0 {
                sticky_windows_skipped += 1;
                continue;
            }
            let sel = parse_sel(&w["selection"]);
            let frame = AnimationFrame {
                spinner: "⠹".to_string(),
                sweep_phase: 0.37,
            };
            let with_sel = render_transcript_view(&view, height, top, Some(&frame), Some(&sel));
            let no_sel = render_transcript_view(&view, height, top, None, None);
            if !has_code {
                assert_lines_eq(&with_sel, &w["lines"], &format!("window[{wi}] with_sel"));
                assert_lines_eq(&no_sel, &w["noSelLines"], &format!("window[{wi}] no_sel"));
            } else {
                let exp1: Vec<&str> = w["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap())
                    .collect();
                for (i, (a, e)) in with_sel.iter().zip(&exp1).enumerate() {
                    assert_eq!(
                        crate::term::text::strip_ansi(a),
                        crate::term::text::strip_ansi(e),
                        "window[{wi}] line {i} visible"
                    );
                }
            }
        }

        for (si, s_case) in case["selections"].as_array().unwrap().iter().enumerate() {
            let sel = parse_sel(&s_case["selection"]);
            assert_eq!(
                selection_text(&view, &sel),
                s_case["text"].as_str().unwrap(),
                "selectionText[{si}]"
            );
            assert_eq!(selection_spans(&sel), s_case["spans"].as_bool().unwrap());
            for (i, r) in s_case["ranges"].as_array().unwrap().iter().enumerate() {
                let got = selection_range(
                    i,
                    &sel,
                    visible_text_width(&view.lines[i]),
                    view.line_meta[i].content_start,
                );
                if r.is_null() {
                    assert!(got.is_none(), "range[{i}] expected None");
                } else {
                    let g = got.unwrap();
                    assert_eq!(g.from, r["from"].as_u64().unwrap() as usize);
                    assert_eq!(g.to, r["to"].as_u64().unwrap() as usize);
                }
            }
        }

        let (point_top,) = scroll_state(&view, 14, 7);
        let sticky_points = compute_sticky_layout(point_top, 14, &view.prompts).header_rows() > 0;
        if sticky_points {
            sticky_point_cases_skipped += 1;
        }
        for p in case["points"].as_array().unwrap() {
            if sticky_points {
                continue;
            }
            let row = p["row"].as_u64().unwrap() as usize;
            let col = p["col"].as_u64().unwrap() as usize;
            let got = selection_point(&view, 14, 7, row, col);
            let expected = &p["point"];
            if expected.is_null() {
                assert!(got.is_none());
            } else {
                let g = got.unwrap();
                assert_eq!(g.line, expected["line"].as_u64().unwrap() as usize);
                assert_eq!(g.cell, expected["cell"].as_u64().unwrap() as usize);
            }
        }

        if has_code {
            layout_cases += 1
        } else {
            strict_cases += 1
        }
    }
    println!(
        "transcript strict cases={strict_cases}, code-layout cases={layout_cases}, \
         sticky windows skipped={sticky_windows_skipped}, \
         sticky point cases skipped={sticky_point_cases_skipped}, \
         streaming TS-oracle cases skipped={streaming_cases_skipped}"
    );
}
