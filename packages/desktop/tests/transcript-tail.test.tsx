// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { Transcript } from "../src/components/Transcript.tsx";

afterEach(cleanup);

const baseProps = {
	sessionId: "session-1",
	planning: false,
	running: false,
	onApproveSpec: () => undefined,
	onReviseSpec: () => undefined,
};

describe("对话流尾部留白", () => {
	it("最后一轮还没有助手内容时补留白，避免消息操作按钮被底部渐隐吃掉", () => {
		const { container } = render(
			<Transcript
				{...baseProps}
				turns={[{ key: "turn-1", inputSeq: 1, prompt: "你能用什么工具吗", images: 0, blocks: [] }]}
			/>,
		);
		expect(container.querySelector(".transcript-tail-spacer")).not.toBeNull();
		expect(container.querySelector(".turn.is-unanswered")).not.toBeNull();
	});

	it("最后一轮有助手内容时不补留白", () => {
		const { container } = render(
			<Transcript
				{...baseProps}
				turns={[
					{
						key: "turn-1",
						inputSeq: 1,
						prompt: "你能用什么工具吗",
						images: 0,
						blocks: [{ kind: "assistant", text: "可以。", seq: 2, ts: "2026-12-08T09:53:30.000Z" }],
					},
				]}
			/>,
		);
		expect(container.querySelector(".transcript-tail-spacer")).toBeNull();
		expect(container.querySelector(".turn.is-unanswered")).toBeNull();
	});
});
