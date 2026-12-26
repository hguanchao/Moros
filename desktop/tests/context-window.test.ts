import { describe, expect, it } from "vitest";
import type { ModelCatalog } from "@moros/core/core.ts";

import { contextPercent, contextTone, formatTokenCount, resolveContextWindow } from "../src/utils/context-window.ts";

const catalog = {
	providers: [
		{
			name: "mock",
			models: [
				{ id: "with-window", contextWindow: 128_000 },
				{ id: "without-window" },
				{ id: "zero-window", contextWindow: 0 },
				{ id: "negative-window", contextWindow: -10 },
				{ id: "nan-window", contextWindow: Number.NaN },
			],
		},
	],
} as unknown as ModelCatalog;

describe("resolveContextWindow", () => {
	it("命中 provider 与 model 时返回模型上下文窗口", () => {
		expect(resolveContextWindow(catalog, { provider: "mock", model: "with-window" })).toBe(128_000);
	});

	it("model 缺省、provider/model 未命中或目录缺失时返回 undefined", () => {
		expect(resolveContextWindow(catalog, undefined)).toBeUndefined();
		expect(resolveContextWindow(undefined, { provider: "mock", model: "with-window" })).toBeUndefined();
		expect(resolveContextWindow(catalog, { provider: "other", model: "with-window" })).toBeUndefined();
		expect(resolveContextWindow(catalog, { provider: "mock", model: "missing" })).toBeUndefined();
	});

	it("contextWindow 缺省、0、负数或非有限数视为无窗口上限", () => {
		expect(resolveContextWindow(catalog, { provider: "mock", model: "without-window" })).toBeUndefined();
		expect(resolveContextWindow(catalog, { provider: "mock", model: "zero-window" })).toBeUndefined();
		expect(resolveContextWindow(catalog, { provider: "mock", model: "negative-window" })).toBeUndefined();
		expect(resolveContextWindow(catalog, { provider: "mock", model: "nan-window" })).toBeUndefined();
	});
});

describe("contextPercent", () => {
	it("四舍五入到整数百分比", () => {
		expect(contextPercent(32_000, 128_000)).toBe(25);
		expect(contextPercent(960, 128_000)).toBe(1);
		expect(contextPercent(500, 128_000)).toBe(0);
		expect(contextPercent(1_216, 128_000)).toBe(1);
	});

	it("超过窗口夹紧到 100，负数与非法值夹紧到 0", () => {
		expect(contextPercent(200_000, 128_000)).toBe(100);
		expect(contextPercent(-5, 128_000)).toBe(0);
		expect(contextPercent(Number.NaN, 128_000)).toBe(0);
	});

	it("无窗口上限返回 undefined", () => {
		expect(contextPercent(32_000, undefined)).toBeUndefined();
	});
});

describe("contextTone", () => {
	it("在 80% 与 95% 阈值切换色阶", () => {
		expect(contextTone(0)).toBe("brand");
		expect(contextTone(79)).toBe("brand");
		expect(contextTone(80)).toBe("warn");
		expect(contextTone(94)).toBe("warn");
		expect(contextTone(95)).toBe("danger");
		expect(contextTone(100)).toBe("danger");
	});
});

describe("formatTokenCount", () => {
	it("固定千分位并对负数/非法值兜底", () => {
		expect(formatTokenCount(0)).toBe("0");
		expect(formatTokenCount(128_000)).toBe("128,000");
		expect(formatTokenCount(1_234_567)).toBe("1,234,567");
		expect(formatTokenCount(-3)).toBe("0");
		expect(formatTokenCount(Number.NaN)).toBe("0");
	});
});
