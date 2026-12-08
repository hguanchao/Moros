import type { ReadableStreamReadResult } from "node:stream/web";
import { ProviderError } from "./retry.ts";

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
export async function* parseSse(
	stream: ReadableStream<Uint8Array>,
	options: SseOptions = {},
): AsyncGenerator<SseMessage> {
	const reader = stream.getReader();
	const decoder = new TextDecoder();
	let buffer = "";
	/** 已消费到的位置；每块结束时只把未消费的尾巴搬到 buffer 开头。 */
	let cursor = 0;
	/** 已确认到该位置之前没有行分隔符，超大单行跨块时不必每次从头扫。 */
	let scanned = 0;
	let event = "";
	let id: string | undefined;
	let data: string[] = [];
	let first = true;

	/**
	 * 从 from 起找最近的行分隔符。
	 *
	 * 用带 lastIndex 的全局正则一次定位：原生扫描、命中即停。改成两次 indexOf 会退化成
	 * O(n²)——找不到 "\r" 的那次每次都要扫到缓冲区末尾。
	 */
	const breakPattern = /\r\n|\r|\n/g;
	const nextBreak = (from: number): { readonly index: number; readonly width: number } | undefined => {
		breakPattern.lastIndex = from;
		const match = breakPattern.exec(buffer);
		return match === null ? undefined : { index: match.index, width: match[0].length };
	};

	const dispatch = (): SseMessage | undefined => {
		if (data.length === 0) {
			event = "";
			return undefined;
		}
		const message: SseMessage = { data: data.join("\n") };
		if (event) message.event = event;
		if (id !== undefined) message.id = id;
		event = "";
		data = [];
		return message;
	};

	try {
		while (true) {
			const { value, done } = await readNextChunk(reader, options);
			buffer += done ? decoder.decode() : decoder.decode(value, { stream: true });
			if (first) {
				first = false;
				if (buffer.charCodeAt(0) === 0xfeff) buffer = buffer.slice(1);
			}
			for (;;) {
				const found = nextBreak(Math.max(cursor, scanned));
				if (found === undefined) {
					scanned = buffer.length;
					break;
				}
				const { index: newline, width } = found;
				// 末尾的 CR 可能与下一块的 LF 组成 CRLF：等下一块再判，先不消费
				if (width === 1 && buffer.charCodeAt(newline) === 0x0d && newline === buffer.length - 1 && !done) {
					scanned = newline;
					break;
				}
				const line = buffer.slice(cursor, newline);
				cursor = newline + width;
				scanned = cursor;
				if (line === "") {
					const message = dispatch();
					if (message) yield message;
					continue;
				}
				if (line.startsWith(":")) continue;
				const colon = line.indexOf(":");
				const field = colon < 0 ? line : line.slice(0, colon);
				const fieldValue = colon < 0 ? "" : line.slice(colon + 1).replace(/^ /, "");
				if (field === "data") data.push(fieldValue);
				else if (field === "event") event = fieldValue;
				else if (field === "id" && !fieldValue.includes("\0")) id = fieldValue;
			}
			// 把未消费的尾巴搬到开头，下一块只在它后面追加，buffer 不再随已解析内容增长
			if (cursor > 0) {
				buffer = buffer.slice(cursor);
				scanned = Math.max(0, scanned - cursor);
				cursor = 0;
			}
			if (done) break;
		}
		if (buffer.length > 0) {
			const line = buffer.endsWith("\r") ? buffer.slice(0, -1) : buffer;
			if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
			else if (line.startsWith("event:")) event = line.slice(6).replace(/^ /, "");
		}
		const final = dispatch();
		if (final) yield final;
	} finally {
		reader.releaseLock();
	}
}

async function readNextChunk(
	reader: ReadableStreamDefaultReader<Uint8Array>,
	options: SseOptions,
): Promise<ReadableStreamReadResult<Uint8Array>> {
	if (options.signal?.aborted) throw abortError();
	const read = reader.read();
	const idleTimeoutMs = options.idleTimeoutMs ?? 0;
	if (idleTimeoutMs <= 0 && !options.signal) return read;

	let timeout: ReturnType<typeof setTimeout> | undefined;
	let abortHandler: (() => void) | undefined;
	const guards: Array<Promise<never>> = [];
	if (idleTimeoutMs > 0) {
		guards.push(
			new Promise((_, reject) => {
				timeout = setTimeout(() => {
					reject(new ProviderError("Model stream idle timeout", undefined, undefined, true));
					void reader.cancel("stream idle timeout");
				}, idleTimeoutMs);
			}),
		);
	}
	if (options.signal) {
		guards.push(
			new Promise((_, reject) => {
				abortHandler = () => {
					void reader.cancel("request aborted");
					reject(abortError());
				};
				options.signal!.addEventListener("abort", abortHandler, { once: true });
			}),
		);
	}
	try {
		return await Promise.race([read, ...guards]);
	} finally {
		if (timeout) clearTimeout(timeout);
		if (abortHandler && options.signal) options.signal.removeEventListener("abort", abortHandler);
	}
}

function abortError(): Error {
	const error = new Error("Request aborted");
	error.name = "AbortError";
	return error;
}
