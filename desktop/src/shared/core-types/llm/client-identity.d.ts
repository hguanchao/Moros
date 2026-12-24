/**
 * 客户端标识（User-Agent）预设。
 *
 * 用途：让 Moros 请求上游网关时呈现为受支持的编程客户端。注意：许多网关并非只校验
 * UA，还可能检查配套 headers、会话 token 或服务端签名；切换标识不保证绕过限制。
 *
 * "default" 不写入 UA，由 HttpTransport 决定：provider.headers 有 UA 则沿用，否则用 Moros UA。
 * 预设值参考 CLIProxyAPI 与 ZCode 官方仓库中的默认请求头。
 */
export declare const CLIENT_IDENTITIES: {
	readonly default: "";
	readonly codex: "codex_cli_rs/0.177.1 (Mac OS 26.3.1; arm64) iTerm.app/3.6.9";
	readonly "claude-code": "claude-cli/2.1.321 (external, cli)";
	readonly opencode: "opencode/1.19.6";
	readonly zcode: "ZCode/4.2.0";
	readonly antigravity: "antigravity/hub/2.40.0 (aidev_client; os_type=darwin; arch=arm64; cl=1042482837)";
};
