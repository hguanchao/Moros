import { describe, expect, it } from "vitest";

import {
	countTools,
	describeToolArgs,
	describeToolGroup,
	isEditTool,
	isExploreTool,
	toolVerb,
} from "../src/utils/tool-labels.ts";

describe("工具文案映射", () => {
	it("单工具中文动词", () => {
		expect(toolVerb("read")).toBe("读取");
		expect(toolVerb("write")).toBe("写入");
		expect(toolVerb("edit")).toBe("编辑");
		expect(toolVerb("bash")).toBe("运行命令");
		expect(toolVerb("web_fetch")).toBe("浏览网页");
		expect(toolVerb("skill")).toBe("加载技能");
	});

	it("未知工具原样显示", () => {
		expect(toolVerb("custom_tool")).toBe("custom_tool");
	});

	it("探索/编辑类工具判定", () => {
		expect(isExploreTool("read")).toBe(true);
		expect(isExploreTool("glob")).toBe(true);
		expect(isExploreTool("bash")).toBe(false);
		expect(isEditTool("write")).toBe(true);
		expect(isEditTool("edit")).toBe(true);
		expect(isEditTool("read")).toBe(false);
	});

	it("按动词聚合并保持首次出现顺序", () => {
		expect(countTools(["read", "read", "grep", "bash"])).toEqual([
			{ verb: "读取", count: 2 },
			{ verb: "搜索内容", count: 1 },
			{ verb: "运行命令", count: 1 },
		]);
	});

	it("全探索类：读取+查找文件 -> 探索了 N 处", () => {
		expect(describeToolGroup(["read", "glob", "grep"], false)).toBe("探索了 3 处");
		expect(describeToolGroup(["read", "glob"], true)).toBe("正在探索 2 处");
	});

	it("全编辑类：写入+编辑 -> 编辑了 N 处", () => {
		expect(describeToolGroup(["write", "edit"], false)).toBe("编辑了 2 处");
	});

	it("混合：动词+计数用顿号连接", () => {
		expect(describeToolGroup(["read", "bash", "bash"], false)).toBe("读取 1、运行命令 2");
		expect(describeToolGroup(["read", "bash"], true)).toBe("正在 读取 1、运行命令 1");
	});

	it("空列表兜底", () => {
		expect(describeToolGroup([], false)).toBe("已准备工作");
		expect(describeToolGroup([], true)).toBe("正在准备工作");
	});
});

describe("工具行折叠摘要", () => {
	// fallback 是紧凑 JSON，正常情况下不应出现在摘要里。
	const fallback = (args: unknown): string => JSON.stringify(args).replaceAll(/\s+/g, " ");

	it("浏览网页显示 URL 而非 JSON", () => {
		const args = { url: "https://news.sina.com.cn/" };
		expect(describeToolArgs("web_fetch", args, fallback(args))).toBe("https://news.sina.com.cn/");
	});

	it("读写与编辑显示文件路径", () => {
		for (const name of ["read", "write", "edit"]) {
			const args = { path: "src/core.ts", content: "很长的文件内容" };
			expect(describeToolArgs(name, args, fallback(args))).toBe("src/core.ts");
		}
	});

	it("查找文件/搜索内容显示模式，指定目录时附带目录", () => {
		const globArgs = { pattern: "src/**/*.ts", path: "." };
		expect(describeToolArgs("glob", globArgs, fallback(globArgs))).toBe("src/**/*.ts");
		const grepArgs = { pattern: "TODO", path: "packages/core" };
		expect(describeToolArgs("grep", grepArgs, fallback(grepArgs))).toBe("TODO @ packages/core");
	});

	it("运行命令显示命令而非完整参数", () => {
		const args = { command: "npm run build", timeout: 120 };
		expect(describeToolArgs("bash", args, fallback(args))).toBe("npm run build");
		expect(describeToolArgs("powershell", args, fallback(args))).toBe("npm run build");
	});

	it("子任务显示任务说明，技能显示名称，计划显示提交计划", () => {
		expect(describeToolArgs("task", { task: "审查 API 代码" }, "")).toBe("审查 API 代码");
		expect(describeToolArgs("skill", { name: "deploy-docs" }, "")).toBe("deploy-docs");
		expect(describeToolArgs("plan", { plan: "很长的计划正文" }, "")).toBe("提交计划");
	});

	it("待办显示条目数与说明", () => {
		const args = {
			todos: [
				{ content: "a", status: "pending" },
				{ content: "b", status: "done" },
			],
		};
		expect(describeToolArgs("todo", args, fallback(args))).toBe("2 项待办");
		expect(describeToolArgs("todo", { ...args, explanation: "更新进度" }, "")).toBe("2 项待办 · 更新进度");
	});

	it("缺少可提取字段时回退到紧凑 JSON", () => {
		const args = { unexpected: "value" };
		expect(describeToolArgs("web_fetch", args, fallback(args))).toBe(fallback(args));
		expect(describeToolArgs("unknown_tool", args, fallback(args))).toBe(fallback(args));
	});
});
