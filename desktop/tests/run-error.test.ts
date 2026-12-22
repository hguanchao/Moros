import { describe, expect, it } from "vitest";

import { classifyRunError, runErrorHeadline } from "../src/shared/run-error.ts";

describe("运行错误分类：状态码优先", () => {
	it("402 额度不足、401/403 鉴权、404 不存在：重试仍可用，并给切换模型", () => {
		for (const status of [402, 401, 403, 404]) {
			expect(classifyRunError({ message: "provider says no", status })).toEqual({
				retry: true,
				switchModel: true,
			});
		}
	});

	it("429 限流与 5xx/408 服务端故障：重试 + 切换模型", () => {
		for (const status of [429, 503, 408]) {
			expect(classifyRunError({ message: "upstream error", status })).toEqual({
				retry: true,
				switchModel: true,
			});
		}
	});

	it("其他 4xx（如 400）：重试仍可用，并给切换模型", () => {
		expect(classifyRunError({ message: "bad payload", status: 400 })).toEqual({
			retry: true,
			switchModel: true,
		});
	});

	it("状态码优先于消息特征", () => {
		// 消息看起来像网络错误，但状态码表明是额度问题。
		expect(classifyRunError({ message: "fetch failed", status: 402 })).toEqual({
			retry: true,
			switchModel: true,
		});
	});
});

describe("运行错误分类：无状态码时按错误类型、再按消息", () => {
	it("上游 error.type 可识别", () => {
		expect(classifyRunError({ message: "failed", errorType: "insufficient_quota" })).toEqual({
			retry: true,
			switchModel: true,
		});
		expect(classifyRunError({ message: "failed", errorType: "context_length_exceeded" })).toEqual({
			retry: true,
			switchModel: true,
		});
		expect(classifyRunError({ message: "failed", errorType: "rate_limit_exceeded" })).toEqual({
			retry: true,
			switchModel: true,
		});
	});

	it("消息特征兜底；未知错误只给重试", () => {
		expect(classifyRunError({ message: "fetch failed" })).toEqual({ retry: true, switchModel: true });
		expect(classifyRunError({ message: "Something unexpected happened" })).toEqual({
			retry: true,
			switchModel: false,
		});
	});
});

describe("错误条一句话标题", () => {
	it("按状态码给出对应文案", () => {
		expect(runErrorHeadline({ message: "x", status: 402 })).toBe("模型服务额度不足，请充值或切换模型");
		expect(runErrorHeadline({ message: "x", status: 401 })).toBe("模型服务鉴权失败，请检查 API Key 或切换模型");
		expect(runErrorHeadline({ message: "x", status: 404 })).toBe("模型或接口不存在，请检查配置或切换模型");
		expect(runErrorHeadline({ message: "x", status: 429 })).toBe("模型服务请求过于频繁，请稍后重试或切换模型");
		expect(runErrorHeadline({ message: "x", status: 503 })).toBe("模型服务暂时不可用，请稍后重试或切换模型");
		expect(runErrorHeadline({ message: "x", status: 400 })).toBe("请求被模型服务拒绝，请检查参数或切换模型");
	});

	it("无状态码时按错误类型与消息归类，未知错误用通用文案", () => {
		expect(runErrorHeadline({ message: "x", errorType: "insufficient_quota" })).toBe(
			"模型服务额度不足，请充值或切换模型",
		);
		expect(runErrorHeadline({ message: "maximum context length is 128000 tokens" })).toBe(
			"请求超出模型上下文上限，请缩短对话或切换模型",
		);
		expect(runErrorHeadline({ message: "Something unexpected happened" })).toBe("模型请求失败，请重试或切换模型");
	});
});
