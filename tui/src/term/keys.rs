//! 字节级键鼠与粘贴解码，逐行对应原版 `term/keys.ts`。

use std::sync::LazyLock;

use regex::Regex;

pub const PASTE_START: &str = "\x1b[200~";
pub const PASTE_END: &str = "\x1b[201~";
pub const MOUSE_WHEEL_BIT: i32 = 64;
pub const MOUSE_WHEEL_UP: i32 = MOUSE_WHEEL_BIT;
pub const MOUSE_WHEEL_DOWN: i32 = MOUSE_WHEEL_BIT + 1;
pub const MOUSE_MOTION_BIT: i32 = 32;
pub const MOUSE_BUTTON_MASK: i32 = 3;

pub fn shift_tab_key(text: &str) -> bool {
    matches!(text, "\x1b[Z" | "\x1b[1;2Z" | "\x1b[9;2u")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    Enter,
    Tab,
    Escape,
}

pub fn menu_key(text: &str) -> Option<MenuKey> {
    if text.contains("\x1b[A") || text.contains("\x1bOA") {
        return Some(MenuKey::Up);
    }
    if text.contains("\x1b[B") || text.contains("\x1bOB") {
        return Some(MenuKey::Down);
    }
    if text.contains('\r') || text.contains('\n') {
        return Some(MenuKey::Enter);
    }
    if text == "\t" {
        return Some(MenuKey::Tab);
    }
    if text == "\x1b" {
        return Some(MenuKey::Escape);
    }
    None
}

