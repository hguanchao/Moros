import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import type { ContextCompactor } from "@moros/core/compaction/compactor.ts";
import type { LlmClient } from "@moros/core/llm/client.ts";
import type { CanonicalMessage, ModelRequest, ModelResponse } from "@moros/core/llm/types.ts";
import { AgentLoop } from "@moros/core/loop/agent-loop.ts";
import { EventStore } from "@moros/core/session/event-store.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function makeEvents(): Promise<EventStore> {
	const root = await mkdtemp(join(tmpdir(), "moros-agent-loop-"));
	roots.push(root);
	return new EventStore(join(root, "stream.jsonl"));
}

const REQUEST: Omit<ModelRequest, "messages"> = {
	provider: "test",
	model: "test-model",
	api: "chat-completions",
	baseUrl: "https://test.invalid",
	apiKey: "test",
	maxTokens: 100,
	reasoningEffort: "off",
};

const USAGE = { inputTokens: 1, outputTokens: 1 };

class FakeLlm {
	readonly calls: ModelRequest[] = [];
	readonly #responses: ModelResponse[];

	constructor(responses: ModelResponse[]) {
		this.#responses = responses;
	}

	async complete(request: ModelRequest): Promise<ModelResponse> {
		// messages 是 AgentLoop 的活数组，快照一份才能断言“当时发出去的内容”。
		this.calls.push({ ...request, messages: [...request.messages] });
		const response = this.#responses.shift();
		if (response === undefined) throw new Error("No scripted response");
		return response;
	}
}

function asLlm(llm: FakeLlm): LlmClient {
	return llm as unknown as LlmClient;
}

describe("AgentLoop 中止与步数上限", () => {
	it("模型请求最终失败时返回 error，不伪装成正常完成", async () => {
		const events = await makeEvents();
		const llm = {
			complete: async (): Promise<ModelResponse> => {
				throw new Error("provider exploded");
			},
		} as unknown as LlmClient;
		const loop = new AgentLoop({
			llm,
			request: REQUEST,
			tools: { execute: async () => ({ content: "ok" }) },
			events,
			contextWindow: 10_000,
			maxTurns: 0,
		});

		const result = await loop.run("hello");

		expect(result.error).toBe("provider exploded");
		expect(result.paused).toBe(false);
		expect((await events.read()).some((event) => event.type === "error")).toBe(true);
	});

	it("触顶后为未执行的 toolCalls 补取消结果，下一次运行不再被历史步数卡住", async () => {
		const events = await makeEvents();
		const toolCalls = [
			{ id: "call-a", name: "read", arguments: { path: "a" } },
			{ id: "call-b", name: "read", arguments: { path: "b" } },
		];
		const firstLlm = new FakeLlm([{ text: "", toolCalls, usage: USAGE, stopReason: "tool_use" }]);
		let executed = 0;
		const tools = {
			execute: async (): Promise<{ content: string }> => {
				executed += 1;
				return { content: "ok" };
			},
		};
		const first = new AgentLoop({
			llm: asLlm(firstLlm),
			request: REQUEST,
			tools,
			events,
			contextWindow: 10_000,
			maxTurns: 1,
		});

		const firstResult = await first.run("hello");

		expect(firstResult.paused).toBe(true);
		expect(executed).toBe(0);
		const recorded = await events.read();
		expect(recorded.filter((event) => event.type === "tool.result")).toHaveLength(2);

		const secondLlm = new FakeLlm([{ text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" }]);
		const second = new AgentLoop({
			llm: asLlm(secondLlm),
			request: REQUEST,
			tools,
			events,
			contextWindow: 10_000,
			maxTurns: 1,
		});

		const secondResult = await second.run("again");

		expect(secondResult.paused).toBe(false);
		expect(secondLlm.calls).toHaveLength(1);
		const sent = secondLlm.calls[0]!.messages;
		expect(sent.filter((message) => message.role === "tool").map((message) => message.toolCallId)).toEqual([
			"call-a",
			"call-b",
		]);
	});
});

describe("AgentLoop 压缩结果", () => {
	it("压缩后回写消息与 seq，同一回合的后续请求不再重复摘要", async () => {
		const events = await makeEvents();
		await events.append({ type: "user.input", payload: { text: "earlier question" } });
		await events.append({
			type: "llm.response",
			payload: { text: "earlier answer", toolCalls: [], usage: USAGE, stopReason: "stop" },
		});

		let compactCalls = 0;
		const compactor = {
			compact: async (
				messages: readonly CanonicalMessage[],
				_window: number,
				_signal?: AbortSignal,
				seqs: readonly number[] = [],
			) => {
				if (messages[0]?.role !== "user") return { messages: [...messages], compacted: false };
				compactCalls += 1;
				return {
					messages: [{ role: "system", content: "summary" } as CanonicalMessage],
					compacted: true,
					seqs: [seqs.at(-1) ?? 0],
				};
			},
		} as unknown as ContextCompactor;
		const llm = new FakeLlm([
			{
				text: "",
				toolCalls: [{ id: "call-1", name: "read", arguments: {} }],
				usage: USAGE,
				stopReason: "tool_use",
			},
			{ text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" },
		]);
		const tools = { execute: async (): Promise<{ content: string }> => ({ content: "ok" }) };
		const loop = new AgentLoop({
			llm: asLlm(llm),
			request: REQUEST,
			tools,
			events,
			compactor,
			contextWindow: 10_000,
			maxTurns: 0,
		});

		const result = await loop.run("");

		expect(result.paused).toBe(false);
		expect(compactCalls).toBe(1);
		const secondRequest = llm.calls[1]!;
		expect(secondRequest.messages).toHaveLength(3);
		expect(secondRequest.messages[0]).toMatchObject({ role: "system", content: "summary" });
	});
});
