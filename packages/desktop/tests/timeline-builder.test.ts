import { describe, expect, it } from "vitest";

import type { EventRecord } from "@moros/core/events/schema.ts";
import { buildTimelineBase, TimelineBuilder } from "../src/components/Transcript.tsx";
import { t as tr } from "../src/i18n/index.tsx";

/** 按 seq 生成时间戳，保证回合时长可计算。 */
function event(seq: number, type: EventRecord["type"], payload: unknown): EventRecord {
	return {
		seq,
		ts: `2026-12-05T00:00:${String(seq).padStart(2, "0")}.000Z`,
		type,
		payload,
	} as EventRecord;
}

function fixture(): EventRecord[] {
	return [
		event(1, "user.input", { text: "第一轮" }),
		event(2, "llm.response", {
			text: "答案一",
			toolCalls: [],
			usage: { inputTokens: 1, outputTokens: 1 },
			stopReason: "done",
		}),
		event(3, "model.changed", {
			from: "A",
			to: "B",
			fromModel: "p/a",
			toModel: "p/b",
			appliesNextTurn: true,
		}),
		event(4, "user.input", { text: "第二轮" }),
		event(5, "tool.call", { tool: "read", args: { path: "a.txt" }, toolCallId: "call-1" }),
		event(6, "tool.result", {
			tool: "read",
			result: "内容",
			isError: false,
			toolCallId: "call-1",
			elapsedMs: 12,
		}),
		event(7, "file.changed", {
			path: "a.txt",
			op: "modify",
			before: "old",
			after: "new",
			snapshotId: "snap-1",
		}),
		event(8, "compaction.done", { fromSeq: 1, toSeq: 2, summaryChars: 2, summary: "摘要" }),
		event(9, "llm.response", {
			text: "答案二",
			toolCalls: [],
			usage: { inputTokens: 1, outputTokens: 1 },
			stopReason: "done",
		}),
	];
}

describe("时间线增量构建", () => {
	it("逐条追加的结果与一次性全量构建一致", () => {
		const all = fixture();
		const builder = new TimelineBuilder(tr);
		let snapshot = builder.update(all.slice(0, 1), "session-1");
		for (let end = 2; end <= all.length; end += 1) {
			snapshot = builder.update(all.slice(0, end), "session-1");
		}

		expect(snapshot).toEqual(buildTimelineBase(all));
		expect(snapshot).toHaveLength(2);
	});

	it("追加事件只替换当前回合，已完成回合保持引用", () => {
		const all = fixture();
		const builder = new TimelineBuilder(tr);
		const first = builder.update(all.slice(0, 3), "session-1");
		const second = builder.update(all.slice(0, 4), "session-1");

		expect(first).toHaveLength(1);
		expect(second).toHaveLength(2);
		// 第一轮已收尾：对象引用不变，memo 回合可直接跳过。
		expect(second[0]).toBe(first[0]);
	});

	it("事件数组缩短（输入替换）时全量重建", () => {
		const all = fixture();
		const builder = new TimelineBuilder(tr);
		const before = builder.update(all, "session-1");
		const after = builder.update(all.slice(0, 2), "session-1");

		expect(after).not.toBe(before);
		expect(after).toEqual(buildTimelineBase(all.slice(0, 2)));
	});

	it("等长但末 seq 变化（原位置换）时全量重建", () => {
		const builder = new TimelineBuilder(tr);
		const before = builder.update([event(1, "user.input", { text: "原文" })], "session-1");
		const replacement = [event(3, "user.input", { text: "修订", replacesInputSeq: 1 })];
		const after = builder.update(replacement, "session-1");

		expect(after).not.toBe(before);
		expect(after).toEqual(buildTimelineBase(replacement));
	});

	it("会话切换时重建，不复用另一会话的时间线", () => {
		const all = fixture();
		const builder = new TimelineBuilder(tr);
		const first = builder.update(all.slice(0, 2), "session-1");
		const second = builder.update(all.slice(0, 2), "session-2");

		expect(second).not.toBe(first);
		expect(second).toEqual(buildTimelineBase(all.slice(0, 2)));
	});

	it("翻译函数变化时重建，通知文案切换到新语言", () => {
		const all = fixture();
		const builder = new TimelineBuilder(tr);
		const chinese = builder.update(all.slice(0, 8), "session-1");
		const chineseNotice = chinese[1]?.blocks.find((block) => block.kind === "notice");
		expect(chineseNotice).toMatchObject({ text: expect.stringContaining("上下文已压缩") });

		const english = (source: string): string => `EN:${source}`;
		const translated = builder.update(all.slice(0, 8), "session-1", english);
		expect(translated).not.toBe(chinese);
		const translatedNotice = translated[1]?.blocks.find((block) => block.kind === "notice");
		expect(translatedNotice).toMatchObject({ text: expect.stringContaining("EN:上下文已压缩") });
	});
});