pub fn history_key(text: &str) -> Option<i32> {
    if text == "\x1b[A" || text == "\x1bOA" {
        return Some(-1);
    }
    if text == "\x1b[B" || text == "\x1bOB" {
        return Some(1);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuedEditKey {
    Recall,
    Discard,
}

pub fn queued_edit_key(text: &str) -> Option<QueuedEditKey> {
    match text {
        "\x1b[1;3A" | "\x1b[1;9A" => Some(QueuedEditKey::Recall),
        "\x1b[1;3B" | "\x1b[1;9B" => Some(QueuedEditKey::Discard),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollKey {
    PageUp,
    PageDown,
}

pub fn scroll_key(text: &str) -> Option<ScrollKey> {
    match text {
        "\x1b[5~" => Some(ScrollKey::PageUp),
        "\x1b[6~" => Some(ScrollKey::PageDown),
        _ => None,
    }
}

static MOUSE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[<[0-9;]+[Mm]").unwrap());
static FOCUS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[IO]").unwrap());
static PASTE_BLOCK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\x1b\[200~.*?(?:\x1b\[201~|$)").unwrap());
static PASTE_MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[(200|201)~").unwrap());
static KITTY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[(\d+)(?::\d+)*(?:;(\d+)(?::(\d+))?)?u").unwrap());
static MOUSE_EVENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[<(\d+);(\d+);(\d+)([Mm])").unwrap());

pub fn strip_mouse_events(text: &str) -> String {
    MOUSE_RE.replace_all(text, "").into_owned()
}

pub fn strip_focus_events(text: &str) -> String {
    FOCUS_RE.replace_all(text, "").into_owned()
}

pub fn strip_paste_content(text: &str) -> String {
    PASTE_BLOCK_RE.replace_all(text, "").into_owned()
}

pub fn pasting_after(text: &str, pasting: bool) -> bool {
    let mut state = pasting;
    for caps in PASTE_MARKER_RE.captures_iter(text) {
        state = &caps[1] == "200";
    }
    state
}

/// 对应原版 `decodeKittyKeys`：把 CSI-u 还原为传统序列，粘贴区间内部保持原样。
pub fn decode_kitty_keys(text: &str, pasting: bool) -> String {
    if !text.contains("\x1b[") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut in_paste = pasting;
    while index < text.len() {
        let rest = &text[index..];
        if in_paste {
            match rest.find(PASTE_END) {
                Some(rel) => {
                    let end = index + rel + PASTE_END.len();
                    out.push_str(&text[index..end]);
                    index = end;
                    in_paste = false;
                    continue;
                }
                None => {
                    out.push_str(rest);
                    break;
                }
            }
        }
        let stop = rest
            .find(PASTE_START)
            .map(|rel| index + rel)
            .unwrap_or(text.len());
        let segment = &text[index..stop];
        let mut last = 0usize;
        for caps in KITTY_RE.captures_iter(segment) {
            let m = caps.get(0).unwrap();
            out.push_str(&segment[last..m.start()]);
            let code: u32 = caps[1].parse().unwrap_or(0);
            let modifiers: u32 = caps
                .get(2)
                .and_then(|s| s.as_str().parse().ok())
                .unwrap_or(1);
            let event = caps.get(3).map(|s| s.as_str());
            if event == Some("3") {
                // 松开事件丢弃
            } else if let Some(legacy) =
                kitty_key_to_legacy(code, modifiers.saturating_sub(1) & 0b11111)
            {
                out.push_str(&legacy);
            } else {
                out.push_str(m.as_str());
            }
            last = m.end();
        }
        out.push_str(&segment[last..]);
        if stop >= text.len() {
            break;
        }
        out.push_str(PASTE_START);
        index = stop + PASTE_START.len();
        in_paste = true;
    }
    out
}

/// `None` 表示保留原序列，`Some(s)` 表示替换为 `s`（`s` 为空串即吞掉）。
fn kitty_key_to_legacy(code: u32, mods: u32) -> Option<String> {
    let shift = mods & 1 != 0;
    let alt = mods & 2 != 0;
    let ctrl = mods & 4 != 0;

    if code == 13 {
        if shift && !alt && !ctrl {
            return None;
        }
        if alt && !ctrl {
            return Some("\x1b\r".to_owned());
        }
        return Some(if ctrl { String::new() } else { "\r".to_owned() });
    }
    if code == 9 {
        if shift && !alt && !ctrl {
            return None;
        }
        return Some(if alt {
            "\x1b\t".to_owned()
        } else {
            "\t".to_owned()
        });
    }
    if code == 127 {
        if alt {
            return Some("\x1b\x7f".to_owned());
        }
        return Some(if ctrl { "\x08" } else { "\x7f" }.to_owned());
    }
    if code == 27 {
        return Some("\x1b".to_owned());
    }
    if let Some(key) = keypad_key(code) {
        return Some(key.to_owned());
    }
    if !(32..=126).contains(&code) {
        return None;
    }
    if ctrl {
        let control = control_character(code)?;
        return Some(if alt {
            format!("\x1b{control}")
        } else {
            control.to_string()
        });
    }
    let ch = char::from_u32(code)?;
    if alt {
        let s: String = if shift {
            ch.to_ascii_uppercase().to_string()
        } else {
            ch.to_string()
        };
        return Some(format!("\x1b{s}"));
    }
    Some(if shift {
        ch.to_ascii_uppercase().to_string()
    } else {
        ch.to_string()
    })
}

fn control_character(code: u32) -> Option<char> {
    match code {
        32 => Some('\0'),
        63 => Some('\x7f'),
        64..=95 | 97..=122 => char::from_u32(code & 0x1f),
        _ => None,
    }
}

fn keypad_key(code: u32) -> Option<&'static str> {
    Some(match code {
        57399..=57408 => match code {
            57399 => "0",
            57400 => "1",
            57401 => "2",
            57402 => "3",
            57403 => "4",
            57404 => "5",
            57405 => "6",
            57406 => "7",
            57407 => "8",
            _ => "9",
        },
        57409 => ".",
        57410 => "/",
        57411 => "*",
        57412 => "-",
        57413 => "+",
        57414 => "\r",
        57415 => "=",
        57416 => ",",
        57417 => "\x1b[D",
        57418 => "\x1b[C",
        57419 => "\x1b[A",
        57420 => "\x1b[B",
        57421 => "\x1b[5~",
        57422 => "\x1b[6~",
        57423 => "\x1b[H",
        57424 => "\x1b[F",
        57425 => "\x1b[2~",
        57426 => "\x1b[3~",
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseInput {
    pub button: i32,
    pub column: i32,
    pub row: i32,
    pub press: bool,
}

pub fn drag_motion(button: i32) -> bool {
    (32..64).contains(&button) && (button & MOUSE_BUTTON_MASK) != 3
}

pub fn mouse_events(text: &str) -> Vec<MouseInput> {
    MOUSE_EVENT_RE
        .captures_iter(text)
        .map(|caps| MouseInput {
            button: caps[1].parse().unwrap_or(0),
            column: caps[2].parse().unwrap_or(0),
            row: caps[3].parse().unwrap_or(0),
            press: &caps[4] == "M",
        })
        .collect()
}
