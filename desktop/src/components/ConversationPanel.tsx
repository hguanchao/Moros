import {
	forwardRef,
	useCallback,
	useEffect,
	useImperativeHandle,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type JSX,
	type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import type { EventRecord } from "@moros/core/events/schema.ts";
import type { PlanPreviewInput, SessionView } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { displayPath } from "../utils/format.ts";
import {
	closeAllTabs,
	closeOtherTabs,
	closeTab,
	openResource,
	type WorkbenchState,
	type WorkbenchTabKind,
} from "../utils/workbench.ts";
import { useT } from "../i18n/index.tsx";
import { useApp } from "../store/state.tsx";
import { Markdown } from "./Markdown.tsx";
import {
	ChevronLeftIcon,
	ChevronRightIcon,
	CopyIcon,
	DatabaseIcon,
	DiffIcon,
	FileIcon,
	FileTextIcon,
	FolderOpenIcon,
	GlobeIcon,
	ListChecksIcon,
	ListTreeIcon,
	Maximize2Icon,
	Minimize2Icon,
	PanelRightCloseIcon,
	PlusIcon,
	XIcon,
} from "./Icons.tsx";
import { TracePage } from "../views/TracePage.tsx";
import { ChangesPage } from "../views/ChangesPage.tsx";
import { FilesPage } from "../views/FilesPage.tsx";

/** 右侧面板对外暴露的命令式入口：计划卡点击虚线框时打开/更新计划预览标签。 */
export interface ConversationPanelHandle {
	openPlanTab(input: PlanPreviewInput): void;
}

export interface ConversationPanelProps {
	readonly current: SessionView;
	readonly events: readonly EventRecord[];
	readonly workbench: WorkbenchState;
	readonly onWorkbenchChange: (next: WorkbenchState) => void;
	readonly isFullscreen: boolean;
	readonly onToggleFullscreen: () => void;
	/** 收起面板（open=false，保留标签，下次打开恢复）。 */
	readonly onClose: () => void;
}

interface ContextMenuState {
	readonly kind: WorkbenchTabKind;
	readonly x: number;
	readonly y: number;
}

interface ResourceMenuState {
	readonly x: number;
	readonly y: number;
}

/** 产物条目：当前会话创建的文件，按路径去重。 */
interface Artifact {
	readonly path: string;
	readonly seq: number;
}

interface TabMetaItem {
	readonly label: string;
	readonly description: string;
	readonly icon: JSX.Element;
}

const TAB_META: Readonly<Record<WorkbenchTabKind, TabMetaItem>> = {
	changes: { label: "变更", description: "快照与 Git 变更", icon: <DiffIcon size={15} /> },
	files: { label: "文件", description: "工作区树与预览", icon: <FolderOpenIcon size={15} /> },
	artifacts: { label: "产物", description: "本会话创建的文件", icon: <FileTextIcon size={15} /> },
	trace: { label: "轨迹", description: "按回合执行轨迹", icon: <ListTreeIcon size={15} /> },
	plan: { label: "计划", description: "计划 Markdown 预览", icon: <ListChecksIcon size={15} /> },
};

const ALL_TAB_KINDS: readonly WorkbenchTabKind[] = ["changes", "files", "artifacts", "trace", "plan"];
/** 启动器只放 4 个 2×2 卡片；计划从计划卡或 `+` 菜单打开。 */
const LAUNCHER_KINDS: readonly WorkbenchTabKind[] = ["changes", "files", "artifacts", "trace"];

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

/** 从事件流兜底找最近一次计划工具提交及对应批准路径；供从 `+` 菜单直接打开“计划”时使用。 */
export function latestPlanFromEvents(events: readonly EventRecord[]): PlanPreviewInput | undefined {
	for (let index = events.length - 1; index >= 0; index -= 1) {
		const event = events[index];
		if (event?.type !== "tool.call" || event.payload.tool !== "plan") continue;
		const args =
			typeof event.payload.args === "object" && event.payload.args !== null
				? (event.payload.args as Record<string, unknown>)
				: undefined;
		const text = typeof args?.plan === "string" ? args.plan : undefined;
		if (text === undefined) continue;
		let path: string | undefined;
		for (let j = events.length - 1; j >= index; j -= 1) {
			const later = events[j];
			if (later?.type === "plan.approved" && later.payload.toolCallId === event.payload.toolCallId) {
				path = later.payload.path;
				break;
			}
		}
		return { text, ...(path === undefined ? {} : { path }) };
	}
	return undefined;
}

/**
 * 对话区右侧会话资源工作台：变更、文件、产物、轨迹、计划五类单例标签。
 * 收起或切换全屏时不卸载自身与已打开标签，保留内部视图状态、对话滚动与输入草稿。
 */
export const ConversationPanel = forwardRef<ConversationPanelHandle, ConversationPanelProps>(function ConversationPanel(
	{ current, events, workbench, onWorkbenchChange, isFullscreen, onToggleFullscreen, onClose },
	ref,
): JSX.Element {
	const t = useT();
	const { state: appState } = useApp();
	const open = workbench.open;
	const root = appState.project?.root;
	const tabStripRef = useRef<HTMLDivElement | null>(null);
	const activeTabRef = useRef<HTMLDivElement | null>(null);
	const activeKindRef = useRef<WorkbenchTabKind | undefined>(undefined);
	const resourceButtonRef = useRef<HTMLButtonElement | null>(null);
	const lastMenuTriggerRef = useRef<HTMLElement | null>(null);
	const fileFocusNonce = useRef(0);
	const [canScrollLeft, setCanScrollLeft] = useState(false);
	const [canScrollRight, setCanScrollRight] = useState(false);
	const [tabMenu, setTabMenu] = useState<ContextMenuState | undefined>(undefined);
	const [resourceMenu, setResourceMenu] = useState<ResourceMenuState | undefined>(undefined);
	const [planPreview, setPlanPreview] = useState<PlanPreviewInput | undefined>(undefined);
	const [fileFocus, setFileFocus] = useState<{ readonly path: string; readonly nonce: number } | undefined>(undefined);

	const tabs = workbench.tabs;
	const activeKind = workbench.active !== undefined && tabs.includes(workbench.active) ? workbench.active : undefined;
	activeKindRef.current = activeKind;

	// 切换会话时清理会话内临时态（计划临时正文与产物焦点），持久化状态由宿主按 sessionId 恢复。
	useEffect(() => {
		setPlanPreview(undefined);
		setFileFocus(undefined);
		setTabMenu(undefined);
		setResourceMenu(undefined);
	}, [current.meta.id]);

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
	}, [tabs.length, open, updateScrollButtons]);

	// 标签数量超出面板宽度时，把当前标签滚入可视区，避免关闭按钮被裁切。
	useEffect(() => {
		const strip = tabStripRef.current;
		const active = activeTabRef.current;
		if (strip === null || active === null || typeof active.getBoundingClientRect !== "function") return;
		const stripRect = strip.getBoundingClientRect();
		const activeRect = active.getBoundingClientRect();
		if (stripRect.width === 0 || activeRect.width === 0) return;
		if (activeRect.left < stripRect.left) {
			strip.scrollBy({ left: activeRect.left - stripRect.left - 8, behavior: "smooth" });
		} else if (activeRect.right > stripRect.right) {
			strip.scrollBy({ left: activeRect.right - stripRect.right + 8, behavior: "smooth" });
		}
	}, [activeKind, tabs]);

	const openPlanTab = useCallback(
		(input: PlanPreviewInput): void => {
			setPlanPreview({ text: input.text, ...(input.path !== undefined ? { path: input.path } : {}) });
			onWorkbenchChange(openResource(workbench, "plan"));
		},
		[onWorkbenchChange, workbench],
	);
	useImperativeHandle(ref, () => ({ openPlanTab }), [openPlanTab]);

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

	const openArtifactFile = (path: string): void => {
		fileFocusNonce.current += 1;
		setFileFocus({ path, nonce: fileFocusNonce.current });
		onWorkbenchChange(openResource(workbench, "files"));
	};

	const openTabKind = (kind: WorkbenchTabKind): void => {
		setResourceMenu(undefined);
		onWorkbenchChange(openResource(workbench, kind));
	};

	const scrollTabs = (direction: -1 | 1): void => {
		const strip = tabStripRef.current;
		if (strip === null) return;
		strip.scrollBy({ left: direction * Math.max(120, strip.clientWidth * 0.7), behavior: "smooth" });
	};

	const closeMenus = (restoreFocus = false): void => {
		setTabMenu(undefined);
		setResourceMenu(undefined);
		if (restoreFocus) lastMenuTriggerRef.current?.focus();
	};

	const closeTabMenuKind = (kind: WorkbenchTabKind): void => {
		onWorkbenchChange(closeTab(workbench, kind));
	};

	const closeOtherTabMenuKind = (kind: WorkbenchTabKind): void => {
		setTabMenu(undefined);
		onWorkbenchChange(closeOtherTabs(workbench, kind));
		lastMenuTriggerRef.current?.focus();
	};

	const closeAllTabMenuKinds = (): void => {
		setTabMenu(undefined);
		onWorkbenchChange(closeAllTabs(workbench));
	};

	const derivedPlan = useMemo(() => latestPlanFromEvents(events), [events]);
	const shownPlan: PlanPreviewInput | undefined = planPreview ?? derivedPlan;

	return (
		<aside
			className={`conversation-panel conv-workbench ${open ? "" : "is-collapsed"} ${open && isFullscreen ? "is-fullscreen" : ""}`}
			aria-label={t("工作台")}
			aria-hidden={!open}
			inert={!open}
		>
			<div className="conv-workbench-tabbar">
				{isFullscreen ? (
					<button
						type="button"
						className="conv-wb-back-chat"
						aria-label={t("返回对话")}
						data-tooltip={t("返回对话")}
						onClick={onClose}
					>
						<ChevronLeftIcon size={14} />
						<span>{t("返回对话")}</span>
					</button>
				) : null}
				{canScrollLeft ? (
					<button
						type="button"
						className="conv-wb-scroll"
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
					aria-label={t("工作台标签")}
					onScroll={updateScrollButtons}
				>
					{tabs.map((kind) => {
						const label = t(TAB_META[kind].label);
						const isActive = activeKind === kind;
						return (
							<div
								ref={isActive ? activeTabRef : undefined}
								className={`conv-wb-tab-item ${isActive ? "is-active" : ""}`}
								key={kind}
								onContextMenu={(event) => {
									event.preventDefault();
									lastMenuTriggerRef.current =
										event.currentTarget.querySelector<HTMLButtonElement>(".conv-wb-tab-button");
									setResourceMenu(undefined);
									setTabMenu({ kind, x: event.clientX, y: event.clientY });
								}}
							>
								<button
									type="button"
									role="tab"
									aria-selected={isActive}
									className="conv-wb-tab-button"
									onClick={() => onWorkbenchChange(openResource(workbench, kind))}
								>
									{label}
								</button>
								<button
									type="button"
									className="conv-wb-tab-close"
									aria-label={t("关闭{tab}", { tab: label })}
									data-tooltip={t("关闭")}
									onPointerDown={(event) => event.stopPropagation()}
									onClick={(event) => {
										event.stopPropagation();
										closeTabMenuKind(kind);
									}}
								>
									<XIcon size={12} />
								</button>
							</div>
						);
					})}
				</div>
				{canScrollRight ? (
					<button
						type="button"
						className="conv-wb-scroll"
						aria-label={t("向右滚动标签")}
						data-tooltip={t("向右滚动标签")}
						onClick={() => scrollTabs(1)}
					>
						<ChevronRightIcon size={13} />
					</button>
				) : null}
				<div className="conv-wb-controls">
					<button
						ref={resourceButtonRef}
						type="button"
						className={`conv-wb-control-button ${resourceMenu !== undefined ? "is-active" : ""}`}
						aria-label={t("打开资源")}
						data-tooltip={t("打开资源")}
						aria-haspopup="menu"
						aria-expanded={resourceMenu !== undefined}
						onClick={(event) => {
							lastMenuTriggerRef.current = event.currentTarget;
							setTabMenu(undefined);
							if (resourceMenu !== undefined) {
								setResourceMenu(undefined);
								return;
							}
							const rect = event.currentTarget.getBoundingClientRect();
							setResourceMenu({ x: rect.right - 188, y: rect.bottom + 4 });
						}}
					>
						<PlusIcon size={14} />
					</button>
					<button
						type="button"
						className="conv-wb-control-button"
						aria-label={isFullscreen ? t("还原") : t("全屏")}
						data-tooltip={isFullscreen ? t("还原") : t("全屏")}
						onClick={onToggleFullscreen}
					>
						{isFullscreen ? <Minimize2Icon size={14} /> : <Maximize2Icon size={14} />}
					</button>
					<button
						type="button"
						className="conv-wb-control-button"
						aria-label={t("收起工作台")}
						data-tooltip={t("收起工作台")}
						onClick={onClose}
					>
						<PanelRightCloseIcon size={14} />
					</button>
				</div>
			</div>

			<div className="conv-wb-body">
				{activeKind === undefined ? (
					<div className="conv-wb-launcher">
						<div className="launcher-grid" role="group" aria-label={t("选择要打开的资源")}>
							{LAUNCHER_KINDS.map((kind) => {
								const item = TAB_META[kind];
								return (
									<button
										key={kind}
										type="button"
										className="launcher-card"
										aria-label={t("打开{tab}", { tab: t(item.label) })}
										onClick={() => onWorkbenchChange(openResource(workbench, kind))}
									>
										<span className="launcher-card-icon">{item.icon}</span>
										<span className="launcher-card-copy">
											<strong>{t(item.label)}</strong>
											<small>{t(item.description)}</small>
										</span>
									</button>
								);
							})}
						</div>
					</div>
				) : null}

				{tabs.map((kind) => {
					const paneActive = open && activeKind === kind;
					const paneHidden = activeKind !== kind;
					return (
						<div
							key={kind}
							className={`conv-wb-pane conv-wb-pane-${kind}`}
							role="tabpanel"
							aria-label={t(TAB_META[kind].label)}
							hidden={paneHidden}
						>
							{kind === "changes" ? <ChangesPage embedded active={paneActive} /> : null}
							{kind === "files" ? <FilesPage embedded active={paneActive} focusRequest={fileFocus} /> : null}
							{kind === "artifacts" ? (
								<ArtifactsPanel artifacts={artifacts} root={root} onOpenFile={openArtifactFile} />
							) : null}
							{kind === "trace" ? (
								<TracePage
									embedded
									active={paneActive}
									onToggleFullscreen={onToggleFullscreen}
									onLocateInConversation={onClose}
								/>
							) : null}
							{kind === "plan" ? (
								<div className="conv-wb-scroll-body">
									{shownPlan === undefined ? (
										<div className="page-empty conv-wb-plan-empty">
											<ListChecksIcon size={20} />
											<p>{t("暂无计划")}</p>
											<span>{t("从对话中的计划卡打开预览，或在计划模式提交计划")}</span>
										</div>
									) : (
										<PlanPreview text={shownPlan.text} path={shownPlan.path} />
									)}
								</div>
							) : null}
						</div>
					);
				})}
			</div>

			{tabMenu === undefined ? null : (
				<WorkbenchMenu x={tabMenu.x} y={tabMenu.y} ariaLabel={t("标签操作")} onClose={() => closeMenus(true)}>
					<TabMenuItem
						icon={<XIcon size={13} />}
						label={t("关闭")}
						onClick={() => {
							closeMenus(true);
							closeTabMenuKind(tabMenu.kind);
						}}
					/>
					<TabMenuItem
						icon={<XIcon size={13} />}
						label={t("关闭其他")}
						disabled={tabs.length <= 1}
						onClick={() => closeOtherTabMenuKind(tabMenu.kind)}
					/>
					<TabMenuItem icon={<XIcon size={13} />} label={t("关闭全部")} onClick={closeAllTabMenuKinds} />
				</WorkbenchMenu>
			)}
			{resourceMenu === undefined ? null : (
				<WorkbenchMenu x={resourceMenu.x} y={resourceMenu.y} ariaLabel={t("打开资源")} onClose={() => closeMenus(true)}>
					{ALL_TAB_KINDS.map((kind) => (
						<TabMenuItem
							key={kind}
							icon={TAB_META[kind].icon}
							label={t(TAB_META[kind].label)}
							ariaLabel={t("打开{tab}", { tab: t(TAB_META[kind].label) })}
							onClick={() => {
								closeMenus(true);
								openTabKind(kind);
							}}
						/>
					))}
				</WorkbenchMenu>
			)}
		</aside>
	);
});

function ArtifactsPanel({
	artifacts,
	root,
	onOpenFile,
}: {
	readonly artifacts: readonly Artifact[];
	readonly root: string | undefined;
	readonly onOpenFile: (path: string) => void;
}): JSX.Element {
	const t = useT();
	const report = (error: unknown): void => console.error(`[moros] ${errorMessage(error)}`);

	const copyPath = (path: string): void => {
		void call(window.moros.copyText(path)).catch(report);
	};
	const revealFile = (path: string): void => {
		void call(window.moros.revealWorkspaceFile(path)).catch(report);
	};

	return (
		<div className="conv-wb-artifact-scroll">
			{artifacts.length === 0 ? (
				<div className="conv-wb-empty">{t("暂无产物")}</div>
			) : (
				<div className="conv-wb-artifact-list">
					{artifacts.map((artifact) => {
						const { icon, colorClass } = fileTypeIcon(artifact.path);
						return (
							<div className={`conv-wb-artifact-row ${colorClass}`} key={artifact.path}>
								<button
									type="button"
									className="conv-wb-artifact-open"
									onClick={() => onOpenFile(artifact.path)}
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
		</div>
	);
}

/** 计划 Markdown 预览：文件路径（批准前显示「计划预览」）+ 渲染后的正文。 */
function PlanPreview({ text, path }: { readonly text: string; readonly path?: string | undefined }): JSX.Element {
	const t = useT();
	return (
		<div className="plan-preview">
			<div className="plan-preview-file">
				<FileTextIcon size={13} />
				<span data-tooltip={path ?? t("计划预览")}>{path ?? t("计划预览")}</span>
			</div>
			<Markdown text={text} className="plan-preview-md" />
		</div>
	);
}

/**
 * 复用 `.row-menu` 样式的固定定位浮层菜单：
 * - 打开即聚焦第一个可用菜单项，支持上下键/Home/End 与 Tab 离开关闭；
 * - Escape 在 window capture 阶段拦截并 stopPropagation，绝不连带收起工作台；
 * - 位置自动夹在视口内，避免窄面板或贴右/贴底时被裁切。
 */
function WorkbenchMenu({
	x,
	y,
	ariaLabel,
	onClose,
	children,
}: {
	readonly x: number;
	readonly y: number;
	readonly ariaLabel: string;
	readonly onClose: () => void;
	readonly children: ReactNode;
}): JSX.Element {
	const menuRef = useRef<HTMLDivElement | null>(null);
	const onCloseRef = useRef(onClose);
	onCloseRef.current = onClose;
	const [style, setStyle] = useState<{ top: number; left: number }>({ top: -9999, left: -9999 });

	useLayoutEffect(() => {
		const menu = menuRef.current;
		if (menu === null) return;
		const left = Math.max(8, Math.min(x, window.innerWidth - menu.offsetWidth - 8));
		const top = Math.max(8, Math.min(y, window.innerHeight - menu.offsetHeight - 8));
		setStyle({ top, left });
	}, [x, y]);

	useEffect(() => {
		const menu = menuRef.current;
		if (menu === null) return;
		menu.querySelector<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)')?.focus();

		const enabledItems = (): HTMLButtonElement[] =>
			Array.from(menu.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)'));

		const onPointerDown = (event: PointerEvent): void => {
			if (menuRef.current !== null && !menuRef.current.contains(event.target as Node)) onCloseRef.current();
		};
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") {
				event.preventDefault();
				event.stopPropagation();
				onCloseRef.current();
				return;
			}
			if (event.key === "Tab") {
				onCloseRef.current();
				return;
			}
			if (!menuRef.current?.contains(document.activeElement)) return;
			if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Home" || event.key === "End") {
				event.preventDefault();
				event.stopPropagation();
				const items = enabledItems();
				if (items.length === 0) return;
				const index = items.findIndex((item) => item === document.activeElement);
				const nextIndex =
					event.key === "Home"
						? 0
						: event.key === "End"
							? items.length - 1
							: event.key === "ArrowDown"
								? index < 0
									? 0
									: (index + 1) % items.length
								: index < 0
									? items.length - 1
									: (index - 1 + items.length) % items.length;
				items[nextIndex]?.focus();
			}
		};
		const closeOnViewportChange = (): void => onCloseRef.current();

		window.addEventListener("pointerdown", onPointerDown, true);
		window.addEventListener("keydown", onKeyDown, true);
		window.addEventListener("resize", closeOnViewportChange);
		window.addEventListener("scroll", closeOnViewportChange, true);
		return () => {
			window.removeEventListener("pointerdown", onPointerDown, true);
			window.removeEventListener("keydown", onKeyDown, true);
			window.removeEventListener("resize", closeOnViewportChange);
			window.removeEventListener("scroll", closeOnViewportChange, true);
		};
	}, []);

	return createPortal(
		<div
			ref={menuRef}
			className="row-menu menu-portal menu-surface"
			role="menu"
			aria-label={ariaLabel}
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
	ariaLabel,
	disabled = false,
	onClick,
}: {
	readonly icon: ReactNode;
	readonly label: string;
	readonly ariaLabel?: string;
	readonly disabled?: boolean;
	readonly onClick: () => void;
}): JSX.Element {
	return (
		<button
			type="button"
			className="row-menu-item"
			role="menuitem"
			aria-label={ariaLabel}
			disabled={disabled}
			onClick={onClick}
		>
			{icon}
			<span>{label}</span>
		</button>
	);
}
