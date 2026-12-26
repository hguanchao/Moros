/**
 * 全局 QuickPick 的纯过滤与分组规则。
 *
 * 输入按空白拆词，所有词都命中才保留（AND）；大小写不敏感；分组固定为
 * 命令 → 任务 → 工作区，每组最多 5 条、总数最多 15 条；空分区由调用方隐藏。
 */

export const QUICK_PICK_GROUP_LIMIT = 5;
export const QUICK_PICK_TOTAL_LIMIT = 15;
export const QUICK_PICK_GROUP_ORDER = ["command", "task", "workspace"] as const;

export type QuickPickGroupKind = (typeof QUICK_PICK_GROUP_ORDER)[number];
export type QuickPickCommandId = "new-task" | "open-workspace" | "settings" | "toggle-sidebar";

export interface QuickPickCommandDefinition {
	readonly id: QuickPickCommandId;
	/** 中文固定 title；同时作为翻译 key 与固定匹配词。 */
	readonly title: string;
	/** 中英文关键词；英文界面下仍可搜到固定中文名。 */
	readonly keywords: readonly string[];
}

/** 命令固定匹配中文名与关键字，顺序即展示顺序。 */
export const QUICK_PICK_COMMANDS: readonly QuickPickCommandDefinition[] = [
	{
		id: "new-task",
		title: "新建任务",
		keywords: ["new task", "new", "task", "新任务", "新建", "任务"],
	},
	{
		id: "open-workspace",
		title: "打开工作区",
		keywords: ["open workspace", "open", "workspace", "folder", "project", "文件夹", "项目", "工作区"],
	},
	{
		id: "settings",
		title: "设置",
		keywords: ["settings", "preferences", "config", "配置", "偏好"],
	},
	{
		id: "toggle-sidebar",
		title: "切换侧栏",
		keywords: ["toggle sidebar", "sidebar", "side bar", "侧边栏", "侧栏", "面板"],
	},
];

export interface QuickPickCommandLike {
	readonly title: string;
	readonly keywords: readonly string[];
}

export interface QuickPickTaskLike {
	readonly title: string;
	readonly displayTitle?: string | undefined;
	readonly workspaceName?: string | undefined;
	readonly workspaceRoot?: string | undefined;
}

export interface QuickPickWorkspaceLike {
	readonly name: string;
	readonly root: string;
}

export interface QuickPickSections<C, T, W> {
	readonly commands: readonly C[];
	readonly tasks: readonly T[];
	readonly workspaces: readonly W[];
	readonly total: number;
}

/** 按空白拆词并转小写；无查询词返回空数组（表示匹配全部）。 */
export function queryKeywords(query: string): readonly string[] {
	return query
		.trim()
		.toLowerCase()
		.split(/\s+/)
		.filter((token) => token.length > 0);
}

/**
 * 可搜索字段合并后要求每个关键词都命中（AND、大小写不敏感）。
 * 空关键词直接视为命中，便于空查询展示完整列表。
 */
export function matchesQuickPickQuery(
	fields: readonly (string | null | undefined)[],
	keywords: readonly string[],
): boolean {
	const tokens = keywords.map((keyword) => keyword.toLowerCase()).filter((keyword) => keyword.length > 0);
	if (tokens.length === 0) return true;
	const haystack = fields
		.filter((field): field is string => typeof field === "string" && field.length > 0)
		.join("\n")
		.toLowerCase();
	return tokens.every((token) => haystack.includes(token));
}

export function filterCommands<T extends QuickPickCommandLike>(
	items: readonly T[],
	query: string,
	limit = QUICK_PICK_GROUP_LIMIT,
): readonly T[] {
	const keywords = queryKeywords(query);
	const max = Math.max(0, limit);
	return items.filter((item) => matchesQuickPickQuery([item.title, ...item.keywords], keywords)).slice(0, max);
}

export function filterTasks<T extends QuickPickTaskLike>(
	items: readonly T[],
	query: string,
	limit = QUICK_PICK_GROUP_LIMIT,
): readonly T[] {
	const keywords = queryKeywords(query);
	const max = Math.max(0, limit);
	return items
		.filter((item) =>
			matchesQuickPickQuery([item.title, item.displayTitle, item.workspaceName, item.workspaceRoot], keywords),
		)
		.slice(0, max);
}

export function filterWorkspaces<T extends QuickPickWorkspaceLike>(
	items: readonly T[],
	query: string,
	limit = QUICK_PICK_GROUP_LIMIT,
): readonly T[] {
	const keywords = queryKeywords(query);
	const max = Math.max(0, limit);
	return items.filter((item) => matchesQuickPickQuery([item.name, item.root], keywords)).slice(0, max);
}

/**
 * 按固定分组顺序过滤并限制总数；调用方只渲染非空分区。
 * 总数上限按分组顺序依次占用，默认每组 5、总计 15。
 */
export function buildQuickPickSections<
	C extends QuickPickCommandLike,
	T extends QuickPickTaskLike,
	W extends QuickPickWorkspaceLike,
>(options: {
	readonly commands: readonly C[];
	readonly tasks: readonly T[];
	readonly workspaces: readonly W[];
	readonly query: string;
	readonly totalLimit?: number;
}): QuickPickSections<C, T, W> {
	let remaining = Math.max(0, options.totalLimit ?? QUICK_PICK_TOTAL_LIMIT);
	const take = <X>(items: readonly X[]): X[] => {
		const next = items.slice(0, Math.min(QUICK_PICK_GROUP_LIMIT, remaining));
		remaining -= next.length;
		return next;
	};
	const commands = take(filterCommands(options.commands, options.query));
	const tasks = take(filterTasks(options.tasks, options.query));
	const workspaces = take(filterWorkspaces(options.workspaces, options.query));
	return {
		commands,
		tasks,
		workspaces,
		total: commands.length + tasks.length + workspaces.length,
	};
}

export function hasQuickPickResults(
	sections: Pick<QuickPickSections<unknown, unknown, unknown>, "commands" | "tasks" | "workspaces">,
): boolean {
	return sections.commands.length + sections.tasks.length + sections.workspaces.length > 0;
}
