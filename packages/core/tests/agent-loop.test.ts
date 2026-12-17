import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

import { ContextCompactor } from "@moros/core/compaction/compactor.ts";
import type { LlmClient } from "@moros/core/llm/client.ts";
import type { CanonicalMessage, ModelRequest, ModelResponse } from "@moros/core/llm/types.ts";
import { AgentLoop, type ToolExecutor } from "@moros/core/loop/agent-loop.ts";
import { replayMessages } from "@moros/core/loop/message-replay.ts";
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

describe("AgentLoop 后台通知", () => {
	it("请求失败不确认；请求期间新到的结束事件留给下一次，重开后不重复", async () => {
		const events = await makeEvents();
		const first = "cf478a86-afd2-4bb4-8d7e-f5709d3050e8";
		const second = "b802a957-215c-4a62-ba7a-d6e610a31367";
		const finish = (taskId: string) =>
			events.append({ type: "background-task.finished", payload: { taskId, status: "exited", exitCode: 3 } });
		const done: ModelResponse = { text: "ok", toolCalls: [], usage: USAGE, stopReason: "end_turn" };
		const model = new FakeLlm([done, done, done]);
		const run = () =>
			new AgentLoop({
				llm: asLlm(model),
				request: REQUEST,
				events,
				tools: { execute: vi.fn() },
				contextWindow: 10000,
				maxTurns: 3,
			}).run("check");
		await finish(first);
		const complete = vi.spyOn(model, "complete").mockRejectedValueOnce(new Error("offline"));
		expect((await run()).error).toBe("offline");
		complete.mockImplementationOnce(async () => {
			await finish(second);
			return done;
		});
		await run();
		await run();
		await run();
		const prompts = complete.mock.calls.map(([request]) =>
			request.messages
				.filter((m) => m.role === "system")
				.map((m) => m.content)
				.join(""),
		);
		expect(prompts[0]).toContain(first);
		expect(prompts[1]).toBe(prompts[0]);
		expect(prompts[1]).not.toContain(second);
		expect(prompts[2]).toContain(second);
		expect(prompts[2]).not.toContain(first);
		expect(prompts[3]).toBe("");
		const records = await events.read();
		expect(records.filter((e) => e.type === "user.input")).toHaveLength(4);
		expect(records.filter((e) => e.type === "llm.response").map((e) => e.payload.consumedTaskIds)).toEqual([
			[first],
			[second],
			undefined,
		]);
	});
});

