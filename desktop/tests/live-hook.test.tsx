// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import type { JSX } from "react";
import { afterEach, describe, expect, it } from "vitest";

import type { PushMessage } from "../src/shared/contract.ts";
import { routeLivePush, useLiveText } from "../src/store/live.ts";

/**
 * 验证 useLiveText 的订阅接线：流式增量要能推动订阅组件更新，
 * 且没有订阅该会话的组件不应跟着重渲染（这正是把正文移出全局 state 的目的）。
 */

// vitest 未开 globals，RTL 的自动清理不会注册，这里手动卸载避免用例间 DOM 累积
afterEach(cleanup);

let otherRenders = 0;
function Other(): null {
	otherRenders += 1;
	return null;
}

function Probe({ sessionId }: { readonly sessionId: string }): JSX.Element {
	const live = useLiveText(sessionId);
	return <div data-testid="text">{live.text}</div>;
}

function push(message: unknown): void {
	act(() => {
		routeLivePush(message as PushMessage);
	});
}

describe("useLiveText 订阅", () => {
	it("流式增量推动订阅组件更新，未订阅的组件不重渲染", () => {
		otherRenders = 0;
		render(
			<>
				<Probe sessionId="s1" />
				<Other />
			</>,
		);
		expect(screen.getByTestId("text").textContent).toBe("");
		const rendersAfterMount = otherRenders;

		push({ type: "stream", sessionId: "s1", runId: "r", kind: "text", delta: "你" });
		push({ type: "stream", sessionId: "s1", runId: "r", kind: "text", delta: "好" });

		expect(screen.getByTestId("text").textContent).toBe("你好");
		expect(otherRenders).toBe(rendersAfterMount);
	});

	it("别的会话的增量不会影响当前订阅", () => {
		render(<Probe sessionId="s2" />);
		push({ type: "stream", sessionId: "s3", runId: "r", kind: "text", delta: "别的会话" });
		expect(screen.getByTestId("text").textContent).toBe("");
	});

	it("切换会话时换订阅，显示目标会话的正文", () => {
		const { rerender } = render(<Probe sessionId="s4" />);
		push({ type: "stream", sessionId: "s5", runId: "r", kind: "text", delta: "会话五" });

		rerender(<Probe sessionId="s5" />);
		expect(screen.getByTestId("text").textContent).toBe("会话五");

		rerender(<Probe sessionId="s4" />);
		expect(screen.getByTestId("text").textContent).toBe("");
	});

	it("回合结束时清空显示", () => {
		render(<Probe sessionId="s6" />);
		push({ type: "stream", sessionId: "s6", runId: "r", kind: "text", delta: "生成中" });
		expect(screen.getByTestId("text").textContent).toBe("生成中");

		push({ type: "run", sessionId: "s6", runId: "r", state: "idle" });
		expect(screen.getByTestId("text").textContent).toBe("");
	});
});
