import { describe, expect, it } from "vitest";

import { parseSse, type SseMessage } from "../src/llm/sse.ts";

/** 把字符串分块喂给解析器：用来模拟 TCP 在任意位置切断。 */
function streamOf(chunks: readonly string[]): ReadableStream<Uint8Array> {
	const encoder = new TextEncoder();
	let index = 0;
	return new ReadableStream<Uint8Array>({
		pull(controller) {
			const chunk = chunks[index];
			index += 1;
			if (chunk === undefined) {
				controller.close();
				return;
			}
			controller.enqueue(encoder.encode(chunk));
		},
	});
}

async function collect(chunks: readonly string[]): Promise<SseMessage[]> {
	const messages: SseMessage[] = [];
	for await (const message of parseSse(streamOf(chunks))) messages.push(message);
	return messages;
}

describe("SSE 解析", () => {
	it("同一块里的多个事件按顺序返回", async () => {
		expect(await collect(["data: a\n\ndata: b\n\n"])).toEqual([{ data: "a" }, { data: "b" }]);
	});

	it("CRLF 与单独的 CR 都当行分隔", async () => {
		expect(await collect(["data: a\r\n\r\n"])).toEqual([{ data: "a" }]);
		expect(await collect(["data: b\r\r"])).toEqual([{ data: "b" }]);
	});

	it("行被拆到多个 chunk 时能拼回", async () => {
		expect(await collect(["da", "ta: he", "llo\n", "\n"])).toEqual([{ data: "hello" }]);
	});

	it("CR 落在 chunk 末尾时等待下一块的 LF", async () => {
		expect(await collect(["data: a\r", "\n\r\n"])).toEqual([{ data: "a" }]);
	});

	it("多行 data 用换行拼接，event 与 id 字段一并带出", async () => {
		expect(await collect(["event: delta\nid: 7\ndata: a\ndata: b\n\n"])).toEqual([
			{ event: "delta", id: "7", data: "a\nb" },
		]);
	});

	it("开头 BOM 被吃掉，注释行被忽略", async () => {
		expect(await collect(["\uFEFF: keepalive\n\ndata: x\n\n"])).toEqual([{ data: "x" }]);
	});

	it("只有 event 没有 data 的块不产出消息", async () => {
		expect(await collect(["event: ping\n\ndata: z\n\n"])).toEqual([{ data: "z" }]);
	});

	it("EOF 前没有空行时补发最后一个事件", async () => {
		expect(await collect(["data: tail"])).toEqual([{ data: "tail" }]);
	});

	it("一行内大量事件不会丢帧", async () => {
		const chunks = Array.from({ length: 200 }, (_, index) => `data: ${index}\n\n`).join("");
		const messages = await collect([chunks]);
		expect(messages).toHaveLength(200);
		expect(messages[199]).toEqual({ data: "199" });
	});
});
