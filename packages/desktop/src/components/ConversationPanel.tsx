import {
	forwardRef,
	useCallback,
	useEffect,
	useImperativeHandle,
	useMemo,
	useRef,
	useState,
	type JSX,
	type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import type { ChangeStats } from "@moros/core/core.ts";
import type { EventRecord } from "@moros/core/events/schema.ts";
import type {
	FileChangeSummary,
	GitChangeGroup,
	GitWorkspaceStatus,
	PlanPreviewInput,
	SessionView,
} from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { displayPath } from "../utils/format.ts";
import { useDebouncedValue } from "../hooks/use-debounced.ts";
import { useApp, type RunError } from "../store/state.tsx";
import {
	formatSubagentCounts,
	formatTodoCounts,
	subagentGroupCounts,
	todoCounts,
	type SubagentGroup,
	type TodoView,
} from "../utils/task-view.ts";
import { useT } from "../i18n/index.tsx";
import { Markdown } from "./Markdown.tsx";
import {
	ChevronLeftIcon,
	ChevronRightIcon,
	CircleAlertIcon,
	CopyIcon,
	DatabaseIcon,
	DiffIcon,
	FileIcon,
	FileTextIcon,
	FolderOpenIcon,
	GlobeIcon,
	ListTreeIcon,
	PlusIcon,
	SparklesIcon,
	XIcon,
} from "./Icons.tsx";
import { TodoItemList } from "./TodoCard.tsx";
import { SubagentMemberList } from "./SubagentGroupView.tsx";
import { TracePage } from "../views/TracePage.tsx";

/** 右侧面板页签类型；new 是新标签页启动器，plan 是计划 Markdown 预览，其余是按需打开的内容页。 */
type PanelTabKind = "new" | "overview" | "changes" | "artifacts" | "trace" | "plan";

interface PanelTabState {
	readonly id: string;
	readonly kind: PanelTabKind;
	/** plan 页签的 Markdown 正文。 */
	readonly text?: string;
	/** plan 页签对应的文档相对路径；批准前缺省。 */
	readonly path?: string | undefined;
}

/** 右侧面板对外暴露的命令式入口：计划卡点击虚线框时打开/更新计划预览页。 */
export interface ConversationPanelHandle {
	openPlanTab(input: PlanPreviewInput): void;
}

export interface ConversationPanelProps {
	readonly current: SessionView;
	readonly events: readonly EventRecord[];
	readonly open: boolean;
	readonly todo: TodoView | undefined;
	readonly subagent: SubagentGroup | undefined;
	readonly runError: RunError | undefined;
	readonly onClose: () => void;
}

interface TabMenuState {
	readonly id: string;
	readonly x: number;
	readonly y: number;
}

const CONTENT_TABS: readonly {
	readonly kind: Exclude<PanelTabKind, "new">;
	readonly label: string;
	readonly description: string;
	readonly icon: JSX.Element;
}[] = [
	{ kind: "overview", label: "概览", description: "会话、上下文与任务状态", icon: <SparklesIcon size={15} /> },
	{ kind: "changes", label: "变更", description: "快照与 Git 工作区变更", icon: <DiffIcon size={15} /> },
	{ kind: "artifacts", label: "产物", description: "本会话创建的文件", icon: <FileTextIcon size={15} /> },
	{ kind: "trace", label: "轨迹", description: "按回合展开的完整执行轨迹", icon: <ListTreeIcon size={15} /> },
];

function tabLabel(kind: PanelTabKind): string {
	if (kind === "new") return "新标签页";
	if (kind === "plan") return "计划";
	return CONTENT_TABS.find((tab) => tab.kind === kind)?.label ?? kind;
}

const GIT_GROUPS: readonly { readonly id: GitChangeGroup; readonly label: string }[] = [
	{ id: "staged", label: "已暂存" },
	{ id: "unstaged", label: "未暂存" },
	{ id: "untracked", label: "未跟踪" },
];

const MAX_CHANGE_ROWS = 8;

/** 产物条目：当前会话创建的文件，按路径去重。 */
interface Artifact {
	readonly path: string;
	readonly seq: number;
}

/** 按扩展名映射文件类型图标与颜色类。 */
function fileTypeIcon(path: string): { icon: JSX.Element; colorClass: string } {
	const ext = path.slice(path.lastIndexOf(".") + 1).toLowerCase();
	if (ext === "md" || ext === "txt" || ext === "docx" || ext === "doc") {
		return { icon: <FileTextIcon size={14} />, colorClass: "ft-doc" };
	}
	if (ext === "html" || ext === "htm") {
		return { icon: <GlobeIcon size={14} />, colorClass: "ft-web" };
	}
	if (ext === "sql" || ext === "json" || ext === "yaml" || ext === "yml" || ext === "toml") {
		return { icon: <DatabaseIcon size={14} />, colorClass: "ft-data" };
	}
	return { icon: <FileIcon size={14} />, colorClass: "ft-other" };
}

/**
 * 对话区右侧审阅台：概览、变更、产物与执行轨迹。
 * 面板收起时不卸载，本地页签状态随收起/展开保留。
 */
export const ConversationPanel = forwardRef<ConversationPanelHandle, ConversationPanelProps>(function ConversationPanel(
	{ current, events, open, todo, subagent, runError, onClose },
	ref,
): JSX.Element {
	const { state } = useApp();
	const t = useT();
	const nextTabId = useRef(2);
	const tabStripRef = useRef<HTMLDivElement | null>(null);
	const activeTabRef = useRef<HTMLDivElement | null>(null);
	const [tabs, setTabs] = useState<readonly PanelTabState[]>([{ id: "new-1", kind: "new" }]);
	const [activeId, setActiveId] = useState("new-1");
	const [branch, setBranch] = useState<string | undefined>(undefined);
	const [canScrollLeft, setCanScrollLeft] = useState(false);
	const [canScrollRight, setCanScrollRight] = useState(false);
	const [tabMenu, setTabMenu] = useState<TabMenuState | undefined>(undefined);
	const [tabMenuClosing, setTabMenuClosing] = useState(false);
	const tabMenuTimer = useRef<number | undefined>(undefined);
	const root = state.project?.root;
	const activeTab = tabs.find((tab) => tab.id === activeId) ?? tabs[0];
	const activeKind = activeTab?.kind ?? "new";

	useEffect(() => {
		if (!open || tabs.length > 0) return;
		const id = `new-${nextTabId.current++}`;
		setTabs([{ id, kind: "new" }]);
		setActiveId(id);
	}, [open, tabs.length]);

	// 计划预览是单例页签：已存在就更新正文/路径并激活，避免反复点击堆出多个相同页。
	const openPlanTab = useCallback(
		(input: PlanPreviewInput): void => {
			const existing = tabs.find((tab) => tab.kind === "plan");
			if (existing !== undefined) {
				setTabs((current) =>
					current.map((tab) => (tab.id === existing.id ? { ...tab, text: input.text, path: input.path } : tab)),
				);
				setActiveId(existing.id);
				return;
			}
			const id = `plan-${nextTabId.current++}`;
			setTabs((current) => [...current, { id, kind: "plan", text: input.text, path: input.path }]);
			setActiveId(id);
		},
		[tabs],
	);
	useImperativeHandle(ref, () => ({ openPlanTab }), [openPlanTab]);
	const tabNames = useMemo(() => {
		const names = new Map<string, string>();
		let newIndex = 0;
		for (const tab of tabs) {
			if (tab.kind === "new") {
				newIndex += 1;
				names.set(tab.id, t("新标签页 {index}", { index: newIndex }));
			} else {
				names.set(tab.id, t(tabLabel(tab.kind)));
			}
		}
		return names;
	}, [tabs, t]);

	const updateScrollButtons = useCallback(() => {
		const strip = tabStripRef.current;
		if (strip === null) return;
		setCanScrollLeft(strip.scrollLeft > 1);
		setCanScrollRight(strip.scrollLeft + strip.clientWidth < strip.scrollWidth - 1);
	}, []);

	useEffect(() => {
		const strip = tabStripRef.current;
		if (strip === null) return;
		updateScrollButtons();
		if (typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(updateScrollButtons);
		observer.observe(strip);
		return () => observer.disconnect();
	}, [tabs, updateScrollButtons]);

	useEffect(() => () => window.clearTimeout(tabMenuTimer.current), []);

	const closeTabMenu = (): void => {
		if (tabMenu === undefined) return;
		setTabMenuClosing(true);
		window.clearTimeout(tabMenuTimer.current);
		tabMenuTimer.current = window.setTimeout(() => {
			tabMenuTimer.current = undefined;
			setTabMenuClosing(false);
			setTabMenu(undefined);
		}, 120);
	};

	useEffect(() => {
		if (tabMenu === undefined) return;
		const close = (): void => closeTabMenu();
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") close();
		};
		window.addEventListener("pointerdown", close);
		window.addEventListener("keydown", onKeyDown);
		window.addEventListener("resize", close);
		window.addEventListener("scroll", close, true);
		return () => {
			window.removeEventListener("pointerdown", close);
			window.removeEventListener("keydown", onKeyDown);
			window.removeEventListener("resize", close);
			window.removeEventListener("scroll", close, true);
		};
	}, [tabMenu]);

	useEffect(() => {
		if (activeKind !== "overview" || root === undefined || !open) return;
		let cancelled = false;
		void call(window.moros.gitBranches(root))
			.then((info) => {
				if (!cancelled) setBranch(info.current);
			})
			.catch((error: unknown) => {
				if (!cancelled) setBranch(undefined);
				console.warn(`[moros] 无法读取 Git 分支：${errorMessage(error)}`);
			});
		return () => {
			cancelled = true;
		};
	}, [activeKind, root, open]);

	// 标签数量超出面板宽度时，把当前标签滚入可视区，避免关闭按钮被裁切。
	useEffect(() => {
		const strip = tabStripRef.current;
		const active = activeTabRef.current;
		if (strip === null || active === null) return;
		const stripRect = strip.getBoundingClientRect();
		const activeRect = active.getBoundingClientRect();
		if (activeRect.left < stripRect.left) {
			strip.scrollBy({ left: activeRect.left - stripRect.left - 8, behavior: "smooth" });
		} else if (activeRect.right > stripRect.right) {
			strip.scrollBy({ left: activeRect.right - stripRect.right + 8, behavior: "smooth" });
		}
	}, [activeId, tabs]);

	const artifacts = useMemo<readonly Artifact[]>(() => {
		const seen = new Set<string>();
		const result: Artifact[] = [];
		for (let index = events.length - 1; index >= 0; index -= 1) {
			const event = events[index];
			if (event?.type !== "file.changed" || event.payload.op !== "create") continue;
			const path = event.payload.path;
			if (seen.has(path)) continue;
			seen.add(path);
			result.push({ path, seq: event.seq });
		}
		return result;
	}, [events]);

	const openNewTab = (): void => {
		const id = `new-${nextTabId.current++}`;
		setTabs((previous) => [...previous, { id, kind: "new" }]);
		setActiveId(id);
	};

	const openContentTab = (kind: Exclude<PanelTabKind, "new">): void => {
		const id = `${kind}-${nextTabId.current++}`;
		setTabs((previous) => [...previous, { id, kind }]);
		setActiveId(id);
	};

	const scrollTabs = (direction: -1 | 1): void => {
		const strip = tabStripRef.current;
		if (strip === null) return;
		strip.scrollBy({ left: direction * Math.max(120, strip.clientWidth * 0.7), behavior: "smooth" });
	};

	const closeTab = (id: string): void => {
		const index = tabs.findIndex((tab) => tab.id === id);
		if (index < 0) return;
		const remaining = tabs.filter((tab) => tab.id !== id);
		if (remaining.length === 0) {
			setTabs([]);
			setActiveId("");
			closeTabMenu();
			onClose();
			return;
		}
		setTabs(remaining);
		if (activeId === id) {
			const next = remaining[Math.min(index, remaining.length - 1)];
			if (next !== undefined) setActiveId(next.id);
		}
	};

	const closeOtherTabs = (id: string): void => {
		const remaining = tabs.filter((tab) => tab.id === id);
		if (remaining.length === tabs.length) return;
		setTabs(remaining);
		if (!remaining.some((tab) => tab.id === activeId)) setActiveId(id);
		closeTabMenu();
	};

	const closeAllTabs = (): void => {
		setTabs([]);
		setActiveId("");
		closeTabMenu();
		onClose();
	};

	return (
		<aside
			className={`conversation-panel conv-workbench ${open ? "" : "is-collapsed"}`}
			aria-hidden={!open}
			inert={!open}
		>
			<div className="conv-workbench-tabbar">
				{canScrollLeft ? (
					<button
						type="button"
						className="conv-wb-scroll is-left"
						aria-label={t("向左滚动标签")}
						data-tooltip={t("向左滚动标签")}
						onClick={() => scrollTabs(-1)}
					>
						<ChevronLeftIcon size={13} />
					</button>
				) : null}
				<div
					className="conv-wb-tab-strip"
					ref={tabStripRef}
					role="tablist"
					aria-label={t("会话面板页签")}
					onScroll={updateScrollButtons}
				>
					{tabs.map((tab) => (
						<div
							ref={tab.id === activeId ? activeTabRef : undefined}
							className={`conv-wb-tab-item ${tab.id === activeId ? "is-active" : ""}`}
							key={tab.id}
							onContextMenu={(event) => {
								event.preventDefault();
								setActiveId(tab.id);
								setTabMenu({ id: tab.id, x: event.clientX, y: event.clientY });
							}}
						>
							<button
								type="button"
								role="tab"
								aria-selected={tab.id === activeId}
								className="conv-wb-tab-button"
								onClick={() => setActiveId(tab.id)}
							>
								{tabNames.get(tab.id) ?? t(tabLabel(tab.kind))}
							</button>
							<button
								type="button"
								className="conv-wb-tab-close"
								aria-label={t("关闭{tab}", { tab: tabNames.get(tab.id) ?? t(tabLabel(tab.kind)) })}
								data-tooltip={t("关闭")}
								onPointerDown={(event) => event.stopPropagation()}
								onClick={(event) => {
									event.stopPropagation();
									closeTab(tab.id);
								}}
							>
								<XIcon size={12} />
							</button>
						</div>
					))}
				</div>
				{canScrollRight ? (
					<button
						type="button"
						className="conv-wb-scroll is-right"
						aria-label={t("向右滚动标签")}
						data-tooltip={t("向右滚动标签")}
						onClick={() => scrollTabs(1)}
					>
						<ChevronRightIcon size={13} />
					</button>
				) : null}
				<button
					type="button"
					className="conv-wb-add"
					aria-label={t("新建标签页")}
					data-tooltip={t("新建标签页")}
					onClick={openNewTab}
				>
					<PlusIcon size={14} />
				</button>
			</div>

			<div className={`conv-wb-body ${activeKind === "trace" ? "is-trace" : ""}`} role="tabpanel">
				{activeKind === "new" ? <NewTabPanel onOpen={openContentTab} /> : null}
				{activeKind === "overview" ? (
					<OverviewPanel
						current={current}
						root={root}
						branch={branch}
						todo={todo}
						subagent={subagent}
						runError={runError}
					/>
				) : null}
				{activeKind === "changes" ? (
					<ChangesPanel active={open && activeKind === "changes"} current={current} root={root} />
				) : null}
				{activeKind === "artifacts" ? <ArtifactsPanel artifacts={artifacts} root={root} /> : null}
				{activeKind === "plan" ? <PlanPreview text={activeTab?.text ?? ""} path={activeTab?.path} /> : null}
				{activeKind === "trace" ? <TracePage embedded /> : null}
			</div>
			{tabMenu === undefined ? null : (
				<TabContextMenu x={tabMenu.x} y={tabMenu.y} closing={tabMenuClosing}>
					<TabMenuItem
						icon={<XIcon size={13} />}
						label={t("关闭标签")}
						onClick={() => {
							closeTab(tabMenu.id);
							closeTabMenu();
						}}
					/>
					<TabMenuItem
						icon={<XIcon size={13} />}
						label={t("关闭其他标签")}
						onClick={() => closeOtherTabs(tabMenu.id)}
					/>
					<TabMenuItem icon={<XIcon size={13} />} label={t("关闭所有标签")} onClick={closeAllTabs} />
				</TabContextMenu>
			)}
		</aside>
	);
});

/** 计划 Markdown 预览：文件路径（批准前显示「计划预览」）+ 渲染后的正文。 */
function PlanPreview({ text, path }: { readonly text: string; readonly path?: string | undefined }): JSX.Element {
	const t = useT();
	return (
		<div className="plan-preview">
			<div className="plan-preview-file">
				<FileTextIcon size={13} />
				<span>{path ?? t("计划预览")}</span>
			</div>
			<Markdown text={text} className="plan-preview-md" />
		</div>
	);
}

function TabContextMenu({
	x,
	y,
	closing,
	children,
}: {
	readonly x: number;
	readonly y: number;
	readonly closing: boolean;
	readonly children: ReactNode;
}): JSX.Element {
	const menuRef = useRef<HTMLDivElement | null>(null);
	const [style, setStyle] = useState<{ top: number; left: number }>({ top: -9999, left: -9999 });
	useEffect(() => {
		const menu = menuRef.current;
		if (menu === null) return;
		const left = Math.min(x, window.innerWidth - menu.offsetWidth - 8);
		const top = Math.min(y, window.innerHeight - menu.offsetHeight - 8);
		setStyle({ top: Math.max(8, top), left: Math.max(8, left) });
	}, [x, y]);
	return createPortal(
		<div
			ref={menuRef}
			className={`row-menu menu-portal menu-surface ${closing ? "is-closing" : ""}`}
			role="menu"
			data-menu-direction="down"
			style={style}
			onPointerDown={(event) => event.stopPropagation()}
			onClick={(event) => event.stopPropagation()}
		>
			{children}
		</div>,
		document.body,
	);
}

function TabMenuItem({
	icon,
	label,
	onClick,
}: {
	readonly icon: ReactNode;
	readonly label: string;
	readonly onClick: () => void;
}): JSX.Element {
	return (
		<button type="button" className="row-menu-item" role="menuitem" onClick={onClick}>
			{icon}
			<span>{label}</span>
		</button>
	);
}

function PanelSection({ title, children }: { readonly title: string; readonly children: ReactNode }): JSX.Element {
	return (
		<section className="panel-section">
			<h3>{title}</h3>
			{children}
		</section>
	);
}

function PanelMetric({ label, value }: { readonly label: string; readonly value: string }): JSX.Element {
	return (
		<div className="panel-metric">
			<span>{label}</span>
			<strong>{value}</strong>
		</div>
	);
}

function NewTabPanel({ onOpen }: { readonly onOpen: (kind: Exclude<PanelTabKind, "new">) => void }): JSX.Element {
	const t = useT();
	return (
		<section className="new-tab-panel" aria-label={t("新标签页")}>
			<div className="launcher-grid">
				{CONTENT_TABS.map((item) => (
					<button
						key={item.kind}
						type="button"
						className="launcher-card"
						aria-label={t("打开{tab}", { tab: t(item.label) })}
						onClick={() => onOpen(item.kind)}
					>
						<span className="launcher-card-icon">{item.icon}</span>
						<span className="launcher-card-copy">
							<strong>{t(item.label)}</strong>
							<small>{t(item.description)}</small>
						</span>
					</button>
				))}
			</div>
		</section>
	);
}

function OverviewPanel({
	current,
	root,
	branch,
	todo,
	subagent,
	runError,
}: {
	readonly current: SessionView;
	readonly root: string | undefined;
	readonly branch: string | undefined;
	readonly todo: TodoView | undefined;
	readonly subagent: SubagentGroup | undefined;
	readonly runError: RunError | undefined;
}): JSX.Element {
	const t = useT();
	const { state } = useApp();
	const project = state.project;
	const metrics = current.metrics;
	const todoStats = todo === undefined ? undefined : todoCounts(todo.items);
	const subagentStats = subagent === undefined ? undefined : subagentGroupCounts(subagent);
	const targetLabel = project?.target.kind === "tasks" ? t("任务") : t("工作区");

	return (
		<>
			<PanelSection title={t("会话信息")}>
				<div className="panel-detail-list">
					<div className="panel-detail-row">
						<span>{t("工作区")}</span>
						<strong>{targetLabel}</strong>
					</div>
					<div className="panel-detail-row" data-tooltip={root}>
						<span>{t("工作区")}</span>
						<strong>{project?.name ?? "—"}</strong>
					</div>
					<div className="panel-detail-row">
						<span>{t("分支")}</span>
						<strong>{branch ?? "—"}</strong>
					</div>
					<div className="panel-detail-row">
						<span>{t("会话 ID")}</span>
						<strong className="panel-mono">{current.meta.id.slice(0, 12)}</strong>
					</div>
					{current.readOnly === true ? <div className="inline-notice notice-warn">{t("只读会话")}</div> : null}
				</div>
			</PanelSection>

			<PanelSection title={t("上下文")}>
				<div className="panel-metrics">
					<PanelMetric label={t("已用")} value={metrics.contextUsed.toLocaleString()} />
					<PanelMetric label={t("缓存命中")} value={`${Math.round(metrics.cacheHitRate * 100)}%`} />
					<PanelMetric label={t("输入")} value={metrics.inputTokens.toLocaleString()} />
					<PanelMetric label={t("输出")} value={metrics.outputTokens.toLocaleString()} />
				</div>
			</PanelSection>

			<PanelSection title={t("当前任务")}>
				{todo === undefined || todo.items.length === 0 ? (
					<div className="conv-wb-empty">{t("暂无待办")}</div>
				) : (
					<>
						<div className="panel-counts">{formatTodoCounts(todoStats ?? todoCounts(todo.items))}</div>
						<TodoItemList view={todo} running={current.running === true} />
					</>
				)}
			</PanelSection>

			<PanelSection title={t("子任务")}>
				{subagent === undefined || subagent.members.length === 0 ? (
					<div className="conv-wb-empty">{t("暂无子任务")}</div>
				) : (
					<>
						<div className="panel-counts">{formatSubagentCounts(subagentStats ?? subagentGroupCounts(subagent))}</div>
						<SubagentMemberList members={subagent.members} />
					</>
				)}
			</PanelSection>

			{runError === undefined ? null : (
				<PanelSection title={t("运行错误")}>
					<div className="inline-notice notice-error">
						<CircleAlertIcon size={13} />
						<span>{runError.text}</span>
					</div>
				</PanelSection>
			)}
		</>
	);
}

function ChangesPanel({
	active,
	current,
	root,
}: {
	readonly active: boolean;
	readonly current: SessionView;
	readonly root: string | undefined;
}): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const [changes, setChanges] = useState<readonly FileChangeSummary[]>([]);
	const [stats, setStats] = useState<ChangeStats | undefined>(undefined);
	const [gitStatus, setGitStatus] = useState<GitWorkspaceStatus | undefined>(undefined);
	const [error, setError] = useState<string | undefined>(undefined);
	const [version, setVersion] = useState(0);
	const lastSeq = state.eventCursors[current.meta.id]?.lastSeq ?? 0;
	const debouncedSeq = useDebouncedValue(lastSeq, 300);

	useEffect(() => {
		if (!active) return;
		let cancelled = false;
		void (async () => {
			try {
				const [items, changeStats] = await Promise.all([
					call(window.moros.sessionsChanges(current.meta.id)),
					call(window.moros.sessionsChangeStats(current.meta.id)),
				]);
				if (cancelled) return;
				setChanges(items);
				setStats(changeStats);
			} catch (loadError) {
				if (!cancelled) setError(errorMessage(loadError));
			}
			try {
				if (root === undefined) return;
				const status = await call(window.moros.gitWorkspaceStatus(root));
				if (!cancelled) setGitStatus(status);
			} catch {
				if (!cancelled) setGitStatus(undefined);
			}
		})();
		return () => {
			cancelled = true;
		};
	}, [active, current.meta.id, root, debouncedSeq, version]);

	const openSnapshot = (path: string): void => {
		dispatch({ type: "page", page: "changes", focus: { kind: "snapshot", path } });
	};
	const openGit = (group: GitChangeGroup, path: string): void => {
		dispatch({ type: "page", page: "changes", focus: { kind: "git", group, path } });
	};

	const recentChanges = [...changes].reverse().slice(0, MAX_CHANGE_ROWS);
	const gitRows =
		gitStatus === undefined
			? []
			: GIT_GROUPS.flatMap(({ id, label }) => gitStatus[id].map((item) => ({ ...item, group: id, label })));

	return (
		<>
			<div className="panel-refresh-row">
				<button type="button" className="ghost-button small" onClick={() => setVersion((value) => value + 1)}>
					{t("刷新")}
				</button>
			</div>
			{error === undefined ? null : <div className="inline-notice notice-error">{error}</div>}

			<PanelSection title={t("Moros 快照")}>
				<div className="panel-metrics">
					<PanelMetric label={t("文件")} value={String(stats?.files ?? 0)} />
					{(stats?.added ?? 0) > 0 ? <PanelMetric label={t("新增")} value={`+${stats?.added}`} /> : null}
					{(stats?.removed ?? 0) > 0 ? <PanelMetric label={t("删除")} value={`−${stats?.removed}`} /> : null}
				</div>
				{recentChanges.length === 0 ? (
					<div className="conv-wb-empty">{t("当前会话还没有文件变更")}</div>
				) : (
					<div className="panel-rows">
						{recentChanges.map((change) => (
							<button
								key={change.seq}
								type="button"
								className="panel-row"
								onClick={() => openSnapshot(change.path)}
								data-tooltip={change.path}
							>
								<span className={`file-op op-${change.op}`}>
									{t(change.op === "create" ? "新建" : change.op === "delete" ? "删除" : "修改")}
								</span>
								<span>{displayPath(change.path)}</span>
								<ChevronRightIcon size={12} />
							</button>
						))}
						{changes.length > MAX_CHANGE_ROWS ? (
							<button
								type="button"
								className="ghost-button small"
								onClick={() => dispatch({ type: "page", page: "changes" })}
							>
								{t("查看全部")}
							</button>
						) : null}
					</div>
				)}
			</PanelSection>

			<PanelSection title={t("Git 工作区")}>
				<div className="panel-metrics">
					{GIT_GROUPS.map((group) => (
						<PanelMetric key={group.id} label={t(group.label)} value={String(gitStatus?.[group.id].length ?? 0)} />
					))}
				</div>
				{gitRows.length === 0 ? (
					<div className="conv-wb-empty">{t("工作区没有 Git 变更")}</div>
				) : (
					<div className="panel-rows">
						{gitRows.slice(0, MAX_CHANGE_ROWS).map((item) => (
							<button
								key={`${item.group}:${item.path}`}
								type="button"
								className="panel-row"
								onClick={() => openGit(item.group, item.path)}
								data-tooltip={item.path}
							>
								<span className="panel-row-tag">{t(item.label)}</span>
								<span>{displayPath(item.path)}</span>
								<ChevronRightIcon size={12} />
							</button>
						))}
						{gitRows.length > MAX_CHANGE_ROWS ? (
							<button
								type="button"
								className="ghost-button small"
								onClick={() => dispatch({ type: "page", page: "changes" })}
							>
								{t("查看全部")}
							</button>
						) : null}
					</div>
				)}
			</PanelSection>
		</>
	);
}

