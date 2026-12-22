/**
 * 工具调用的展示文案：把内部工具名映射为面向用户的动词短语。
 *
 * 参考 opencode / Codex 的做法——单工具用「动词短语」而非裸工具名，
 * 工具组用「动词 + 计数」聚合。所有映射集中在此，避免散落在渲染代码里。
 * 未知工具原样显示，保证新增工具不会因缺映射而丢失信息。
 */

import { t } from "../i18n/index.tsx";

/** 工具名 -> 展示用动词（单工具行、组头计数共用）。 */
const TOOL_VERBS: Readonly<Record<string, string>> = {
	read: "读取",
	write: "写入",
	edit: "编辑",
	glob: "查找文件",
	grep: "搜索内容",
	bash: "运行命令",
	powershell: "运行命令",
	task: "委派子任务",
	web_fetch: "浏览网页",
	skill: "加载技能",
	plan: "提交计划",
	spec: "提交规格",
	ask_user: "询问用户",
	todo: "更新待办",
};

/**
 * 探索类工具：与 Codex 的 is_exploring_cell / opencode 的 search 归类一致，
 * 这些工具连续出现时组头用「探索」而非「调用」。
 */
const EXPLORE_TOOLS = new Set(["read", "glob", "grep"]);
const EDIT_TOOLS = new Set(["write", "edit"]);

/** 单个工具的动词；未映射的工具返回原名。 */
export function toolVerb(name: string): string {
	return t(TOOL_VERBS[name] ?? name);
}

/** 从工具入参里取非空字符串字段。 */
function stringArg(args: Record<string, unknown> | undefined, key: string): string | undefined {
	const value = args?.[key];
	return typeof value === "string" && value.length > 0 ? value : undefined;
}

/** 压成单行并截断，避免长命令/长文本撑破工具行。 */
function oneLine(text: string, limit = 120): string {
	const line = text.replaceAll(/\s+/g, " ").trim();
	return line.length <= limit ? line : `${line.slice(0, limit - 1)}…`;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
	return value !== null && typeof value === "object" && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;
}

/**
 * 生成工具行的折叠摘要：只取该工具最关键的信息，完整参数在展开面板里查看。
 * 各内置工具的关键字段：
 * - read/write/edit：path
 * - glob/grep：搜索模式（grep 带目录时用 `模式 @ 目录`）
 * - bash/powershell：命令
 * - web_fetch：URL
 * - task：子任务说明；todo：条目数与说明；skill：技能名；plan：提交计划
 * - ask_user：各问题的 header（问题标题）
 * @param name 工具名。
 * @param args 工具入参（原始值）。
 * @param fallback 无法提取核心信息时的兜底文案（一般是紧凑 JSON）。
 * @returns 单行摘要。
 */
export function describeToolArgs(name: string, args: unknown, fallback: string): string {
	const record = asRecord(args);
	const path = stringArg(record, "path") ?? stringArg(record, "file_path");
	switch (name) {
		case "web_fetch":
			return stringArg(record, "url") ?? oneLine(fallback, 100);
		case "bash":
		case "powershell": {
			const command = stringArg(record, "command");
			return command === undefined ? oneLine(fallback, 100) : oneLine(command, 120);
		}
		case "glob":
		case "grep": {
			const pattern = stringArg(record, "pattern");
			if (pattern === undefined) return oneLine(fallback, 100);
			// 默认目录 `.` 没有信息量，只在指定了别的目录时补上。
			const searchPath = stringArg(record, "path");
			return searchPath !== undefined && searchPath !== "." ? `${pattern} @ ${searchPath}` : pattern;
		}
		case "read":
		case "write":
		case "edit":
			return path ?? oneLine(fallback, 100);
		case "task":
			return oneLine(stringArg(record, "task") ?? fallback, 100);
		case "skill":
			return stringArg(record, "name") ?? oneLine(fallback, 100);
		case "todo": {
			const todos = record?.["todos"];
			const count = Array.isArray(todos) ? todos.length : undefined;
			const explanation = stringArg(record, "explanation");
			if (count !== undefined)
				return explanation === undefined
					? t("{count} 项待办", { count })
					: `${t("{count} 项待办", { count })} · ${oneLine(explanation, 60)}`;
			return oneLine(fallback, 100);
		}
		case "plan":
			return t("提交计划");
		case "spec": {
			const stage = stringArg(record, "stage");
			if (stage === "requirements") return t("提交需求文档");
			if (stage === "design") return t("提交设计文档");
			if (stage === "tasks") return t("提交任务清单");
			return t("提交规格");
		}
		case "ask_user": {
			const questions = record?.["questions"];
			if (!Array.isArray(questions)) return oneLine(fallback, 100);
			const headers = questions
				.map((question) => stringArg(asRecord(question), "header"))
				.filter((header): header is string => header !== undefined);
			if (headers.length === 0) return oneLine(fallback, 100);
			return oneLine(headers.join("、"), 100);
		}
		default:
			return path ?? oneLine(fallback, 100);
	}
}

/** 探索类工具判定，用于工具组文案聚合。 */
export function isExploreTool(name: string): boolean {
	return EXPLORE_TOOLS.has(name);
}

/** 编辑类工具判定，用于工具组文案聚合。 */
export function isEditTool(name: string): boolean {
	return EDIT_TOOLS.has(name);
}

/** 工具组明细：各工具的计数，键为展示用动词。 */
export interface ToolCount {
	readonly verb: string;
	readonly count: number;
}

/**
 * 按动词聚合工具计数，保持首次出现顺序。
 * 例：[read, read, grep, bash] -> [{verb:"读取",count:2},{verb:"搜索内容",count:1},{verb:"运行命令",count:1}]
 */
export function countTools(names: readonly string[]): readonly ToolCount[] {
	const counts = new Map<string, number>();
	for (const name of names) {
		const verb = toolVerb(name);
		counts.set(verb, (counts.get(verb) ?? 0) + 1);
	}
	return [...counts].map(([verb, count]) => ({ verb, count }));
}

/**
 * 生成工具组标题（动词 + 计数），参考 opencode 的 activity-label。
 *
 * - 运行中：以「正在」开头
 * - 全部为探索类：「探索了 N 处」
 * - 全部为编辑类：「编辑了 N 处」
 * - 混合：取动词 + 计数，用「、」连接，如「读取 2、搜索内容 1、运行命令 1」
 */
export function describeToolGroup(names: readonly string[], running: boolean): string {
	if (names.length === 0) return running ? t("正在准备工作") : t("已准备工作");

	const allExplore = names.every(isExploreTool);
	if (allExplore) {
		return running
			? t("正在探索 {count} 处", { count: names.length })
			: t("探索了 {count} 处", { count: names.length });
	}
	const allEdit = names.every(isEditTool);
	if (allEdit) {
		return running
			? t("正在编辑 {count} 处", { count: names.length })
			: t("编辑了 {count} 处", { count: names.length });
	}

	const counts = countTools(names)
		.map(({ verb, count }) => `${verb} ${count}`)
		.join(t("、"));
	return running ? t("正在 {actions}", { actions: counts }) : counts;
}
