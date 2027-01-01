//! Tauri 命令：工作台内嵌终端（portable-pty 持久伪终端，Windows 走 ConPTY）。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Runtime, State};

use crate::error::RpcError;
use crate::state::AppState;

pub const TERMINAL_DATA_EVENT: &str = "moros:terminal-data";
pub const TERMINAL_EXIT_EVENT: &str = "moros:terminal-exit";

struct PtySession {
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

fn sessions() -> &'static Mutex<HashMap<String, PtySession>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, PtySession>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TerminalDataPayload {
    id: String,
    data_base64: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TerminalExitPayload {
    id: String,
    exit_code: Option<i32>,
}

fn shell_command() -> CommandBuilder {
    #[cfg(windows)]
    {
        let mut cmd = CommandBuilder::new("powershell.exe");
        cmd.arg("-NoLogo");
        cmd
    }
    #[cfg(not(windows))]
    {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
        CommandBuilder::new(shell)
    }
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.clamp(2, 500),
        cols: cols.clamp(2, 500),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// 打开持久 PTY 会话：启动用户 shell，输出按原始字节 base64 以事件流推送，退出时推送退出码。
#[tauri::command]
pub async fn terminal_open<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    root: String,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<Value, RpcError> {
    let cwd = state
        .host()?
        .resolve_terminal_cwd(&root, cwd.as_deref())
        .await?;
    let id = uuid::Uuid::new_v4().to_string();
    let pair = native_pty_system()
        .openpty(pty_size(cols, rows))
        .map_err(|error| RpcError::new(format!("Failed to open PTY: {error}")))?;
    let master = pair.master;
    let slave = pair.slave;
    let mut command = shell_command();
    command.cwd(&cwd);
    command.env("TERM", "xterm-256color");
    let mut child = slave
        .spawn_command(command)
        .map_err(|error| RpcError::new(format!("Failed to start shell: {error}")))?;
    drop(slave);
    let mut reader = match master.try_clone_reader() {
        Ok(reader) => reader,
        Err(error) => {
            let _ = child.kill();
            return Err(RpcError::new(format!("Failed to read PTY: {error}")));
        }
    };
    let writer = match master.take_writer() {
        Ok(writer) => writer,
        Err(error) => {
            let _ = child.kill();
            return Err(RpcError::new(format!("Failed to write PTY: {error}")));
        }
    };
    let killer = child.clone_killer();

    // 先登记会话再启动读/退出线程：进程若立即退出，退出线程的清理不会早于登记。
    {
        let mut map = match sessions().lock() {
            Ok(map) => map,
            Err(_) => {
                let _ = child.kill();
                return Err(RpcError::new("Terminal lock poisoned"));
            }
        };
        map.insert(
            id.clone(),
            PtySession {
                writer,
                master,
                killer,
            },
        );
    }

    let reader_id = id.clone();
    let reader_app = app.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let payload = TerminalDataPayload {
                        id: reader_id.clone(),
                        data_base64: base64::engine::general_purpose::STANDARD.encode(&buf[..n]),
                    };
                    let _ = reader_app.emit(TERMINAL_DATA_EVENT, payload);
                }
            }
        }
    });

    let exit_id = id.clone();
    let exit_app = app.clone();
    std::thread::spawn(move || {
        let exit_code = child
            .wait()
            .ok()
            .map(|status| i32::try_from(status.exit_code()).unwrap_or(-1));
        let _ = exit_app.emit(
            TERMINAL_EXIT_EVENT,
            TerminalExitPayload {
                id: exit_id.clone(),
                exit_code,
            },
        );
        if let Ok(mut map) = sessions().lock() {
            map.remove(&exit_id);
        }
    });

    Ok(json!({ "id": id, "cwd": cwd }))
}

/// 向 PTY 写入键盘输入（xterm onData 产出的原始字节串）。
#[tauri::command]
pub async fn terminal_write(id: String, data: String) -> Result<(), RpcError> {
    let mut map = sessions()
        .lock()
        .map_err(|_| RpcError::new("Terminal lock poisoned"))?;
    let session = map
        .get_mut(&id)
        .ok_or_else(|| RpcError::new("Terminal session not found"))?;
    let result = session
        .writer
        .write_all(data.as_bytes())
        .and_then(|()| session.writer.flush());
    result.map_err(|error| RpcError::new(format!("Terminal write failed: {error}")))
}

/// 同步终端窗口尺寸到 PTY，保证全屏程序与自动换行正确。
#[tauri::command]
pub async fn terminal_resize(id: String, cols: u16, rows: u16) -> Result<(), RpcError> {
    let map = sessions()
        .lock()
        .map_err(|_| RpcError::new("Terminal lock poisoned"))?;
    let session = map
        .get(&id)
        .ok_or_else(|| RpcError::new("Terminal session not found"))?;
    session
        .master
        .resize(pty_size(cols, rows))
        .map_err(|error| RpcError::new(format!("Terminal resize failed: {error}")))
}

/// 终止并移除 PTY 会话。
#[tauri::command]
pub async fn terminal_kill(id: String) -> Result<(), RpcError> {
    let removed = sessions()
        .lock()
        .map_err(|_| RpcError::new("Terminal lock poisoned"))?
        .remove(&id);
    if let Some(mut session) = removed {
        let _ = session.killer.kill();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pty_size_clamps_extreme_dimensions() {
        let small = pty_size(0, 1);
        assert_eq!((small.cols, small.rows), (2, 2));
        let huge = pty_size(10_000, 999);
        assert_eq!((huge.cols, huge.rows), (500, 500));
        let normal = pty_size(120, 36);
        assert_eq!((normal.cols, normal.rows), (120, 36));
    }
}
