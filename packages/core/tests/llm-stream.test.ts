import { describe, expect, it } from "vitest";

import { anthropicMessagesAdapter } from "@moros/core/llm/adapter/anthropic-messages.ts";
import { chatCompletionsAdapter } from "@moros/core/llm/adapter/chat-completions.ts";
import { googleGenerativeAiAdapter } from "@moros/core/llm/adapter/google-generative-ai.ts";
import { responsesAdapter } from "@moros/core/llm/adapter/responses.ts";
import type { ModelRequest } from "@moros/core/llm/types.ts";

function streamOf(body: string): ReadableStream<Uint8Array> {
	return new ReadableStream({
		start(controller) {
			controller.enqueue(new TextEncoder().encode(body));
			controller.close();
		},
	});
}

const REQUEST: ModelRequest = {
	provider: "test",
	model: "test-model",
	api: "anthropic-messages",
	baseUrl: "https://test.invalid",
	apiKey: "test",
	maxTokens: 100,
	messages: [],
};

describe("流式协议完成标记", () => {
	it("Google Gemini 的 STOP finishReason 视为正常结束", async () => {
		const body = 'data: {"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]}\n\n';

		const response = await googleGenerativeAiAdapter.parse(streamOf(body), {
			...REQUEST,
			api: "google-generative-ai",
		});

		expect(response.text).toBe("done");
		expect(response.stopReason).toBe("end_turn");
	});

	it("Google Gemini 流缺少 finishReason 时按可重试错误处理", async () => {
		const body = 'data: {"candidates":[{"content":{"parts":[{"text":"half"}]}}]}\n\n';

		await expect(
			googleGenerativeAiAdapter.parse(streamOf(body), { ...REQUEST, api: "google-generative-ai" }),
		).rejects.toMatchObject({ retryable: true });
	});

	it("Anthropic 流在 message_stop 之前结束按可重试错误处理", async () => {
		const body =
			'event: message_start\ndata: {"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}\n\n' +
			'event: content_block_delta\ndata: {"type":"content_block_delta","delta":{"type":"text_delta","text":"half"}}\n\n';

		await expect(anthropicMessagesAdapter.parse(streamOf(body), REQUEST)).rejects.toMatchObject({ retryable: true });
	});

	it("Anthropic 流带 message_stop 时正常返回", async () => {
		const body =
			'event: message_start\ndata: {"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}\n\n' +
			'event: content_block_delta\ndata: {"type":"content_block_delta","delta":{"type":"text_delta","text":"done"}}\n\n' +
			'event: message_stop\ndata: {"type":"message_stop"}\n\n';

		await expect(anthropicMessagesAdapter.parse(streamOf(body), REQUEST)).resolves.toMatchObject({ text: "done" });
	});

	it("Responses 流在 response.completed 之前结束按可重试错误处理", async () => {
		const body = 'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"half"}\n\n';

		await expect(responsesAdapter.parse(streamOf(body), { ...REQUEST, api: "responses" })).rejects.toMatchObject({
			retryable: true,
		});
	});

	it("Responses 流带 response.completed 时正常返回", async () => {
		const body =
			'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"done"}\n\n' +
			'event: response.completed\ndata: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":1,"output_tokens":1}}}\n\n';

		await expect(responsesAdapter.parse(streamOf(body), { ...REQUEST, api: "responses" })).resolves.toMatchObject({
			text: "done",
		});
	});
});

describe("Google Gemini 请求格式", () => {
	const base: ModelRequest = {
		...REQUEST,
		api: "google-generative-ai",
		baseUrl: "https://generativelanguage.googleapis.com/v1beta",
		model: "models/gemini-2.5-flash",
		messages: [
			{ role: "system", content: "system prompt" },
			{ role: "user", content: "hi" },
		],
	};

	it("拼接 /v1beta/models/{model}:streamGenerateContent 并使用 x-goog-api-key", () => {
		expect(googleGenerativeAiAdapter.endpoint(base.baseUrl, base)).toBe(
			"https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
		);
		expect(googleGenerativeAiAdapter.headers(base).get("x-goog-api-key")).toBe("test");
	});

	it("系统提示放在顶层 systemInstruction，老模型使用 thinkingBudget", () => {
		const body = googleGenerativeAiAdapter.body({ ...base, reasoningEffort: "high" });

		expect(body.systemInstruction).toEqual({ parts: [{ text: "system prompt" }] });
		expect(body.generationConfig).toMatchObject({ thinkingConfig: { includeThoughts: true, thinkingBudget: 24576 } });
	});

	it("Gemini 3 使用 thinkingLevel", () => {
		const body = googleGenerativeAiAdapter.body({
			...base,
			model: "gemini-3-flash-preview",
			reasoningEffort: "max",
		});

		expect(body.generationConfig).toMatchObject({ thinkingConfig: { thinkingLevel: "XHIGH" } });
	});

	it("解析思考、正文、工具调用与用量", async () => {
		const body =
			'data: {"candidates":[{"content":{"parts":[{"text":"thinking","thought":true}]}}]}\n\n' +
			'data: {"candidates":[{"content":{"parts":[{"functionCall":{"id":"call_1","name":"bash","args":{"command":"ls"}}}]}}],"usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":2,"thoughtsTokenCount":1}}\n\n' +
			'data: {"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]}\n\n';
		const reasoning: string[] = [];

		const response = await googleGenerativeAiAdapter.parse(streamOf(body), base, undefined, undefined, (piece) =>
			reasoning.push(piece),
		);

		expect(reasoning).toEqual(["thinking"]);
		expect(response.reasoning).toBe("thinking");
		expect(response.text).toBe("done");
		expect(response.toolCalls).toEqual([{ id: "call_1", name: "bash", arguments: { command: "ls" } }]);
		expect(response.usage).toEqual({ inputTokens: 5, outputTokens: 3 });
		expect(response.stopReason).toBe("tool_use");
	});
});

