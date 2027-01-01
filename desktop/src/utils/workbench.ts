/** 右侧资源工作台的标签模型与按会话持久化（desktop-ui-redesign 4.4）。 */

export type WorkbenchResourceKind =
	"changes" | "files" | "artifacts" | "trace" | "plan" | "sources" | "terminal" | "browser" | "subtasks";
/** 新标签页按实例区分（newtab:1、newtab:2…）；保留旧版单例 "newtab" 以兼容已持久化状态。 */
export type WorkbenchNewTabKind = "newtab" | `newtab:${number}`;
/** 资源标签为同类型单例，新标签页可同时存在多个。 */
export type WorkbenchTabKind = WorkbenchResourceKind | WorkbenchNewTabKind;

export interface WorkbenchState {
	readonly open: boolean;
	readonly tabs: readonly WorkbenchTabKind[];
	readonly active: WorkbenchTabKind | undefined;
}

export const WORKBENCH_RESOURCE_KINDS: readonly WorkbenchResourceKind[] = [
	"changes",
	"files",
	"artifacts",
	"trace",
	"plan",
	"sources",
	"terminal",
	"browser",
	"subtasks",
];
export const WORKBENCH_STORAGE_VERSION = 1;
export const WORKBENCH_STORAGE_PREFIX = "moros.workbench.v1.";
export const WORKBENCH_SINGLE_MAX_WIDTH = 560;

export function isWorkbenchSingleMode(containerWidth: number): boolean {
	return containerWidth < WORKBENCH_SINGLE_MAX_WIDTH;
}

export const INITIAL_WORKBENCH_STATE: WorkbenchState = {
	open: false,
	tabs: [],
	active: undefined,
};

export function isNewTabKind(value: unknown): value is WorkbenchNewTabKind {
	return typeof value === "string" && (value === "newtab" || /^newtab:\d+$/.test(value));
}

export function isWorkbenchTabKind(value: unknown): value is WorkbenchTabKind {
	return (
		typeof value === "string" &&
		((WORKBENCH_RESOURCE_KINDS as readonly string[]).includes(value) || isNewTabKind(value))
	);
}

export function workbenchStorageKey(sessionId: string): string {
	return `${WORKBENCH_STORAGE_PREFIX}${sessionId}`;
}

function normalizeTabs(value: unknown): WorkbenchTabKind[] {
	if (!Array.isArray(value)) return [];
	const seen = new Set<WorkbenchTabKind>();
	const tabs: WorkbenchTabKind[] = [];
	for (const item of value) {
		if (!isWorkbenchTabKind(item) || seen.has(item)) continue;
		seen.add(item);
		tabs.push(item);
	}
	return tabs;
}

function normalizeActive(active: unknown, tabs: readonly WorkbenchTabKind[]): WorkbenchTabKind | undefined {
	if (isWorkbenchTabKind(active) && tabs.includes(active)) return active;
	return tabs[0];
}

/**
 * 解析持久化字符串；损坏 JSON、版本不符或字段类型非法时返回默认收起态，不抛错。
 * 纯函数不读取也不写入 storage。
 */
export function parseWorkbenchState(raw: string | null | undefined): WorkbenchState {
	if (raw === null || raw === undefined || raw === "") return INITIAL_WORKBENCH_STATE;
	let parsed: unknown;
	try {
		parsed = JSON.parse(raw);
	} catch {
		return INITIAL_WORKBENCH_STATE;
	}
	if (typeof parsed !== "object" || parsed === null) return INITIAL_WORKBENCH_STATE;
	const record = parsed as Record<string, unknown>;
	if (record.version !== WORKBENCH_STORAGE_VERSION) return INITIAL_WORKBENCH_STATE;
	if (typeof record.open !== "boolean") return INITIAL_WORKBENCH_STATE;
	// 版本与核心字段非法回退空默认；若只是某个 tab 项混入脏值，normalizeTabs 会剔除非法项。
	if (!Array.isArray(record.tabs)) return INITIAL_WORKBENCH_STATE;
	if (record.active !== undefined && record.active !== null && !isWorkbenchTabKind(record.active)) {
		return INITIAL_WORKBENCH_STATE;
	}
	const tabs = normalizeTabs(record.tabs);
	if (record.open && tabs.length === 0) {
		// 不变量：展开的面板至少有一个标签；历史空标签展开态补一个初始「新标签页」。
		return { open: true, tabs: ["newtab:1"], active: "newtab:1" };
	}
	return {
		open: record.open,
		tabs,
		active: normalizeActive(record.active, tabs),
	};
}

/** 仅序列化 open / tabs / active；计划正文与全屏/单页临时状态绝不写入。 */
export function serializeWorkbenchState(state: WorkbenchState): string {
	const tabs = normalizeTabs(state.tabs);
	const active = normalizeActive(state.active, tabs);
	return JSON.stringify({
		version: WORKBENCH_STORAGE_VERSION,
		open: state.open,
		tabs,
		...(active === undefined ? {} : { active }),
	});
}