function ArtifactsPanel({
	artifacts,
	root,
}: {
	readonly artifacts: readonly Artifact[];
	readonly root: string | undefined;
}): JSX.Element {
	const { dispatch } = useApp();
	const t = useT();
	const report = (error: unknown): void => console.error(`[moros] ${errorMessage(error)}`);

	const openFile = (path: string): void => {
		dispatch({ type: "page", page: "files", focus: { kind: "file", path } });
	};
	const copyPath = (path: string): void => {
		void call(window.moros.copyText(path)).catch(report);
	};
	const revealFile = (path: string): void => {
		void call(window.moros.revealWorkspaceFile(path)).catch(report);
	};

	return (
		<PanelSection title={t("产物")}>
			{artifacts.length === 0 ? (
				<div className="conv-wb-empty">{t("暂无产物")}</div>
			) : (
				<div className="panel-rows">
					{artifacts.map((artifact) => {
						const { icon, colorClass } = fileTypeIcon(artifact.path);
						return (
							<div className={`conv-wb-artifact-row ${colorClass}`} key={artifact.seq}>
								<button
									type="button"
									className="conv-wb-artifact-open"
									onClick={() => openFile(artifact.path)}
									data-tooltip={artifact.path}
								>
									{icon}
									<span>{displayPath(artifact.path)}</span>
								</button>
								<button
									type="button"
									className="icon-button small"
									aria-label={t("复制路径")}
									data-tooltip={t("复制路径")}
									onClick={() => copyPath(artifact.path)}
								>
									<CopyIcon size={12} />
								</button>
								<button
									type="button"
									className="icon-button small"
									aria-label={t("在文件管理器中显示")}
									data-tooltip={t("在文件管理器中显示")}
									disabled={root === undefined}
									onClick={() => revealFile(artifact.path)}
								>
									<FolderOpenIcon size={12} />
								</button>
							</div>
						);
					})}
				</div>
			)}
		</PanelSection>
	);
}
