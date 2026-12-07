import { describe, expect, it } from "vitest";

import { chatCompletionsAdapter } from "@moros/core/llm/adapter/chat-completions.ts";
import { HttpTransport } from "@moros/core/llm/http.ts";
import type { ModelRequest } from "@moros/core/llm/types.ts";

const REQUEST: ModelRequest = {
	provider: "test",
	model: "test-model",
	api: "chat-completions",
	baseUrl: "https://test.invalid/v1",
	apiKey: "test",
	maxTokens: 100,
	messages: [],
};

function transportReturning(body: string, status: number): HttpTransport {
	return new HttpTransport({
		fetch: async () => new Response(body, { status, headers: { "content-type": "application/json" } }),
	});
}

describe("上游错误响应解析", () => {
	it("保留 HTTP 状态码、error.type 与 error.message", async () => {
		const transport = transportReturning(
			JSON.stringify({ error: { message: "Insufficient credits", type: "insufficient_quota" } }),
			402,
		);
		await expect(
			transport.withResponse(REQUEST, chatCompletionsAdapter, undefined, async () => "unused"),
		).rejects.toMatchObject({
			status: 402,
			errorType: "insufficient_quota",
			message: "Insufficient credits",
		});
	});

	it("error.type 缺失时退回 error.code", async () => {
		const transport = transportReturning(
			JSON.stringify({ error: { message: "Slow down", code: "rate_limit_exceeded" } }),
			429,
		);
		await expect(
			transport.withResponse(REQUEST, chatCompletionsAdapter, undefined, async () => "unused"),
		).rejects.toMatchObject({ status: 429, errorType: "rate_limit_exceeded" });
	});

	it("非 JSON 响应只保留字节数，不产生错误类型", async () => {
		const transport = transportReturning("gateway failure", 502);
		await expect(
			transport.withResponse(REQUEST, chatCompletionsAdapter, undefined, async () => "unused"),
		).rejects.toMatchObject({ status: 502, message: "Provider request failed (15 bytes)" });
	});
});
