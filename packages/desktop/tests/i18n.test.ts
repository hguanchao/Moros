import { describe, expect, it } from "vitest";

import { resolveLocale, setActiveLocale, systemLocale, translate } from "../src/i18n/index.tsx";
import { describeUserError } from "../src/shared/errors.ts";
import { effortText, riskText } from "../src/utils/labels.ts";

describe("界面语言", () => {
	it("auto 跟随系统：中文系统用简中，其余用英文", () => {
		expect(systemLocale("zh-CN")).toBe("zh-CN");
		expect(systemLocale("zh-TW")).toBe("zh-CN");
		expect(systemLocale("en-US")).toBe("en");
		expect(systemLocale("ja-JP")).toBe("en");
	});

	it("显式选择优先于系统语言", () => {
		expect(resolveLocale("zh-CN")).toBe("zh-CN");
		expect(resolveLocale("en")).toBe("en");
	});

	it("英文表缺失时回退原文，并支持占位符替换", () => {
		expect(translate("en", "设置")).toBe("Settings");
		expect(translate("en", "模型与推理强度")).toBe("Model and reasoning effort");
		expect(translate("en", "上一个匹配")).toBe("Previous match");
		expect(translate("en", "下一个匹配")).toBe("Next match");
		expect(translate("en", "已选 {count} 项", { count: 3 })).toBe("3 selected");
		expect(translate("en", "未收录的文案")).toBe("未收录的文案");
		expect(translate("zh-CN", "设置")).toBe("设置");
	});

	it("工具函数标签跟随当前语言", () => {
		setActiveLocale("en");
		expect(effortText("off")).toBe("Reasoning off");
		expect(riskText("high")).toBe("High risk");
		setActiveLocale("zh-CN");
		expect(effortText("off")).toBe("推理关闭");
	});
});

describe("错误文案语言", () => {
	it("英文界面翻译错误码，其余保留原文", () => {
		expect(describeUserError({ code: "trust-required", message: "x" }, "en")).toBe(
			"This workspace is not trusted yet. Trust it before continuing.",
		);
		expect(describeUserError(new Error("Session is busy"), "en")).toBe("Session is busy");
	});

	it("中文界面仍把已知技术错误翻译成中文", () => {
		expect(describeUserError(new Error("Session is busy"))).toBe("会话正忙，请稍后重试");
	});
});
