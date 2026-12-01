import { describe, expect, it } from "vitest";

import { anthropicMessagesAdapter } from "@moros/core/llm/adapter/anthropic-messages.ts";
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
