import type { McpTransport } from "./transport.ts";
import type { McpCallResult, McpToolInfo } from "./types.ts";
/** 控制请求（握手、列工具）的固定短超时。 */
export declare const CONTROL_TIMEOUT_MS = 15000;
/** 工具调用没配置时限时的默认值。 */
export declare const DEFAULT_CALL_TIMEOUT_MS = 120000;
/** 当前支持的最新协议版本；与 pi 的实现保持一致。 */
export declare const LATEST_PROTOCOL_VERSION = "2025-11-25";
export declare const SUPPORTED_PROTOCOL_VERSIONS: readonly ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
export interface McpRequestOptions {
	readonly signal?: AbortSignal;
	readonly timeoutMs?: number;
	readonly onProgress?: (progress: unknown) => void;
}
export interface McpClientOptions {
	readonly transport: McpTransport;
	readonly clientName: string;
	readonly version: string;
	readonly controlTimeoutMs?: number;
	readonly callTimeoutMs: number;
	/** 工作区根；声明 roots 能力并回应 server 的 roots/list。 */
	readonly roots?: readonly {
		readonly uri: string;
		readonly name: string;
	}[];
	/** 服务端通知（无 id 的报文）；`tools/list_changed` 由管理器关心。 */
	readonly onNotification?: (method: string, params: unknown) => void;
	/** 传输层错误；不会自动终止连接，连接关闭会另行派发。 */
	readonly onError?: (error: Error) => void;
}
type ClientState = "idle" | "connecting" | "connected" | "closed";
/**
 * MCP 客户端：把 JSON-RPC 的一问一答对上号。
 *
 * 传输层只管搬报文；这里负责请求 id、超时、取消、服务端反向请求，以及 tools 相关的
 * 协议细节。连接一旦关闭，所有在途请求都以 McpConnectionClosedError 收尾，不留下永不
 * 兑现的 Promise。
 */
export declare class McpClient {
	#private;
	constructor(options: McpClientOptions);
	get state(): ClientState;
	/** server 在 initialize 里声明的能力；未连接时为 undefined。 */
	get serverCapabilities(): Record<string, unknown> | undefined;
	/** server 在 initialize 里给出的使用说明；没有就是 undefined。 */
	get instructions(): string | undefined;
	/** 握手：initialize → notifications/initialized。 */
	connect(): Promise<void>;
	/**
	 * 列出远端工具，按 cursor 翻完所有页。
	 * @throws 对端返回的结构不符合协议、cursor 重复或超过页数上限时抛出。
	 */
	listTools(options?: McpRequestOptions): Promise<readonly McpToolInfo[]>;
	/** 调用远端工具；`isError` 由结果表达，不作为协议错误抛出。 */
	callTool(name: string, args: Record<string, unknown>, options?: McpRequestOptions): Promise<McpCallResult>;
	/**
	 * 健康检查：优先 ping；server 不实现 ping 时退回列一次工具。
	 * @throws ping 与列工具都失败时抛出最后一次错误。
	 */
	ping(options?: McpRequestOptions): Promise<void>;
	/** 关闭连接并拒绝所有在途请求；可重复调用。 */
	close(): Promise<void>;
}
export {};
