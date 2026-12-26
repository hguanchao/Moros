import { describe, expect, it } from "vitest";

import {
	QUICK_PICK_COMMANDS,
	QUICK_PICK_GROUP_LIMIT,
	QUICK_PICK_TOTAL_LIMIT,
	buildQuickPickSections,
	filterCommands,
	filterTasks,
	filterWorkspaces,
	hasQuickPickResults,
	matchesQuickPickQuery,
	queryKeywords,
} from "../src/utils/quick-pick.ts";

const tasks = [
	{
		id: "t1",
		title: "修复登录问题",
		displayTitle: "修复登录问题",
		workspaceName: "Moros",
		workspaceRoot: "C:/Work/Moros",
		updatedAt: "2026-12-26T10:00:00Z",
	},
	{
		id: "t2",
		title: "raw title",
		displayTitle: "重构侧栏布局",
		workspaceName: "Other",
		workspaceRoot: "C:/Work/Other",
		updatedAt: "2026-12-26T09:00:00Z",
	},
	{
		id: "t3",
		title: "部署脚本",
		displayTitle: "部署脚本",
		workspaceName: "Moros",
		workspaceRoot: "C:/Work/Moros",
		updatedAt: "2026-12-25T09:00:00Z",
	},
];

const workspaces = [
	{ root: "C:/Work/Moros", name: "Moros" },
	{ root: "C:/Work/Other", name: "Other" },
	{ root: "D:/design/Alpha", name: "Alpha Studio" },
];

describe("QuickPick 过滤规则（5.2）", () => {
	it("按空白拆词，全部命中（AND）且大小写不敏感，空查询匹配全部", () => {
		expect(queryKeywords("  Moros   修复  ")).toEqual(["moros", "修复"]);
		expect(matchesQuickPickQuery(["Moros", "修复登录"], queryKeywords("MOROS 修复"))).toBe(true);
		expect(matchesQuickPickQuery(["Moros", "修复登录"], queryKeywords("moros 部署"))).toBe(false);
		expect(matchesQuickPickQuery(["Moros"], queryKeywords("   "))).toBe(true);
		expect(matchesQuickPickQuery([undefined, null, "Alpha"], queryKeywords("alpha"))).toBe(true);
	});

	it("任务匹配标题、展示标题、工作区名与工作区路径", () => {
		expect(filterTasks(tasks, "moros 修复").map((task) => task.id)).toEqual(["t1"]);
		expect(filterTasks(tasks, "重构").map((task) => task.id)).toEqual(["t2"]);
		expect(filterTasks(tasks, "raw").map((task) => task.id)).toEqual(["t2"]);
		expect(filterTasks(tasks, "other 侧栏").map((task) => task.id)).toEqual(["t2"]);
		expect(filterTasks(tasks, "c:/work/moros 部署").map((task) => task.id)).toEqual(["t3"]);
		expect(filterTasks(tasks, "不存在的词")).toEqual([]);
	});

	it("工作区匹配名称与根路径，命令固定匹配中文名与中英文关键词", () => {
		expect(filterWorkspaces(workspaces, "alpha").map((item) => item.name)).toEqual(["Alpha Studio"]);
		expect(filterWorkspaces(workspaces, "c:/work/other").map((item) => item.name)).toEqual(["Other"]);
		expect(filterWorkspaces(workspaces, "design alpha").map((item) => item.name)).toEqual(["Alpha Studio"]);

		expect(filterCommands(QUICK_PICK_COMMANDS, "新建").map((item) => item.id)).toEqual(["new-task"]);
		expect(filterCommands(QUICK_PICK_COMMANDS, "SIDEBAR").map((item) => item.id)).toEqual(["toggle-sidebar"]);
		expect(filterCommands(QUICK_PICK_COMMANDS, "设置").map((item) => item.id)).toEqual(["settings"]);
		expect(filterCommands(QUICK_PICK_COMMANDS, "open folder").map((item) => item.id)).toEqual(["open-workspace"]);
	});

	it("分组顺序固定为命令→任务→工作区，空分区保留空数组，分组上限 5、总数上限 15", () => {
		const commands = Array.from({ length: 8 }, (_, index) => ({
			title: `命令 ${index}`,
			keywords: ["cmd"],
		}));
		const manyTasks = Array.from({ length: 8 }, (_, index) => ({
			title: `任务 ${index}`,
			displayTitle: `任务 ${index}`,
			workspaceName: "Moros",
			workspaceRoot: "C:/Work/Moros",
		}));
		const manyWorkspaces = Array.from({ length: 8 }, (_, index) => ({
			name: `工作区 ${index}`,
			root: `C:/Work/${index}`,
		}));
		const sections = buildQuickPickSections({
			commands,
			tasks: manyTasks,
			workspaces: manyWorkspaces,
			query: "",
		});
		expect(sections.commands).toHaveLength(QUICK_PICK_GROUP_LIMIT);
		expect(sections.tasks).toHaveLength(QUICK_PICK_GROUP_LIMIT);
		expect(sections.workspaces).toHaveLength(QUICK_PICK_GROUP_LIMIT);
		expect(sections.total).toBe(QUICK_PICK_TOTAL_LIMIT);
		expect(hasQuickPickResults(sections)).toBe(true);

		const limited = buildQuickPickSections({
			commands,
			tasks: manyTasks,
			workspaces: manyWorkspaces,
			query: "",
			totalLimit: 7,
		});
		expect(limited.commands).toHaveLength(5);
		expect(limited.tasks).toHaveLength(2);
		expect(limited.workspaces).toHaveLength(0);
		expect(limited.total).toBe(7);
	});

	it("空态与仅命中工作区时隐藏其它分区", () => {
		const none = buildQuickPickSections({
			commands: QUICK_PICK_COMMANDS,
			tasks,
			workspaces,
			query: "没有任何命中",
		});
		expect(none.commands).toHaveLength(0);
		expect(none.tasks).toHaveLength(0);
		expect(none.workspaces).toHaveLength(0);
		expect(none.total).toBe(0);
		expect(hasQuickPickResults(none)).toBe(false);

		const onlyWorkspace = buildQuickPickSections({
			commands: QUICK_PICK_COMMANDS,
			tasks,
			workspaces,
			query: "alpha",
		});
		expect(onlyWorkspace.commands).toHaveLength(0);
		expect(onlyWorkspace.tasks).toHaveLength(0);
		expect(onlyWorkspace.workspaces.map((item) => item.name)).toEqual(["Alpha Studio"]);
	});
});
