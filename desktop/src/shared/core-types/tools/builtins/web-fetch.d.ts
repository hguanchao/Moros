import type { ToolDefinition } from "../../harness/types.ts";
/** 网页抓取的网络选项；代理口径与 Core 的全局配置一致。 */
export interface WebFetchOptions {
	readonly proxyMode?: "system" | "direct" | "manual";
	readonly httpProxy?: string;
	/** system 模式读取 HTTPS_PROXY 的来源；测试可注入。 */
	readonly env?: NodeJS.ProcessEnv;
	/** 测试注入；与代理互斥（与 HttpTransport 同一约束）。 */
	readonly fetch?: typeof fetch;
	/** 测试注入 DNS 解析，生产环境始终校验所有解析地址。 */
	readonly lookupHost?: LookupHost;
}
/** 判定 IPv4/IPv6 是否落在私网、环回、链路本地等禁止抓取的范围（SSRF 防护）。 */
export declare function isPrivateAddress(ip: string): boolean;
type LookupHost = (hostname: string) => Promise<
	readonly {
		address: string;
	}[]
>;
/**
 * 校验抓取目的地不是私网地址：IP 字面量直接判定；域名解析出的**全部**地址都必须公开。
 * 用于初始 URL 与每一跳重定向，防止 SSRF 把工具变成内网探测探针。
 * @param hostname 目标主机名。
 * @param lookupHost DNS 解析函数；测试可注入固定值。
 * @throws 目的地是私网地址或解析失败时抛错（fail-closed）。
 */
export declare function assertPublicDestination(hostname: string, lookupHost?: LookupHost): Promise<void>;
/** 按 Content-Type 把响应体转成模型可读文本：HTML/XML 走 Markdown，纯文本与 JSON 原样返回。 */
export declare function bodyToText(contentType: string, body: string): string;
interface SearchResult {
	title: string;
	snippet: string;
	url: string;
}
export declare function parseWebSearchResults(
	html: string,
	domains?: readonly string[],
	maxResults?: number,
): SearchResult[];
/**
 * 建立浏览网页工具定义：读取公开网页并转为 Markdown 交给模型。
 * 网络出站动作按 shell 资源门控——ask 挂卡、auto 按风险放行（medium 静默）、
 * 计划模式与只读审查的 standard 档直接拒绝；私网目的地一律阻断。
 * @param options 代理与测试注入；代理口径与 Core 全局配置一致。
 */
export declare function createWebFetchTool(options?: WebFetchOptions): ToolDefinition;
export declare function createWebSearchTool(options?: WebFetchOptions): ToolDefinition;
export {};
