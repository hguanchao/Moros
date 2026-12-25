//! Windows 原始 VT 输入（与 Node/libuv `process.stdin` 原始字节块语义对齐）。
//!
//! 背景：启用 Kitty 键盘协议（`\x1b[>1u`）后 Windows Terminal 发送 CSI u（如 Esc=`\x1b[27u`、
//! Ctrl+C=`\x1b[99;5u`）。若不开 `ENABLE_VIRTUAL_TERMINAL_INPUT` 而用 crossterm 的
//! `ReadConsoleInputW` 读 `INPUT_RECORD`，conhost 会先把 CSI u 拆坏成字面字符 `[27u`。
//! 开启 `ENABLE_VIRTUAL_TERMINAL_INPUT` 后由专用线程经安全 `std::io::stdin()` 读取原始字节，
//! 通过 channel 交给 UI 主循环/`drive_live_events` 统一送入 `dispatch::handle_raw_chunk`。
//! 窗口尺寸在轮询中比较 `terminal::size()`（不混用 crossterm `ReadConsoleInputW` 事件队列）。
//!
//! 全 crate 的 `unsafe` 仅限本文件这 3 处整数模式位 FFI 调用（无裸缓冲区指针操作）。

#![allow(unsafe_code)]

use std::io::{self, Read};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Console::{
    ENABLE_VIRTUAL_TERMINAL_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
};

use crate::term::utf8_stream::Utf8Carry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VtPoll {
    Bytes(String),
    Resized,
    TimedOut,
}

struct VtInner {
    rx: mpsc::Receiver<io::Result<Vec<u8>>>,
    carry: Utf8Carry,
}

static GLOBAL: OnceLock<Mutex<VtInner>> = OnceLock::new();

fn global() -> &'static Mutex<VtInner> {
    GLOBAL.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("moros-vt-stdin".to_string())
            .spawn(move || {
                let stdin = io::stdin();
                let mut locked = stdin.lock();
                loop {
                    let mut buf = [0u8; 8192];
                    match locked.read(&mut buf) {
                        Ok(0) => {
                            let _ = tx.send(Ok(Vec::new()));
                            break;
                        }
                        Ok(n) => {
                            if tx.send(Ok(buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => {
                            let _ = tx.send(Err(error));
                            break;
                        }
                    }
                }
            });
        Mutex::new(VtInner {
            rx,
            carry: Utf8Carry::new(),
        })
    })
}

pub fn save_stdin_mode() -> Option<u32> {
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if handle.is_null() {
            return None;
        }
        let mut mode = 0u32;
        if GetConsoleMode(handle, &mut mode) == 0 {
            None
        } else {
            Some(mode)
        }
    }
}

pub fn enable_vt_input() -> bool {
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if handle.is_null() {
            return false;
        }
        let mut mode = 0u32;
        if GetConsoleMode(handle, &mut mode) == 0 {
            return false;
        }
        SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_INPUT) != 0
    }
}

pub fn restore_stdin_mode(mode: u32) {
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if !handle.is_null() {
            let _ = SetConsoleMode(handle, mode);
        }
    }
}

pub fn drain_nonblocking() -> String {
    let Ok(mut inner) = global().lock() else {
        return String::new();
    };
    let mut raw = Vec::new();
    for _ in 0..64 {
        match inner.rx.try_recv() {
            Ok(Ok(bytes)) => raw.extend_from_slice(&bytes),
            Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => break,
        }
    }
    if raw.is_empty() {
        String::new()
    } else {
        inner.carry.feed(&raw)
    }
}

pub fn poll_chunk(timeout: Duration, last_size: &mut (usize, usize)) -> VtPoll {
    let deadline = Instant::now() + timeout;
    loop {
        let text = drain_nonblocking();
        if !text.is_empty() {
            return VtPoll::Bytes(text);
        }
        if let Ok((cols, rows)) = crossterm::terminal::size() {
            let size = (cols as usize, rows as usize);
            if size != *last_size {
                *last_size = size;
                return VtPoll::Resized;
            }
        }
        let now = Instant::now();
        if now >= deadline {
            return VtPoll::TimedOut;
        }
        let remaining = deadline.saturating_duration_since(now);
        std::thread::sleep(remaining.min(Duration::from_millis(4)));
    }
}

#[cfg(test)]
mod tests {
    use super::save_stdin_mode;

    #[test]
    fn save_stdin_mode_is_non_panicking_in_test_runner() {
        let _ = save_stdin_mode();
    }
}
