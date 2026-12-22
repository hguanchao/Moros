import { describe, expect, it } from "vitest";

import type { EventRecord } from "@moros/core/events/schema.ts";
import type { LiveState } from "../src/shared/contract.ts";
import {
	buildTimeline,
	buildTimelineBase,
	currentSubagentGroup,
	currentTodoView,
} from "../src/components/Transcript.tsx";
import { describeToolArgs } from "../src/utils/tool-labels.ts";

const emptyLive: LiveState = { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} };

const userInput = (seq: number): EventRecord => ({
	seq,
	ts: "2026-12-04T00:00:00.000Z",
	type: "user.input",
	payload: { text: "测试工具显示" },
});

function toolCall(seq: number, tool: string, args: unknown, toolCallId = `call-${seq}`): EventRecord {
	return {
		seq,
		ts: "2026-12-04T00:00:01.000Z",
		type: "tool.call",
		payload: { tool, args, toolCallId },
	};
}

describe("四个专用工具的对话区显示", () => {
	it("提交计划：计划调用生成 plan 块，正文是 Markdown，不生成普通工具行", () => {
		const plan = "# 实现用户登录\n\n1. 新增 auth 模块\n2. 接入会话";
		const turns = buildTimelineBase([userInput(1), toolCall(2, "plan", { plan })]);
		const blocks = turns.flatMap((turn) => turn.blocks);

		expect(blocks).toHaveLength(1);
		expect(blocks[0]).toMatchObject({ kind: "plan", text: plan, seq: 2, toolCallId: "call-2" });
		expect(describeToolArgs("plan", { plan }, "")).toBe("提交计划");
	});

	it("提交规格：spec 调用按阶段生成 spec 块，不生成普通工具行", () => {
		const content = "# 需求：登录重构\n\n1. 支持手机号登录";
		const turns = buildTimelineBase([userInput(1), toolCall(2, "spec", { stage: "requirements", content })]);
		const blocks = turns.flatMap((turn) => turn.blocks);

		expect(blocks).toHaveLength(1);
		expect(blocks[0]).toMatchObject({ kind: "spec", stage: "requirements", text: content, seq: 2 });
		expect(describeToolArgs("spec", { stage: "requirements", content }, "")).toBe("提交需求文档");
		expect(describeToolArgs("spec", { stage: "tasks", content }, "")).toBe("提交任务清单");
	});

	it("提交规格：阶段非法或正文为空时退回普通工具行，校验错误才有处可挂", () => {
		const badStage = buildTimelineBase([userInput(1), toolCall(2, "spec", { stage: "unknown", content: "x" })]);
		expect(badStage.flatMap((turn) => turn.blocks)[0]).toMatchObject({ kind: "tool", name: "spec" });

		const emptyContent = buildTimelineBase([userInput(1), toolCall(2, "spec", { stage: "design", content: "" })]);
		expect(emptyContent.flatMap((turn) => turn.blocks)[0]).toMatchObject({ kind: "tool", name: "spec" });
	});

	it("更新待办：todo 调用生成 todo 块，未收尾不落对话流（由输入框上方常驻面板负责）", () => {
		const todos = [
			{ content: "设计", status: "completed" },
			{ content: "实现", status: "in_progress" },
			{ content: "测试", status: "pending" },
		];
		const turns = buildTimelineBase([userInput(1), toolCall(2, "todo", { todos })]);
		const blocks = turns.flatMap((turn) => turn.blocks);
		const todoBlock = blocks.find((block) => block.kind === "todo");

		expect(todoBlock).toMatchObject({ kind: "todo", finished: false });
		expect(blocks.some((block) => block.kind === "tool")).toBe(false); // 不重复显示工具行
		if (todoBlock?.kind === "todo") expect(todoBlock.view.items).toHaveLength(3);
		expect(describeToolArgs("todo", { todos }, "")).toBe("3 项待办");
	});

	it("更新待办：全部完成时 finished=true，作为收尾卡落入对话流", () => {
		const todos = [
			{ content: "设计", status: "completed" },
			{ content: "实现", status: "completed" },
		];
		const turns = buildTimelineBase([userInput(1), toolCall(2, "todo", { todos })]);
		const todoBlock = turns.flatMap((turn) => turn.blocks).find((block) => block.kind === "todo");
		expect(todoBlock).toMatchObject({ kind: "todo", finished: true });
	});

	it("委派子任务：task 调用 + subagent 事件生成带聚合状态的 tool 块", () => {
		const events: EventRecord[] = [
			userInput(1),
			toolCall(2, "task", { task: "审查 API 代码" }, "call-task"),
			{
				seq: 3,
				ts: "2026-12-04T00:00:02.000Z",
				type: "subagent.started",
				payload: { toolCallId: "call-task", task: "审查 API 代码" },
			},
			{
				seq: 4,
				ts: "2026-12-04T00:00:05.000Z",
				type: "subagent.finished",
				payload: {
					toolCallId: "call-task",
					steps: 3,
					totalTokens: 1200,
					durationMs: 3000,
					ok: true,
					paused: false,
					preview: "审查完成",
				},
			},
		];
		const turns = buildTimeline(events, emptyLive, {});
		const block = turns.flatMap((turn) => turn.blocks).find((item) => item.kind === "tool");

		expect(block).toMatchObject({ kind: "tool", name: "task" });
		if (block?.kind === "tool") {
			expect(block.subagent).toMatchObject({ task: "审查 API 代码", status: "done", steps: 3, totalTokens: 1200 });
			expect(block.durationMs).toBe(3000);
		}
		expect(describeToolArgs("task", { task: "审查 API 代码" }, "")).toBe("审查 API 代码");
	});

	it("技能：skill 调用只是普通工具行，摘要显示技能名", () => {
		const turns = buildTimelineBase([userInput(1), toolCall(2, "skill", { name: "deploy-docs" })]);
		const blocks = turns.flatMap((turn) => turn.blocks);

		expect(blocks).toHaveLength(1);
		expect(blocks[0]).toMatchObject({ kind: "tool", name: "skill" });
		expect(describeToolArgs("skill", { name: "deploy-docs" }, "")).toBe("deploy-docs");
	});
});

