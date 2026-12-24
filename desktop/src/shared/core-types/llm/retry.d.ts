import type { LlmClientOptions, RetryOptions } from "./types.ts";
/** HTTP 响应错误及请求重试分类信息。 */
export declare class ProviderError extends Error {
	readonly status: number | undefined;
	readonly headers: Headers | undefined;
	readonly retryable: boolean | undefined;
	/** 上游 error.type / error.code（如 insufficient_quota、rate_limit_exceeded）。 */
	readonly errorType: string | undefined;
	constructor(message: string, status?: number, headers?: Headers, retryable?: boolean, errorType?: string);
}
/** 根据 HTTP 状态与错误类型判断请求是否可重试。 */
export declare function isRetryable(error: unknown): boolean;
/** 按可重试策略执行操作，退避等待可被 AbortSignal 中止。 */
export declare function withRetry<T>(
	operation: () => Promise<T>,
	retry: RetryOptions,
	runtime?: Pick<LlmClientOptions, "now" | "random" | "sleep">,
): Promise<T>;
