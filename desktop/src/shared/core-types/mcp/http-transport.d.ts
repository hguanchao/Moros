import { type JsonRpcMessage } from "./json-rpc.ts";
import { TransportEvents, type McpTransport } from "./transport.ts";
/** HTTP 状态错误；body 只保留片段，避免把整页错误塞进状态行。 */
export declare class McpHttpError extends Error {
	readonly status: number;
	readonly body: string;
	constructor(status: number, message: string, body?: string);
}
export interface StreamableHttpTransportOptions {
	readonly url: string;
	readonly headers?: Readonly<Record<string, string>>;
	readonly fetch?: typeof fetch;
	/** 是否在初始化后打开 server→client 的 GET 事件流；默认 true。 */
	readonly openGetStream?: boolean;
}
/**
 * MCP Streamable HTTP 传输。
 *
 * 客户端消息用 POST；响应可能是单个 JSON，也可能是一条 SSE 流（服务端在干活过程中把
 * 进度/结果推回来）。初始化完成后另开一条 GET 流接收服务端主动通知；部分服务端不提供
 * 这条流，遇到 404/405/406/501 就安静停止，不影响工具调用。
 */
export declare class StreamableHttpTransport extends TransportEvents implements McpTransport {
	#private;
	constructor(options: StreamableHttpTransportOptions);
	start(): Promise<void>;
	setProtocolVersion(version: string): void;
	send(
		message: JsonRpcMessage,
		options?: {
			readonly signal?: AbortSignal;
		},
	): Promise<void>;
	close(): Promise<void>;
}
