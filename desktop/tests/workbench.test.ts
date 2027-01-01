// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";

import {
	INITIAL_WORKBENCH_STATE,
	WORKBENCH_RESOURCE_KINDS,
	WORKBENCH_STORAGE_PREFIX,
	activateTab,
	addTab,
	closeAllTabs,
	closeOtherTabs,
	closeTab,
	isNewTabKind,
	isWorkbenchSingleMode,
	isWorkbenchTabKind,
	loadWorkbenchState,
	openNewTab,
	openResource,
	parseWorkbenchState,
	saveWorkbenchState,
	serializeWorkbenchState,
	toggleOpen,
	workbenchStorageKey,
	type WorkbenchState,
} from "../src/utils/workbench.ts";

const DEFAULT = { open: false, tabs: [], active: undefined } as WorkbenchState;

describe("workbench 标签枚举与单双栏阈值（7.1 / 4.5）", () => {
	it("资源标签枚举固定，新标签页支持按实例编号，无 overview", () => {
		expect(WORKBENCH_RESOURCE_KINDS).toEqual([
			"changes",
			"files",
			"artifacts",
			"trace",
			"plan",
			"sources",
			"terminal",
			"browser",
			"subtasks",
		]);
		expect(isWorkbenchTabKind("terminal")).toBe(true);
		expect(isWorkbenchTabKind("browser")).toBe(true);
		expect(isWorkbenchTabKind("subtasks")).toBe(true);
		expect(isWorkbenchTabKind("overview")).toBe(false);
		expect(isWorkbenchTabKind("new")).toBe(false);
		expect(isWorkbenchTabKind("newtab:x")).toBe(false);
		expect(isWorkbenchTabKind(1)).toBe(false);
		expect(isWorkbenchTabKind("plan")).toBe(true);
		expect(isWorkbenchTabKind("newtab")).toBe(true);
		expect(isWorkbenchTabKind("newtab:12")).toBe(true);
		expect(isNewTabKind("newtab:12")).toBe(true);
		expect(isNewTabKind("newtab")).toBe(true);
		expect(isNewTabKind("files")).toBe(false);
	});

	it("容器宽度 <560 单页、>=560 双栏", () => {
		expect(isWorkbenchSingleMode(320)).toBe(true);
		expect(isWorkbenchSingleMode(559)).toBe(true);
		expect(isWorkbenchSingleMode(560)).toBe(false);
		expect(isWorkbenchSingleMode(600)).toBe(false);
	});
});