describe("待办胶囊的显示时机", () => {
	const doneTodos = [
		{ content: "设计", status: "completed" },
		{ content: "实现", status: "completed" },
	];
	const partialTodos = [
		{ content: "设计", status: "completed" },
		{ content: "实现", status: "pending" },
	];

	function todoTurn(seq: number, todos: readonly { content: string; status: string }[]): EventRecord[] {
		return [userInput(seq), toolCall(seq + 1, "todo", { todos })];
	}

	it("全部完成后胶囊仍显示，直到用户下一次发消息才消失", () => {
		const first = buildTimelineBase(todoTurn(1, doneTodos));
		expect(currentTodoView(first)?.items).toHaveLength(2); // 收尾后继续显示

		// 用户发新消息，产生新的一轮，todo 留在旧轮。
		const second = buildTimelineBase([...todoTurn(1, doneTodos), userInput(10)]);
		expect(currentTodoView(second)).toBeUndefined();
	});

	it("部分完成与失败后胶囊同样保持显示", () => {
		for (const todos of [partialTodos, [{ content: "实现", status: "failed" }]]) {
			const turns = buildTimelineBase(todoTurn(1, todos));
			expect(currentTodoView(turns)?.items).toHaveLength(todos.length);
		}
	});

	it("新一轮里再次调用 todo 时，胶囊切换显示新的清单", () => {
		const events = [...todoTurn(1, doneTodos), ...todoTurn(10, partialTodos)];
		const turns = buildTimelineBase(events);
		expect(currentTodoView(turns)?.items).toEqual(partialTodos);
	});
});

describe("子代理胶囊与对话流卡片", () => {
	const started = (seq: number): EventRecord => ({
		seq,
		ts: "2026-12-04T00:00:02.000Z",
		type: "subagent.started",
		payload: { toolCallId: "call-s", task: "审查 API" },
	});
	const finished = (seq: number, ok: boolean): EventRecord => ({
		seq,
		ts: "2026-12-04T00:00:05.000Z",
		type: "subagent.finished",
		payload: {
			toolCallId: "call-s",
			steps: 3,
			totalTokens: 1200,
			durationMs: 3000,
			ok,
			paused: false,
			preview: "done",
		},
	});

	it("运行中：胶囊有数据，对话流无子代理卡片", () => {
		const turns = buildTimeline(
			[userInput(1), toolCall(2, "task", { task: "审查 API" }, "call-s"), started(3)],
			emptyLive,
			{},
		);
		const group = currentSubagentGroup(turns);
		expect(group?.members).toMatchObject([{ task: "审查 API", status: "running" }]);
	});

	it("完成后：胶囊消失（无运行中成员）", () => {
		const turns = buildTimeline(
			[userInput(1), toolCall(2, "task", { task: "审查 API" }, "call-s"), started(3), finished(4, true)],
			emptyLive,
			{},
		);
		expect(currentSubagentGroup(turns)).toBeUndefined();
	});
});

describe("中止提示", () => {
	it("用户停止后 run.aborted 在对话流末尾留下可见提示", () => {
		const aborted: EventRecord = {
			seq: 2,
			ts: "2026-12-04T00:00:02.000Z",
			type: "run.aborted",
			payload: { reason: "user" },
		};
		const turns = buildTimelineBase([userInput(1), aborted], (text: string) => text);
		expect(turns[0]?.blocks).toEqual([{ kind: "divider", text: "已停止生成", retry: true }]);
	});

	it("中止时保留部分回答，并在其后显示停止提示", () => {
		const partial: EventRecord = {
			seq: 2,
			ts: "2026-12-04T00:00:01.000Z",
			type: "llm.response",
			payload: {
				text: "已经生成的部分",
				toolCalls: [],
				usage: { inputTokens: 0, outputTokens: 0 },
				stopReason: "aborted",
			},
		};
		const aborted: EventRecord = {
			seq: 3,
			ts: "2026-12-04T00:00:02.000Z",
			type: "run.aborted",
			payload: { reason: "user" },
		};
		const turns = buildTimelineBase([userInput(1), partial, aborted], (text: string) => text);
		expect(turns[0]?.blocks[0]).toMatchObject({
			kind: "assistant",
			text: "已经生成的部分",
			stopped: true,
		});
		expect(turns[0]?.blocks[1]).toEqual({ kind: "divider", text: "已停止生成", retry: true });
	});

	it("外部中止显示中断文案", () => {
		const aborted: EventRecord = {
			seq: 2,
			ts: "2026-12-04T00:00:02.000Z",
			type: "run.aborted",
			payload: { reason: "external" },
		};
		const turns = buildTimelineBase([userInput(1), aborted], (text: string) => text);
		expect(turns[0]?.blocks).toEqual([{ kind: "divider", text: "生成已中断", retry: true }]);
	});
});
