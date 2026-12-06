import { describe, expect, it, vi } from "vitest";

import { createAskUserTool } from "@moros/core/tools/builtins/ask-user.ts";
import type { QuestionRequest, QuestionResult, ToolContext } from "@moros/core/harness/types.ts";

const context = (requestUserInput?: (request: QuestionRequest) => Promise<QuestionResult>): ToolContext => ({
	sessionId: "s1",
	projectRoot: "/tmp",
	policy: {
		id: "standard",
		sandboxPathLock: true,
		access: { read: "allow", write: "allow", shell: "allow" },
		snapshot: false,
		breakpoint: false,
		toolRateLimit: { maxConsecutiveFailures: 5 },
	},
	...(requestUserInput
		? {
				requestUserInput: (request: QuestionRequest) => requestUserInput(request),
			}
		: {}),
});

const args = {
	questions: [
		{
			header: "方案",
			question: "用哪种方案？",
			options: [{ label: "A", description: "简洁" }, { label: "B" }],
			multiSelect: false,
		},
	],
};

describe("ask_user 工具", () => {
	it("无宿主回调时返回 no_ui 错误，而不是崩溃", async () => {
		const result = await createAskUserTool().execute(args, context());
		expect(result.isError).toBe(true);
		expect(result.content).toContain("No user input channel");
	});

	it("拒绝不合法的问题（选项不足两个）", async () => {
		const requestUserInput = vi.fn();
		const result = await createAskUserTool().execute(
			{ questions: [{ ...args.questions[0], options: [{ label: "A" }] }] },
			context(requestUserInput),
		);
		expect(result.isError).toBe(true);
		expect(requestUserInput).not.toHaveBeenCalled();
	});

	it("答案作为工具结果回灌模型", async () => {
		const seen: QuestionRequest[] = [];
		const answers = [{ question: "用哪种方案？", selected: ["A"], custom: "或者 C" }];
		const result = await createAskUserTool().execute(
			args,
			context(async (request) => {
				seen.push(request);
				return { id: request.id, outcome: "answered", answers };
			}),
		);
		expect(result.content).toBe(JSON.stringify(answers));
		expect(seen).toHaveLength(1);
		expect(seen[0]?.questions[0]?.options[0]?.description).toBe("简洁");
	});

	it("拒答/超时是正常决策，不标成工具错误，也不伪装成答案", async () => {
		for (const outcome of ["declined", "timeout"] as const) {
			const result = await createAskUserTool().execute(
				args,
				context(async (request) => ({ id: request.id, outcome, answers: [] })),
			);
			expect(result.isError).toBeUndefined();
			expect(result.content).toContain(outcome);
			expect(result.content).not.toContain('"selected"');
		}
	});

	it("multiSelect 缺省时默认为 false", async () => {
		const seen: QuestionRequest[] = [];
		const result = await createAskUserTool().execute(
			{ questions: [{ ...args.questions[0], multiSelect: undefined }] },
			context(async (request) => {
				seen.push(request);
				return { id: request.id, outcome: "answered", answers: [] };
			}),
		);
		expect(result.isError).toBeUndefined();
		expect(seen[0]?.questions[0]?.multiSelect).toBe(false);
	});
});
