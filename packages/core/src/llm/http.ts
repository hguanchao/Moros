import type { ProxyAgent } from "undici";

import { VERSION } from "../version.ts";
import { ProviderError } from "./retry.ts";
import type { ModelRequest } from "./types.ts";
import type { ProtocolAdapter } from "./protocol.ts";

/** 客户端标识 UA：如实亮明 Moros 身份与版本，供上游供应商识别（RFC 7231 单 token 形态）。 */
export const CLIENT_USER_AGENT = `moros/${VERSION}`;

export interface HttpTransportOptions {
	readonly fetch?: typeof fetch;
	/** HTTPS_PROXY 的可注入来源。 */
	readonly env?: NodeJS.ProcessEnv;
}

/** 通过原生 fetch 发起协议请求，并在完整消费响应流后释放请求时限。 */
export class HttpTransport {
	readonly #fetch: typeof fetch;
	readonly #env: NodeJS.ProcessEnv;

	constructor(options: HttpTransportOptions = {}) {
		this.#fetch = options.fetch ?? fetch;
		this.#env = options.env ?? process.env;
	}

	/** 在提供的回调中消费响应；超时覆盖请求头等待和响应流读取。 */
	async withResponse<T>(
		request: ModelRequest,
		adapter: ProtocolAdapter,
		signal: AbortSignal | undefined,
		consume: (stream: ReadableStream<Uint8Array>, signal: AbortSignal) => Promise<T>,
	): Promise<T> {
		const controller = new AbortController();
		const timeout = setTimeout(() => controller.abort(new Error("Request timed out")), request.timeoutMs ?? 120_000);
		const combinedSignal = signal ? AbortSignal.any([signal, controller.signal]) : controller.signal;
		let proxyAgent: ProxyAgent | undefined;

		try {
			const url = adapter.endpoint(request.baseUrl, request);
			const body = JSON.stringify(adapter.body(request));
			const headers = adapter.headers(request);
			// 客户端标识：未显式配置时补默认 UA，供应商 headers 里的同名头（大小写不敏感）优先
			const hasUserAgent = [...headers.keys()].some((key) => key.toLowerCase() === "user-agent");
			if (!hasUserAgent) headers.set("user-agent", CLIENT_USER_AGENT);
			// 显式 direct 强制直连（忽略 HTTPS_PROXY）；其余沿用旧行为：
			// 有显式 httpProxy 用它，否则回退到系统 HTTPS_PROXY。
			const proxyUrl =
				request.proxyMode === "direct"
					? undefined
					: (request.httpProxy ?? (this.#fetch === fetch ? this.#env.HTTPS_PROXY : undefined));
			let fetchImpl: typeof fetch = this.#fetch;
			let init: RequestInit = {
				method: "POST",
				headers: Object.fromEntries(headers.entries()),
				body,
				signal: combinedSignal,
			};
			if (proxyUrl !== undefined) {
				if (this.#fetch !== fetch) throw new Error("Custom fetch implementations cannot be combined with httpProxy");
				// 只有配了代理才需要 undici：静态导入会让每个用户都付它的加载成本（实测约 127 ms），
				// 而原生 fetch 不支持自定义 dispatcher，又绕不开它。
				const { ProxyAgent: createProxyAgent, fetch: undiciFetch } = await import("undici");
				proxyAgent = new createProxyAgent(proxyUrl);
				fetchImpl = undiciFetch as unknown as typeof fetch;
				init = { ...init, dispatcher: proxyAgent } as RequestInit;
			}

			const response = await fetchImpl(url, init);
			if (!response.ok) {
				const raw = await response.text();
				const failure = providerFailure(raw);
				throw new ProviderError(
					failure.message,
					response.status,
					new Headers(Object.fromEntries(response.headers.entries())),
					undefined,
					failure.errorType,
				);
			}
			if (!response.body) throw new ProviderError("Provider response has no body", undefined, undefined, true);
			return await consume(response.body as unknown as ReadableStream<Uint8Array>, combinedSignal);
		} catch (error) {
			if (controller.signal.aborted && !signal?.aborted) {
				throw new ProviderError("Provider request timed out", undefined, undefined, true);
			}
			throw error;
		} finally {
			clearTimeout(timeout);
			await proxyAgent?.close().catch(() => undefined);
		}
	}
}

/**
 * 从上游错误响应体提取用户可读消息与错误类型。
 * 优先 `error.type` / `error.code`（OpenAI 风格）或顶层 `type` / `code`；
 * 消息缺失时退回错误类型，非 JSON 响应只保留字节数。
 */
function providerFailure(raw: string): { message: string; errorType?: string } {
	try {
		const value: unknown = JSON.parse(raw);
		if (value && typeof value === "object" && !Array.isArray(value)) {
			const record = value as Record<string, unknown>;
			const nested = record.error;
			const source =
				nested && typeof nested === "object" && !Array.isArray(nested) ? (nested as Record<string, unknown>) : record;
			const errorType = stringValue(source.type) ?? stringValue(source.code);
			const message = stringValue(source.message) ?? errorType;
			if (message !== undefined) {
				return {
					message: message.slice(0, 1000),
					...(errorType === undefined ? {} : { errorType: errorType.slice(0, 200) }),
				};
			}
		}
	} catch {
		return { message: `Provider request failed (${raw.length} bytes)` };
	}
	return { message: `Provider request failed (${raw.length} bytes)` };
}

function stringValue(value: unknown): string | undefined {
	return typeof value === "string" && value.length > 0 ? value : undefined;
}
