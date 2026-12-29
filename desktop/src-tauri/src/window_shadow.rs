//! Windows 无边框窗口的 DWM 投影。
//!
//! `tauri.conf.json` 关闭 `shadow` 后，tao 的 `WM_NCCALCSIZE` 会让客户区铺满整个窗口，
//! 四边不再出现原生窗框线（开着 `shadow` 时 Windows 10 只在左/右/下画 1px 深色线，顶部没有）。
//! 这里再调用 `DwmExtendFrameIntoClientArea` 做 1px 顶部玻璃延伸，让 DWM 重新为无边框窗口
//! 绘制投影：内容铺满四边、没有窗框线，窗口外仍有系统阴影（Chromium 无边框窗口同款做法）。

use tauri::{Runtime, Window};

#[cfg(windows)]
use tauri::Manager;
#[cfg(windows)]
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
#[cfg(windows)]
use windows::Win32::UI::Controls::MARGINS;

/// 让 DWM 为无边框窗口绘制投影；最大化时清空玻璃延伸，还原后再恢复。
pub(crate) fn sync_window_shadow<R: Runtime>(window: &Window<R>) {
    #[cfg(windows)]
    apply(window);
    #[cfg(not(windows))]
    let _ = window;
}

/// 只有非最大化时才做顶部 1px 玻璃延伸；最大化铺满工作区，不应再要投影。
#[cfg(windows)]
fn frame_margins(maximized: bool) -> MARGINS {
    if maximized {
        return MARGINS::default();
    }
    MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: 1,
        cyBottomHeight: 0,
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn apply<R: Runtime>(window: &Window<R>) {
    let Some(webview_window) = window.app_handle().get_webview_window(window.label()) else {
        return;
    };
    let Ok(hwnd) = webview_window.hwnd() else {
        return;
    };
    let margins = frame_margins(window.is_maximized().unwrap_or(false));
    // 仅一次最小范围的 Win32 调用：顶部 1px 玻璃延伸触发 DWM 投影。
    let result = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
    if let Err(error) = result {
        eprintln!("[moros] window shadow update failed: {error}");
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::frame_margins;

    #[test]
    fn margins_only_extend_top_when_not_maximized() {
        let normal = frame_margins(false);
        assert_eq!(
            (
                normal.cxLeftWidth,
                normal.cxRightWidth,
                normal.cyTopHeight,
                normal.cyBottomHeight
            ),
            (0, 0, 1, 0)
        );
        let maximized = frame_margins(true);
        assert_eq!(
            (
                maximized.cxLeftWidth,
                maximized.cxRightWidth,
                maximized.cyTopHeight,
                maximized.cyBottomHeight
            ),
            (0, 0, 0, 0)
        );
    }
}
