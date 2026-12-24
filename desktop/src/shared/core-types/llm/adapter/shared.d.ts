import type { ModelRequest, ModelUsage } from "../types.ts";
/** 流式请求的公共头：JSON 请求体与 SSE 响应；凭据头由各协议自行追加。 */
export declare function streamHeaders(request: ModelRequest): Headers;
/** 读取 JSON 对象里的有限数值；缺失或类型不符时按 0 计。 */
export declare function numberAt(value: Record<string, unknown>, key: string): number;
/** 合并同一响应的多次用量上报：后到的非零值覆盖，缓存字段沿用已有值。 */
export declare function mergeUsage(
	previous: ModelUsage | undefined,
	next: ModelUsage | undefined,
): ModelUsage | undefined;
/** 把流式累积的工具参数拼成结构化调用；参数不是合法 JSON 时报错。 */
export declare function parseToolCall(value: { id: string; name: string; json: string; itemId?: string }): {
	itemId?: string | undefined;
	id: string;
	name: string;
	arguments: Record<string, unknown>;
};
