import { describe, expect, it } from "vitest";

import { initialState, reducer } from "../src/store/state.tsx";

describe("会话内联提示", () => {
	it("warning 推送写入对应会话，其他会话不受影响", () => {
		const next = reducer(initialState, {
			type: "push",
			message: {
				type: "inline-notice",
				sessionId: "s1",
				tone: "warn",
				text: "Session title generation failed: fetch failed",
			},
		});
		expect(next.inlineNotices["s1"]).toEqual([{ tone: "warn", text: "Session title generation failed: fetch failed" }]);
		expect(next.inlineNotices["s2"]).toBeUndefined();
	});

	it("同一会话的多条提示按顺序追加，超过上限时只保留最近 20 条", () => {
		let state = initialState;
		for (let i = 0; i < 25; i += 1) {
			state = reducer(state, {
				type: "push",
				message: { type: "inline-notice", sessionId: "s1", tone: "warn", text: `warn-${i}` },
			});
		}
		const notices = state.inlineNotices["s1"] ?? [];
		expect(notices).toHaveLength(20);
		expect(notices[0]?.text).toBe("warn-5");
		expect(notices.at(-1)?.text).toBe("warn-24");
	});
});

describe("运行错误条", () => {
	const errorPush = (actions: { retry: boolean; switchModel: boolean }, source?: "llm" | "run") => ({
		type: "push" as const,
		message: {
			type: "run" as const,
			sessionId: "s1",
			runId: "r1",
			state: "error" as const,
			error: "HTTP 429 rate limit exceeded",
			...(source === undefined ? {} : { errorSource: source }),
			errorActions: actions,
		},
	});

	it("run 错误写入错误条而不是会话内联提示", () => {
		const next = reducer(initialState, errorPush({ retry: true, switchModel: true }));
		expect(next.runErrors["s1"]).toEqual({
			text: "HTTP 429 rate limit exceeded",
			source: "run",
			retry: true,
			switchModel: true,
		});
		expect(next.inlineNotices["s1"]).toBeUndefined();
		expect(next.runStates["s1"]).toBe("error");
	});

	it("保留 LLM 来源标记：对话流已有 error 事件摘要，不重复补行", () => {
		const next = reducer(initialState, errorPush({ retry: true, switchModel: true }, "llm"));
		expect(next.runErrors["s1"]?.source).toBe("llm");
	});

	it("新一轮运行开始时清除旧错误条", () => {
		let state = reducer(initialState, errorPush({ retry: true, switchModel: true }));
		state = reducer(state, {
			type: "push",
			message: { type: "run", sessionId: "s1", runId: "r2", state: "running" },
		});
		expect(state.runErrors["s1"]).toBeUndefined();
	});

	it("用户关闭后清除错误条", () => {
		let state = reducer(initialState, errorPush({ retry: false, switchModel: true }));
		state = reducer(state, { type: "run-error-dismiss", sessionId: "s1" });
		expect(state.runErrors["s1"]).toBeUndefined();
	});
});
