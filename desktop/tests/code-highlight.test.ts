import { describe, expect, it } from "vitest";

import { highlightLinesToHtml, languageForPath } from "../src/utils/code-highlight.ts";

describe("代码预览语法高亮", () => {
	it("按扩展名识别常见语言，未知扩展名不高亮", () => {
		expect(languageForPath("package.json")).toBe("json");
		expect(languageForPath("src/App.tsx")).toBe("typescript");
		expect(languageForPath("styles/app.css")).toBe("css");
		expect(languageForPath("frontend/index.html")).toBe("xml");
		expect(languageForPath("README.md")).toBe("markdown");
		expect(languageForPath("notes.unknown")).toBeUndefined();
	});

	it("JSON 输出 hljs 属性与字符串 class，并保持原有行数", () => {
		const lines = highlightLinesToHtml('{\n  "name": "moros"\n}', "json");
		expect(lines).toHaveLength(3);
		expect(lines[1]).toContain("hljs-attr");
		expect(lines[1]).toContain("hljs-string");
		expect(lines[1]).toContain("moros");
	});

	it("HTML 内嵌 script 跨行高亮，不在每一行重置词法上下文", () => {
		const lines = highlightLinesToHtml("<script>\n  const value = 1;\n  // note\n</script>", "xml");
		expect(lines[0]).toContain("hljs-tag");
		expect(lines[1]).toContain("hljs-keyword");
		expect(lines[1]).toContain("hljs-number");
		expect(lines[2]).toContain("hljs-comment");
		expect(lines[3]).toContain("hljs-tag");
	});

	it("未识别语言按纯文本转义", () => {
		const lines = highlightLinesToHtml("<tag>\n& text", undefined);
		expect(lines).toEqual(["&lt;tag&gt;", "&amp; text"]);
	});
});
