//! 原版 TS 差分测试：调用 Node 导出的期望夹具逐字节比对 Rust 纯渲染输出。

use serde_json::{Value, json};

use crate::kit::menu::MenuListState;
use crate::render::{approval, command_summary, describe, footer, format, panels, question, todo};
use crate::term::text::set_ambiguous_wide_override;

fn setup() {
    set_ambiguous_wide_override(Some(false));
}

fn load(name: &str) -> Value {
    let raw: &[u8] = match name {
        "format" => include_bytes!("../../tests/fixtures/ts-oracle/format.json"),
        "footer" => include_bytes!("../../tests/fixtures/ts-oracle/footer.json"),
        "menus" => include_bytes!("../../tests/fixtures/ts-oracle/menus.json"),
        "approval" => include_bytes!("../../tests/fixtures/ts-oracle/approval.json"),
        "question" => include_bytes!("../../tests/fixtures/ts-oracle/question.json"),
        "describe" => include_bytes!("../../tests/fixtures/ts-oracle/describe.json"),
        "command-summary" => include_bytes!("../../tests/fixtures/ts-oracle/command-summary.json"),
        "todo" => include_bytes!("../../tests/fixtures/ts-oracle/todo.json"),
        "band" => include_bytes!("../../tests/fixtures/ts-oracle/band.json"),
        "page" => include_bytes!("../../tests/fixtures/ts-oracle/page.json"),
        "scroll" => include_bytes!("../../tests/fixtures/ts-oracle/scroll.json"),
        _ => unreachable!(),
    };
    serde_json::from_slice(raw).expect("fixture json")
}

fn assert_lines_eq(actual: &[String], expected: &Value, label: &str) {
    let exp: Vec<&str> = expected
        .as_array()
        .unwrap_or_else(|| panic!("{label}: expected not array: {expected}"))
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    if actual.len() != exp.len() {
        panic!(
            "{label}: line count differs: actual {} vs expected {}\nactual={actual:#?}\nexpected={exp:#?}",
            actual.len(),
            exp.len()
        );
    }
    for (i, (a, e)) in actual.iter().zip(exp.iter()).enumerate() {
        if a != e {
            let pos = a
                .chars()
                .zip(e.chars())
                .position(|(x, y)| x != y)
                .unwrap_or(a.chars().count().min(e.chars().count()));
            panic!(
                "{label}: line {i} mismatch at char {pos}\nactual  ({}): {:?}\nexpected({}): {:?}",
                a.chars().count(),
                a.escape_debug().to_string(),
                e.chars().count(),
                e.escape_debug().to_string(),
            );
        }
    }
}

fn menu_state(v: &Value) -> MenuListState {
    MenuListState {
        cursor: v.get("cursor").and_then(Value::as_u64).unwrap_or(0) as usize,
        scroll_top: v.get("scrollTop").and_then(Value::as_u64).unwrap_or(0) as usize,
        hover: v.get("hover").and_then(Value::as_u64).map(|x| x as usize),
        pressed: v.get("pressed").and_then(Value::as_u64).map(|x| x as usize),
    }
}

#[test]
fn oracle_format() {
    setup();
    let data = load("format");
    for case in data.as_array().unwrap() {
        let kind = case["kind"].as_str().unwrap();
        let actual = match kind {
            "bytes" => format::format_bytes(case["input"].as_f64().unwrap()),
            "duration" => format::format_duration(case["input"].as_f64().unwrap()),
            "compactTokens" => format::format_compact_tokens(case["input"].as_f64().unwrap()),
            "firstLine" => format::first_line(
                case["input"]["text"].as_str().unwrap(),
                case["input"]["limit"].as_u64().unwrap() as usize,
            ),
            _ => unreachable!(),
        };
        assert_eq!(
            actual,
            case["expected"].as_str().unwrap(),
            "format {kind} input={}",
            case["input"]
        );
    }
}

