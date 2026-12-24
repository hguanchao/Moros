export interface SseMessage {
	event?: string;
	data: string;
	id?: string;
}
export interface SseOptions {
	readonly idleTimeoutMs?: number;
	readonly signal?: AbortSignal;
}
/** 按 SSE 行协议分块解码，处理 CRLF、跨 chunk 行、多 data 行和 EOF 尾帧。 */
export declare function parseSse(stream: ReadableStream<Uint8Array>, options?: SseOptions): AsyncGenerator<SseMessage>;
