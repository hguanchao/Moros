import { useEffect, useState } from "react";

/**
 * 延迟一段时间后才更新的值；连续变化会重置计时。
 *
 * 用于「事件计数」这类高频触发源：每个事件都发一次全量 RPC 代价太高，等输入稳定后再刷新。
 */
export function useDebouncedValue<T>(value: T, delayMs: number): T {
	const [debounced, setDebounced] = useState(value);
	useEffect(() => {
		const timer = setTimeout(() => setDebounced(value), delayMs);
		return () => clearTimeout(timer);
	}, [value, delayMs]);
	return debounced;
}
