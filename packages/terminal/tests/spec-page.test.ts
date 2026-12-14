import { describe, expect, it } from "vitest";

import type { TranscriptSpec } from "../src/tui/app/transcript/index.ts";
import { specActionLines, specReviewLines } from "../src/tui/app/page/spec.ts";

function spec(stage: TranscriptSpec["stage"], text: string): TranscriptSpec {
	return { kind: "spec", stage, text };
}

/** 页面行带 ANSI 颜色（逐字符上色），断言前统一剥掉。 */
function plain(lines: readonly string[]): string {
	// eslint-disable-next-line no-control-regex
	return lines.join("\n").replaceAll(/\u001b\[[0-9;]*m/g, "");
}

describe("规格审批页", () => {
	it("标题标注当前阶段，正文按 Markdown 排版", () => {
		const text = plain(specReviewLines(spec("design", "# 登录方案\n\n- 使用 JWT"), 80));
		expect(text).toContain("Design");
		expect(text).toContain("登录方案");
	});

	it("requirements/design 阶段动作条是「批准并继续」", () => {
		const line = plain(specActionLines(80, "requirements"));
		expect(line).toContain("approve & continue");
		expect(line).toContain("leave spec");
	});

	it("tasks 阶段动作条是「批准并实施」", () => {
		const line = plain(specActionLines(80, "tasks"));
		expect(line).toContain("approve & implement");
		expect(line).toContain("leave spec");
	});

	it("窄屏退到短标签时仍保留四个按键", () => {
		// 短标签动作条宽 39 列：45 列放得下，完整标签（约 79 列）放不下
		const line = plain(specActionLines(45, "design"));
		expect(line).toContain("a approve");
		expect(line).toContain("r revise");
		expect(line).toContain("q leave");
		expect(line).toContain("Esc close");
	});
});