describe("workbench 纯函数状态操作（4.4）", () => {
	const base: WorkbenchState = { open: true, tabs: ["changes", "files", "trace"], active: "files" };

	it("addTab / openResource 同类型单例，重复打开只激活不堆叠", () => {
		const added = addTab(base, "plan");
		expect(added).toEqual({ open: true, tabs: ["changes", "files", "trace", "plan"], active: "plan" });
		expect(addTab(added, "plan")).toEqual(added);
		// addTab 不改变 open，openResource 会把收起状态置为 open=true
		expect(addTab({ ...base, open: false }, "plan").open).toBe(false);
		const reopened = openResource({ ...base, open: false }, "changes");
		expect(reopened).toEqual({ open: true, tabs: ["changes", "files", "trace"], active: "changes" });
	});

	it("closeTab：关非激活项不动 active；关激活项选相邻项；关最后一项收起区域并清空标签", () => {
		const nonActive = closeTab(base, "trace");
		expect(nonActive).toEqual({ open: true, tabs: ["changes", "files"], active: "files" });
		expect(base.tabs).toHaveLength(3); // 纯函数不改入参

		// 关闭中间激活项 files（索引 1）→ 选原索引位置的新项 trace
		expect(closeTab(base, "files")).toEqual({ open: true, tabs: ["changes", "trace"], active: "trace" });
		// 关闭末尾激活项 → 选前一个相邻项
		const lastActive: WorkbenchState = { open: true, tabs: ["changes", "trace"], active: "trace" };
		expect(closeTab(lastActive, "trace")).toEqual({ open: true, tabs: ["changes"], active: "changes" });

		expect(closeTab({ open: true, tabs: ["files"], active: "files" }, "files")).toEqual(DEFAULT);
		// 关闭不存在的标签原样返回
		expect(closeTab(base, "plan")).toBe(base);
	});

	it("每次点 + 新建独立新标签页（递增编号），可激活切换与关闭", () => {
		const first = openNewTab(DEFAULT);
		expect(first).toEqual({ open: true, tabs: ["newtab:1"], active: "newtab:1" });
		const second = openNewTab(first);
		expect(second).toEqual({ open: true, tabs: ["newtab:1", "newtab:2"], active: "newtab:2" });
		const third = openNewTab({ open: true, tabs: ["newtab", "changes"], active: "changes" });
		expect(third).toEqual({ open: true, tabs: ["newtab", "changes", "newtab:2"], active: "newtab:2" });
		expect(activateTab(second, "newtab:1")).toEqual({
			open: true,
			tabs: ["newtab:1", "newtab:2"],
			active: "newtab:1",
		});
		expect(closeTab(second, "newtab:2")).toEqual({ open: true, tabs: ["newtab:1"], active: "newtab:1" });
	});

	it("从新标签页打开资源：只替换/移除当前激活的新标签页，不影响其他空白标签", () => {
		const activeBlank: WorkbenchState = { open: true, tabs: ["changes", "newtab:1", "trace"], active: "newtab:1" };
		expect(openResource(activeBlank, "files")).toEqual({
			open: true,
			tabs: ["changes", "files", "trace"],
			active: "files",
		});

		const otherBlank: WorkbenchState = { open: true, tabs: ["newtab:1", "newtab:2"], active: "newtab:1" };
		expect(openResource(otherBlank, "files")).toEqual({
			open: true,
			tabs: ["files", "newtab:2"],
			active: "files",
		});

		const existing: WorkbenchState = { open: true, tabs: ["changes", "newtab:9", "files"], active: "newtab:9" };
		expect(openResource(existing, "files")).toEqual({ open: true, tabs: ["changes", "files"], active: "files" });

		const inactiveBlank: WorkbenchState = { open: true, tabs: ["changes", "newtab:1"], active: "changes" };
		expect(openResource(inactiveBlank, "plan")).toEqual({
			open: true,
			tabs: ["changes", "newtab:1", "plan"],
			active: "plan",
		});
	});

	it("closeOtherTabs 只留目标并激活；closeAllTabs 清空收起", () => {
		expect(closeOtherTabs(base, "trace")).toEqual({ open: true, tabs: ["trace"], active: "trace" });
		expect(closeOtherTabs(base, "plan")).toBe(base);
		expect(closeAllTabs(base)).toEqual(DEFAULT);
	});

	it("toggleOpen 收起保留标签与 active，再展开恢复同一 active（回到上次位置）", () => {
		const closed = toggleOpen(base);
		expect(closed).toEqual({ open: false, tabs: ["changes", "files", "trace"], active: "files" });
		expect(toggleOpen(closed)).toEqual(base);
		// 关闭最后一个标签后再展开：面板重新打开时补一个「新标签页」，顶栏不出现空条。
		const cleared = closeTab({ open: true, tabs: ["plan"], active: "plan" }, "plan");
		expect(toggleOpen(cleared, true)).toEqual({ open: true, tabs: ["newtab:1"], active: "newtab:1" });
	});
});

