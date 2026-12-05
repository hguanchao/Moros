/**
 * 将不可信工具参数收窄为对象。
 * @param value 待检查的参数值。
 * @returns 普通对象；输入不是对象时返回空对象。
 */
export function asToolArguments(value: unknown): Record<string, unknown> {
	return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
}

/**
 * 把 end 回退到 UTF-8 字符起始字节；续字节形如 `10xxxxxx`。
 * `Buffer.subarray` 的终点用它，避免把一个多字节字符截成 U+FFFD。
 */
export function utf8BoundaryEnd(buffer: Buffer, end: number): number {
	let index = Math.max(0, Math.min(end, buffer.length));
	while (index > 0 && (buffer[index]! & 0xc0) === 0x80) index -= 1;
	return index;
}

/** 把 start 前进到 UTF-8 字符起始字节；保留尾部预算时用它。 */
export function utf8BoundaryStart(buffer: Buffer, start: number): number {
	let index = Math.max(0, Math.min(start, buffer.length));
	while (index < buffer.length && (buffer[index]! & 0xc0) === 0x80) index += 1;
	return index;
}

/** 按 UTF-8 字节预算截取文本前缀；返回值始终落在字符边界上。 */
export function truncateUtf8(text: string, maxBytes: number): { text: string; truncated: boolean } {
	const buffer = Buffer.from(text, "utf8");
	if (buffer.length <= maxBytes) return { text, truncated: false };
	return { text: buffer.subarray(0, utf8BoundaryEnd(buffer, maxBytes)).toString("utf8"), truncated: true };
}
