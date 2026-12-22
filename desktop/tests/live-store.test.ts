import { afterEach, describe, expect, it, vi } from "vitest";

import type { PushMessage } from "../src/shared/contract.ts";

import {
	applyStreamDelta,
	applyToolOutputDelta,
	liveTextOf,
	resetLiveText,
	seedLiveText,
	routeLivePush,
	subscribeLiveText,
} from "../src/store/live.ts";

/** 每个用例用不同会话 id，避免跨用例污染模块级快照。 */
let seq = 0;
function sessionId(): string {
	seq += 1;
	return `session-${seq}`;
}

afterEach(() => {
	vi.restoreAllMocks();
});

describe("实时正文存储", () => {
	it("正文与推理分别累加", () => {
		const id = sessionId();
		applyStreamDelta(id, "text", "你");
		applyStreamDelta(id, "text", "好");
		applyStreamDelta(id, "reasoning", "思考中");

		expect(liveTextOf(id)).toMatchObject({ text: "你好", reasoning: "思考中" });
	});

	it("工具输出按 callId 分别累加", () => {
		const id = sessionId();
		applyToolOutputDelta(id, "call-1", "a");
		applyToolOutputDelta(id, "call-1", "b");
		applyToolOutputDelta(id, "call-2", "c");

		expect(liveTextOf(id).toolOutputs).toEqual({ "call-1": "ab", "call-2": "c" });
	});

	it("每次变更都换新快照，未变更时引用稳定", () => {
		const id = sessionId();
		const before = liveTextOf(id);
		applyStreamDelta(id, "text", "x");
		const after = liveTextOf(id);
		expect(after).not.toBe(before);
		expect(liveTextOf(id)).toBe(after);
	});

	it("reset 清空正文、推理与工具输出，并让订阅者收到通知", () => {
		const id = sessionId();
		applyStreamDelta(id, "text", "内容");
		applyToolOutputDelta(id, "call-1", "输出");
		const listener = vi.fn();
		const unsubscribe = subscribeLiveText(id, listener);

		resetLiveText(id);
		expect(liveTextOf(id)).toEqual({ text: "", reasoning: "", toolOutputs: {} });
		expect(listener).toHaveBeenCalledTimes(1);

		// 已空的会话再次 reset 是空操作，不再通知
		resetLiveText(id);
		expect(listener).toHaveBeenCalledTimes(1);
		unsubscribe();
	});

	it("seed 用宿主快照回填；全空时等价于 reset", () => {
		const id = sessionId();
		seedLiveText(id, "已生成", "推理", { "call-1": "部分输出" });
		expect(liveTextOf(id)).toEqual({ text: "已生成", reasoning: "推理", toolOutputs: { "call-1": "部分输出" } });

		seedLiveText(id, "", "", {});
		expect(liveTextOf(id)).toEqual({ text: "", reasoning: "", toolOutputs: {} });
	});

	it("订阅只在对应会话变更时收到通知，退订后不再收到", () => {
		const id = sessionId();
		const other = sessionId();
		const listener = vi.fn();
		const unsubscribe = subscribeLiveText(id, listener);

		applyStreamDelta(other, "text", "别的会话");
		expect(listener).not.toHaveBeenCalled();

		applyStreamDelta(id, "text", "本会话");
		expect(listener).toHaveBeenCalledTimes(1);

		unsubscribe();
		applyStreamDelta(id, "text", "退订后");
		expect(listener).toHaveBeenCalledTimes(1);
	});

	it("没有数据的会话返回稳定空快照", () => {
		const id = sessionId();
		expect(liveTextOf(id)).toBe(liveTextOf(id));
	});
});

describe("推送路由", () => {
	it("stream 与 tool-output 被正文存储消费，不再进 reducer", () => {
		const id = sessionId();
		const stream = { type: "stream", sessionId: id, runId: "r", kind: "text", delta: "你" } as PushMessage;
		const toolOutput = {
			type: "tool-output",
			sessionId: id,
			runId: "r",
			toolCallId: "call-1",
			delta: "输出",
		} as PushMessage;

		expect(routeLivePush(stream)).toBe(true);
		expect(routeLivePush(toolOutput)).toBe(true);
		expect(liveTextOf(id)).toMatchObject({ text: "你", toolOutputs: { "call-1": "输出" } });
	});

	it("重试、回合结束、会话删除：清理正文但继续走 reducer", () => {
		const id = sessionId();
		applyStreamDelta(id, "text", "内容");
		expect(routeLivePush({ type: "retry", sessionId: id, runId: "r" } as PushMessage)).toBe(false);
		expect(liveTextOf(id).text).toBe("");

		applyStreamDelta(id, "text", "又一段");
		expect(routeLivePush({ type: "run", sessionId: id, runId: "r", state: "idle" } as PushMessage)).toBe(false);
		expect(liveTextOf(id).text).toBe("");

		applyStreamDelta(id, "text", "第三段");
		expect(routeLivePush({ type: "session-cleared", sessionId: id } as PushMessage)).toBe(false);
		expect(liveTextOf(id).text).toBe("");
	});

	it("运行中（running/paused）不清空正文，也不拦下 reducer", () => {
		const id = sessionId();
		applyStreamDelta(id, "text", "生成中");
		expect(routeLivePush({ type: "run", sessionId: id, runId: "r", state: "running" } as PushMessage)).toBe(false);
		expect(liveTextOf(id).text).toBe("生成中");
	});

	it("与正文无关的推送原样交给 reducer", () => {
		const id = sessionId();
		expect(routeLivePush({ type: "queue", sessionId: id, items: [] } as unknown as PushMessage)).toBe(false);
		expect(liveTextOf(id).text).toBe("");
	});
});
