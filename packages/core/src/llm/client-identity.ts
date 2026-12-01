/**
 * 客户端标识（User-Agent）预设。
 *
 * 用途：让 Moros 请求上游网关时呈现为受支持的编程客户端。注意：许多网关并非只校验
 * UA，还可能检查配套 headers、会话 token 或服务端签名；切换标识不保证绕过限制。
 *
 * "default" 不写入 UA，由 HttpTransport 决定：provider.headers 有 UA 则沿用，否则用 Moros UA。
 */
export const CLIENT_IDENTITIES = {
	default: "",
	codex: "codex_cli_rs/0.104.0 (Windows 10.0.19045; x86_64)",
	"claude-code": "claude-cli/2.1.353 (external, cli)",
	cline: "Cline/3.18.0",
	opencode: "opencode/1.0.0",
	zcode: "zcode/1.0.0",
} as const;

export type ClientIdentity = keyof typeof CLIENT_IDENTITIES;

export const CLIENT_IDENTITY_VALUES = Object.keys(CLIENT_IDENTITIES) as readonly ClientIdentity[];
