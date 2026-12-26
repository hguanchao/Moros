import {
	useEffect,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type JSX,
	type KeyboardEvent,
	type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import type { RecentProject } from "../shared/contract.ts";
import { errorMessage } from "../api/api.ts";
import { useDesktopActions } from "../hooks/actions.ts";
import { useT } from "../i18n/index.tsx";
import { useApp } from "../store/state.tsx";
import { relativeTime } from "../utils/format.ts";
import { displaySessionTitle } from "../utils/labels.ts";
import { buildQuickPickSections, QUICK_PICK_COMMANDS, type QuickPickCommandId } from "../utils/quick-pick.ts";
import { workspaceRootsMatch, workspaceTarget } from "../utils/workspace.ts";
import { FolderIcon, FolderPlusIcon, MessagePlusIcon, PanelIcon, SearchIcon, SettingsIcon } from "./Icons.tsx";

interface QuickPickerProps {
	readonly open: boolean;
	readonly onClose: () => void;
	readonly onToggleSidebar: () => void;
}

interface TaskChoice {
	readonly id: string;
	readonly title: string;
	readonly displayTitle: string;
	readonly updatedAt: string;
	readonly workspaceName?: string | undefined;
	readonly workspaceRoot?: string | undefined;
}

interface PickerRow {
	readonly key: string;
	readonly title: string;
	readonly meta?: string | undefined;
	readonly icon: ReactNode;
	readonly run: () => void;
}

interface PickerGroup {
	readonly kind: "command" | "task" | "workspace";
	readonly title: string;
	readonly rows: readonly PickerRow[];
}

interface PositionedGroup extends PickerGroup {
	readonly start: number;
}

const EMPTY_RECENT: readonly RecentProject[] = [];

function commandShortcut(platform: NodeJS.Platform, id: QuickPickCommandId): string {
	const key = id === "new-task" ? "N" : id === "open-workspace" ? "O" : id === "settings" ? "," : "B";
	return platform === "darwin" ? `⌘${key}` : `Ctrl ${key}`;
}

function commandIcon(id: QuickPickCommandId): JSX.Element {
	switch (id) {
		case "new-task":
			return <MessagePlusIcon size={15} />;
		case "open-workspace":
			return <FolderPlusIcon size={15} />;
		case "settings":
			return <SettingsIcon size={15} />;
		case "toggle-sidebar":
			return <PanelIcon size={15} />;
	}
}

/**
 * 全局 QuickPick（标题栏搜索按钮 / Ctrl/Cmd+K）：命令 → 任务 → 工作区固定分组过滤与键盘执行。
 * 打开时记录并锁定焦点，关闭后归还；任务/工作区/命令只复用既有动作与 reducer，不新增 IPC。
 */
export function QuickPicker({ open, onClose, onToggleSidebar }: QuickPickerProps): JSX.Element | null {
	const { state, dispatch } = useApp();
	const actions = useDesktopActions();
	const t = useT();
	const platform = state.app?.platform ?? "win32";
	const [query, setQuery] = useState("");
	const [activeIndex, setActiveIndex] = useState(0);
	const inputRef = useRef<HTMLInputElement>(null);
	const returnFocusRef = useRef<HTMLElement | null>(null);
	const closingRef = useRef(false);
	const onCloseRef = useRef(onClose);
	const listId = useId();

	useLayoutEffect(() => {
		onCloseRef.current = onClose;
	}, [onClose]);

	useLayoutEffect(() => {
		if (!open) return;
		closingRef.current = false;
		setQuery("");
		setActiveIndex(0);
		const active = document.activeElement;
		returnFocusRef.current = active instanceof HTMLElement && active !== document.body ? active : null;
		inputRef.current?.focus({ preventScroll: true });
		return () => {
			const target = returnFocusRef.current;
			returnFocusRef.current = null;
			if (target !== null && target.isConnected && target.closest("[inert]") === null) {
				target.focus({ preventScroll: true });
				return;
			}
			const fallback = document.querySelector<HTMLElement>(".titlebar-search-trigger");
			(fallback ?? document.querySelector<HTMLElement>(".titlebar-toggle"))?.focus({ preventScroll: true });
		};
	}, [open]);

	useEffect(() => {
		if (!open) return;
		const onKeyDown = (event: globalThis.KeyboardEvent): void => {
			if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
			event.preventDefault();
			event.stopPropagation();
			onCloseRef.current();
		};
		window.addEventListener("keydown", onKeyDown, true);
		return () => window.removeEventListener("keydown", onKeyDown, true);
	}, [open]);

	useEffect(() => {
		if (!open) return;
		const onResize = (): void => onCloseRef.current();
		window.addEventListener("resize", onResize);
		return () => window.removeEventListener("resize", onResize);
	}, [open]);

	const recentProjects = state.app?.recentProjects ?? EMPTY_RECENT;
	const taskRoot = state.app?.taskRoot;

	const workspaceChoices = useMemo(
		() =>
			recentProjects.filter(
				(project) => taskRoot === undefined || !workspaceRootsMatch(project.root, taskRoot, platform),
			),
		[recentProjects, taskRoot, platform],
	);

	const taskChoices = useMemo<TaskChoice[]>(() => {
		const sessions = state.sessions.filter((meta) => !meta.archived);
		return sessions
			.map((meta): TaskChoice => {
				const workspace = recentProjects.find((project) =>
					workspaceRootsMatch(project.root, meta.projectRoot, platform),
				);
				return {
					id: meta.id,
					title: meta.title,
					displayTitle: displaySessionTitle(meta.title),
					updatedAt: meta.updatedAt,
					...(workspace?.name === undefined ? {} : { workspaceName: workspace.name }),
					...(meta.projectRoot.length === 0 ? {} : { workspaceRoot: workspace?.root ?? meta.projectRoot }),
				};
			})
			.sort((left, right) => right.updatedAt.localeCompare(left.updatedAt));
	}, [state.sessions, recentProjects, platform, t]);

	const sections = buildQuickPickSections({
		commands: QUICK_PICK_COMMANDS,
		tasks: taskChoices,
		workspaces: workspaceChoices,
		query,
	});

	const report = (label: string, error: unknown): void => {
		console.error(`[moros] ${label}：${errorMessage(error)}`);
		dispatch({ type: "error", message: t("操作失败：{message}", { message: errorMessage(error) }) });
	};

	const runCommand = (id: QuickPickCommandId): void => {
		switch (id) {
			case "new-task":
				actions.newTask();
				return;
			case "open-workspace":
				void actions.openProjectDialog().catch((error: unknown) => report(t("打开工作区"), error));
				return;
			case "settings":
				dispatch({ type: "page", page: "settings" });
				return;
			case "toggle-sidebar":
				onToggleSidebar();
				return;
		}
	};

	const commandRows: PickerRow[] = sections.commands.map((command) => ({
		key: `command:${command.id}`,
		title: t(command.title),
		meta: commandShortcut(platform, command.id),
		icon: commandIcon(command.id),
		run: () => runCommand(command.id),
	}));

	const taskRows: PickerRow[] = sections.tasks.map((task) => ({
		key: `task:${task.id}`,
		title: task.displayTitle,
		meta: relativeTime(task.updatedAt),
		icon: <MessagePlusIcon size={15} />,
		run: () => {
			void actions.activateSession(task.id).catch((error: unknown) => report("打开任务", error));
		},
	}));

	const workspaceRows: PickerRow[] = sections.workspaces.map((project) => ({
		key: `workspace:${project.root}`,
		title: project.name,
		meta: project.root,
		icon: <FolderIcon size={15} />,
		run: () => {
			// 与 new-task reducer 的 draftGeneration 规则保持一致：从已有会话切回新任务会重置草稿代数。
			const nextGeneration = state.current === undefined ? state.draftGeneration : state.draftGeneration + 1;
			actions.newTaskInProject(project);
			void actions
				.prepareTask(workspaceTarget(project), nextGeneration)
				.catch((error: unknown) => report("准备任务", error));
		},
	}));

	const groups: PickerGroup[] = [];
	if (commandRows.length > 0) groups.push({ kind: "command", title: t("命令"), rows: commandRows });
	if (taskRows.length > 0) groups.push({ kind: "task", title: t("任务"), rows: taskRows });
	if (workspaceRows.length > 0) {
		groups.push({ kind: "workspace", title: t("工作区"), rows: workspaceRows });
	}
	let offset = 0;
	const positionedGroups: PositionedGroup[] = groups.map((group) => {
		const start = offset;
		offset += group.rows.length;
		return { ...group, start };
	});
	const rows = groups.flatMap((group) => group.rows);
	const active = rows.length === 0 ? -1 : Math.min(activeIndex, rows.length - 1);
	const activeRow = active >= 0 ? rows[active] : undefined;
	const optionId = (index: number): string => `${listId}-option-${index}`;

	const executeRow = (row: PickerRow): void => {
		if (!open || closingRef.current) return;
		closingRef.current = true;
		onCloseRef.current();
		row.run();
	};

	const moveActive = (delta: 1 | -1): void => {
		if (rows.length === 0) return;
		setActiveIndex((current) => {
			const index = Math.min(Math.max(current, 0), rows.length - 1);
			return delta > 0 ? (index + 1) % rows.length : (index - 1 + rows.length) % rows.length;
		});
	};

	const handleInputKeyDown = (event: KeyboardEvent<HTMLInputElement>): void => {
		if (event.nativeEvent.isComposing) return;
		if (event.key === "ArrowDown" || event.key === "ArrowUp") {
			event.preventDefault();
			event.stopPropagation();
			moveActive(event.key === "ArrowDown" ? 1 : -1);
			return;
		}
		if (event.key === "Enter") {
			event.preventDefault();
			event.stopPropagation();
			if (activeRow !== undefined) executeRow(activeRow);
			return;
		}
		if (event.key === "Tab") {
			event.preventDefault();
			event.stopPropagation();
			inputRef.current?.focus({ preventScroll: true });
		}
	};

	const handleDialogKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
		if (event.key === "Tab") {
			event.preventDefault();
			inputRef.current?.focus({ preventScroll: true });
		}
	};

	if (!open) return null;

	return createPortal(
		<div
			className="quick-pick-backdrop"
			onPointerDown={(event) => {
				if (event.target !== event.currentTarget) return;
				event.preventDefault();
				onCloseRef.current();
			}}
			onMouseDown={(event) => {
				if (event.target === event.currentTarget) event.preventDefault();
			}}
		>
			<div
				className="quick-pick"
				role="dialog"
				aria-modal="true"
				aria-label={t("快速打开")}
				onPointerDown={(event) => event.stopPropagation()}
				onKeyDown={handleDialogKeyDown}
			>
				<div className="quick-pick-input-row">
					<SearchIcon size={16} />
					<input
						ref={inputRef}
						className="quick-pick-input"
						type="text"
						role="combobox"
						aria-expanded={true}
						aria-autocomplete="list"
						aria-controls={listId}
						aria-activedescendant={active >= 0 ? optionId(active) : undefined}
						aria-label={t("快速打开")}
						placeholder={t("搜索命令、任务或工作区…")}
						value={query}
						autoComplete="off"
						spellCheck={false}
						onChange={(event) => {
							setQuery(event.target.value);
							setActiveIndex(0);
						}}
						onKeyDown={handleInputKeyDown}
					/>
					<kbd className="quick-pick-keycap">Esc</kbd>
				</div>
				<div
					className="quick-pick-list"
					id={listId}
					role={rows.length > 0 ? "listbox" : undefined}
					aria-label={rows.length > 0 ? t("快速打开") : undefined}
					onMouseDown={(event) => event.preventDefault()}
				>
					{rows.length === 0 ? (
						<div className="quick-pick-empty" role="status">
							{t("没有匹配的结果")}
						</div>
					) : (
						positionedGroups.map((group) => {
							const titleId = `${listId}-group-${group.kind}`;
							return (
								<div key={group.kind} className="quick-pick-group" role="group" aria-labelledby={titleId}>
									<div className="quick-pick-group-title" id={titleId}>
										{group.title}
									</div>
									{group.rows.map((row, rowIndex) => {
										const index = group.start + rowIndex;
										const isActive = index === active;
										return (
											<div
												key={row.key}
												id={optionId(index)}
												className={`quick-pick-item${isActive ? " is-active" : ""}`}
												role="option"
												aria-selected={isActive}
												onMouseMove={() => {
													if (active !== index) setActiveIndex(index);
												}}
												onClick={() => executeRow(row)}
											>
												<span className="quick-pick-item-icon" aria-hidden="true">
													{row.icon}
												</span>
												<span className="quick-pick-item-title">{row.title}</span>
												{row.meta !== undefined && row.meta !== "" ? (
													<span className="quick-pick-item-meta">{row.meta}</span>
												) : null}
											</div>
										);
									})}
								</div>
							);
						})
					)}
				</div>
				<div className="quick-pick-footer">
					<span className="quick-pick-hint">
						<span className="quick-pick-hint-key">↑↓</span> {t("选择")}
					</span>
					<span className="quick-pick-hint">
						<span className="quick-pick-hint-key">Enter</span> {t("打开")}
					</span>
					<span className="quick-pick-hint">
						<span className="quick-pick-hint-key">Esc</span> {t("关闭")}
					</span>
				</div>
			</div>
		</div>,
		document.body,
	);
}