#[test]
fn oracle_footer() {
    setup();
    let data = load("footer");
    for (i, case) in data["render"].as_array().unwrap().iter().enumerate() {
        let input = &case["input"];
        let status: Option<footer::RuntimeStatus> = input
            .get("status")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .unwrap();
        let info: Option<footer::FooterInfo> = input
            .get("info")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .unwrap();
        let layout: footer::FooterLayout = serde_json::from_value(input["layout"].clone()).unwrap();
        let actual = footer::render_footer(
            input["width"].as_u64().unwrap() as usize,
            input["input"].as_str().unwrap(),
            input["focused"].as_bool().unwrap(),
            status.as_ref(),
            info.as_ref(),
            &layout,
        );
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("footer[{i}] input={}", input["input"]),
        );
    }
    for (i, case) in data["move"].as_array().unwrap().iter().enumerate() {
        let input = &case["input"];
        let text = input["input"].as_str().unwrap();
        let utf16_cursor = input["cursor"].as_u64().unwrap() as usize;
        // JS 下标是 UTF-16 码元，Rust InputBuffer 下标是 char：换算后调用同一逻辑再换回 UTF-16 比较
        let cursor_chars = {
            let mut count = 0usize;
            let mut u16_pos = 0usize;
            for ch in text.chars() {
                if u16_pos >= utf16_cursor {
                    break;
                }
                u16_pos += ch.len_utf16();
                count += 1;
            }
            count
        };
        let actual = footer::move_input_row(
            text,
            cursor_chars,
            input["delta"].as_i64().unwrap() as isize,
            input["width"].as_u64().unwrap() as usize,
        );
        let actual_utf16: Option<usize> =
            actual.map(|c_idx| text.chars().take(c_idx).map(char::len_utf16).sum());
        let expected = case["expected"].as_u64().map(|x| x as usize);
        assert_eq!(actual_utf16, expected, "move[{i}] input={input}");
    }
    for case in data["queueHeights"].as_array().unwrap() {
        assert_eq!(
            footer::queue_height(case["input"].as_u64().unwrap() as usize) as u64,
            case["expected"].as_u64().unwrap()
        );
    }
}

