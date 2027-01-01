// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { JSX } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { EventRecord } from "@moros/core";
import { I18nProvider } from "../src/i18n/index.tsx";
import { SubtasksPage, deriveSubtaskMembers } from "../src/views/SubtasksPage.tsx";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

function wrap(node: JSX.Element): JSX.Element {
	return <I18nProvider choice="zh-CN">{node}</I18nProvider>;
}

describe("子任务对话流 SubtasksPage", () => {
	const events = [
		{
			seq: 1,
			ts: "2026-12-09T00:00:01.000Z",
			type: "subagent.started",
			payload: { toolCallId: "c1", task: "调研路由结构" },
		},
		{
			seq: 2,
			ts: "2026-12-09T00:00:02.000Z",
			type: "subagent.started",
			payload: { toolCallId: "c2", task: "回归测试" },
		},
		{
			seq: 3,
			ts: "2026-12-09T00:00:03.000Z",
			type: "subagent.event",
			payload: {
				toolCallId: "c1",
				event: {
					seq: 1,
					ts: "2026-12-09T00:00:02.500Z",
					type: "llm.response",
					payload: { model: "test", text: "已梳理清楚路由结构" },
				},
			},
		},
		{
			seq: 4,
			ts: "2026-12-09T00:00:04.000Z",
			type: "subagent.finished",
			payload: {
				toolCallId: "c1",
				steps: 4,
				totalTokens: 1200,
				durationMs: 5000,
				ok: true,
				paused: false,
				preview: "已梳理清楚路由结构",
				status: "exited",
			},
		},
	] as unknown as readonly EventRecord[];

	it("deriveSubtaskMembers 汇总运行中与已完成成员", () => {
		const members = deriveSubtaskMembers(events);
		expect(members).toHaveLength(2);
		expect(members[0]).toMatchObject({
			callId: "c1",
			task: "调研路由结构",
			status: "done",
			steps: 4,
			totalTokens: 1200,
			durationMs: 5000,
			result: "已梳理清楚路由结构",
		});
		expect(members[1]).toMatchObject({ callId: "c2", task: "回归测试", status: "running" });
	});

	it("列表展示全部子代理，默认选中第一个并支持切换；失败成员展示失败原因", () => {
		const failedEvents = [
			...events,
			{
				seq: 4,
				ts: "2026-12-09T00:00:04.000Z",
				type: "subagent.finished",
				payload: {
					toolCallId: "c2",
					steps: 2,
					totalTokens: 300,
					durationMs: 1200,
					ok: false,
					paused: false,
					preview: "断言失败：缺少标题",
					status: "error",
				},
			},
		] as unknown as readonly EventRecord[];
		render(wrap(<SubtasksPage events={failedEvents} />));
		expect(screen.getAllByRole("option")).toHaveLength(2);
		expect(screen.getByText("已梳理清楚路由结构")).toBeTruthy();
		expect(screen.getByText("已梳理清楚路由结构")).toBeTruthy();
		const second = screen.getAllByRole("option")[1] as HTMLElement;
		fireEvent.click(second);
		expect(second.getAttribute("aria-selected")).toBe("true");
		expect(screen.getByText("断言失败：缺少标题")).toBeTruthy();
		expect(screen.getByText("失败原因")).toBeTruthy();
	});

	it("没有子代理时展示空态", () => {
		render(wrap(<SubtasksPage events={[]} />));
		expect(screen.getByText("暂无子代理")).toBeTruthy();
	});
});