describe("AgentLoop 工具调度", () => {
	function batch(events: EventStore, names: string[], execute: ToolExecutor["execute"], compactor?: ContextCompactor) {
		const toolCalls = names.map((name, index) => ({ id: `call-${index}`, name, arguments: {} }));
		const llm = new FakeLlm([
			{ text: "", toolCalls, usage: USAGE, stopReason: "tool_use" },
			{ text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" },
		]);
		const loop = new AgentLoop({
			llm: asLlm(llm),
			request: REQUEST,
			tools: {
				execute,
				isConcurrencySafe: (invocation) => ["read", "glob", "grep"].includes(invocation.name),
			},
			events,
			...(compactor ? { compactor } : {}),
			contextWindow: 10_000,
			maxTurns: 3,
			maxConsecutiveFailures: 2,
		});
		return { loop, llm };
	}

	it("只读调用并行执行，按调用顺序发送和重放，压缩覆盖最后完成的结果", async () => {
		const events = await makeEvents();
		const compactor = new ContextCompactor(
			{ compactAt: 0, keepRecent: 0, summaryTimeoutSec: 0 },
			{ summarize: async () => "summary" },
			events,
		);
		const compact = vi.spyOn(compactor, "compact");
		const names = ["read", "glob", "grep"];
		const { loop, llm } = batch(
			events,
			names,
			async ({ id, name }, { corr }) => {
				if (name === "read") await Promise.resolve();
				await events.append({
					type: "tool.result",
					corr,
					payload: { tool: name, result: name, isError: name === "read", elapsedMs: 1, toolCallId: id },
				});
				return { content: name, isError: name === "read" };
			},
			compactor,
		);
		const result = await loop.run("start");
		const records = await events.read();
		const results = records.filter((event) => event.type === "tool.result");
		expect(results.map((event) => event.payload.tool)).toEqual(["glob", "grep", "read"]);
		expect(llm.calls[1]!.messages.slice(2).map((message) => message.content)).toEqual(names);
		const replayed = await replayMessages(records);
		expect(replayed.messages).toEqual(result.messages);
		expect(replayed.consecutiveFailures).toBe(0);
		const seqs = [results[2]!.seq, results[0]!.seq, results[1]!.seq];
		expect(compact.mock.calls[1]![3]!.slice(2, 5)).toEqual(seqs);
		expect(replayed.seqs.slice(2, 5)).toEqual(seqs);
		const folded = await compactor.compact(replayed.messages, 100, undefined, replayed.seqs, { force: true });
		expect(folded.toSeq).toBe(results[2]!.seq);
		expect((await replayMessages(await events.read())).messages).toEqual(folded.messages);
	});

	it("恢复部分完成的并行响应后，按模型调用顺序结算工具结果", async () => {
		const events = await makeEvents();
		await events.append({ type: "user.input", payload: { text: "original" } });
		await events.append({
			type: "llm.response",
			corr: "recovered-run",
			payload: {
				text: "",
				toolCalls: [
					{ id: "call-0", name: "read", arguments: {} },
					{ id: "call-1", name: "grep", arguments: {} },
				],
				usage: USAGE,
				stopReason: "tool_use",
			},
		});
		await events.append({
			type: "tool.result",
			corr: "recovered-run",
			payload: { tool: "grep", result: "second result", isError: false, elapsedMs: 1, toolCallId: "call-1" },
		});
		const llm = new FakeLlm([{ text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" }]);
		const loop = new AgentLoop({
			llm: asLlm(llm),
			request: REQUEST,
			tools: { execute: async () => ({ content: "unexpected execution" }) },
			events,
			contextWindow: 10_000,
			maxTurns: 3,
		});

		const result = await loop.run("resume");

		expect(llm.calls[0]!.messages.map((message) => message.role)).toEqual([
			"user",
			"assistant",
			"tool",
			"tool",
			"user",
		]);
		expect(llm.calls[0]!.messages.slice(2, 4)).toMatchObject([
			{ role: "tool", toolCallId: "call-0", content: "Tool call was cancelled before execution.", isError: true },
			{ role: "tool", toolCallId: "call-1", content: "second result" },
		]);
		expect((await replayMessages(await events.read())).messages).toEqual(result.messages);
	});

	it.each(["write", "edit", "bash", "mcp__demo__read", "todo", "ask_user", "unknown"])(
		"混入 %s 时安全调用分批并发，非安全调用独占屏障",
		async (tool) => {
			const names = ["read", "glob", tool, "read", "grep"];
			const trace: string[] = [];
			const { loop } = batch(await makeEvents(), names, async ({ name }) => {
				trace.push(name);
				await Promise.resolve();
				trace.push("done");
				return { content: name };
			});
			await loop.run("start");
			expect(trace.slice(0, 4).sort()).toEqual(["done", "done", "glob", "read"]);
			expect(trace[4]).toBe(tool);
			expect(trace[5]).toBe("done");
			expect(trace.slice(6).sort()).toEqual(["done", "done", "grep", "read"]);
		},
	);

	it("并行时单个异常不丢失其他结果，连续失败只触发一次熔断", async () => {
		const events = await makeEvents();
		const { loop, llm } = batch(events, ["read", "grep", "glob"], async ({ name }) => {
			if (name !== "glob") throw new Error(name);
			return { content: "ok" };
		});
		const result = await loop.run("start");
		expect(result.paused).toBe(true);
		expect(llm.calls).toHaveLength(1);
		expect(result.messages.slice(2).map((message) => message.content)).toEqual(["read", "grep", "ok"]);
		const records = await events.read();
		expect(records.filter((event) => event.type === "breakpoint.paused")).toMatchObject([
			{ payload: { reason: "circuit-break" } },
		]);
		expect((await replayMessages(records)).pendingCalls).toHaveLength(0);
	});

	it("中止通知所有并行调用，未启动的调用补取消结果，每个调用只结算一次", async () => {
		const events = await makeEvents();
		const started: string[] = [];
		const stopped: string[] = [];
		const names = Array<string>(8).fill("read");
		const { loop, llm } = batch(events, names, async ({ id }, { signal }) => {
			started.push(id);
			await Promise.resolve();
			if (id === "call-0") loop.abort("user");
			if (signal?.aborted) stopped.push(id);
			throw new Error("aborted");
		});
		await loop.run("start");
		expect(started.length).toBeGreaterThan(1);
		expect(started.length).toBeLessThan(names.length);
		expect(stopped).toEqual(started);
		expect(llm.calls).toHaveLength(1);
		const records = await events.read();
		const ids = records.filter((event) => event.type === "tool.result").map((event) => event.payload.toolCallId);
		expect(ids.sort()).toEqual(names.map((_, index) => `call-${index}`));
		expect(records.filter((event) => event.type === "breakpoint.paused")).toHaveLength(0);
		expect(records.at(-1)).toMatchObject({ type: "run.aborted", payload: { reason: "user" } });
	});
});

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

	it("用户中止时在事件流里落一条 run.aborted，供界面显示停止提示", async () => {
		const events = await makeEvents();
		let started: (() => void) | undefined;
		const requestStarted = new Promise<void>((resolve) => {
			started = resolve;
		});
		const llm = {
			complete: async (_request: ModelRequest, options?: { signal?: AbortSignal }): Promise<ModelResponse> => {
				started?.();
				await new Promise<void>((_resolve, reject) => {
					options?.signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
				});
				throw new Error("unreachable");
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

		const running = loop.run("hello");
		await requestStarted;
		loop.abort("user");
		const result = await running;

		expect(result.paused).toBe(false);

		const aborted = (await events.read()).find((event) => event.type === "run.aborted");
		expect(aborted).toMatchObject({ type: "run.aborted", payload: { reason: "user" } });
	});

	it("会话关闭等原因映射到 session，供界面区分文案", async () => {
		const events = await makeEvents();
		let started: (() => void) | undefined;
		const requestStarted = new Promise<void>((resolve) => {
			started = resolve;
		});
		const llm = {
			complete: async (_request: ModelRequest, options?: { signal?: AbortSignal }): Promise<ModelResponse> => {
				started?.();
				await new Promise<void>((_resolve, reject) => {
					options?.signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
				});
				throw new Error("unreachable");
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

		const running = loop.run("hello");
		await requestStarted;
		loop.abort("session");
		await running;

		const aborted = (await events.read()).find((event) => event.type === "run.aborted");
		expect(aborted).toMatchObject({ type: "run.aborted", payload: { reason: "session" } });
	});

	it("中止时把已流出的正文落成 stopReason=aborted 的部分响应", async () => {
		const events = await makeEvents();
		let started: (() => void) | undefined;
		const requestStarted = new Promise<void>((resolve) => {
			started = resolve;
		});
		const llm = {
			complete: async (
				_request: ModelRequest,
				options?: { signal?: AbortSignal; onText?: (text: string) => void },
			): Promise<ModelResponse> => {
				options?.onText?.("已经生成的部分");
				started?.();
				await new Promise<void>((_resolve, reject) => {
					options?.signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
				});
				throw new Error("unreachable");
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

		const running = loop.run("hello");
		await requestStarted;
		loop.abort("user");
		await running;

		const recorded = await events.read();
		const partial = recorded.find((event) => event.type === "llm.response");
		expect(partial).toMatchObject({
			type: "llm.response",
			payload: { text: "已经生成的部分", stopReason: "aborted" },
		});
		expect(recorded.at(-1)?.type).toBe("run.aborted");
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

describe("AgentLoop 运行中输入", () => {
	it("当前请求不变，输入在下一次请求前追加到上下文", async () => {
		const events = await makeEvents();
		const calls: ModelRequest[] = [];
		let releaseFirst = (_response: ModelResponse): void => undefined;
		let signalFirst = (): void => undefined;
		const firstResponse = new Promise<ModelResponse>((resolve) => {
			releaseFirst = resolve;
		});
		const firstStarted = new Promise<void>((resolve) => {
			signalFirst = resolve;
		});
		const llm = {
			complete: async (request: ModelRequest): Promise<ModelResponse> => {
				calls.push({ ...request, messages: [...request.messages] });
				if (calls.length === 1) {
					signalFirst();
					return firstResponse;
				}
				return { text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" };
			},
		} as unknown as LlmClient;
		const consumed: string[] = [];
		let initialCommits = 0;
		const loop = new AgentLoop({
			llm,
			request: REQUEST,
			tools: { execute: async () => ({ content: "ok" }) },
			events,
			contextWindow: 10_000,
			maxTurns: 3,
			onInputCommitted: () => {
				initialCommits += 1;
			},
			onInputConsumed: (id) => consumed.push(id),
		});

		const running = loop.run("original");
		await firstStarted;
		expect(initialCommits).toBe(1);
		expect(loop.enqueueInput({ id: "queued-1", text: "during run", images: [] })).toBe(true);
		expect(calls[0]?.messages.filter((message) => message.role === "user").map((message) => message.content)).toEqual([
			"original",
		]);
		releaseFirst({ text: "first response", toolCalls: [], usage: USAGE, stopReason: "end_turn" });
		await running;

		expect(calls).toHaveLength(2);
		expect(calls[1]?.messages.filter((message) => message.role === "user").map((message) => message.content)).toEqual([
			"original",
			"during run",
		]);
		expect(consumed).toEqual(["queued-1"]);
		expect(
			(await events.read()).filter((event) => event.type === "user.input").map((event) => event.payload.text),
		).toEqual(["original", "during run"]);
	});

	it("输入在请求准备阶段到达时仍进入即将发出的下一请求", async () => {
		const events = await makeEvents();
		const calls: ModelRequest[] = [];
		let releaseFirst = (_response: ModelResponse): void => undefined;
		let signalFirst = (): void => undefined;
		const firstResponse = new Promise<ModelResponse>((resolve) => {
			releaseFirst = resolve;
		});
		const firstStarted = new Promise<void>((resolve) => {
			signalFirst = resolve;
		});
		let releaseCompaction = (): void => undefined;
		let signalCompaction = (): void => undefined;
		const compactionGate = new Promise<void>((resolve) => {
			releaseCompaction = resolve;
		});
		const compactionStarted = new Promise<void>((resolve) => {
			signalCompaction = resolve;
		});
		let compactCalls = 0;
		const compactor = {
			compact: async (
				messages: readonly CanonicalMessage[],
				_window: number,
				_signal?: AbortSignal,
				seqs: readonly number[] = [],
			) => {
				compactCalls += 1;
				if (compactCalls === 2) {
					signalCompaction();
					await compactionGate;
				}
				return { messages: [...messages], compacted: false, seqs: [...seqs] };
			},
		} as unknown as ContextCompactor;
		const llm = {
			complete: async (request: ModelRequest): Promise<ModelResponse> => {
				calls.push({ ...request, messages: [...request.messages] });
				if (calls.length === 1) {
					signalFirst();
					return firstResponse;
				}
				return { text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" };
			},
		} as unknown as LlmClient;
		const loop = new AgentLoop({
			llm,
			request: REQUEST,
			tools: { execute: async () => ({ content: "ok" }) },
			events,
			compactor,
			contextWindow: 10_000,
			maxTurns: 4,
		});

		const running = loop.run("original");
		await firstStarted;
		expect(loop.enqueueInput({ id: "queued-before-compact", text: "before compact", images: [] })).toBe(true);
		releaseFirst({ text: "first response", toolCalls: [], usage: USAGE, stopReason: "end_turn" });
		await compactionStarted;
		expect(loop.enqueueInput({ id: "queued-during-compact", text: "during compact", images: [] })).toBe(true);
		releaseCompaction();
		await running;

		expect(calls).toHaveLength(2);
		expect(calls[1]?.messages.filter((message) => message.role === "user").map((message) => message.content)).toEqual([
			"original",
			"before compact",
			"during compact",
		]);
	});

	it("等当前工具调用组全部结束后再注入输入", async () => {
		const events = await makeEvents();
		const llm = new FakeLlm([
			{
				text: "",
				toolCalls: [{ id: "call-1", name: "read", arguments: { path: "a" } }],
				usage: USAGE,
				stopReason: "tool_use",
			},
			{ text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" },
		]);
		let releaseTool = (): void => undefined;
		let signalTool = (): void => undefined;
		const toolGate = new Promise<void>((resolve) => {
			releaseTool = resolve;
		});
		const toolStarted = new Promise<void>((resolve) => {
			signalTool = resolve;
		});
		const loop = new AgentLoop({
			llm: asLlm(llm),
			request: REQUEST,
			tools: {
				execute: async () => {
					signalTool();
					await toolGate;
					return { content: "tool result" };
				},
			},
			events,
			contextWindow: 10_000,
			maxTurns: 3,
		});

		const running = loop.run("original");
		await toolStarted;
		expect(loop.enqueueInput({ id: "queued-2", text: "after tools", images: [] })).toBe(true);
		expect(llm.calls).toHaveLength(1);
		releaseTool();
		await running;

		const messages = llm.calls[1]?.messages ?? [];
		expect(messages.map((message) => message.role)).toEqual(["user", "assistant", "tool", "user"]);
		expect(messages.at(-1)?.content).toBe("after tools");
	});

	it("运行中注入的图片在写入事件后附加到下一请求", async () => {
		const events = await makeEvents();
		const calls: ModelRequest[] = [];
		let releaseFirst = (_response: ModelResponse): void => undefined;
		let signalFirst = (): void => undefined;
		const firstResponse = new Promise<ModelResponse>((resolve) => {
			releaseFirst = resolve;
		});
		const firstStarted = new Promise<void>((resolve) => {
			signalFirst = resolve;
		});
		const stored: string[] = [];
		const llm = {
			complete: async (request: ModelRequest): Promise<ModelResponse> => {
				calls.push({ ...request, messages: [...request.messages] });
				if (calls.length === 1) {
					signalFirst();
					return firstResponse;
				}
				return { text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" };
			},
		} as unknown as LlmClient;
		const loop = new AgentLoop({
			llm,
			request: REQUEST,
			tools: { execute: async () => ({ content: "ok" }) },
			events,
			contextWindow: 10_000,
			maxTurns: 3,
			storeImages: async (images) => {
				stored.push(...images.map((image) => image.data));
				return images.map((image) => ({
					attachmentId: "queued-image",
					mediaType: image.mediaType,
					width: image.width,
					height: image.height,
					bytes: 3,
				}));
			},
			loadImage: async () => "AQID",
		});

		const running = loop.run("original");
		await firstStarted;
		expect(
			loop.enqueueInput({
				id: "queued-image-message",
				text: "look at this",
				images: [{ mediaType: "image/gif", data: "AQID", width: 1, height: 1 }],
			}),
		).toBe(true);
		releaseFirst({ text: "first response", toolCalls: [], usage: USAGE, stopReason: "end_turn" });
		await running;

		expect(stored).toEqual(["AQID"]);
		expect(calls[1]?.messages.at(-1)).toMatchObject({
			role: "user",
			content: [
				{ type: "text", text: "look at this" },
				{ type: "image", mediaType: "image/gif", data: "AQID" },
			],
		});
		expect((await events.read()).filter((event) => event.type === "user.input").at(-1)).toMatchObject({
			payload: { text: "look at this", images: [{ attachmentId: "queued-image" }] },
		});
	});

	it("当前请求已占满本轮步数时拒绝注入，交由宿主后续排队", async () => {
		const events = await makeEvents();
		let releaseFirst = (_response: ModelResponse): void => undefined;
		let signalFirst = (): void => undefined;
		const firstResponse = new Promise<ModelResponse>((resolve) => {
			releaseFirst = resolve;
		});
		const firstStarted = new Promise<void>((resolve) => {
			signalFirst = resolve;
		});
		const llm = {
			complete: async (): Promise<ModelResponse> => {
				signalFirst();
				return firstResponse;
			},
		} as unknown as LlmClient;
		const loop = new AgentLoop({
			llm,
			request: REQUEST,
			tools: { execute: async () => ({ content: "ok" }) },
			events,
			contextWindow: 10_000,
			maxTurns: 1,
		});

		const running = loop.run("original");
		await firstStarted;
		expect(loop.enqueueInput({ id: "queued-3", text: "next run", images: [] })).toBe(false);
		releaseFirst({ text: "done", toolCalls: [], usage: USAGE, stopReason: "end_turn" });
		await running;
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

describe("AgentLoop todo 停滞提醒", () => {
	function done(text = "done"): ModelResponse {
		return { text, toolCalls: [], usage: USAGE, stopReason: "end_turn" };
	}
	/** 用工具响应延续回合（纯文本响应会结束回合，无法观察后续请求）。 */
	function toolStep(): ModelResponse {
		return {
			text: "",
			toolCalls: [{ id: `read-${Math.random()}`, name: "read", arguments: { path: "a.txt" } }],
			usage: USAGE,
			stopReason: "tool_use",
		};
	}
	function todoCall(): ModelResponse {
		return {
			text: "",
			toolCalls: [
				{
					id: "todo-1",
					name: "todo",
					arguments: {
						todos: [
							{ content: "设计接口", status: "in_progress" },
							{ content: "运行测试", status: "pending" },
						],
					},
				},
			],
			usage: USAGE,
			stopReason: "tool_use",
		};
	}

	it("未完成任务长期未更新时注入提醒，且提醒不落事件流", async () => {
		const events = await makeEvents();
		// 第 1 步建 todo；随后多次工具响应延续回合（intervalSteps=2，第 2 次后应注入提醒）。
		const llm = new FakeLlm([todoCall(), toolStep(), toolStep(), done("c")]);
		const loop = new AgentLoop({
			llm: asLlm(llm),
			request: REQUEST,
			tools: { execute: async () => ({ content: "Task list updated (2 tasks)." }) },
			events,
			contextWindow: 10_000,
			maxTurns: 0,
			todoReminder: { intervalSteps: 2 },
		});

		await loop.run("start");

		// 至少有一次请求里带了 system-reminder，且只注入一次。
		const reminders = llm.calls.filter((call) =>
			call.messages.some(
				(message) => message.role === "system" && String(message.content).includes("<system-reminder>"),
			),
		);
		expect(reminders.length).toBeGreaterThanOrEqual(1);
		const reminderText = reminders[0]!.messages.find(
			(message) => message.role === "system" && String(message.content).includes("<system-reminder>"),
		);
		expect(String(reminderText?.content)).toContain("设计接口");
		// 提醒没有写入事件流。
		const raw = await events.read();
		expect(
			raw.some((event) => event.type === "user.input" && String(event.payload.text).includes("<system-reminder>")),
		).toBe(false);
	});

	it("注入提醒后仍保持消息与事件 seq 一一对应，压缩区间不错位", async () => {
		const events = await makeEvents();
		const diffs: number[] = [];
		// 提醒走系统提示通道，不进 #messages；压缩器收到的消息与 seq 必须始终等长。
		const compactor = {
			compact: async (
				messages: readonly CanonicalMessage[],
				_contextWindow: number,
				_signal?: AbortSignal,
				seqs: readonly number[] = [],
			) => {
				diffs.push(messages.length - seqs.length);
				return { messages: [...messages], compacted: false };
			},
		} as unknown as ContextCompactor;
		const llm = new FakeLlm([todoCall(), toolStep(), toolStep(), done("c")]);
		const loop = new AgentLoop({
			llm: asLlm(llm),
			request: REQUEST,
			tools: { execute: async () => ({ content: "Task list updated (2 tasks)." }) },
			events,
			compactor,
			contextWindow: 10_000,
			maxTurns: 0,
			todoReminder: { intervalSteps: 1 },
		});

		await loop.run("start");

		// 提醒只改系统提示，不改变压缩器看到的历史消息与 seq 对齐。
		expect(diffs.length).toBeGreaterThanOrEqual(3);
		expect(diffs.every((diff) => diff === 0)).toBe(true);
	});

	it("未配置 todoReminder 时不注入提醒", async () => {
		const events = await makeEvents();
		const llm = new FakeLlm([todoCall(), toolStep(), toolStep(), done("b")]);
		const loop = new AgentLoop({
			llm: asLlm(llm),
			request: REQUEST,
			tools: { execute: async () => ({ content: "ok" }) },
			events,
			contextWindow: 10_000,
			maxTurns: 0,
		});

		await loop.run("start");
		const hasReminder = llm.calls.some((call) =>
			call.messages.some(
				(message) => message.role === "system" && String(message.content).includes("<system-reminder>"),
			),
		);
		expect(hasReminder).toBe(false);
	});
});
