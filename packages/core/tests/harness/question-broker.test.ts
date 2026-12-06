import { describe, expect, it, vi } from "vitest";

import { createQuestionBroker } from "@moros/core/harness/question-broker.ts";
import type { QuestionAnswer, QuestionRequest } from "@moros/core/harness/types.ts";

function request(id: string): QuestionRequest {
	return {
		id,
		toolCallId: `call-${id}`,
		questions: [
			{
				header: "方案",
				question: "用哪种方案？",
				options: [{ label: "A", description: "简洁" }, { label: "B" }],
				multiSelect: false,
			},
		],
	};
}

const answers: readonly QuestionAnswer[] = [{ question: "用哪种方案？", selected: ["A"] }];

describe("QuestionBroker", () => {
	it("回答时回传选定答案并清掉挂起项", async () => {
		const broker = createQuestionBroker({ timeoutMs: 0 });
		const pending = broker.request(request("q1"), undefined, "s1");
		expect(broker.pendingId()).toBe("q1");
		broker.respond("q1", answers);
		await expect(pending).resolves.toEqual({ id: "q1", outcome: "answered", answers });
		expect(broker.pending()).toBeUndefined();
	});

	it("跳过与超时是不同 outcome，不会被当成用户拒答", async () => {
		const broker = createQuestionBroker({ timeoutMs: 0 });
		const declined = broker.request(request("q1"), undefined, "s1");
		broker.decline("q1");
		await expect(declined).resolves.toMatchObject({ outcome: "declined" });

		vi.useFakeTimers();
		try {
			const timed = createQuestionBroker({ timeoutMs: 10 });
			const pending = timed.request(request("q2"), undefined, "s1");
			await vi.advanceTimersByTimeAsync(10);
			await expect(pending).resolves.toMatchObject({ outcome: "timeout" });
		} finally {
			vi.useRealTimers();
		}
	});

	it("中止信号把提问按跳过收尾，不留挂起项", async () => {
		const broker = createQuestionBroker({ timeoutMs: 0 });
		const controller = new AbortController();
		const pending = broker.request(request("q1"), controller.signal, "s1");
		controller.abort();
		await expect(pending).resolves.toMatchObject({ outcome: "declined" });
		expect(broker.pending()).toBeUndefined();
	});

	it("只清理指定会话的挂起提问", async () => {
		const broker = createQuestionBroker({ timeoutMs: 0 });
		const a = broker.request(request("a"), undefined, "s1");
		const b = broker.request(request("b"), undefined, "s2");
		broker.cancelSession("s1");
		await expect(a).resolves.toMatchObject({ outcome: "declined" });
		expect(broker.pendingId()).toBe("b");
		broker.respond("b", answers);
		await expect(b).resolves.toMatchObject({ outcome: "answered" });
	});
});
