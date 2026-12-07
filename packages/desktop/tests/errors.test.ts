import { describe, expect, it } from "vitest";

import { describeUserError } from "../src/shared/errors.ts";

describe("用户可见错误文案", () => {
	it("模型/供应商错误保留原文", () => {
		const raw = "星驰API: function_call_output requires item_reference (HTTP 400, invalid_request_error)";
		expect(describeUserError(raw)).toBe(raw);
	});

	it("额度不足的供应商错误保留原文，不套「操作失败」前缀", () => {
		const raw =
			'HappyCoding: Insufficient credits. Add more using https://example.ai ({"limit_source":"openrouter_credits"}) (out of its allowance: not asked again before 16:00)';
		expect(describeUserError(raw)).toBe(raw);
	});

	it("常见技术错误翻译成可行动的中文", () => {
		expect(describeUserError("Session is busy")).toBe("会话正忙，请稍后重试");
		expect(describeUserError("A turn is already running")).toBe("当前回合仍在运行，请等待完成后再试");
		expect(describeUserError("The review produced no report")).toBe("审查没有产出报告");
	});

	it("中文原文不再二次包装", () => {
		expect(describeUserError("项目有未提交的改动")).toBe("项目有未提交的改动");
	});

	it("系统错误码翻译成中文", () => {
		const error = Object.assign(new Error("spawn failed"), { code: "ENOENT" });
		expect(describeUserError(error)).toBe("目标文件或目录不存在");
	});

	it("未知英文兜底为操作失败", () => {
		expect(describeUserError("unexpected internal state")).toBe("操作失败：unexpected internal state");
	});
});
