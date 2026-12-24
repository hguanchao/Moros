import { type JsonRpcMessage } from "./json-rpc.ts";
/** 单帧安全上限；超过视为协议错误，不把内存交给对端。 */
export declare const DEFAULT_MAX_MESSAGE_BYTES: number;
/** stderr 尾部保留量；`/mcps` 只展示诊断，不需要完整日志。 */
export declare const DEFAULT_MAX_STDERR_BYTES: number;
export interface JsonRpcLineReaderOptions {
	readonly maxMessageBytes?: number;
	readonly maxStderrBytes?: number;
	readonly onMessage: (message: JsonRpcMessage) => void;
	readonly onError: (error: Error) => void;
	readonly onStderr?: (chunk: string) => void;
}
/**
 * 把子进程 stdout 按 MCP stdio 的分帧规则切开：一行一条 JSON-RPC 报文。
 *
 * 一次 data 事件可能带半条报文、也可能带好几条；不完整的字节先缓存，等到换行再一次性
 * 拼接解析。stderr 按协议只放日志，保留尾部供失败诊断，不参与协议。
 */
export declare class JsonRpcLineReader {
	#private;
	constructor(options: JsonRpcLineReaderOptions);
	/** 最近收到的 stderr 尾部（UTF-8）。 */
	get stderr(): string;
	/** 接收一段 stdout 字节，按换行派发完整报文。 */
	readStdout(chunk: Uint8Array): void;
	/** 接收一段 stderr 字节，只保留尾部。 */
	readStderr(chunk: Uint8Array): void;
	/** stdout 结束：没等到换行的半条报文属于协议错误，丢弃并报告。 */
	end(): void;
}