describe("workbench localStorage 信封与容错（4.4 / 7.1）", () => {
	beforeEach(() => {
		window.localStorage.clear();
	});

	it("serialize 只持久化 version/open/tabs/active，不写入临时态字段", () => {
		const dirty = {
			open: true,
			tabs: ["changes", "overview", "changes", "plan"],
			active: "plan",
			fullscreen: true,
			text: "# 临时计划正文",
		} as unknown as WorkbenchState;
		const parsed = JSON.parse(serializeWorkbenchState(dirty)) as Record<string, unknown>;
		expect(Object.keys(parsed).sort()).toEqual(["active", "open", "tabs", "version"]);
		expect(parsed).toEqual({ version: 1, open: true, tabs: ["changes", "plan"], active: "plan" });
	});

	it("null / 空串 / 坏 JSON / 非对象 / 版本不符 / 字段类型不合法均回退默认收起且不抛错", () => {
		const invalidRaws = [
			null,
			undefined,
			"",
			"{not json",
			"null",
			"[]",
			"123",
			'"str"',
			JSON.stringify({ version: 2, open: true, tabs: ["plan"], active: "plan" }),
			JSON.stringify({ open: true, tabs: ["plan"], active: "plan" }),
			JSON.stringify({ version: 1, open: "true", tabs: ["plan"], active: "plan" }),
			JSON.stringify({ version: 1, open: true, tabs: "plan", active: "plan" }),
			JSON.stringify({ version: 1, open: true, tabs: ["plan"], active: "overview" }),
			JSON.stringify({ version: 1, open: true, tabs: ["plan"], active: 42 }),
		];
		for (const raw of invalidRaws) {
			expect(parseWorkbenchState(raw)).toEqual(DEFAULT);
		}
	});

	it("标签数组中的脏项与重复项被清洗，active 不在合法 tabs 内时回退 tabs[0]（空则 undefined）", () => {
		const parsed = parseWorkbenchState(
			JSON.stringify({
				version: 1,
				open: true,
				tabs: ["bogus", "files", "files", null, "trace"],
				active: "changes",
			}),
		);
		expect(parsed).toEqual({ open: true, tabs: ["files", "trace"], active: "files" });
	});

	it("newtab 多实例可解析与持久化，兼容旧版单例 newtab", () => {
		expect(
			parseWorkbenchState(
				JSON.stringify({ version: 1, open: true, tabs: ["newtab:1", "files", "newtab:2"], active: "newtab:2" }),
			),
		).toEqual({ open: true, tabs: ["newtab:1", "files", "newtab:2"], active: "newtab:2" });
		expect(parseWorkbenchState(JSON.stringify({ version: 1, open: true, tabs: ["newtab"], active: "newtab" }))).toEqual(
			{
				open: true,
				tabs: ["newtab"],
				active: "newtab",
			},
		);
	});

	it("storage key 按会话隔离，读写 localStorage 可往返恢复", () => {
		expect(workbenchStorageKey("s-1")).toBe(`${WORKBENCH_STORAGE_PREFIX}s-1`);
		const a: WorkbenchState = { open: true, tabs: ["files", "plan"], active: "plan" };
		saveWorkbenchState("s-1", a);
		expect(loadWorkbenchState("s-1")).toEqual(a);
		expect(loadWorkbenchState("s-2")).toEqual(DEFAULT);
		saveWorkbenchState("s-2", { open: false, tabs: ["trace"], active: "trace" });
		expect(loadWorkbenchState("s-2")).toEqual({ open: false, tabs: ["trace"], active: "trace" });
		expect(loadWorkbenchState("s-1")).toEqual(a);
	});

	it("localStorage getItem/setItem 抛错（隐私模式/配额满）时不向外抛异常", () => {
		const brokenStorage = {
			getItem(): string | null {
				throw new Error("denied");
			},
			setItem(): void {
				throw new Error("quota");
			},
		};
		expect(loadWorkbenchState("s-1", brokenStorage)).toEqual(INITIAL_WORKBENCH_STATE);
		expect(() =>
			saveWorkbenchState("s-1", { open: true, tabs: ["plan"], active: "plan" }, brokenStorage),
		).not.toThrow();
	});
});
