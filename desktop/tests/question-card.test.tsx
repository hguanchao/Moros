// @vitest-environment jsdom
import { createElement } from "react";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { EventRecord } from "@moros/core/events/schema.ts";
import { Transcript, buildTimelineBase } from "../src/components/Transcript.tsx";

vi.mock("../src/components/Markdown.tsx", () => ({
	Markdown: ({ text }: { readonly text: string }) => createElement("div", { className: "prose" }, text),
}));

afterEach(cleanup);

const QUESTIONS = [
	{
		header: "形态",
		question: "spec 以什么形态落地？",
		options: [
			{ label: "多文件三件套", description: "三份文档" },
			{ label: "单文件 spec.md" },
			{ label: "不落盘仅卡片" },
		],
		multiSelect: false,
	},
	{
		header: "范围",
		question: "首版覆盖哪些端？",
		options: [{ label: "双端一次到位" }, { label: "只做桌面端" }],
		multiSelect: false,
	},
];

type Answer = { readonly question: string; readonly selected: readonly string[]; readonly custom?: string };

/** 构造一轮 ask_user：tool.call → question.asked → question.answered → tool.result。 */
function questionEvents(answers: readonly Answer[], outcome: "answered" | "declined" = "answered"): EventRecord[] {
	return [
		{ seq: 1, ts: "2026-12-05T00:00:00.000Z", type: "user.input", payload: { text: "设计 spec" } },
		{
			seq: 2,
			ts: "2026-12-05T00:00:01.000Z",
			type: "tool.call",
			payload: { tool: "ask_user", args: { questions: QUESTIONS }, toolCallId: "call-1" },
		},
		{
			seq: 3,
			ts: "2026-12-05T00:00:02.000Z",
			type: "question.asked",
			payload: { id: "q-1", toolCallId: "call-1", questions: QUESTIONS },
		},
		{
			seq: 4,
			ts: "2026-12-05T00:00:03.000Z",
			type: "question.answered",
			payload: {
				id: "q-1",
				outcome,
				answers: answers.map((answer) => ({ ...answer, selected: [...answer.selected] })),
				durationMs: 1200,
			},
		},
		{
			seq: 5,
			ts: "2026-12-05T00:00:04.000Z",
			type: "tool.result",
			payload: { tool: "ask_user", toolCallId: "call-1", result: "{}", isError: false },
		},
	];
}

const ANSWERS: readonly Answer[] = [
	{ question: "spec 以什么形态落地？", selected: ["多文件三件套"] },
	{ question: "首版覆盖哪些端？", selected: ["只做桌面端"] },
];

function renderTranscript(input: readonly EventRecord[]) {
	return render(
		<Transcript
			turns={buildTimelineBase(input)}
			sessionId="s1"
			planning={false}
			running={false}
			onApproveSpec={() => undefined}
			onReviseSpec={() => undefined}
		/>,
	);
}

describe("已回答的提问卡", () => {
	it("真实回答后 ask_user 工具行换成对话流里的回答卡", () => {
		const timeline = buildTimelineBase(questionEvents(ANSWERS));
		expect(timeline[0]?.blocks.map((block) => block.kind)).toEqual(["question"]);
	});

	it("只读回显候选与选中项，支持逐题翻页", () => {
		const view = renderTranscript(questionEvents(ANSWERS));
		const card = view.container.querySelector(".question-answer-card");
		expect(card).not.toBeNull();
		expect(card?.querySelector(".card-title")?.textContent).toBe("spec 以什么形态落地？");
		const labels = [...(card?.querySelectorAll(".opt-label") ?? [])].map((label) => label.textContent);
		expect(labels).toEqual(["多文件三件套", "单文件 spec.md", "不落盘仅卡片"]);

		const selected = card?.querySelector(".opt-row.is-selected");
		expect(selected?.textContent).toContain("多文件三件套");
		expect(selected?.querySelector(".answer-check")).not.toBeNull();

		fireEvent.click(view.getByLabelText("下一题"));
		expect(card?.querySelector(".card-title")?.textContent).toBe("首版覆盖哪些端？");
		expect(card?.querySelector(".card-nav span")?.textContent).toBe("2/2");
	});

	it("自定义答案作为候选之外的额外一行回显", () => {
		const view = renderTranscript(
			questionEvents([
				{ question: "spec 以什么形态落地？", selected: ["多文件三件套"] },
				{ question: "首版覆盖哪些端？", selected: ["其他"], custom: "先做桌面端，CLI 下一版补" },
			]),
		);
		fireEvent.click(view.getByLabelText("下一题"));
		const card = view.container.querySelector(".question-answer-card");
		expect(card?.textContent).toContain("先做桌面端，CLI 下一版补");
		expect(card?.querySelector(".answer-check.is-pencil")).not.toBeNull();
	});

	it("被跳过的题在回答卡里显示已跳过，不按索引错配答案", () => {
		const view = renderTranscript(questionEvents([{ question: "首版覆盖哪些端？", selected: ["只做桌面端"] }]));
		const card = view.container.querySelector(".question-answer-card");
		expect(card?.textContent).toContain("本题已跳过");
		fireEvent.click(view.getByLabelText("下一题"));
		expect(card?.textContent).toContain("只做桌面端");
		expect(card?.querySelector(".answer-skipped")).toBeNull();
	});

	it("跳过提问时保留工具行，不生成回答卡", () => {
		const timeline = buildTimelineBase(questionEvents([], "declined"));
		expect(timeline[0]?.blocks[0]?.kind).toBe("tool");
		const view = renderTranscript(questionEvents([], "declined"));
		expect(view.container.querySelector(".question-answer-card")).toBeNull();
	});
});
