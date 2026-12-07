import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { NoticeBar } from "../src/components/NoticeBar.tsx";

const noop = (): void => undefined;

function render(
	error:
		| {
				text: string;
				source: "llm" | "run";
				status?: number;
				type?: string;
				retry: boolean;
				switchModel: boolean;
		  }
		| undefined,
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
	it("按状态码给出一句话标题，原文作为次要详情", () => {
		const html = render({
			text: "HTTP 429 rate limit exceeded",
			source: "llm",
			status: 429,
			retry: true,
			switchModel: true,
		});
		expect(html).toContain("模型服务请求过于频繁，请稍后重试或切换模型");
		expect(html).toContain("HTTP 429 rate limit exceeded");
		expect(html).toContain("重试");
		expect(html).toContain("切换模型");
		expect(html).toContain("详情");
	});

	it("标题后接上游错误消息，错误类型只进详情弹窗", () => {
		const html = render({
			text: "HappyCoding: Insufficient credits. Add more using https://example.ai",
			source: "llm",
			status: 402,
			type: "insufficient_quota",
			retry: false,
			switchModel: true,
		});
		expect(html).toContain("模型服务额度不足，请充值或切换模型");
		expect(html).toContain("：HappyCoding: Insufficient credits. Add more using https://example.ai");
		// 错误类型不在消息条上展示，只在详情弹窗里。
		expect(html).not.toContain("insufficient_quota");
		expect(html).toContain("切换模型");
		expect(html).not.toContain(">重试<");
	});

	it("运行类错误标题就是可行动消息，没有重复详情", () => {
		const html = render({
			text: "模型缺失，请检查配置",
			source: "run",
			retry: false,
			switchModel: false,
		});
		expect(html).toContain("模型缺失，请检查配置");
		expect(html.match(/模型缺失，请检查配置/g)).toHaveLength(1);
		expect(html).not.toContain(">重试<");
		expect(html).not.toContain("切换模型");
		expect(html).toContain("详情");
		expect(html).toContain("关闭错误提示");
	});

	it("无错误也无警告时不渲染", () => {
		expect(render(undefined)).toBe("");
	});
});
