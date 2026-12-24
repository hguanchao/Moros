import type { ConfigSkip } from "../config/schema.ts";
import { type SecretResolverOptions } from "../config/secrets.ts";
import type { McpServerConfig } from "./types.ts";
/**
 * `config.toml` 里的 MCP server 配置（与 Reins 同形）。
 *
 * 表名 `mcp_servers` / `mcpServers` 由 config/keys.ts 统一成后者；项目级 `project.toml`
 * 的同一张表在装载层被忽略——MCP 决定启动哪个本地进程，只允许用户级配置。
 */
export declare const SERVER_NAME_PATTERN: RegExp;
/**
 * 设置页写回 config.toml 的 MCP server 草稿（字段名与 TOML 一致）。
 * 校验直接复用 parseMcpServers，避免两处规则漂移。
 */
export interface McpServerDraft {
	readonly type?: "stdio" | "http" | "sse" | undefined;
	readonly command?: string | undefined;
	readonly args?: readonly string[] | undefined;
	readonly url?: string | undefined;
	readonly headers?: Readonly<Record<string, string>> | undefined;
	readonly env?: Readonly<Record<string, string>> | undefined;
	readonly timeout?: number | undefined;
	readonly disabled?: boolean | undefined;
}
/** 校验并规范化一个 server 草稿；非法时抛错（消息可直接展示给使用者）。 */
export declare function validateMcpServerDraft(name: string, draft: McpServerDraft): McpServerConfig;
/**
 * 解析 `[mcp_servers]` 表，逐条容错。
 *
 * - 名称只允许字母、数字、`-`、`_`；
 * - `type` 可省略，由 command/url 推断；
 * - command 与 url 互斥且必须有一个；
 * - stdio 必须有 command，http/sse 必须有 url；
 * - 字段校验失败只跳过该条目，其余 server 照常加载。
 * @param raw 归一化后的 `mcpServers` 值；undefined 表示没有配置。
 * @returns 通过校验的 server 清单与被跳过条目的诊断。
 */
export declare function parseMcpServers(raw: unknown): {
	readonly servers: readonly McpServerConfig[];
	readonly skipped: readonly ConfigSkip[];
};
/**
 * 解析一个 server 的 env / headers 里的 `${ENV}` 与 `!command`。
 *
 * 与 providers.json 的密钥规则共用 `resolveSecret`；缺失变量或命令失败会抛错，由管理器
 * 把该 server 标成不可用，而不是拿半套凭据去连接。
 * @param config 目标 server 配置。
 * @param options 环境变量来源、命令执行器与中止信号（测试可注入）。
 */
export declare function resolveMcpEnvironment(
	config: McpServerConfig,
	options?: SecretResolverOptions,
): Promise<{
	readonly env: Record<string, string>;
	readonly headers: Record<string, string>;
}>;
