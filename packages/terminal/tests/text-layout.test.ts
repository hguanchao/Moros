import { describe, expect, it } from "vitest";

import { fit, fitLine, clip } from "../src/tui/kit/fit.ts";
import { displayWidth, truncateToWidth, wrapText, wrapWords } from "../src/tui/term/text.ts";

/**
 * 终端排版的基础不变量：一行的显示宽度必须等于它占的列数，否则父容器按坐标拼接时会错位。
 * 这些用例覆盖宽字符、组合字符、emoji 与 ANSI 序列——正是最容易算错的地方。
 */

describe("显示宽度", () => {
	it("ASCII 与全角字符按列计算", () => {
		expect(displayWidth("abc")).toBe(3);
		expect(displayWidth("中文")).toBe(4);
		expect(displayWidth("ａｂ")).toBe(4);
		expect(displayWidth("")).toBe(0);
	});

	it("组合字符与变体选择符不额外占列", () => {
		// e + 组合重音符是一个字素，占一列
		expect(displayWidth("e\u0301")).toBe(1);
		// 带 emoji 呈现选择符的爱心占两列
		expect(displayWidth("\u2764\uFE0F")).toBe(2);
	});

	it("emoji 序列整体按两列算", () => {
		expect(displayWidth("😀")).toBe(2);
		// 国旗是两个区域指示符组成的字素
		expect(displayWidth("🇨🇳")).toBe(2);
		// ZWJ 家庭序列不能被拆成三个人物
		expect(displayWidth("👨‍👩‍👧")).toBe(2);
	});
});

describe("按宽度截断", () => {
	it("不切断宽字符，结果可能略窄于上限", () => {
		expect(truncateToWidth("abcdef", 3)).toBe("abc");
		expect(truncateToWidth("中文", 3)).toBe("中");
		expect(truncateToWidth("中文", 4)).toBe("中文");
		expect(truncateToWidth("😀😀", 3)).toBe("😀");
		expect(truncateToWidth("abc", 0)).toBe("");
	});

	it("不拆散组合序列", () => {
		expect(truncateToWidth("e\u0301e\u0301", 1)).toBe("e\u0301");
	});
});

describe("按宽度折行", () => {
	it("ASCII 逐字符折行，换行符是硬断行", () => {
		expect(wrapText("abcdefg", 5)).toEqual(["abcde", "fg"]);
		expect(wrapText("a\nb", 5)).toEqual(["a", "b"]);
		expect(wrapText("", 5)).toEqual([""]);
		expect(wrapText("abc", 0)).toEqual([""]);
	});

	it("中文按列折行，不会把宽字符切成半个", () => {
		expect(wrapText("中文中文", 4)).toEqual(["中文", "中文"]);
		expect(wrapText("中文", 3)).toEqual(["中", "文"]);
	});

	it("每一行的显示宽度不超过上限（除非单个字素本身更宽）", () => {
		for (const limit of [4, 7, 10]) {
			for (const line of wrapText("中文 mixed 内容 with spaces 😀 emoji", limit)) {
				expect(displayWidth(line)).toBeLessThanOrEqual(limit);
			}
		}
	});

	it("按词折行优先在空格处断开，长词退回逐字符", () => {
		expect(wrapWords("hello world", 8)).toEqual(["hello", "world"]);
		expect(wrapWords("abcdefghij", 4)).toEqual(["abcd", "efgh", "ij"]);
		// 词边界被保留：拼回空格后与原文一致
		expect(wrapWords("a b c d", 3).join(" ")).toBe("a b c d");
	});
});

describe("行宽归一", () => {
	it("补白到指定列宽，保留原有内容", () => {
		expect(fitLine("ab", 4)).toBe("ab  ");
		expect(fitLine("中文", 4)).toBe("中文");
		expect(fitLine("", 3)).toBe("   ");
	});

	it("溢出时裁掉，且裁掉的部分不留转义序列", () => {
		const colored = "\u001b[31mabcdef\u001b[0m";
		const clipped = clip(colored, 3);
		expect(clipped).toBe("abc");
		expect(clipped).not.toContain("\u001b");
	});

	it("未溢出时原样保留颜色", () => {
		const colored = "\u001b[31mab\u001b[0m";
		expect(clip(colored, 5)).toBe(colored);
	});

	it("整块补齐行数与列宽，多余的裁掉", () => {
		const lines = fit(["a", "bb"], 3, 3);
		expect(lines).toEqual(["a  ", "bb ", "   "]);
		expect(fit(["a", "b", "c"], 2, 2)).toEqual(["a ", "b "]);
		expect(fit(["a"], 2, 0)).toEqual([]);
	});

	it("负宽度与负高度按零处理", () => {
		expect(fit(["abc"], -1, 1)).toEqual([""]);
		expect(fit([], 2, -1)).toEqual([]);
		expect(fitLine("abc", -1)).toBe("");
	});
});
