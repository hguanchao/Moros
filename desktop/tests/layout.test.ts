import { describe, expect, it } from "vitest";

import { MAX_PANEL_WIDTH, MAX_SIDEBAR_WIDTH, MIN_CONTENT_WIDTH, MIN_SIDEBAR_WIDTH } from "../src/shared/contract.ts";
import { clampPanelToViewport, clampSidebarToViewport } from "../src/utils/layout.ts";

describe("clampSidebarToViewport", () => {
	it("侧栏未超上限时不调整", () => {
		expect(clampSidebarToViewport(280, 1200, true)).toBeUndefined();
	});

	it("窗口收窄导致内容不足保底时收窄侧栏", () => {
		// 860 - 480 = 380，当前 480 需收到 380
		expect(clampSidebarToViewport(MAX_SIDEBAR_WIDTH, 860, true)).toBe(380);
	});

	it("收窄结果不低于侧栏最小宽度", () => {
		// 极端窄视口：视口 - 保底 < 最小值时，仍保证 MIN_SIDEBAR_WIDTH
		const tiny = MIN_SIDEBAR_WIDTH + MIN_CONTENT_WIDTH - 40;
		expect(clampSidebarToViewport(MAX_SIDEBAR_WIDTH, tiny, true)).toBe(MIN_SIDEBAR_WIDTH);
	});

	it("侧栏收起时不参与钳制", () => {
		expect(clampSidebarToViewport(MAX_SIDEBAR_WIDTH, 860, false)).toBeUndefined();
	});

	it("视口宽度无效时不调整", () => {
		expect(clampSidebarToViewport(MAX_SIDEBAR_WIDTH, 0, true)).toBeUndefined();
	});

	it("窗口放大不自动放宽侧栏", () => {
		// 当前 300 远小于 1440 下的上限，保持不动
		expect(clampSidebarToViewport(300, 1440, true)).toBeUndefined();
	});
});

describe("clampPanelToViewport", () => {
	it("面板未超上限时不调整", () => {
		// 视口 1440 - 侧栏 280 - 保底 480 = 680，当前 320 无需调整
		expect(clampPanelToViewport(320, 1440, true, 280, true)).toBeUndefined();
	});

	it("窗口收窄导致内容不足保底时收窄面板", () => {
		// 视口 1200 - 侧栏 280 - 保底 480 = 440，当前 560 收到 440
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 1200, true, 280, true)).toBe(440);
	});

	it("连最小面板宽度都放不下时要求收起面板", () => {
		// 视口 1000 - 侧栏 280 = 720，小于 保底 480 + 面板最小 260
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 1000, true, 280, true)).toBe("close");
		// 最小窗口 860、侧栏 260 时同样放不下
		expect(clampPanelToViewport(320, 860, true, 260, true)).toBe("close");
	});

	it("侧栏收起时面板上限更大", () => {
		// 视口 1000 - 侧栏 0 - 保底 480 = 520，当前 560 收到 520
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 1000, true, 280, false)).toBe(520);
	});

	it("面板收起时不参与钳制", () => {
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 860, false, 280, true)).toBeUndefined();
	});

	it("视口宽度无效时不调整", () => {
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 0, true, 280, true)).toBeUndefined();
	});

	it("窗口放大不自动放宽面板", () => {
		expect(clampPanelToViewport(320, 1920, true, 280, true)).toBeUndefined();
	});
});
