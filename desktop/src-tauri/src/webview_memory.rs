//! WebView2 后台内存策略：窗口最小化或不可见时请求低内存级别，恢复时回到正常级别。

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
use tauri::Manager;
use tauri::{Runtime, Window};

static APPLIED_LOW_MEMORY: AtomicBool = AtomicBool::new(false);

/// 只有窗口不可见（包括最小化）时才降低 WebView2 内存级别，避免正常使用时增加首帧延迟。
pub(crate) fn should_use_low_memory(minimized: bool, visible: bool) -> bool {
    minimized || !visible
}

#[cfg(windows)]
pub(crate) fn sync_window_memory_policy<R: Runtime>(window: &Window<R>) {
    let Some(webview_window) = window.app_handle().get_webview_window(window.label()) else {
        return;
    };
    let low = should_use_low_memory(
        window.is_minimized().unwrap_or(false),
        window.is_visible().unwrap_or(true),
    );
    if APPLIED_LOW_MEMORY.swap(low, Ordering::SeqCst) == low {
        return;
    }
    if let Err(error) = webview_window.with_webview(move |webview| set_memory_level(webview, low)) {
        APPLIED_LOW_MEMORY.store(!low, Ordering::SeqCst);
        eprintln!("[moros] webview memory policy dispatch failed: {error}");
    }
}

#[cfg(not(windows))]
pub(crate) fn sync_window_memory_policy<R: Runtime>(_window: &Window<R>) {}

#[cfg(windows)]
fn set_memory_level(webview: tauri::webview::PlatformWebview, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    use windows_core::Interface;

    #[allow(unsafe_code)]
    let result: windows_core::Result<()> = (|| {
        let controller = webview.controller();
        // COM 调用需要 unsafe；作用域仅限取得 WebView2 接口并设置内存目标级别。
        let core = unsafe { controller.CoreWebView2()? };
        let core = core.cast::<ICoreWebView2_19>()?;
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        unsafe { core.SetMemoryUsageTargetLevel(level) }
    })();
    if let Err(error) = result {
        eprintln!("[moros] webview memory level update failed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::should_use_low_memory;

    #[test]
    fn low_memory_only_when_minimized_or_hidden() {
        assert!(!should_use_low_memory(false, true));
        assert!(should_use_low_memory(true, true));
        assert!(should_use_low_memory(false, false));
    }
}
