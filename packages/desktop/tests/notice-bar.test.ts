import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { NoticeBar } from "../src/components/NoticeBar.tsx";

const noop = (): void => undefined;

function render(
	error: { text: string; source: "llm" | "run"; retry: boolean; switchModel: boolean } | undefined,
): string {
	return renderToStaticMarkup(
		createElement(NoticeBar, {
			error,
			notices: [],
			onRetry: noop,
			onSwitchModel: noop,
			onDismissError: noop,
		}),
	);
}

describe("输入框上方错误条", () => {
	it("瞬时错误：同时显示重试与切换模型", () => {
		const html = render({ text: "HTTP 429 rate limit exceeded", source: "llm", retry: true, switchModel: true });
		expect(html).toContain("HTTP 429 rate limit exceeded");
		expect(html).toContain("重试");
		expect(html).toContain("切换模型");
	});

	it("模型绑定错误：只显示切换模型", () => {
		const html = render({ text: "insufficient_quota", source: "llm", retry: false, switchModel: true });
		expect(html).toContain("切换模型");
		expect(html).not.toContain(">重试<");
	});

	it("无可行动作：只显示文本与关闭入口", () => {
		const html = render({
			text: "model missing/model is not available",
			source: "run",
			retry: false,
			switchModel: false,
		});
		expect(html).toContain("model missing/model is not available");
		expect(html).not.toContain(">重试<");
		expect(html).not.toContain("切换模型");
		expect(html).toContain("关闭错误提示");
	});

	it("无错误也无警告时不渲染", () => {
		expect(render(undefined)).toBe("");
	});
});
