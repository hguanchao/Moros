import { type JsonRpcMessage } from "./json-rpc.ts";
import { TransportEvents, type McpTransport } from "./transport.ts";
export interface StdioTransportOptions {
	readonly command: string;
	readonly args?: readonly string[];
	readonly cwd: string;
	/** 叠加在宿主环境之上的变量；默认继承宿主环境。 */
	readonly env?: Readonly<Record<string, string>>;
	/** false 时只传 `env`，不继承宿主环境。 */
	readonly inheritEnv?: boolean;
	readonly maxMessageBytes?: number;
	readonly maxStderrBytes?: number;
	/** SIGTERM 之后等多久发 SIGKILL，默认 2000ms。 */
	readonly closeTimeoutMs?: number;
	readonly onStderr?: (chunk: string) => void;
}
/**
 * 本地 MCP server 的 stdio 传输。
 *
 * 报文按行分帧，stdout 只认 JSON-RPC，stderr 只留尾部诊断。关闭遵循 MCP 的约定：
 * 关闭 stdin → 宽限 → SIGTERM → SIGKILL，并清理整个进程组。
 */
export declare class StdioTransport extends TransportEvents implements McpTransport {
	#private;
	constructor(options: StdioTransportOptions);
	get pid(): number | undefined;
	/** 最近收到的 stderr 尾部，连接失败时带进状态与 `/mcps`。 */
	get stderr(): string;
	start(): Promise<void>;
	send(
		message: JsonRpcMessage,
		options?: {
			readonly signal?: AbortSignal;
		},
	): Promise<void>;
	close(): Promise<void>;
}
