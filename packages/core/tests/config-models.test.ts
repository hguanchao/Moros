import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

import { normalizeConfigKeys } from "@moros/core/config/keys.ts";
import { ModelSchema, parseConfig } from "@moros/core/config/schema.ts";
import { readSettings, writeSettings } from "@moros/core/config/settings.ts";

describe("辅助模型配置", () => {
	it("接受顶层的 compact_model 与 review_model", () => {
		const { config, skipped } = parseConfig({
			provider: "local",
			model: "main",
			compactModel: "cheap",
			reviewModel: "guard",
		});

		expect(config.compactModel).toBe("cheap");
		expect(config.reviewModel).toBe("guard");
		expect(skipped).toEqual([]);
	});

	it("未配置时审查关闭、压缩复用激活模型", () => {
		const { config } = parseConfig({});

		expect(config.compactModel).toBeUndefined();
		expect(config.reviewModel).toBeUndefined();
	});

	it("snake_case 别名归一为 camelCase", () => {
		expect(normalizeConfigKeys({ compact_model: "a", review_model: "b" })).toEqual({
			compactModel: "a",
			reviewModel: "b",
		});
	});

	it("模型写在 [compaction] 里是旧写法，按未知键剥离", () => {
		const { config, skipped } = parseConfig({ compaction: { model: "x" } });

		expect(skipped).toEqual([{ path: "compaction.model", reason: "Unknown config key (stripped)" }]);
		expect(config.compaction.compactAt).toBe(0.8);
	});
});

describe("外观配置键别名", () => {
	it("font_size、work_step_detail 与 review_timeout_sec 归一为 camelCase", () => {
		expect(
			normalizeConfigKeys({
				limits: { review_timeout_sec: 120 },
				ui: { work_step_detail: "detailed", font_size: 16 },
			}),
		).toEqual({
			limits: { reviewTimeoutSec: 120 },
			ui: { workStepDetail: "detailed", fontSize: 16 },
		});
	});

	it("[ui] 补写的 work_step_detail 读回时生效，不按未知键剥离", () => {
		const { config, skipped } = parseConfig(normalizeConfigKeys({ ui: { work_step_detail: "detailed" } }));

		expect(config.ui.workStepDetail).toBe("detailed");
		expect(skipped).toEqual([]);
	});
});

describe("ui 配置裁剪", () => {
	it("缺省时只保留 5 个 ui 键与 schema 默认值", () => {
		const { config, skipped } = parseConfig({});

		expect(config.ui).toEqual({
			theme: "auto",
			language: "auto",
			notify: "auto",
			fontSize: 14,
			workStepDetail: "standard",
		});
		expect(skipped).toEqual([]);
	});

	it("旧配置中已删除的微调键按未知键剥离", () => {
		const { config, skipped } = parseConfig({
			ui: {
				workStepDetail: "full",
				llmTitle: true,
				collapseTiming: "never",
				collapsedReplies: "none",
				codeWorkspace: false,
				codeThemeLight: "one-light",
				codeThemeDark: "one-dark",
				codeLineNumbers: false,
				codeWrap: true,
				codeFontSize: 14,
			},
		});

		expect(config.ui.workStepDetail).toBe("full");
		expect(Object.keys(config.ui).sort()).toEqual(["fontSize", "language", "notify", "theme", "workStepDetail"]);
		expect(skipped.map((item) => item.path)).toEqual([
			"ui.llmTitle",
			"ui.collapseTiming",
			"ui.collapsedReplies",
			"ui.codeWorkspace",
			"ui.codeThemeLight",
			"ui.codeThemeDark",
			"ui.codeLineNumbers",
			"ui.codeWrap",
			"ui.codeFontSize",
		]);
	});

	it("写补丁后读回生效，不按未知键剥离", async () => {
		const home = await mkdtemp(join(tmpdir(), "moros-ui-settings-"));
		try {
			await writeSettings(home, {
				ui: {
					theme: "dark",
					language: "en",
					notify: "off",
					fontSize: 16,
					workStepDetail: "full",
				},
			});
			const snapshot = await readSettings(home);

			expect(snapshot.config.ui).toEqual({
				theme: "dark",
				language: "en",
				notify: "off",
				fontSize: 16,
				workStepDetail: "full",
			});
			expect(snapshot.skipped).toEqual([]);
		} finally {
			await rm(home, { recursive: true, force: true });
		}
	});
});

describe("模型输入类型与能力", () => {
	it("接受视频、PDF 输入与能力标记", () => {
		const model = ModelSchema.parse({
			id: "vision",
			maxTokens: 8192,
			reasoning: true,
			reasoningEfforts: ["minimal", "high"],
			input: ["text", "image", "video", "pdf"],
			capabilities: ["structured-output", "web-search", "mid-conversation-system"],
		});

		expect(model.input).toEqual(["text", "image", "video", "pdf"]);
		expect(model.capabilities).toEqual(["structured-output", "web-search", "mid-conversation-system"]);
		expect(model.reasoningEfforts).toEqual(["minimal", "high"]);
	});

	it("未配置能力标记时保持缺省", () => {
		const model = ModelSchema.parse({ id: "text-only", maxTokens: 8192, reasoning: false, input: ["text"] });

		expect(model.capabilities).toBeUndefined();
		expect(model.reasoningEfforts).toBeUndefined();
	});

	it("兼容旧版单档位 reasoningEffort 字段", () => {
		const model = ModelSchema.parse({
			id: "legacy",
			maxTokens: 8192,
			reasoning: true,
			reasoningEffort: "high",
			input: ["text"],
		});

		expect(model.reasoningEffort).toBe("high");
	});
});

describe("界面语言配置", () => {
	it("缺省为 auto，并接受三种档位", () => {
		expect(parseConfig({}).config.ui.language).toBe("auto");
		expect(parseConfig({ ui: { language: "en" } }).config.ui.language).toBe("en");
		expect(parseConfig({ ui: { language: "zh-CN" } }).config.ui.language).toBe("zh-CN");
	});

	it("写入后读回生效，不按未知键剥离", async () => {
		const home = await mkdtemp(join(tmpdir(), "moros-language-"));
		try {
			await writeSettings(home, { ui: { language: "en" } });
			const snapshot = await readSettings(home);

			expect(snapshot.config.ui.language).toBe("en");
			expect(snapshot.skipped).toEqual([]);
		} finally {
			await rm(home, { recursive: true, force: true });
		}
	});
});
