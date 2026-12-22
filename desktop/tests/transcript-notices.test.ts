import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { EventRecord } from "@moros/core/events/schema.ts";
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

function render(props: { readonly notices?: readonly { tone: "warn" | "error"; text: string }[] }): string {
	return renderToStaticMarkup(
		createElement(Transcript, {
			turns: buildTimeline([input], emptyLive, {}),
			sessionId: "s1",
			planning: false,
			running: false,
			onApproveSpec: () => {},
			onReviseSpec: () => {},
			...props,
		}),
	);
}

describe("对话流末尾的警告留档", () => {
	it("过程性警告在对话流末尾留一行（错误由输入框上方的消息条承担，不会传到这里）", () => {
		const html = render({ notices: [{ tone: "warn", text: "无法读取指令文件 AGENTS.md" }] });
		expect(html).toContain("无法读取指令文件 AGENTS.md");
	});

	it("没有提示时不渲染提示区", () => {
		expect(render({})).not.toContain("chat-notices");
	});
});
