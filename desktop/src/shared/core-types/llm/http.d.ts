import type { ModelRequest } from "./types.ts";
import type { ProtocolAdapter } from "./protocol.ts";
/** 客户端标识 UA：如实亮明 Moros 身份与版本，供上游供应商识别（RFC 7231 单 token 形态）。 */
export declare const CLIENT_USER_AGENT = "moros/0.1.0";
export interface HttpTransportOptions {
	readonly fetch?: typeof fetch;
	/** HTTPS_PROXY 的可注入来源。 */
	readonly env?: NodeJS.ProcessEnv;
}
/** 通过原生 fetch 发起协议请求，并在完整消费响应流后释放请求时限。 */
export declare class HttpTransport {
	#private;
	constructor(options?: HttpTransportOptions);
	/** 在提供的回调中消费响应；超时覆盖请求头等待和响应流读取。 */
	withResponse<T>(
		request: ModelRequest,
		adapter: ProtocolAdapter,
		signal: AbortSignal | undefined,
		consume: (stream: ReadableStream<Uint8Array>, signal: AbortSignal) => Promise<T>,
	): Promise<T>;
}
