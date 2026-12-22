// @vitest-environment jsdom
import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Markdown } from "../src/components/Markdown.tsx";

describe("Markdown 渲染", () => {
	it("识别紧贴中文的粗体标记", () => {
		const { container } = render(<Markdown text="一套**工具（Tools）**可以用" />);
		expect(container.querySelector("strong")?.textContent).toBe("工具（Tools）");
	});

	it("识别紧贴中文的双下划线粗体", () => {
		const { container } = render(<Markdown text="一套__工具__可以用" />);
		expect(container.querySelector("strong")?.textContent).toBe("工具");
	});

	it("保留 GFM 任务列表复选框", () => {
		const { container } = render(<Markdown text="- [x] 已完成" />);
		expect(container.querySelector('input[type="checkbox"]')).not.toBeNull();
	});

	it("代码块中的星号不当作粗体", () => {
		const { container } = render(<Markdown text={"```\na**b**c\n```"} />);
		expect(container.querySelector("strong")).toBeNull();
		expect(container.querySelector("code")?.textContent).toContain("a**b**c");
	});

	it("代码块带语言标签和复制按钮", () => {
		const { container } = render(<Markdown text={"```ts\nconst a = 1;\n```"} />);
		expect(container.querySelector(".code-block-lang")?.textContent).toBe("ts");
		expect(container.querySelector("[data-copy-code]")).not.toBeNull();
	});

	it("原始 HTML 当作文本显示", () => {
		const { container } = render(<Markdown text="<script>alert(1)</script>" />);
		expect(container.querySelector("script")).toBeNull();
		expect(container.textContent).toContain("<script>");
	});
});