#[test]
fn oracle_menus() {
    setup();
    let data = load("menus");
    for case in data["command"].as_array().unwrap() {
        let i = &case["input"];
        let state = menu_state(&i["state"]);
        let items: Vec<panels::CommandMenuItem> =
            serde_json::from_value(i["state"]["items"].clone()).unwrap();
        let actual = panels::render_command_menu(
            i["width"].as_u64().unwrap() as usize,
            &state,
            &items,
            i["maxVisible"].as_u64().unwrap() as usize,
        );
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("command-menu width={} input={}", i["width"], i),
        );
    }
    for case in data["model"].as_array().unwrap() {
        let i = &case["input"];
        let state = menu_state(&i["state"]);
        let items: Vec<panels::ModelMenuItem> =
            serde_json::from_value(i["state"]["items"].clone()).unwrap();
        let actual = panels::render_model_menu(
            i["width"].as_u64().unwrap() as usize,
            &state,
            &items,
            i["maxVisible"].as_u64().unwrap() as usize,
        );
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("model-menu width={} input={}", i["width"], i),
        );
    }
    for case in data["effort"].as_array().unwrap() {
        let i = &case["input"];
        let state = menu_state(&i["state"]);
        let actual = panels::render_effort_menu(
            i["width"].as_u64().unwrap() as usize,
            &state,
            i["current"].as_str().unwrap(),
            i["maxVisible"].as_u64().unwrap() as usize,
        );
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("effort-menu width={}", i["width"]),
        );
    }
    for case in data["session"].as_array().unwrap() {
        let i = &case["input"];
        let state = menu_state(&i["state"]);
        let items: Vec<panels::SessionMenuItem> =
            serde_json::from_value(i["state"]["items"].clone()).unwrap();
        let actual = panels::render_session_menu(
            i["width"].as_u64().unwrap() as usize,
            &state,
            &items,
            i["maxVisible"].as_u64().unwrap() as usize,
        );
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("session-menu width={} input={}", i["width"], i),
        );
    }
    for case in data["file"].as_array().unwrap() {
        let i = &case["input"];
        let state = menu_state(&i["state"]);
        let items: Vec<String> = serde_json::from_value(i["state"]["items"].clone()).unwrap();
        let actual = panels::render_file_menu(
            i["width"].as_u64().unwrap() as usize,
            &state,
            &items,
            i["maxVisible"].as_u64().unwrap() as usize,
        );
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("file-menu width={} input={}", i["width"], i),
        );
    }
    for case in data["skill"].as_array().unwrap() {
        let i = &case["input"];
        let state = menu_state(&i["state"]);
        let items: Vec<panels::SkillMenuItem> =
            serde_json::from_value(i["state"]["items"].clone()).unwrap();
        let actual = panels::render_skill_menu(
            i["width"].as_u64().unwrap() as usize,
            &state,
            &items,
            i["maxVisible"].as_u64().unwrap() as usize,
        );
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("skill-menu width={} input={}", i["width"], i),
        );
    }
    for case in data["tokens"].as_array().unwrap() {
        let text = case["input"]["text"].as_str().unwrap();
        let cursor = case["input"]["cursor"].as_u64().unwrap() as usize;
        let k = case["kind"].as_str().unwrap();
        let actual = if k == "at" {
            panels::find_at_token(text, cursor)
                .map(|t| json!({"start": t.start, "end": t.end, "query": t.query}))
        } else {
            panels::find_skill_token(text, cursor)
                .map(|t| json!({"start": t.start, "end": t.end, "query": t.query}))
        };
        let expected = if case["expected"].is_null() {
            Value::Null
        } else {
            case["expected"].clone()
        };
        assert_eq!(
            actual.unwrap_or(Value::Null),
            expected,
            "token {k} text={text:?} cursor={cursor}"
        );
    }
    for case in data["filters"].as_array().unwrap() {
        let kind = case["kind"].as_str().unwrap();
        let inp = &case["input"];
        let q = inp["query"].as_str().unwrap();
        let limit = inp["limit"].as_u64().unwrap() as usize;
        if kind == "files" {
            let files: Vec<String> = serde_json::from_value(inp["files"].clone()).unwrap();
            let actual = panels::filter_files(&files, q, limit);
            let expected: Vec<String> = serde_json::from_value(case["expected"].clone()).unwrap();
            assert_eq!(actual, expected, "filter_files q={q}");
        } else {
            let skills: Vec<panels::SkillMenuItem> =
                serde_json::from_value(inp["skills"].clone()).unwrap();
            let actual = panels::filter_skills(&skills, q, limit);
            let expected: Vec<panels::SkillMenuItem> =
                serde_json::from_value(case["expected"].clone()).unwrap();
            assert_eq!(actual, expected, "filter_skills q={q}");
        }
    }
    for case in data["refs"].as_array().unwrap() {
        assert_eq!(
            panels::format_file_reference(case["input"].as_str().unwrap()),
            case["expected"].as_str().unwrap()
        );
    }
}

#[test]
fn oracle_approval() {
    setup();
    let data = load("approval");
    for (i, case) in data["render"].as_array().unwrap().iter().enumerate() {
        let inp = &case["input"];
        let prompt: approval::ApprovalPromptData =
            serde_json::from_value(inp["prompt"].clone()).unwrap();
        let selected: approval::ApprovalAnswer =
            serde_json::from_value(inp["selected"].clone()).unwrap();
        let expanded = inp["expanded"].as_bool().unwrap();
        let w = inp["width"].as_u64().unwrap() as usize;
        let rows = inp["rows"].as_u64().unwrap() as usize;
        let top = inp["scrollTop"].as_u64().unwrap() as usize;
        let lines = approval::render_approval_panel(w, rows, &prompt, selected, expanded, top);
        assert_lines_eq(
            &lines,
            &case["expected"]["lines"],
            &format!("approval[{i}] w={w}"),
        );
        assert_eq!(
            approval::approval_panel_height(&prompt, expanded, w, rows) as u64,
            case["expected"]["height"].as_u64().unwrap()
        );
        assert_eq!(
            approval::approval_preview_scroll_limit(&prompt, expanded, w, rows) as u64,
            case["expected"]["limit"].as_u64().unwrap()
        );
    }
    for case in data["hits"].as_array().unwrap() {
        let inp = &case["input"];
        let prompt: approval::ApprovalPromptData =
            serde_json::from_value(inp["prompt"].clone()).unwrap();
        let hit = approval::approval_action_at(
            inp["width"].as_u64().unwrap() as usize,
            &prompt,
            inp["column"].as_u64().unwrap() as usize,
        );
        let actual = match hit {
            None => Value::Null,
            Some(approval::ApprovalAnswer::Once) => json!("once"),
            Some(approval::ApprovalAnswer::Always) => json!("always"),
            Some(approval::ApprovalAnswer::Deny) => json!("deny"),
        };
        assert_eq!(actual, case["expected"], "approval_hit input={inp}");
    }
}

