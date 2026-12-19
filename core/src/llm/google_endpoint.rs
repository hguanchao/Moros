//! Google Generative Language API 的 Base URL 与模型 ID 归一。

/// 规范化 Google Generative Language API 的 Base URL，保证落在 `/v1beta`。
pub fn google_base_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.ends_with("/v1beta/models") {
        base[..base.len() - "/models".len()].to_string()
    } else if let Some(without_models) = base.strip_suffix("/models") {
        format!("{without_models}/v1beta")
    } else if base.ends_with("/v1beta") {
        base.to_string()
    } else {
        format!("{base}/v1beta")
    }
}

/// 把用户填写或上游返回的模型 ID 规范为 Google API 使用的 `models/{id}`。
pub fn google_model_id(model: &str) -> String {
    let trimmed = model.trim();
    let stripped = trimmed.strip_prefix("models/").unwrap_or(trimmed);
    format!("models/{stripped}")
}
