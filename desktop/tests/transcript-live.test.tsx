// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { Transcript } from "../src/components/Transcript.tsx";

afterEach(cleanup);

/** 流式块走 Markdown + DOMPurify 渲染，这条用例覆盖「正文最终出现在对话流里」这一段。 */
describe("对话流渲染实时正文", () => {
	it("live 块按 Markdown 渲染，代码与强调都能出来", () => {
		const { container } = render(
			<Transcript
				turns={[
					{
						key: "turn-1",
						inputSeq: 1,
						prompt: "解释一下",
						images: 0,
						blocks: [{ kind: "live", text: "**加粗**与 `code` 都渲染", reasoning: "" }],
					},
				]}
				sessionId="session-1"
				planning={false}
				running
				onApproveSpec={() => undefined}
				onReviseSpec={() => undefined}
			/>,
		);

		expect(container.textContent).toContain("加粗");
		expect(container.querySelector("strong")?.textContent).toBe("加粗");
		expect(container.querySelector("code")?.textContent).toBe("code");
	});

	it("空对话显示空态而不是崩溃", () => {
		const { container } = render(
			<Transcript
				turns={[]}
				sessionId="session-1"
				planning={false}
				running={false}
				onApproveSpec={() => undefined}
				onReviseSpec={() => undefined}
			/>,
		);
		expect(container.querySelector(".chat-empty")).not.toBeNull();
	});
});