describe("Responses function_call item id 回传", () => {
	const responsesRequest = (messages: ModelRequest["messages"]): ModelRequest => ({
		...REQUEST,
		api: "responses",
		messages,
	});

	it("流式解析保留 function_call 的 item id", async () => {
		const body =
			'event: response.output_item.added\ndata: {"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"fc_123","call_id":"call_abc","name":"bash","arguments":""}}\n\n' +
			'event: response.function_call_arguments.delta\ndata: {"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\\"command\\":\\"ls\\"}"}\n\n' +
			'event: response.completed\ndata: {"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","id":"fc_123","call_id":"call_abc","name":"bash","arguments":"{\\"command\\":\\"ls\\"}"}],"usage":{"input_tokens":1,"output_tokens":1}}}\n\n';

		const response = await responsesAdapter.parse(streamOf(body), responsesRequest([]));

		expect(response.toolCalls).toEqual([
			{ id: "call_abc", name: "bash", arguments: { command: "ls" }, itemId: "fc_123" },
		]);
	});

	it("回传历史的 function_call 带原始 item id，与 function_call_output 的 call_id 配对", () => {
		const body = responsesAdapter.body(
			responsesRequest([
				{
					role: "assistant",
					content: "",
					toolCalls: [{ id: "call_abc", name: "bash", arguments: { command: "ls" }, itemId: "fc_123" }],
				},
				{ role: "tool", toolCallId: "call_abc", content: "ok" },
			]),
		);
		const input = body.input as Array<Record<string, unknown>>;

		expect(input[0]).toEqual({
			type: "function_call",
			id: "fc_123",
			call_id: "call_abc",
			name: "bash",
			arguments: '{"command":"ls"}',
		});
		expect(input[1]).toEqual({ type: "function_call_output", call_id: "call_abc", output: "ok" });
	});
});

describe("三家协议请求参数格式", () => {
	const base: ModelRequest = { ...REQUEST, messages: [{ role: "user", content: "hi" }] };

	it("Chat Completions 同时发送 max_tokens 与 max_completion_tokens", () => {
		const body = chatCompletionsAdapter.body(base);
		expect(body.max_tokens).toBe(base.maxTokens);
		expect(body.max_completion_tokens).toBe(base.maxTokens);
		expect(body.stream_options).toEqual({ include_usage: true });
	});

	it("xhigh 档位在三家协议里都能映射为合法请求值", () => {
		const xhigh = { ...base, reasoningEffort: "xhigh" as const };
		expect(chatCompletionsAdapter.body(xhigh).reasoning_effort).toBe("xhigh");
		expect((responsesAdapter.body(xhigh).reasoning as { effort: string }).effort).toBe("xhigh");
		const anthropic = anthropicMessagesAdapter.body({ ...xhigh, maxTokens: 4096 });
		expect((anthropic.thinking as { budget_tokens: number }).budget_tokens).toBeGreaterThanOrEqual(1024);
	});

	it("Anthropic thinking budget 低于 1024 时夹紧到 1024", () => {
		const body = anthropicMessagesAdapter.body({ ...base, reasoningEffort: "minimal", maxTokens: 1500 });
		// minimal 比例只有 0.05（75），但 Anthropic 要求至少 1024
		expect((body.thinking as { budget_tokens: number }).budget_tokens).toBe(1024);
	});

	it("max 档位映射到各协议支持的最高合法值", () => {
		const max = { ...base, reasoningEffort: "max" as const };
		expect(chatCompletionsAdapter.body(max).reasoning_effort).toBe("xhigh");
		expect((responsesAdapter.body(max).reasoning as { effort: string }).effort).toBe("xhigh");
	});
});

describe("Responses 历史 assistant 消息结构", () => {
	const withResponses = (messages: ModelRequest["messages"]): ModelRequest => ({
		...REQUEST,
		api: "responses",
		messages,
	});

	it("文本直接用 output_text part，不再嵌套 message item", () => {
		const body = responsesAdapter.body(
			withResponses([
				{ role: "user", content: "第一问" },
				{ role: "assistant", content: "第一答" },
				{ role: "user", content: "第二问" },
			]),
		);
		const input = body.input as Array<Record<string, unknown>>;

		expect(input[1]).toEqual({
			role: "assistant",
			content: [{ type: "output_text", text: "第一答" }],
		});
	});

	it("文本与工具调用拆成顶层 input item", () => {
		const body = responsesAdapter.body(
			withResponses([
				{
					role: "assistant",
					content: "答",
					toolCalls: [{ id: "call_1", name: "bash", arguments: {}, itemId: "fc_1" }],
				},
			]),
		);
		const input = body.input as Array<Record<string, unknown>>;
		expect(input[0]).toEqual({
			role: "assistant",
			content: [{ type: "output_text", text: "答" }],
		});
		expect(input[1]).toEqual({
			type: "function_call",
			id: "fc_1",
			call_id: "call_1",
			name: "bash",
			arguments: "{}",
		});
	});
});
