//! 客户端标识（User-Agent）预设与请求头覆盖。
//!
//! 对应原 `llm/client-identity.ts` 与 `core.ts` 的 `requestClientHeaders`：
//! 预设值让 Moros 请求上游网关时呈现为受支持的编程客户端；`default` 不写 UA，
//! 由 `HttpTransport` 决定（provider headers 有 UA 则沿用，否则用 Moros UA）。

use std::collections::BTreeMap;

pub use crate::config::schema::ClientIdentity;

/// 按客户端标识返回固定 User-Agent；`default` 返回空串（不覆盖请求头）。
pub const fn client_identity_user_agent(identity: ClientIdentity) -> &'static str {
    match identity {
        ClientIdentity::Default => "",
        ClientIdentity::Codex => "codex_cli_rs/0.177.1 (Mac OS 26.3.1; arm64) iTerm.app/3.6.9",
        ClientIdentity::ClaudeCode => "claude-cli/2.1.321 (external, cli)",
        ClientIdentity::Opencode => "opencode/1.19.6",
        ClientIdentity::Zcode => "ZCode/4.2.0",
        ClientIdentity::Antigravity => {
            "antigravity/hub/2.40.0 (aidev_client; os_type=darwin; arch=arm64; cl=1042482837)"
        }
    }
}

/// 将客户端标识应用到 provider headers，返回新的请求 headers。
///
/// - `default`：原样保留 provider headers；为空时返回 `None`（省略 `headers` 字段）。
/// - 预设值：剔除所有大小写不敏感的 `User-Agent`，写入 `"User-Agent": <预设值>`；
///   provider headers 本身不会被修改。
pub fn request_client_headers(
    provider_headers: &BTreeMap<String, String>,
    identity: ClientIdentity,
) -> Option<BTreeMap<String, String>> {
    if identity == ClientIdentity::Default {
        return (!provider_headers.is_empty()).then(|| provider_headers.clone());
    }
    let mut headers = BTreeMap::new();
    for (name, value) in provider_headers {
        if !name.eq_ignore_ascii_case("user-agent") {
            headers.insert(name.clone(), value.clone());
        }
    }
    headers.insert(
        "User-Agent".to_string(),
        client_identity_user_agent(identity).to_string(),
    );
    Some(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_is_empty_only_for_default() {
        assert_eq!(client_identity_user_agent(ClientIdentity::Default), "");
        for identity in [
            ClientIdentity::Codex,
            ClientIdentity::ClaudeCode,
            ClientIdentity::Opencode,
            ClientIdentity::Zcode,
            ClientIdentity::Antigravity,
        ] {
            assert!(!client_identity_user_agent(identity).is_empty());
        }
    }
}
