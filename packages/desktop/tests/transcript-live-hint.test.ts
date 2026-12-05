import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { EventRecord } from "@moros/core/events/schema.ts";
import type { LiveState } from "../src/shared/contract.ts";
import { buildTimeline, Transcript } from "../src/components/Transcript.tsx";

// Markdown 依赖 DOMPurify（需要 DOM），这里换成纯文本占位
vi.mock("../src/components/Markdown.tsx", () => ({
	Markdown: ({ text }: { readonly text: string }) => createElement("div", { className: "prose" }, text),
}));

const input: EventRecord = {
	seq: 1,
	ts: "2026-12-05T00:00:00.000Z",
	corr: "test",
	type: "user.input",
	payload: { text: "hi" },
};

const emptyLive: LiveState = { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} };

/** 一次未返回结果的工具调用，用于构造「工具执行中」阶段。 */
const toolCall: EventRecord = {
	seq: 2,
	ts: "2026-12-05T00:00:01.000Z",
	corr: "test",
	type: "tool.call",
	payload: { tool: "bash", args: { command: "ls" }, toolCallId: "c1" },
};

/** 子任务启动，构造「子任务执行中」阶段。 */
const subagentStarted: EventRecord = {
	seq: 2,
	ts: "2026-12-05T00:00:01.000Z",
	corr: "test",
	type: "subagent.started",
	payload: { toolCallId: "s1", task: "查文档" },
};

const compactionStart: EventRecord = {
	seq: 2,
	ts: "2026-12-05T00:00:01.000Z",
	corr: "test",
	type: "compaction.start",
	payload: { messageCount: 42 },
};

function render(
	events: readonly EventRecord[],
	live: LiveState,
	props: { readonly planning?: boolean; readonly approvalPending?: boolean } = {},
): string {
	const turns = buildTimeline(events, live, {});
	return renderToStaticMarkup(
		createElement(Transcript, {
			turns,
			sessionId: "s1",
			inlineNotices: [],
			planning: props.planning === true,
			running: true,
			approvalPending: props.approvalPending === true,
			onApprovePlan: () => {},
			onRevisePlan: () => {},
		}),
	);
}

describe("运行状态行文案", () => {
	it("只有推理、没有正文：显示「正在思考」", () => {
		const html = render([input], { ...emptyLive, running: true, reasoning: "先看项目结构" });
		expect(html).toContain("正在思考");
		expect(html.match(/typing-dots/g)?.length).toBe(1);
	});

	it("正文流式中：显示「正在回复」", () => {
		const html = render([input], { ...emptyLive, running: true, text: "答案正文", reasoning: "先看项目结构" });
		expect(html).toContain("正在回复");
		expect(html).not.toContain("正在思考");
		expect(html.match(/typing-dots/g)?.length).toBe(1);
	});

	it("工具执行中：显示「正在调用工具」", () => {
		const html = render([input, toolCall], { ...emptyLive, running: true });
		expect(html).toContain("正在调用工具");
	});

	it("子任务执行中：显示「子任务执行中」而不是「正在调用工具」", () => {
		const html = render([input, subagentStarted], { ...emptyLive, running: true });
		expect(html).toContain("子任务执行中");
		expect(html).not.toContain("正在调用工具");
	});

	it("上下文压缩中：显示「正在压缩上下文」", () => {
		const html = render([input, compactionStart], { ...emptyLive, running: true });
		expect(html).toContain("正在压缩上下文");
	});

	it("规划模式：显示「正在拟定计划」", () => {
		const html = render([input], { ...emptyLive, running: true }, { planning: true });
		expect(html).toContain("正在拟定计划");
	});

	it("等审批优先于工具：显示「等待批准」", () => {
		const html = render([input, toolCall], { ...emptyLive, running: true }, { approvalPending: true });
		expect(html).toContain("等待批准");
		expect(html).not.toContain("正在调用工具");
	});

	it("压缩完成：状态回到「正在思考」，并留下压缩提示", () => {
		const done: EventRecord = {
			seq: 3,
			ts: "2026-12-05T00:00:02.000Z",
			corr: "test",
			type: "compaction.done",
			payload: { fromSeq: 1, toSeq: 9, summaryChars: 120, summary: "…" },
		};
		const html = render([input, compactionStart, done], { ...emptyLive, running: true });
		expect(html).not.toContain("正在压缩上下文");
		expect(html).toContain("上下文已压缩");
	});
});
