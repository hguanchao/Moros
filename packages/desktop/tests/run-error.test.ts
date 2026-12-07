import { describe, expect, it } from "vitest";

import { classifyRunError } from "../src/shared/run-error.ts";

describe("运行错误动作分类", () => {
	it("429 / 5xx / 网络错误：可重试，也可切换模型", () => {
		for (const message of [
			"HTTP 429 rate limit exceeded",
			"HTTP 503 service unavailable",
			"fetch failed",
			"socket hang up",
			"ECONNRESET",
		]) {
			expect(classifyRunError(message)).toEqual({ retry: true, switchModel: true });
		}
	});

	it("配额 / 上下文超限 / 鉴权：重试无意义，只给切换模型", () => {
		for (const message of [
			"insufficient_quota: You exceeded your current quota",
			"maximum context length is 128000 tokens",
			"invalid_api_key",
			"permission denied",
		]) {
			expect(classifyRunError(message)).toEqual({ retry: false, switchModel: true });
		}
	});

	it("未知错误：只给重试，不展示误导性的切模型入口", () => {
		expect(classifyRunError("Something unexpected happened")).toEqual({ retry: true, switchModel: false });
	});
});