#[test]
fn oracle_question() {
    setup();
    let data = load("question");
    for (i, case) in data.as_array().unwrap().iter().enumerate() {
        let inp = &case["input"];
        let state: question::QuestionPromptState =
            serde_json::from_value(inp["state"].clone()).unwrap();
        let actual =
            question::render_question_panel(inp["width"].as_u64().unwrap() as usize, &state);
        assert_lines_eq(
            &actual,
            &case["expected"],
            &format!("question[{i}] width={}", inp["width"]),
        );
    }
}

#[test]
fn oracle_describe_and_summary() {
    setup();
    let desc = load("describe");
    for (i, case) in desc.as_array().unwrap().iter().enumerate() {
        let inp = &case["input"];
        let root = inp["workspaceRoot"].as_str();
        let d = describe::describe_tool_call(inp["tool"].as_str().unwrap(), &inp["args"], root);
        let actual = serde_json::to_value(&d).unwrap();
        assert_eq!(actual, case["expected"], "describe[{i}] input={inp}");
    }
    let cs = load("command-summary");
    for (i, case) in cs.as_array().unwrap().iter().enumerate() {
        let inp = &case["input"];
        let actual = command_summary::command_core(
            inp["command"].as_str().unwrap(),
            inp["workspaceRoot"].as_str(),
        );
        assert_eq!(
            actual,
            case["expected"].as_str().unwrap(),
            "command-summary[{i}] input={inp}"
        );
    }
}

#[test]
fn oracle_todo() {
    setup();
    let data = load("todo");
    for case in data.as_array().unwrap() {
        if case.get("kind").and_then(Value::as_str) == Some("render") {
            let inp = &case["input"];
            let mut card: todo::TranscriptTodo =
                serde_json::from_value(inp["card"].clone()).unwrap();
            card.collapsed = inp["collapsed"].as_bool().unwrap();
            card.running = inp["running"].as_bool().unwrap();
            let width = inp["width"].as_u64().unwrap() as usize;
            let frame = crate::kit::sweep::AnimationFrame {
                spinner: "⠋".to_owned(),
                sweep_phase: 0.3,
            };
            let lines = todo::todo_card_lines(&card, width, 1_700_000_000_000.0);
            let panel = todo::todo_panel_lines(&card, width, &frame, 1_700_000_000_000.0);
            assert_lines_eq(
                &lines,
                &case["expected"]["lines"],
                &format!("todo-card w={width}"),
            );
            assert_lines_eq(
                &panel,
                &case["expected"]["panel"],
                &format!("todo-panel w={width}"),
            );
        } else {
            let actual: Option<todo::TranscriptTodo> = todo::todo_card_from_args(&case["input"]);
            let expected_val = &case["expected"];
            assert_eq!(
                actual.is_some(),
                !expected_val.is_null(),
                "todo parse presence input={}",
                case["input"]
            );
            if let (Some(card), Some(exp)) = (actual, expected_val.as_object()) {
                assert_eq!(exp.get("kind").and_then(Value::as_str), Some("todo"));
                let exp_items =
                    serde_json::to_value(exp.get("items").cloned().unwrap_or(Value::Null)).unwrap();
                let actual_items = serde_json::to_value(&card.items).unwrap();
                assert_eq!(
                    actual_items, exp_items,
                    "todo items input={}",
                    case["input"]
                );
                assert_eq!(
                    card.collapsed,
                    exp["collapsed"].as_bool().unwrap(),
                    "todo collapsed"
                );
                assert_eq!(
                    card.explanation.as_deref(),
                    exp.get("explanation").and_then(Value::as_str),
                    "todo explanation"
                );
            }
        }
    }
}

