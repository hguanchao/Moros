import { describe, expect, it } from "vitest";

import type { ModelMetadata } from "@moros/core/config/model-catalog/fill.ts";
import type { ProviderView } from "@moros/core/config/settings.ts";

import {
	MODEL_INPUT_VALUES,
	currentModelRow,
	emptyForm,
	emptyModel,
	ensureCapabilities,
	ensureInputTypes,
	formFromProvider,
	formatCompactCount,
	isHttpUrl,
	mergeDiscoveredModel,
} from "../src/views/settings/providers-model.ts";

function providerView(overrides: Partial<ProviderView> = {}): ProviderView {
	return {
		name: "demo",
		api: "anthropic-messages",
		baseUrl: "https://api.demo.test",
		timeoutMs: 60_000,
		apiKey: { display: "***", source: "env" },
		models: [],
		...overrides,
	};
}

describe("供应商表单：上下文窗口显示", () => {
	it("按百万/千分组压缩，非法与空值给占位符", () => {
		expect(formatCompactCount("1048576")).toBe("1.0M");
		expect(formatCompactCount("1500000")).toBe("1.5M");
		expect(formatCompactCount("1200000")).toBe("1.2M");
		expect(formatCompactCount("131072")).toBe("131K");
		expect(formatCompactCount("200000")).toBe("200K");
		expect(formatCompactCount("512")).toBe("512");
		expect(formatCompactCount("")).toBe("—");
		expect(formatCompactCount("   ")).toBe("—");
		expect(formatCompactCount("abc")).toBe("—");
		expect(formatCompactCount("0")).toBe("—");
		expect(formatCompactCount("-1")).toBe("—");
	});
});

describe("供应商表单：输入类型与能力过滤", () => {
	it("文本恒在首位，未知取值被丢弃", () => {
		expect(ensureInputTypes(["text", "image"])).toEqual(["text", "image"]);
		expect(ensureInputTypes(["image"])).toEqual(["text", "image"]);
		expect(ensureInputTypes(["image", "audio", "text"])).toEqual(["text", "image"]);
		expect(ensureInputTypes([])).toEqual(["text"]);
		// 顺序跟随固定枚举，不跟随入参顺序
		expect(ensureInputTypes(["pdf", "video"])).toEqual(["text", "video", "pdf"]);
	});

	it("能力按固定顺序返回并过滤未知值", () => {
		expect(ensureCapabilities(["web-search", "structured-output"])).toEqual(["structured-output", "web-search"]);
		expect(ensureCapabilities(["unknown"])).toEqual([]);
	});
});

describe("供应商表单：默认值", () => {
	it("新建供应商只带可用的默认值", () => {
		expect(emptyForm()).toMatchObject({ api: "anthropic-messages", timeoutMs: "120000", models: [] });
		expect(emptyModel()).toMatchObject({ maxTokens: "8192", input: ["text"], reasoningEfforts: [] });
	});

	it("只接受 http/https 地址", () => {
		expect(isHttpUrl("https://api.demo.test")).toBe(true);
		expect(isHttpUrl("http://127.0.0.1:8080")).toBe(true);
		expect(isHttpUrl("ftp://api.demo.test")).toBe(false);
		expect(isHttpUrl("api.demo.test")).toBe(false);
	});
});

describe("供应商表单：从 ProviderView 回填", () => {
	it("数字转字符串、密钥留空，推理档位回落到全局设置", () => {
		const form = formFromProvider(
			providerView({
				models: [
					{
						id: "m1",
						name: "Model One",
						maxTokens: 8192,
						contextWindow: 200_000,
						reasoning: true,
						input: ["text"],
					},
				],
			}),
			"high",
		);
		expect(form.originalName).toBe("demo");
		expect(form.apiKey).toBe("");
		expect(form.timeoutMs).toBe("60000");
		expect(form.models[0]).toMatchObject({
			id: "m1",
			maxTokens: "8192",
			contextWindow: "200000",
			reasoningEfforts: ["high"],
		});
	});

	it("推理关闭时档位为空；全局档位为 off 时回落到 medium", () => {
		const offForm = formFromProvider(
			providerView({
				models: [{ id: "a", maxTokens: 1024, reasoning: false, input: ["text"] }],
			}),
			"high",
		);
		expect(offForm.models[0]?.reasoningEfforts).toEqual([]);
		// 缺省 contextWindow 不写进表单，避免保存时空串被解析成 0
		expect(offForm.models[0]?.contextWindow).toBe("");

		const fallbackForm = formFromProvider(
			providerView({ models: [{ id: "b", maxTokens: 1024, reasoning: true, input: ["text"] }] }),
			"off",
		);
		expect(fallbackForm.models[0]?.reasoningEfforts).toEqual(["medium"]);
	});

	it("显式档位优先于全局默认，旧版单档位字段仍可回填", () => {
		const form = formFromProvider(
			providerView({
				models: [
					{ id: "c", maxTokens: 1024, reasoning: true, reasoningEfforts: ["low"], input: ["text"] },
					{ id: "d", maxTokens: 1024, reasoning: true, reasoningEffort: "off", input: ["text"] },
				],
			}),
			"high",
		);
		expect(form.models[0]?.reasoningEfforts).toEqual(["low"]);
		// 旧字段是 off：过滤掉，不留下非法档位
		expect(form.models[1]?.reasoningEfforts).toEqual([]);
	});
});

describe("模型发现：上游与快照合并", () => {
	it("上游字段优先，缺失项由快照补全", () => {
		const merged = mergeDiscoveredModel({ id: " gpt-x ", input: ["text", "image"] }, {
			name: "GPT X",
			contextWindow: 128_000,
			maxTokens: 4096,
			reasoningEfforts: ["low", "high"],
			input: ["text"],
		} as ModelMetadata);
		expect(merged).toEqual({
			id: "gpt-x",
			name: "GPT X",
			contextWindow: 128_000,
			maxTokens: 4096,
			reasoning: true,
			reasoningEfforts: ["low", "high"],
			input: ["text", "image"],
		});
	});

	it("没有快照时保留上游原样，不补出空字段", () => {
		const merged = mergeDiscoveredModel({ id: "bare" }, null);
		expect(merged).toEqual({ id: "bare", name: "", reasoning: false, reasoningEfforts: [], input: ["text"] });
		expect("contextWindow" in merged).toBe(false);
		expect("maxTokens" in merged).toBe(false);
	});
});

describe("模型发现：当前列表补行", () => {
	it("裁剪空白、解析数字，非法数字视为缺省", () => {
		const row = currentModelRow({
			id: " m1 ",
			name: " Model ",
			maxTokens: "8192",
			contextWindow: "not-a-number",
			input: ["image"],
			capabilities: [],
			reasoningEfforts: ["high"],
		});
		expect(row).toMatchObject({
			id: "m1",
			name: "Model",
			maxTokens: 8192,
			reasoning: true,
			reasoningEfforts: ["high"],
			input: ["text", "image"],
			added: true,
			fromUpstream: false,
		});
		expect("contextWindow" in row).toBe(false);
	});

	it("没有推理档位时不标记推理支持", () => {
		const row = currentModelRow({
			id: "plain",
			name: "",
			maxTokens: "",
			contextWindow: "",
			input: ["text"],
			capabilities: [],
			reasoningEfforts: [],
		});
		expect(row.reasoning).toBe(false);
		expect(MODEL_INPUT_VALUES).toContain("text");
	});
});
