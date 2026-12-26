import { describe, expect, it } from "vitest";

import {
	DEFAULT_PANEL_WIDTH,
	MIN_PANEL_WIDTH,
	MAX_PANEL_WIDTH,
	MAX_SIDEBAR_WIDTH,
	MIN_CONTENT_WIDTH,
	MIN_SIDEBAR_WIDTH,
} from "../src/shared/contract.ts";
import {
	canSplitWorkbench,
	clampPanelToViewport,
	clampSidebarToViewport,
	maxSplitPanelWidth,
} from "../src/utils/layout.ts";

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

describe("clampPanelToViewport（阶段 1 工作台宽度契约）", () => {
	it("默认宽度 420、范围 320–720", () => {
		expect(DEFAULT_PANEL_WIDTH).toBe(420);
		expect(MIN_PANEL_WIDTH).toBe(320);
		expect(MAX_PANEL_WIDTH).toBe(720);
	});

	it("可拆分时面板未超上限不调整", () => {
		// 1440 - 侧栏 280 - 保底 480 = 680 上限，当前 420 无需调整
		expect(clampPanelToViewport(420, 1440, true, 280, true)).toBeUndefined();
	});

	it("可拆分时窗口收窄导致超上限则钳制到剩余宽度", () => {
		// 视口 1200、侧栏 280：上限 1200 - 280 - 480 = 440（不低于 320）
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 1200, true, 280, true)).toBe(440);
	});

	it("不再满足拆分条件（视口 < 1024 或对话 < 480）时返回 undefined 走全屏而非关闭", () => {
		expect(clampPanelToViewport(420, 1000, true, 280, true)).toBeUndefined();
		// 视口 >= 1024 但扣除侧栏与面板后对话不足 480：1024 - 320 - 420 - 4 = 280 < 480
		expect(clampPanelToViewport(420, 1024, true, 320, true)).toBeUndefined();
		expect(canSplitWorkbench({ viewportWidth: 1024, sidebarWidth: 320, sidebarOpen: true })).toBe(false);
	});

	it("侧栏收起时可拆分范围更大", () => {
		// 上限 1200 - 0 - 480 = 720（传 800 才触发钳制；传 720 恰好在上限内不调整）
		expect(clampPanelToViewport(800, 1200, true, 280, false)).toBe(720);
		expect(clampPanelToViewport(800, 1200, true, 280, true)).toBe(440);
		expect(canSplitWorkbench({ viewportWidth: 1024, sidebarWidth: 320, sidebarOpen: false })).toBe(true);
	});

	it("工作台未打开或视口无效时不调整", () => {
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 860, false, 280, true)).toBeUndefined();
		expect(clampPanelToViewport(MAX_PANEL_WIDTH, 0, true, 280, true)).toBeUndefined();
	});

	it("窗口放大不自动放宽用户已调窄的面板", () => {
		expect(clampPanelToViewport(340, 1920, true, 280, true)).toBeUndefined();
	});
});

describe("canSplitWorkbench 与 maxSplitPanelWidth", () => {
	it("视口 1024 是分屏边界，1184 与 1024（有侧栏）按公式判定", () => {
		expect(canSplitWorkbench({ viewportWidth: 1023, sidebarWidth: 280, sidebarOpen: false })).toBe(false);
		expect(canSplitWorkbench({ viewportWidth: 1024, sidebarWidth: 280, sidebarOpen: false })).toBe(true);
		// 1184 - 280 - 420 - 4 = 480 恰好满足
		expect(canSplitWorkbench({ viewportWidth: 1184, sidebarWidth: 280, sidebarOpen: true })).toBe(true);
		expect(canSplitWorkbench({ viewportWidth: 1183, sidebarWidth: 280, sidebarOpen: true })).toBe(false);
	});

	it("maxSplitPanelWidth 在 MAX_PANEL_WIDTH 与对话保底之间取小值且不低于 MIN_PANEL_WIDTH", () => {
		expect(maxSplitPanelWidth(1440, 280, true)).toBe(680);
		expect(maxSplitPanelWidth(1920, 280, true)).toBe(MAX_PANEL_WIDTH);
		expect(maxSplitPanelWidth(1024, 320, true)).toBe(MIN_PANEL_WIDTH);
	});
});
