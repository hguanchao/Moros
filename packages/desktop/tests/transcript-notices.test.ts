import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { EventRecord } from "@moros/core/events/schema.ts";
import type { RunError } from "../src/store/state.tsx";
import type { LiveState } from "../src/shared/contract.ts";
import { buildTimeline, Transcript } from "../src/components/Transcript.tsx";

vi.mock("../src/components/Markdown.tsx", () => ({
	Markdown: ({ text }: { readonly text: string }) => createElement("div", { className: "prose" }, text),
}));

const input: EventRecord = {
	seq: 1,
	ts: "2026-12-05T00:00:00.000Z",
	corr: "test",
	type: "user.input",
	payload: { text: "hi" },
};
const emptyLive: LiveState = { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} };

function render(props: {
	readonly notices?: readonly { tone: "warn" | "error"; text: string }[];
	readonly runError?: RunError;
}): string {
	return renderToStaticMarkup(
		createElement(Transcript, {
			turns: buildTimeline([input], emptyLive, {}),
			sessionId: "s1",
			planning: false,
			running: false,
			onApprovePlan: () => {},
			onRevisePlan: () => {},
			...props,
		}),
	);
}

describe("对话流末尾的提示摘要", () => {
	it("会话提示在对话流末尾留一行", () => {
		const html = render({
			notices: [
				{ tone: "warn", text: "无法读取指令文件 AGENTS.md" },
				{ tone: "error", text: "发送失败：会话正忙" },
			],
		});
		expect(html).toContain("无法读取指令文件 AGENTS.md");
		expect(html).toContain("发送失败：会话正忙");
	});

	it("非 LLM 运行错误在流内补一行；LLM 来源不重复（已有 error 事件摘要）", () => {
		expect(render({ runError: { text: "模型配置不可用", source: "run", retry: false, switchModel: false } })).toContain(
			"模型配置不可用",
		);
		expect(
			render({ runError: { text: "HTTP 429 rate limit", source: "llm", retry: true, switchModel: true } }),
		).not.toContain("HTTP 429 rate limit");
	});

	it("没有提示时不渲染提示区", () => {
		expect(render({})).not.toContain("chat-notices");
	});
});
