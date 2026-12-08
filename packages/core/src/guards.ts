/**
 * 「非 null 的对象且不是数组」这一判定在配置、事件回放、MCP 报文里反复出现，
 * 各自抄一份只会慢慢漂移，这里统一一处实现。
 */
export function isRecord(value: unknown): value is Record<string, unknown> {
	return typeof value === "object" && value !== null && !Array.isArray(value);
}
