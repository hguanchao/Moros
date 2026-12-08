import { afterEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "../src/i18n/index.tsx";
import { displayPath, fileName, firstLine, formatBytes, formatDuration, relativeTime } from "../src/utils/format.ts";

/** 这些函数决定界面上的时间、体积与路径文案，属于「看起来对但容易差一位」的逻辑。 */

afterEach(() => {
	vi.useRealTimers();
});

describe("时长格式化", () => {
	it("毫秒、秒、分秒三档切换", () => {
		expect(formatDuration(undefined)).toBe("");
		expect(formatDuration(0)).toBe("0 ms");
		expect(formatDuration(999)).toBe("999 ms");
		expect(formatDuration(1_000)).toBe("1.0 s");
		expect(formatDuration(59_400)).toBe("59.4 s");
		expect(formatDuration(60_000)).toBe("1m 0s");
		expect(formatDuration(95_000)).toBe("1m 35s");
	});

	it("余数进位到 60 秒时进一分钟，不出现 5m 60s", () => {
		expect(formatDuration(359_600)).toBe("6m 0s");
		expect(formatDuration(119_700)).toBe("2m 0s");
	});
});

describe("体积格式化", () => {
	it("B/KB/MB/GB 按 1024 进位", () => {
		expect(formatBytes(0)).toBe("0 B");
		expect(formatBytes(1_023)).toBe("1023 B");
		expect(formatBytes(1_024)).toBe("1.0 KB");
		expect(formatBytes(1_536)).toBe("1.5 KB");
		expect(formatBytes(1_048_576)).toBe("1.0 MB");
		expect(formatBytes(1_073_741_824)).toBe("1.0 GB");
		expect(formatBytes(2_147_483_648)).toBe("2.0 GB");
	});
});

describe("路径显示", () => {
	it("反斜杠统一成正斜杠，文件名取最后一段", () => {
		expect(displayPath("src\\tui\\index.ts")).toBe("src/tui/index.ts");
		expect(fileName(displayPath("src\\tui\\index.ts"))).toBe("index.ts");
		expect(fileName("src/tui/index.ts")).toBe("index.ts");
		expect(fileName("index.ts")).toBe("index.ts");
	});
});

describe("首行摘要", () => {
	it("压平空白并裁剪到上限", () => {
		expect(firstLine("  hello\n\n  world  ")).toBe("hello world");
		expect(firstLine("abcdef", 4)).toBe("abc…");
		expect(firstLine("abcdef", 10)).toBe("abcdef");
	});

	it("按码位截断，不把 emoji 切成半个代理对", () => {
		const summary = firstLine("😀😀😀😀", 3);
		expect(summary).toBe("😀😀…");
		expect(summary).not.toMatch(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])/);
	});
});

describe("相对时间", () => {
	it("按分、小时、天分段，超过一周显示日期", () => {
		setActiveLocale("zh-CN");
		vi.useFakeTimers();
		vi.setSystemTime(new Date("2026-12-08T12:00:00Z"));

		expect(relativeTime(undefined)).toBe("");
		expect(relativeTime("not-a-date")).toBe("");
		expect(relativeTime("2026-12-08T11:59:30Z")).toBe("刚刚");
		expect(relativeTime("2026-12-08T11:55:00Z")).toBe("5 分钟前");
		expect(relativeTime("2026-12-08T09:00:00Z")).toBe("3 小时前");
		expect(relativeTime("2026-12-06T12:00:00Z")).toBe("2 天前");
		// 超过一周落到日期：具体格式跟随系统区域，只断言不再带「前」
		expect(relativeTime("2026-11-01T12:00:00Z")).not.toContain("前");
	});
});