#[test]
fn oracle_kit() {
    setup();
    let band = load("band");
    for case in band.as_array().unwrap() {
        let inp = &case["input"];
        if inp.get("blank").is_some() {
            let actual = crate::kit::band::band_blank_line(
                inp["width"].as_u64().unwrap() as usize,
                inp["start"].as_u64().unwrap() as usize,
            );
            assert_lines_eq(
                &[actual],
                &serde_json::json!([case["expected"].clone()]),
                "band_blank_line",
            );
        } else {
            let g = &inp["geometry"];
            let geometry = crate::kit::band::BandGeometry {
                width: g["width"].as_u64().unwrap() as usize,
                start: g["start"].as_u64().unwrap() as usize,
                right_padding: g["rightPadding"].as_u64().unwrap() as usize,
                min_content: g["minContent"].as_u64().unwrap() as usize,
            };
            let actual = crate::kit::band::banded_lines(
                inp["text"].as_str().unwrap(),
                geometry,
                crate::term::theme::TEXT_PRIMARY,
                crate::term::theme::DETAIL_BG,
            );
            assert_lines_eq(&actual, &case["expected"], "banded_lines");
        }
    }

    let page = load("page");
    for (i, case) in page.as_array().unwrap().iter().enumerate() {
        let inp = &case["input"];
        let props = parse_page_props(&inp["props"]);
        let w = inp["width"].as_u64().unwrap() as usize;
        let h = inp["height"].as_u64().unwrap() as usize;
        assert_lines_eq(
            &crate::kit::page::page_lines(&props, w, h),
            &case["expected"]["lines"],
            &format!("page_lines[{i}]"),
        );
        assert_eq!(
            crate::kit::page::page_height(&props, w) as u64,
            case["expected"]["height"].as_u64().unwrap()
        );
        assert_lines_eq(
            &crate::kit::page::page_content_lines(&props, w),
            &case["expected"]["content"],
            &format!("page_content[{i}]"),
        );
    }

    let scroll = load("scroll");
    for case in scroll.as_array().unwrap() {
        let inp = &case["input"];
        let actual = crate::kit::scroll::scrollbar_column(
            inp["h"].as_u64().unwrap() as usize,
            inp["total"].as_u64().unwrap() as usize,
            inp["top"].as_u64().unwrap() as usize,
        );
        assert_lines_eq(&actual, &case["expected"], "scrollbar_column");
    }
}

fn parse_page_props(v: &Value) -> crate::kit::page::PageProps {
    use crate::kit::page::*;
    let mut sections = Vec::new();
    for s in v["sections"].as_array().unwrap() {
        let layout = s.get("layout").and_then(Value::as_str).map(|l| {
            if l == "card" {
                PageLayoutKind::Card
            } else {
                PageLayoutKind::Table
            }
        });
        let entries = s["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| PageEntry {
                name: e["name"].as_str().unwrap_or("").to_owned(),
                description: e["description"].as_str().unwrap_or("").to_owned(),
                note: e.get("note").and_then(Value::as_str).map(str::to_owned),
                selected: e.get("selected").and_then(Value::as_bool).unwrap_or(false),
            })
            .collect();
        sections.push(PageSection {
            title: s["title"].as_str().unwrap_or("").to_owned(),
            entries,
            empty: s.get("empty").and_then(Value::as_str).map(str::to_owned),
            layout,
        });
    }
    let status = v
        .get("status")
        .filter(|s| !s.is_null())
        .map(|s| PageStatus {
            text: s["text"].as_str().unwrap_or("").to_owned(),
            tone: s.get("tone").and_then(Value::as_str).map(|t| match t {
                "warning" => PageStatusTone::Warning,
                "error" => PageStatusTone::Error,
                _ => PageStatusTone::Notice,
            }),
        });
    let footnotes = v
        .get("footnotes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|x| x.as_str().unwrap_or("").to_owned())
                .collect()
        })
        .unwrap_or_default();
    let actions = v
        .get("actions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|x| {
                    (
                        x[0].as_str().unwrap_or("").to_owned(),
                        x[1].as_str().unwrap_or("").to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    PageProps {
        title: v["title"].as_str().unwrap_or("").to_owned(),
        status,
        sections,
        footnotes,
        actions,
        scroll_top: v.get("scrollTop").and_then(Value::as_u64).unwrap_or(0) as usize,
    }
}
