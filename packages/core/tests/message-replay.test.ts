import { describe, expect, it } from "vitest";

import type { EventRecord, UserInputImage } from "@moros/core/events/schema.ts";
import { replayMessages } from "@moros/core/loop/message-replay.ts";
import type { CanonicalMessage } from "@moros/core/llm/types.ts";

const MB = 1024 * 1024;

function inputEvent(
	seq: number,
	text: string,
	images: readonly Pick<UserInputImage, "attachmentId" | "bytes">[],
): EventRecord {
	const record: EventRecord = {
		seq,
		ts: "2026-01-01T00:00:00.000Z",
		type: "user.input",
		payload: {
			text,
			...(images.length > 0
				? {
						images: images.map((image) => ({
							attachmentId: image.attachmentId,
							mediaType: "image/png",
							width: 100,
							height: 100,
							bytes: image.bytes,
						})),
					}
				: {}),
		},
	};
	return record;
}

function partsOf(message: CanonicalMessage | undefined): Array<{ type: string; text?: string }> {
	if (message?.role !== "user" || typeof message.content === "string") return [];
	return message.content;
}

describe("replayMessages 压缩折叠", () => {
	function responseEvent(seq: number, text: string): EventRecord {
		return {
			seq,
			ts: "2026-01-01T00:00:00.000Z",
			type: "llm.response",
			payload: { text, toolCalls: [], usage: { inputTokens: 1, outputTokens: 1 }, stopReason: "stop" },
		};
	}

	function compactionEvent(seq: number, fromSeq: number, toSeq: number, summary: string): EventRecord {
		return {
			seq,
			ts: "2026-01-01T00:00:00.000Z",
			type: "compaction.done",
			payload: { fromSeq, toSeq, summaryChars: summary.length, summary },
		};
	}

	it("折叠后摘要消息的 seq 与消息一一对应，并指向区间末条事件", async () => {
		const records = [
			inputEvent(1, "first", []),
			responseEvent(2, "first answer"),
			inputEvent(3, "second", []),
			responseEvent(4, "second answer"),
			compactionEvent(5, 1, 2, "summary of first turn"),
		];
		const replayed = await replayMessages(records);

		expect(replayed.messages).toHaveLength(3);
		expect(replayed.seqs).toHaveLength(3);
		expect(replayed.messages[0]).toEqual({
			role: "system",
			content: "Earlier conversation summary:\nsummary of first turn",
		});
		expect(replayed.seqs).toEqual([2, 3, 4]);
	});

	it("二次压缩基于折叠后的 seq 定位区间", async () => {
		const records = [
			inputEvent(1, "first", []),
			responseEvent(2, "first answer"),
			inputEvent(3, "second", []),
			responseEvent(4, "second answer"),
			compactionEvent(5, 1, 2, "first summary"),
			compactionEvent(6, 1, 4, "second summary"),
		];
		const replayed = await replayMessages(records);

		expect(replayed.messages).toEqual([{ role: "system", content: "Earlier conversation summary:\nsecond summary" }]);
		expect(replayed.seqs).toEqual([4]);
	});
});

describe("replayMessages 工具调用 itemId", () => {
	it("从事件流恢复 Responses 的 itemId，供后续请求原样回传", async () => {
		const events: EventRecord[] = [
			{
				seq: 1,
				ts: "2026-01-01T00:00:00.000Z",
				type: "llm.response",
				payload: {
					text: "",
					toolCalls: [{ id: "call_abc", name: "bash", arguments: { command: "ls" }, itemId: "fc_123" }],
					usage: { inputTokens: 1, outputTokens: 1 },
					stopReason: "tool_use",
				},
			},
			{
				seq: 2,
				ts: "2026-01-01T00:00:00.000Z",
				type: "tool.result",
				payload: { tool: "bash", result: "ok", isError: false, toolCallId: "call_abc" },
			},
		];

		const replayed = await replayMessages(events);

		expect(replayed.messages[0]).toMatchObject({
			role: "assistant",
			toolCalls: [{ id: "call_abc", itemId: "fc_123" }],
		});
	});
});

describe("replayMessages 图片预算", () => {
	it("只加载预算内的历史图片，更旧的图片不解码", async () => {
		const records = [
			inputEvent(1, "", [{ attachmentId: "a", bytes: 12 * MB }]),
			inputEvent(2, "", [{ attachmentId: "b", bytes: 12 * MB }]),
			inputEvent(3, "", [{ attachmentId: "c", bytes: 12 * MB }]),
		];
		const loaded: string[] = [];
		const replayed = await replayMessages(records, async (image) => {
			loaded.push(image.attachmentId);
			return "AAAA";
		});

		expect(loaded).toEqual(["c"]);
		expect(replayed.messages).toHaveLength(3);
		const first = partsOf(replayed.messages[0]);
		expect(first).toHaveLength(1);
		expect(first[0]).toMatchObject({ type: "text" });
		expect(first[0]?.text).toContain("image omitted");
	});

	it("预算内保留的图片仍按原顺序进入消息", async () => {
		const records = [
			inputEvent(1, "看这张", [{ attachmentId: "a", bytes: 20 * MB }]),
			inputEvent(2, "再看这两张", [
				{ attachmentId: "b", bytes: 8 * MB },
				{ attachmentId: "c", bytes: 8 * MB },
			]),
		];
		const loaded: string[] = [];
		const replayed = await replayMessages(records, async (image) => {
			loaded.push(image.attachmentId);
			return "AAAA";
		});

		expect(loaded).toEqual(["b", "c"]);
		const second = partsOf(replayed.messages[1]);
		expect(second.map((part) => part.type)).toEqual(["text", "image", "image"]);
		const first = partsOf(replayed.messages[0]);
		expect(first.map((part) => part.type)).toEqual(["text", "text"]);
	});

	it("纯文本会话不触碰图片读取器", async () => {
		const replayed = await replayMessages([inputEvent(1, "hello", [])], async () => {
			throw new Error("should not load");
		});
		expect(replayed.messages[0]).toMatchObject({ role: "user", content: "hello" });
	});
});