type StorageLike = Pick<Storage, "getItem" | "setItem">;

export function loadWorkbenchState(sessionId: string, storage?: StorageLike | null): WorkbenchState {
	const target = storage ?? defaultStorage();
	if (target === null || sessionId.length === 0) return INITIAL_WORKBENCH_STATE;
	try {
		return parseWorkbenchState(target.getItem(workbenchStorageKey(sessionId)));
	} catch {
		return INITIAL_WORKBENCH_STATE;
	}
}

export function saveWorkbenchState(sessionId: string, state: WorkbenchState, storage?: StorageLike | null): void {
	const target = storage ?? defaultStorage();
	if (target === null || sessionId.length === 0) return;
	try {
		target.setItem(workbenchStorageKey(sessionId), serializeWorkbenchState(state));
	} catch {
		// 隐私模式 / 配额满时不抛错；内存状态仍然生效。
	}
}

function defaultStorage(): StorageLike | null {
	try {
		return typeof window === "undefined" ? null : window.localStorage;
	} catch {
		return null;
	}
}

function nextNewTabKind(tabs: readonly WorkbenchTabKind[]): WorkbenchNewTabKind {
	let max = 0;
	for (const tab of tabs) {
		if (tab === "newtab") {
			max = Math.max(max, 1);
			continue;
		}
		if (isNewTabKind(tab)) {
			const seq = Number(tab.slice("newtab:".length));
			if (Number.isFinite(seq)) max = Math.max(max, seq);
		}
	}
	return `newtab:${max + 1}`;
}

/** 追加（若不存在）并激活标签；不改变 open（保持纯标签操作语义）。 */
export function addTab(state: WorkbenchState, kind: WorkbenchTabKind): WorkbenchState {
	const tabs = state.tabs.includes(kind) ? state.tabs : [...state.tabs, kind];
	return { open: state.open, tabs, active: kind };
}

/** 激活已存在的标签（不新建）。 */
export function activateTab(state: WorkbenchState, kind: WorkbenchTabKind): WorkbenchState {
	if (!state.tabs.includes(kind)) return state;
	return { open: true, tabs: state.tabs, active: kind };
}

/** 新建一个空白新标签页：每次点 + 都生成新的实例并追加到末尾、激活。 */
export function openNewTab(state: WorkbenchState): WorkbenchState {
	const kind = nextNewTabKind(state.tabs);
	return { open: true, tabs: [...state.tabs, kind], active: kind };
}

/** 打开资源：同类单例；若当前激活的是某个新标签页，则原地替换它；确保工作台展开。 */
export function openResource(state: WorkbenchState, kind: WorkbenchResourceKind): WorkbenchState {
	const active = state.active !== undefined && state.tabs.includes(state.active) ? state.active : undefined;
	if (active !== undefined && isNewTabKind(active)) {
		if (state.tabs.includes(kind)) {
			return { open: true, tabs: state.tabs.filter((tab) => tab !== active), active: kind };
		}
		return { open: true, tabs: state.tabs.map((tab) => (tab === active ? kind : tab)), active: kind };
	}
	const tabs = state.tabs.includes(kind) ? state.tabs : [...state.tabs, kind];
	return { open: true, tabs, active: kind };
}

/** 关闭指定标签：关激活项选相邻项；关最后一个标签时收起区域。 */
export function closeTab(state: WorkbenchState, kind: WorkbenchTabKind): WorkbenchState {
	const index = state.tabs.indexOf(kind);
	if (index < 0) return state;
	const tabs = state.tabs.filter((tab) => tab !== kind);
	if (tabs.length === 0) return { open: false, tabs: [], active: undefined };
	if (state.active !== kind) {
		return { open: state.open, tabs, active: normalizeActive(state.active, tabs) };
	}
	return { open: state.open, tabs, active: tabs[Math.min(index, tabs.length - 1)] };
}

/** 只保留目标标签并激活。 */
export function closeOtherTabs(state: WorkbenchState, kind: WorkbenchTabKind): WorkbenchState {
	if (!state.tabs.includes(kind)) return state;
	return { open: state.open, tabs: [kind], active: kind };
}

/** 关闭全部标签并收起区域。 */
export function closeAllTabs(_state: WorkbenchState): WorkbenchState {
	return { open: false, tabs: [], active: undefined };
}

/** 展开/收起切换：收起保留标签与激活项；展开时恢复合法激活项，没有标签则新建一个「新标签页」。 */
export function toggleOpen(state: WorkbenchState, open = !state.open): WorkbenchState {
	if (open === state.open) return state;
	if (!open) return { ...state, open: false };
	if (state.tabs.length === 0) return openNewTab({ ...state, open: true });
	return { open: true, tabs: state.tabs, active: normalizeActive(state.active, state.tabs) };
}
