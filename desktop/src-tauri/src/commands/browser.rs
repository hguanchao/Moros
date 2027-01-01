//! Tauri 命令：工作台内嵌浏览器（原生子 WebView，真实导航，不使用 iframe）。

use serde_json::json;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Runtime, WebviewBuilder, WebviewUrl,
    Window,
};

use crate::error::RpcError;

const BROWSER_LABEL: &str = "moros-browser";
const BROWSER_URL_EVENT: &str = "moros:browser-url";

fn parse_http_url(url: &str) -> Result<url::Url, RpcError> {
    let parsed = url::Url::parse(url).map_err(|_| RpcError::new("Invalid URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(RpcError::new("Only http(s) URLs are allowed"));
    }
    Ok(parsed)
}

fn browser_webview<R: Runtime>(app: &AppHandle<R>) -> Result<tauri::Webview<R>, RpcError> {
    app.get_webview(BROWSER_LABEL)
        .ok_or_else(|| RpcError::new("Browser is not open"))
}

/// 打开（或复用）内嵌浏览器 WebView：首导航按给定 bounds 创建子 WebView，后续复用并导航。
#[tauri::command]
pub async fn browser_open<R: Runtime>(
    app: AppHandle<R>,
    window: Window<R>,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), RpcError> {
    let parsed = parse_http_url(&url)?;
    let width = width.max(1.0);
    let height = height.max(1.0);
    if let Some(webview) = app.get_webview(BROWSER_LABEL) {
        webview
            .set_position(LogicalPosition::new(x, y))
            .map_err(|error| RpcError::new(error.to_string()))?;
        webview
            .set_size(LogicalSize::new(width, height))
            .map_err(|error| RpcError::new(error.to_string()))?;
        webview
            .navigate(parsed)
            .map_err(|error| RpcError::new(error.to_string()))?;
        webview
            .show()
            .map_err(|error| RpcError::new(error.to_string()))?;
        return Ok(());
    }
    let emit_app = app.clone();
    let builder = WebviewBuilder::new(BROWSER_LABEL, WebviewUrl::External(parsed)).on_navigation(
        move |target| {
            let _ = emit_app.emit(BROWSER_URL_EVENT, json!({ "url": target.as_str() }));
            true
        },
    );
    window
        .add_child(
            builder,
            LogicalPosition::new(x, y),
            LogicalSize::new(width, height),
        )
        .map_err(|error| RpcError::new(format!("Failed to open browser webview: {error}")))?;
    Ok(())
}

/// 让内嵌 WebView 导航到新的 http(s) 地址。
#[tauri::command]
pub async fn browser_navigate<R: Runtime>(app: AppHandle<R>, url: String) -> Result<(), RpcError> {
    let parsed = parse_http_url(&url)?;
    browser_webview(&app)?
        .navigate(parsed)
        .map_err(|error| RpcError::new(error.to_string()))
}

/// 网页历史后退。
#[tauri::command]
pub async fn browser_back<R: Runtime>(app: AppHandle<R>) -> Result<(), RpcError> {
    browser_webview(&app)?
        .eval("history.back()")
        .map_err(|error| RpcError::new(error.to_string()))
}

/// 网页历史前进。
#[tauri::command]
pub async fn browser_forward<R: Runtime>(app: AppHandle<R>) -> Result<(), RpcError> {
    browser_webview(&app)?
        .eval("history.forward()")
        .map_err(|error| RpcError::new(error.to_string()))
}

/// 重新加载当前页面。
#[tauri::command]
pub async fn browser_reload<R: Runtime>(app: AppHandle<R>) -> Result<(), RpcError> {
    browser_webview(&app)?
        .reload()
        .map_err(|error| RpcError::new(error.to_string()))
}

/// 同步工作台面板在窗口客户区中的逻辑像素位置与尺寸到子 WebView。
#[tauri::command]
pub async fn browser_set_bounds<R: Runtime>(
    app: AppHandle<R>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), RpcError> {
    let webview = browser_webview(&app)?;
    webview
        .set_position(LogicalPosition::new(x, y))
        .map_err(|error| RpcError::new(error.to_string()))?;
    webview
        .set_size(LogicalSize::new(width.max(1.0), height.max(1.0)))
        .map_err(|error| RpcError::new(error.to_string()))
}

/// 显示或隐藏子 WebView（工作台切到其他标签/面板收起时隐藏，避免原生层遮挡 DOM）。
#[tauri::command]
pub async fn browser_set_visible<R: Runtime>(
    app: AppHandle<R>,
    visible: bool,
) -> Result<(), RpcError> {
    let Some(webview) = app.get_webview(BROWSER_LABEL) else {
        return Ok(());
    };
    let result = if visible {
        webview.show()
    } else {
        webview.hide()
    };
    result.map_err(|error| RpcError::new(error.to_string()))
}

/// 关闭并释放内嵌浏览器 WebView。
#[tauri::command]
pub async fn browser_close<R: Runtime>(app: AppHandle<R>) -> Result<(), RpcError> {
    if let Some(webview) = app.get_webview(BROWSER_LABEL) {
        webview
            .close()
            .map_err(|error| RpcError::new(error.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_http_url_allows_only_http_and_https() {
        assert!(parse_http_url("http://localhost:3000").is_ok());
        assert!(parse_http_url("https://example.com/docs?q=1").is_ok());
        assert!(parse_http_url("file:///C:/secret").is_err());
        assert!(parse_http_url("javascript:alert(1)").is_err());
        assert!(parse_http_url("not a url").is_err());
    }
}
