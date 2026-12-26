import {
	DEFAULT_PANEL_WIDTH,
	MAX_PANEL_WIDTH,
	MAX_SIDEBAR_WIDTH,
	MIN_CONTENT_WIDTH,
	MIN_PANEL_WIDTH,
	MIN_SIDEBAR_WIDTH,
} from "../shared/contract.ts";

/** 工作台拆分/全屏判定的视口下限与拖拽分隔条计入宽度（px）。 */
export const WORKBENCH_SPLIT_MIN_VIEWPORT = 1024;
export const WORKBENCH_SPLIT_HANDLE_WIDTH = 4;
/** 侧栏文档流与左侧抽屉的视口分界：低于 1024px 时侧栏脱离文档流。 */
export const SIDEBAR_DRAWER_BREAKPOINT = 1024;
/** 抽屉宽度上限与右侧最小留白（px）：具体宽度为 min(300, 视口 - 48)。 */
export const SIDEBAR_DRAWER_MAX_WIDTH = 300;
export const SIDEBAR_DRAWER_GUTTER = 48;

/** 视口是否处于侧栏抽屉模式（760–1023px 可用范围，与工作台拆分断点一致）。 */
export function isSidebarDrawer(viewportWidth: number): boolean {
	return viewportWidth > 0 && viewportWidth < SIDEBAR_DRAWER_BREAKPOINT;
}

/** 抽屉模式下的侧栏宽度：min(300px, 100vw - 48px)，与 CSS 保持同一公式。 */
export function sidebarDrawerWidth(viewportWidth: number): number {
	if (viewportWidth <= 0) return SIDEBAR_DRAWER_MAX_WIDTH;
	return Math.max(0, Math.min(SIDEBAR_DRAWER_MAX_WIDTH, viewportWidth - SIDEBAR_DRAWER_GUTTER));
}

/**
 * 窗口收窄时把侧栏宽度钳制到能为内容区保底的范围。
 *
 * 侧栏展开时，内容区可用宽度 = 视口宽度 - 侧栏宽度，需不低于 MIN_CONTENT_WIDTH。
 * 因此侧栏上限 = 视口宽度 - MIN_CONTENT_WIDTH，再与拖拽范围取交集。
 * 窗口放大时不主动放宽侧栏（返回 undefined），避免覆盖用户手动设定的宽度。
 *
 * @param sidebarWidth 当前侧栏宽度（px）。
 * @param viewportWidth 当前窗口内容区宽度（px）。
 * @param sidebarOpen 侧栏是否展开；收起时宽度为 0，无需钳制。
 * @returns 需要收窄到的新宽度；无需调整时返回 undefined。
 * @example clampSidebarToViewport(480, 860, true) // 380（860 - 480 保底，收到上限）
 */
export function clampSidebarToViewport(
	sidebarWidth: number,
	viewportWidth: number,
	sidebarOpen: boolean,
): number | undefined {
	if (!sidebarOpen || viewportWidth <= 0) return undefined;
	const maxAllowed = Math.min(MAX_SIDEBAR_WIDTH, viewportWidth - MIN_CONTENT_WIDTH);
	const upper = Math.max(MIN_SIDEBAR_WIDTH, maxAllowed);
	if (sidebarWidth <= upper) return undefined;
	return Math.max(MIN_SIDEBAR_WIDTH, Math.min(upper, sidebarWidth));
}

/**
 * 工作台是否采用「对话 + 工作台」左右拆分（4.6）：
 * 视口 >= 1024 且 视口 - 侧栏占用 - 默认面板宽 - 拖拽条 >= 480（对话保底）。
 */
export function canSplitWorkbench({
	viewportWidth,
	sidebarWidth,
	sidebarOpen,
}: {
	readonly viewportWidth: number;
	readonly sidebarWidth: number;
	readonly sidebarOpen: boolean;
}): boolean {
	if (viewportWidth <= 0) return false;
	const sidebarOccupied = sidebarOpen ? sidebarWidth : 0;
	return (
		viewportWidth >= WORKBENCH_SPLIT_MIN_VIEWPORT &&
		viewportWidth - sidebarOccupied - DEFAULT_PANEL_WIDTH - WORKBENCH_SPLIT_HANDLE_WIDTH >= MIN_CONTENT_WIDTH
	);
}

/** 拆分态下为对话保留 MIN_CONTENT_WIDTH 时，工作台面板允许的最大宽度。 */
export function maxSplitPanelWidth(viewportWidth: number, sidebarWidth: number, sidebarOpen: boolean): number {
	const upper = Math.min(MAX_PANEL_WIDTH, viewportWidth - (sidebarOpen ? sidebarWidth : 0) - MIN_CONTENT_WIDTH);
	return Math.max(MIN_PANEL_WIDTH, Math.floor(upper));
}

/**
 * 窗口变化时把拆分态面板宽度收窄到对话保底允许的上限。
 * 不满足拆分条件时不收窄也不返回关闭：此时工作台走全屏覆盖，不挤压对话列；
 * 窗口放大时不主动放宽，避免覆盖用户手动设定的宽度。
 */
export function clampPanelToViewport(
	panelWidth: number,
	viewportWidth: number,
	panelOpen: boolean,
	sidebarWidth: number,
	sidebarOpen: boolean,
): number | undefined {
	if (!panelOpen || viewportWidth <= 0) return undefined;
	if (!canSplitWorkbench({ viewportWidth, sidebarWidth, sidebarOpen })) return undefined;
	const upper = maxSplitPanelWidth(viewportWidth, sidebarWidth, sidebarOpen);
	if (panelWidth <= upper) return undefined;
	return Math.max(MIN_PANEL_WIDTH, upper);
}
