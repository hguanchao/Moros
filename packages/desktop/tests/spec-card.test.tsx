// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { EventRecord } from "@moros/core/events/schema.ts";
import { Transcript, buildTimelineBase } from "../src/components/Transcript.tsx";

afterEach(cleanup);

/** 构造一轮带 spec 提交的事件流；stage 决定卡片阶段，seq 用于「最新提交」判定。 */
function specTurns(stage: "requirements" | "design" | "tasks", seq = 2) {
	const events: EventRecord[] = [
		{ seq: 1, ts: "2026-12-04T00:00:00.000Z", type: "user.input", payload: { text: "规划登录重构" } },
		{
			seq,
			ts: "2026-12-04T00:00:01.000Z",
			type: "tool.call",
			payload: { tool: "spec", args: { stage, content: "# 标题\n\n- 一条需求" }, toolCallId: `call-${seq}` },
		},
	];
	return buildTimelineBase(events);
}

function renderSpec(options: {
	readonly stage?: "requirements" | "design" | "tasks";
	readonly specStage?: "requirements" | "design" | "tasks" | undefined;
	readonly specSeq?: number | undefined;
	readonly onApprove?: () => void;
}) {
	const onApprove = options.onApprove ?? (() => undefined);
	return render(
		<Transcript
			turns={specTurns(options.stage ?? "requirements")}
			sessionId="session-1"
			planning={false}
			running={false}
			{...(options.specStage === undefined ? {} : { specStage: options.specStage })}
			{...(options.specSeq === undefined ? {} : { specSeq: options.specSeq })}
			onApproveSpec={onApprove}
			onReviseSpec={() => undefined}
		/>,
	);
}

describe("规格卡", () => {
	it("当前阶段的提交显示阶段标注与批准/修改按钮，批准点击回调宿主", () => {
		let approved = false;
		const view = renderSpec({ specStage: "requirements", specSeq: 2, onApprove: () => (approved = true) });
		expect(view.container.querySelector(".spec-card .spec-stage")?.textContent).toBe("需求文档");
		const labels = [...view.container.querySelectorAll(".spec-card .opt-row .opt-label")].map(
			(label) => label.textContent,
		);
		expect(labels).toContain("批准并继续");
		fireEvent.click(view.container.querySelector(".spec-card .opt-row.is-selected")!);
		expect(approved).toBe(true);
	});

	it("tasks 阶段的批准按钮是「批准并实施」", () => {
		const view = renderSpec({ stage: "tasks", specStage: "tasks", specSeq: 2 });
		const labels = [...view.container.querySelectorAll(".spec-card .opt-row .opt-label")].map(
			(label) => label.textContent,
		);
		expect(labels).toContain("批准并实施");
	});

	it("没有进行中的 spec、阶段不匹配或非最新提交时不显示按钮", () => {
		const noSpec = renderSpec({});
		expect(noSpec.container.querySelector(".spec-card .opt-row")).toBeNull();

		const advanced = renderSpec({ specStage: "design", specSeq: 2 });
		expect(advanced.container.querySelector(".spec-card .opt-row")).toBeNull();

		const stale = renderSpec({ specStage: "requirements", specSeq: 99 });
		expect(stale.container.querySelector(".spec-card .opt-row")).toBeNull();
	});
});
