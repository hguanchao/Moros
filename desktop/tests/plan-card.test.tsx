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

const PLAN = "# 统一三卡样式\n\n1. 读取 token\n2. 替换颜色";

function planEvents(approved = true): EventRecord[] {
	return [
		{ seq: 1, ts: "2026-12-12T00:00:00.000Z", type: "user.input", payload: { text: "出个计划" } },
		{
			seq: 2,
			ts: "2026-12-12T00:00:01.000Z",
			type: "tool.call",
			payload: { tool: "plan", args: { plan: PLAN }, toolCallId: "call-plan-1" },
		},
		...(approved
			? [
					{
						seq: 3,
						ts: "2026-12-12T00:00:02.000Z",
						type: "plan.approved" as const,
						payload: { toolCallId: "call-plan-1", path: ".moros/plans/test-plan-2.md" },
					},
				]
			: []),
	];
}

function renderTranscript(options: {
	planning: boolean;
	approved?: boolean;
	activePlanSeq?: number;
	onOpenPlan?: (input: unknown) => void;
}) {
	return render(
		<Transcript
			turns={buildTimelineBase(options.approved === false ? planEvents(false) : planEvents())}
			sessionId="s1"
			planning={options.planning}
			{...(options.activePlanSeq === undefined ? {} : { activePlanSeq: options.activePlanSeq })}
			running={false}
			onApproveSpec={() => undefined}
			onReviseSpec={() => undefined}
			{...(options.onOpenPlan === undefined ? {} : { onOpenPlan: options.onOpenPlan })}
		/>,
	);
}

describe("计划卡在对话流中的显示", () => {
	it("待批准计划在输入框位置时，不在对话流重复渲染", () => {
		const view = renderTranscript({ planning: true, activePlanSeq: 2 });
		expect(view.container.querySelector(".plan-card")).toBeNull();
	});

	it("批准后渲染只读记录：已批准 pill、无操作行，点击虚线框打开预览", () => {
		const onOpenPlan = vi.fn();
		const view = renderTranscript({ planning: false, onOpenPlan });
		const record = view.container.querySelector(".plan-record");
		expect(record).not.toBeNull();
		expect(record?.querySelector(".plan-status.is-approved")?.textContent).toBe("已批准");
		expect(record?.querySelector(".opt-row")).toBeNull();
		expect(record?.querySelector(".card-close")).toBeNull();

		fireEvent.click(record?.querySelector(".plan-steps") as Element);
		expect(onOpenPlan).toHaveBeenCalledWith({ text: PLAN, path: ".moros/plans/test-plan-2.md" });
	});

	it("未批准的旧计划在流里显示为中性记录", () => {
		const view = renderTranscript({ planning: true, approved: false, activePlanSeq: 99 });
		const record = view.container.querySelector(".plan-record");
		expect(record).not.toBeNull();
		expect(record?.querySelector(".plan-status.is-approved")).toBeNull();
		expect(record?.querySelector(".plan-status")?.textContent).toBe("计划");
	});

	it("批准计划后的实现指令只显示一句状态，不重复整份计划", () => {
		const events: EventRecord[] = [
			{
				seq: 1,
				ts: "2026-12-12T00:00:00.000Z",
				type: "user.input",
				payload: { text: "Implement this plan (saved to .moros/plans/test.md):\n\n# 大计划\n\n1. 很多步骤" },
			},
		];
		const view = render(
			<Transcript
				turns={buildTimelineBase(events)}
				sessionId="s1"
				planning={false}
				running={false}
				onApproveSpec={() => undefined}
				onReviseSpec={() => undefined}
			/>,
		);
		const bubble = view.container.querySelector(".user-message .bubble");
		expect(bubble?.textContent).toBe("已批准计划，开始实施");
		expect(bubble?.textContent).not.toContain("很多步骤");
	});
});
