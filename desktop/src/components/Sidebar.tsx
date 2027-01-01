import { useEffect, useMemo, useRef, useState, type JSX, type ReactNode } from "react";
import { createPortal } from "react-dom";

import type { SessionMeta } from "@moros/core";
import type { ProjectRef, WorkspaceTarget } from "../shared/contract.ts";
import { useDesktopActions } from "../hooks/actions.ts";
import { call, errorMessage } from "../api/api.ts";
import {
	ArchiveIcon,
	BranchIcon,
	CheckIcon,
	CircleAlertIcon,
	CopyIcon,
	DownloadIcon,
	FileTextIcon,
	FolderIcon,
	FolderOpenIcon,
	FolderPlusIcon,
	ListChevronsDownUpIcon,
	ListChevronsUpDownIcon,
	ListChecksIcon,
	MessagePlusIcon,
	MoreIcon,
	PencilIcon,
	PinIcon,
	PinOffIcon,
	PuzzleIcon,
	SettingsIcon,
	TrashIcon,
	XIcon,
} from "./Icons.tsx";
import { useConfirm } from "./ConfirmDialog.tsx";
import { MarqueeTitle } from "./MarqueeTitle.tsx";
import { useApp } from "../store/state.tsx";
import { useT } from "../i18n/index.tsx";
import { groupByTarget, type BatchEntry } from "../utils/batch.ts";
import { relativeTime } from "../utils/format.ts";
import { displaySessionTitle } from "../utils/labels.ts";
import { showToast } from "../utils/toast.ts";
import { workspaceRootsMatch } from "../utils/workspace.ts";

type MenuKey = string;

interface RowTarget {
	readonly target: WorkspaceTarget;
	/** 明确工作区归属；任务根为 null。 */
	readonly project: ProjectRef | null;
}

/** 侧栏：新任务草稿、未关联工作区的任务与工作区会话；设置固定在底部。抽屉模式下为左侧临时导航。 */
export function Sidebar({
	open,
	drawer = false,
	onClose,
	onNavigate,
}: {
	readonly open: boolean;
	readonly drawer?: boolean;
	readonly onClose?: () => void;
	readonly onNavigate?: () => void;
}): JSX.Element {
	const { state, dispatch } = useApp();
	const { confirm } = useConfirm();
	const actions = useDesktopActions();
	const t = useT();
	const sidebarRef = useRef<HTMLElement>(null);
	const [expanded, setExpanded] = useState<Readonly<Record<string, boolean>>>({});
	const [openMenu, setOpenMenu] = useState<MenuKey | undefined>(undefined);
	const [menuClosing, setMenuClosing] = useState(false);
	const menuCloseTimer = useRef<number | undefined>(undefined);
	/** 菜单锚点：触发按钮的视口矩形，菜单经 portal 渲染到 body 后据此定位，避开侧栏折叠容器的 overflow 裁剪。 */
	const [menuAnchor, setMenuAnchor] = useState<DOMRect | undefined>(undefined);
	const [copiedRoot, setCopiedRoot] = useState<string | undefined>(undefined);
	const copyTimer = useRef<number | undefined>(undefined);
	const [renaming, setRenaming] = useState<{ meta: SessionMeta; target: WorkspaceTarget; title: string } | undefined>(
		undefined,
	);
	const [sidebarError, setSidebarError] = useState<string | undefined>(undefined);
	// 批量模式：selection 保存当前勾选的会话归属，key 为会话 id；进入时预选触发菜单的那一行。
	const [batchMode, setBatchMode] = useState(false);
	const [selection, setSelection] = useState<ReadonlyMap<string, WorkspaceTarget>>(new Map());
	const platform = state.app?.platform ?? "win32";
	const taskRoot = state.app?.taskRoot;
	// 侧栏在流式输出期间会随全局状态重渲染（约 25Hz），分组与排序结果只随会话/置顶/工作区变化，
	// 缓存下来避免每次重渲染都对每个工作区重排一遍。
	const sessions = useMemo(() => state.sessions.filter((meta) => !meta.archived), [state.sessions]);
	const pinned = state.pinnedSessionIds;
	const tasks = useMemo(
		() => (taskRoot === undefined ? [] : orderedForRoot(sessions, taskRoot, platform, pinned)),
		[sessions, taskRoot, platform, pinned],
	);
	const projects = useMemo(
		() =>
			(state.app?.recentProjects ?? []).filter(
				(project) => taskRoot === undefined || !workspaceRootsMatch(project.root, taskRoot, platform),
			),
		[state.app?.recentProjects, taskRoot, platform],
	);
	const grouped = useMemo(
		() => new Map(projects.map((project) => [project.root, orderedForRoot(sessions, project.root, platform, pinned)])),
		[projects, sessions, platform, pinned],
	);
	// 工作区默认跟随当前活动工作区展开；显式切换过的工作区以 expanded 为准。
	const isProjectExpanded = (root: string): boolean => {
		const isActive =
			state.project?.target.kind === "project" && workspaceRootsMatch(state.project.root, root, platform);
		return expanded[root] ?? isActive;
	};
	const allProjectsExpanded = projects.length > 0 && projects.every((project) => isProjectExpanded(project.root));
	const toggleAllProjects = (): void => {
		const next = !allProjectsExpanded;
		const nextExpanded = { ...expanded };
		for (const project of projects) nextExpanded[project.root] = next;
		setExpanded(nextExpanded);
	};

	// 批量模式的候选集与下方渲染同源：任务根会话 + 各工作区会话，每个 id 只归属一处。
	const visibleTargets = new Map<string, WorkspaceTarget>();
	for (const meta of tasks) visibleTargets.set(meta.id, { kind: "tasks" });
	for (const project of projects) {
		const target: WorkspaceTarget = { kind: "project", root: project.root };
		for (const meta of grouped.get(project.root) ?? []) {
			visibleTargets.set(meta.id, target);
		}
	}
	// 只保留仍然可见的会话，避免外部变更导致对已消失的 id 执行操作。
	const selectedEntries: BatchEntry[] = [];
	for (const [id, target] of selection) {
		if (visibleTargets.has(id)) selectedEntries.push({ id, target: visibleTargets.get(id) ?? target });
	}
	const allSelected = visibleTargets.size > 0 && selectedEntries.length === visibleTargets.size;

	useEffect(
		() => () => {
			window.clearTimeout(copyTimer.current);
			window.clearTimeout(menuCloseTimer.current);
		},
		[],
	);

	const closeMenu = (): void => {
		if (openMenu === undefined) return;
		setMenuClosing(true);
		window.clearTimeout(menuCloseTimer.current);
		menuCloseTimer.current = window.setTimeout(() => {
			menuCloseTimer.current = undefined;
			setMenuClosing(false);
			setOpenMenu(undefined);
		}, 120);
	};
	const openMenuAt = (key: MenuKey, anchor: DOMRect): void => {
		window.clearTimeout(menuCloseTimer.current);
		menuCloseTimer.current = undefined;
		setMenuClosing(false);
		setMenuAnchor(anchor);
		setOpenMenu(key);
	};

	useEffect(() => {
		if (openMenu === undefined) return;
		const close = (): void => closeMenu();
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") close();
		};
		document.addEventListener("pointerdown", close);
		document.addEventListener("keydown", onKeyDown);
		return () => {
			document.removeEventListener("pointerdown", close);
			document.removeEventListener("keydown", onKeyDown);
		};
	}, [openMenu]);

	const report = (error: unknown): void => {
		const message = errorMessage(error);
		console.error(`[moros] ${message}`);
		setSidebarError(message);
	};
	const mutate = async (action: () => Promise<unknown>): Promise<boolean> => {
		try {
			await action();
			dispatch({ type: "sessions-changed" });
			setSidebarError(undefined);
			return true;
		} catch (error) {
			report(error);
			// 部分成功也要刷新列表，失败项才会以真实状态留下。
			dispatch({ type: "sessions-changed" });
			return false;
		}
	};
	const deleteSessions = async (ids: readonly string[], target: WorkspaceTarget): Promise<void> => {
		const result = await call(window.moros.sessionsDeleteInTarget(ids, target));
		const first = result.failed[0];
		if (first !== undefined) throw new Error(first.error);
	};

	const exitBatchMode = (): void => {
		setBatchMode(false);
		setSelection(new Map());
	};
	const toggleSelected = (id: string, target: WorkspaceTarget): void => {
		setSelection((previous) => {
			const next = new Map(previous);
			if (next.has(id)) next.delete(id);
			else next.set(id, target);
			return next;
		});
	};
	const toggleAllSelected = (): void => {
		setSelection(allSelected ? new Map() : new Map(visibleTargets));
	};

	// 归档为单条 IPC，按归属分组后并行发出；删除 IPC 本身支持批量，同样按归属分组以通过根校验。
	const runBatchArchive = async (entries: readonly BatchEntry[]): Promise<void> => {
		const groups = groupByTarget(entries);
		const ok = await mutate(async () => {
			for (const group of groups.values()) {
				await Promise.all(group.ids.map((id) => call(window.moros.sessionsArchiveInTarget(id, true, group.target))));
			}
		});
		if (!ok) return;
		exitBatchMode();
		showToast({
			message: t("已归档 {count} 个会话", { count: entries.length }),
			tone: "success",
			action: {
				label: t("撤销"),
				run: async () => {
					const restored = await mutate(async () => {
						for (const group of groups.values()) {
							await Promise.all(
								group.ids.map((id) => call(window.moros.sessionsArchiveInTarget(id, false, group.target))),
							);
						}
					});
					if (restored) showToast({ message: t("已恢复 {count} 个会话", { count: entries.length }), tone: "success" });
				},
			},
		});
	};
	const runBatchDelete = async (entries: readonly BatchEntry[]): Promise<void> => {
		const confirmed = await confirm({
			title: t("批量删除会话"),
			message: t("删除选中的 {count} 个会话？该操作不可恢复。", { count: entries.length }),
			confirmLabel: t("删除"),
			danger: true,
		});
		if (!confirmed) return;
		const groups = groupByTarget(entries);
		const ok = await mutate(async () => {
			for (const group of groups.values()) {
				await deleteSessions(group.ids, group.target);
			}
		});
		if (ok) exitBatchMode();
	};

	// 批量模式中 Escape 退出，避免与菜单的 Escape 关闭逻辑冲突（菜单关闭只改 openMenu）。
	useEffect(() => {
		if (!batchMode) return;
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") {
				setBatchMode(false);
				setSelection(new Map());
			}
		};
		document.addEventListener("keydown", onKeyDown);
		return () => document.removeEventListener("keydown", onKeyDown);
	}, [batchMode]);

	// 抽屉打开时把焦点移入抽屉主体；关闭后的焦点归还由 App 负责。
	useEffect(() => {
		if (!drawer || !open) return;
		sidebarRef.current?.focus({ preventScroll: true });
	}, [drawer, open]);

	// 抽屉模式下 Escape 关闭：避让输入控件、行菜单、批量模式与弹窗，并阻止继续冒泡到工作台 Esc。
	useEffect(() => {
		if (!drawer || !open) return;
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key !== "Escape" || event.defaultPrevented) return;
			if (openMenu !== undefined || batchMode || renaming !== undefined) return;
			if (document.querySelector(".modal-backdrop") !== null) return;
			const target = event.target;
			if (target instanceof Element && target.closest("input, textarea, select, [contenteditable='true']") !== null)
				return;
			event.preventDefault();
			event.stopPropagation();
			onClose?.();
		};
		document.addEventListener("keydown", onKeyDown);
		return () => document.removeEventListener("keydown", onKeyDown);
	}, [drawer, open, openMenu, batchMode, renaming, onClose]);

	const toggleMenu = (key: MenuKey, button: HTMLButtonElement): void => {
		if (openMenu === key) {
			closeMenu();
			return;
		}
		openMenuAt(key, button.getBoundingClientRect());
	};
	const select = (id: string): void => {
		onNavigate?.();
		// 已选中的会话不再重复激活，避免重复拉取事件与刷新导致闪烁。
		if (state.current?.meta.id === id) return;
		void actions.activateSession(id).catch(report);
	};

	const sessionRow = (meta: SessionMeta, rowTarget: RowTarget, keyPrefix: string): JSX.Element => {
		const menuKey = `${keyPrefix}:${meta.id}`;
		const selected =
			state.current?.meta.id === meta.id &&
			workspaceRootsMatch(state.current.meta.projectRoot, meta.projectRoot, platform);
		const isChecked = selection.has(meta.id);
		const isPinned = pinned.includes(meta.id);
		// 行内活状态按优先级：执行中 > 等待审批 > 置顶标记
		const runState = state.runStates[meta.id];
		const isRunning = runState === "running";
		const isPaused = runState === "paused";
		const slotStatus = isRunning ? t("运行中") : isPaused ? t("等待审批") : isPinned ? t("已置顶") : undefined;
		return (
			<div
				className={`sidebar-row ${selected ? "is-selected" : ""} ${batchMode && isChecked ? "is-checked" : ""}`}
				key={meta.id}
			>
				<button
					className="row-main session-row"
					aria-pressed={batchMode ? isChecked : undefined}
					onClick={() => (batchMode ? toggleSelected(meta.id, rowTarget.target) : select(meta.id))}
				>
					{/* 批量模式显示勾选框；否则单一图标槽：执行中转圈 / 待审批警示 / 置顶图钉，标题列始终对齐 */}
					{batchMode ? (
						<span className={`batch-checkbox ${isChecked ? "is-checked" : ""}`} aria-hidden="true">
							{isChecked ? <CheckIcon size={13} strokeWidth={3} /> : null}
						</span>
					) : (
						<span
							className={`row-icon-slot ${isRunning ? "session-running" : ""} ${isPaused ? "session-paused" : ""}`}
							aria-hidden={slotStatus === undefined}
							{...(slotStatus === undefined
								? {}
								: { role: "status", "aria-label": slotStatus, "data-tooltip": slotStatus })}
						>
							{isRunning ? (
								<span className="spinner small" />
							) : isPaused ? (
								<CircleAlertIcon size={14} />
							) : isPinned ? (
								<PinIcon size={14} />
							) : null}
						</span>
					)}
					<MarqueeTitle title={displaySessionTitle(meta.title)} />
				</button>
				<span className="row-trailing">
					<span className="session-time">{relativeTime(meta.updatedAt)}</span>
				</span>
				<button
					className="row-menu-trigger"
					aria-label={t("{title} 操作", { title: meta.title })}
					aria-haspopup="menu"
					aria-expanded={openMenu === menuKey}
					data-tooltip={t("操作")}
					onPointerDown={(event) => event.stopPropagation()}
					onClick={(event) => toggleMenu(menuKey, event.currentTarget)}
				>
					<MoreIcon size={14} />
				</button>
				{openMenu === menuKey ? (
					<RowMenu anchor={menuAnchor} closing={menuClosing}>
						<MenuItem
							icon={<PencilIcon size={14} />}
							label={t("重命名")}
							onClick={() => {
								closeMenu();
								setRenaming({ meta, target: rowTarget.target, title: meta.title });
							}}
						/>
						<MenuItem
							icon={<BranchIcon size={14} />}
							label={t("分叉会话")}
							onClick={() => {
								closeMenu();
								void mutate(() => call(window.moros.sessionsFork(meta.id)));
							}}
						/>
						<MenuItem
							icon={<DownloadIcon size={14} />}
							label={t("导出会话")}
							onClick={() => {
								closeMenu();
								void mutate(() => call(window.moros.sessionsExport(meta.id)));
							}}
						/>
						{/* 任务组会话有独立任务目录；工作区会话的文件就是工作区本身，不重复入口。 */}
						{meta.workspaceRoot === undefined ? null : (
							<MenuItem
								icon={<FolderOpenIcon size={14} />}
								label={t("打开任务文件夹")}
								onClick={() => {
									closeMenu();
									void mutate(() => call(window.moros.sessionsOpenWorkspace(meta.id)));
								}}
							/>
						)}
						<MenuItem
							icon={isPinned ? <PinOffIcon size={14} /> : <PinIcon size={14} />}
							label={isPinned ? t("取消置顶") : t("置顶")}
							onClick={() => {
								closeMenu();
								void mutate(() => call(window.moros.sessionPin(meta.id, !isPinned)));
							}}
						/>
						<MenuItem
							icon={<ArchiveIcon size={14} />}
							label={meta.archived ? t("取消归档") : t("归档")}
							onClick={() => {
								closeMenu();
								const nextArchived = !meta.archived;
								void (async () => {
									const ok = await mutate(() =>
										call(window.moros.sessionsArchiveInTarget(meta.id, nextArchived, rowTarget.target)),
									);
									if (!ok || !nextArchived) return;
									showToast({
										message: t("已归档「{title}」", { title: meta.title }),
										tone: "success",
										action: {
											label: t("撤销"),
											run: async () => {
												const restored = await mutate(() =>
													call(window.moros.sessionsArchiveInTarget(meta.id, false, rowTarget.target)),
												);
												if (restored)
													showToast({ message: t("已恢复「{title}」", { title: meta.title }), tone: "success" });
											},
										},
									});
								})();
							}}
						/>
						<MenuItem
							icon={<TrashIcon size={14} />}
							label={t("删除")}
							danger
							onClick={async () => {
								closeMenu();
								const confirmed = await confirm({
									title: t("删除会话"),
									message: t("删除会话「{title}」？该操作不可恢复。", { title: meta.title }),
									confirmLabel: t("删除"),
									danger: true,
								});
								if (!confirmed) return;
								void mutate(() => deleteSessions([meta.id], rowTarget.target));
							}}
						/>
						<div className="row-menu-separator" role="separator" />
						<MenuItem
							icon={<ListChecksIcon size={14} />}
							label={t("批量操作")}
							onClick={() => {
								closeMenu();
								setBatchMode(true);
								setSelection(new Map([[meta.id, rowTarget.target]]));
							}}
						/>
					</RowMenu>
				) : null}
			</div>
		);
	};

	return (
		<aside
			ref={sidebarRef}
			className={`sidebar ${open ? "" : "is-collapsed"} ${batchMode ? "is-batch-mode" : ""}`}
			tabIndex={drawer ? -1 : undefined}
			role={drawer ? "dialog" : undefined}
			aria-modal={drawer ? true : undefined}
			aria-label={drawer ? t("侧栏") : undefined}
			inert={!open}
			aria-hidden={!open}
		>
			<div className="brand">
				<span className="brand-name">Moros</span>
				<span className="brand-tag">Harness</span>
			</div>

			{sidebarError !== undefined ? (
				<div className="sidebar-error inline-notice notice-error" role="alert">
					<CircleAlertIcon size={13} />
					<span>{sidebarError}</span>
					<button
						type="button"
						className="icon-button icon-close"
						aria-label={t("关闭错误提示")}
						onClick={() => setSidebarError(undefined)}
					>
						<XIcon size={12} />
					</button>
				</div>
			) : null}

			<div className="side-menu">
				<button
					className="row-menu-item"
					onClick={() => {
						onNavigate?.();
						actions.newTask();
					}}
				>
					<MessagePlusIcon size={14} />
					<span>{t("新建任务")}</span>
				</button>
				<button
					className="row-menu-item"
					onClick={() => {
						onNavigate?.();
						dispatch({ type: "page", page: "settings", settingsSection: "extensions" });
					}}
				>
					<PuzzleIcon size={14} />
					<span>{t("技能·连接器")}</span>
				</button>
			</div>

			<div className="sidebar-body">
				<div className="workspace-head">
					<span>{t("任务")}</span>
					<button
						className="group-add"
						aria-label={t("在任务中新建任务")}
						data-tooltip={t("新建任务")}
						onClick={() => {
							onNavigate?.();
							actions.newTaskInProject(null);
						}}
					>
						<MessagePlusIcon size={14} />
					</button>
				</div>
				<div className="task-list">
					{tasks.length === 0 ? <div className="side-empty">{t("暂无任务")}</div> : null}
					{tasks.map((meta) => sessionRow(meta, { target: { kind: "tasks" }, project: null }, "session"))}
				</div>

				<div className="workspace-head">
					<span>{t("工作区")}</span>
					<div className="workspace-head-actions">
						<button
							className="group-add"
							aria-label={allProjectsExpanded ? t("收起所有工作区任务") : t("展开所有工作区任务")}
							data-tooltip={allProjectsExpanded ? t("收起所有工作区任务") : t("展开所有工作区任务")}
							disabled={projects.length === 0}
							onClick={toggleAllProjects}
						>
							{allProjectsExpanded ? <ListChevronsDownUpIcon size={14} /> : <ListChevronsUpDownIcon size={14} />}
						</button>
						<button
							className="group-add"
							aria-label={t("添加工作区")}
							data-tooltip={t("添加工作区")}
							onClick={() => {
								onNavigate?.();
								void actions.openProjectDialog().catch(report);
							}}
						>
							<FolderPlusIcon size={14} />
						</button>
					</div>
				</div>
				{projects.length === 0 ? <div className="side-empty">{t("暂无工作区")}</div> : null}
				{projects.map((project) => {
					const items = grouped.get(project.root) ?? [];
					const target: WorkspaceTarget = { kind: "project", root: project.root };
					const projectRef: ProjectRef = { root: project.root, name: project.name };
					const isExpanded = isProjectExpanded(project.root);
					const menuKey = `project:${project.root}`;
					return (
						<div key={project.root} className={`project-group ${isExpanded ? "is-expanded" : ""}`}>
							<div className="sidebar-row project-line">
								<button
									className="row-main project-row"
									aria-expanded={isExpanded}
									data-tooltip={project.root}
									onClick={() => {
										setExpanded((previous) => ({ ...previous, [project.root]: !isExpanded }));
									}}
								>
									{isExpanded ? <FolderOpenIcon size={16} /> : <FolderIcon size={16} />}
									<span className="project-name">{project.name}</span>
								</button>
								<button
									className="project-add"
									aria-label={t("在 {name} 中新建任务", { name: project.name })}
									data-tooltip={t("在工作区中新建任务")}
									onClick={() => {
										onNavigate?.();
										actions.newTaskInProject(projectRef);
									}}
								>
									<MessagePlusIcon size={14} />
								</button>
								<button
									className="row-menu-trigger"
									aria-label={t("{name} 操作", { name: project.name })}
									aria-haspopup="menu"
									aria-expanded={openMenu === menuKey}
									data-tooltip={t("操作")}
									onPointerDown={(event) => event.stopPropagation()}
									onClick={(event) => toggleMenu(menuKey, event.currentTarget)}
								>
									<MoreIcon size={14} />
								</button>
								{openMenu === menuKey ? (
									<RowMenu anchor={menuAnchor} closing={menuClosing}>
										<MenuItem
											icon={<FileTextIcon size={14} />}
											label={t("浏览文件")}
											onClick={() => {
												closeMenu();
												onNavigate?.();
												void actions
													.openProject(project.root, project.roots)
													.then(() => dispatch({ type: "page", page: "files" }))
													.catch(report);
											}}
										/>
										<MenuItem
											icon={<FolderOpenIcon size={14} />}
											label={t("打开文件夹")}
											onClick={() => {
												closeMenu();
												void mutate(() => call(window.moros.openProjectFolder(project.root)));
											}}
										/>
										<MenuItem
											icon={copiedRoot === project.root ? <CheckIcon size={14} /> : <CopyIcon size={14} />}
											label={copiedRoot === project.root ? t("已复制") : t("复制路径")}
											onClick={() => {
												void call(window.moros.copyProjectPath(project.root)).then(() => {
													setCopiedRoot(project.root);
													window.clearTimeout(copyTimer.current);
													copyTimer.current = window.setTimeout(() => {
														setCopiedRoot(undefined);
														closeMenu();
													}, 900);
												}, report);
											}}
										/>
										<MenuItem
											icon={<XIcon size={14} />}
											label={t("从侧栏移除")}
											danger
											onClick={() => {
												closeMenu();
												void mutate(async () => {
													const recent = await call(window.moros.forgetProject(project.root));
													dispatch({ type: "recent-projects", projects: recent });
												});
											}}
										/>
									</RowMenu>
								) : null}
							</div>
							<div className={`project-tasks ${isExpanded ? "is-expanded" : ""}`}>
								{/* 内容常驻挂载（折叠时 visibility 隐藏），grid-rows 过渡才有高度动画 */}
								<div className="project-tasks-inner">
									{items.length === 0 ? <div className="side-empty">{t("暂无会话")}</div> : null}
									{items.map((meta) => sessionRow(meta, { target, project: projectRef }, `project:${project.root}`))}
								</div>
							</div>
						</div>
					);
				})}
			</div>
			<div className="sidebar-footer">
				{batchMode ? (
					<div className="batch-bar">
						<label className="batch-select-all">
							<input type="checkbox" aria-label={t("全选")} checked={allSelected} onChange={toggleAllSelected} />
							<span>{t("全选")}</span>
						</label>
						<span className="batch-count">{t("已选 {count} 项", { count: selectedEntries.length })}</span>
						<div className="batch-actions">
							<button className="batch-action is-close" data-tooltip={t("取消批量操作")} onClick={exitBatchMode}>
								<XIcon size={14} />
							</button>
							<button
								className="batch-action"
								data-tooltip={t("归档所选")}
								disabled={selectedEntries.length === 0}
								onClick={() => void runBatchArchive(selectedEntries)}
							>
								<ArchiveIcon size={14} />
							</button>
							<button
								className="batch-action is-danger"
								data-tooltip={t("删除所选")}
								disabled={selectedEntries.length === 0}
								onClick={() => void runBatchDelete(selectedEntries)}
							>
								<TrashIcon size={14} />
							</button>
						</div>
					</div>
				) : (
					<button
						className="settings-button"
						aria-label={t("设置")}
						disabled={!state.ready}
						onClick={() => {
							onNavigate?.();
							dispatch({ type: "page", page: "settings" });
						}}
					>
						<SettingsIcon size={16} />
						<span>{t("设置")}</span>
					</button>
				)}
			</div>

			{renaming !== undefined ? (
				<InlineRename
					title={renaming.title}
					onCancel={() => setRenaming(undefined)}
					onSave={(title) => {
						const { meta, target } = renaming;
						setRenaming(undefined);
						void mutate(() => call(window.moros.sessionsRenameInTarget(meta.id, title, target)));
					}}
				/>
			) : null}
		</aside>
	);
}

/** 组内先按置顶顺序，再按更新时间排列；置顶只在所属组内生效。 */
function orderedForRoot(
	sessions: readonly SessionMeta[],
	root: string,
	platform: NodeJS.Platform,
	pinned: readonly string[],
): SessionMeta[] {
	// 每次比较都 indexOf 是 O(pinned)；先建索引，排序比较回到 O(1)。
	const pinIndex = new Map(pinned.map((id, index) => [id, index]));
	return sessions
		.filter((meta) => workspaceRootsMatch(meta.projectRoot, root, platform))
		.sort((left, right) => {
			const leftPinned = pinIndex.get(left.id);
			const rightPinned = pinIndex.get(right.id);
			if (leftPinned !== undefined && rightPinned !== undefined) return leftPinned - rightPinned;
			if (leftPinned !== undefined) return -1;
			if (rightPinned !== undefined) return 1;
			return right.updatedAt.localeCompare(left.updatedAt);
		});
}

function RowMenu({
	anchor,
	closing,
	children,
}: {
	/** 触发按钮的视口矩形；菜单渲染到 body 后据此定位。 */
	readonly anchor: DOMRect | undefined;
	readonly closing: boolean;
	readonly children: ReactNode;
}): JSX.Element {
	// 菜单挂在 body 而非侧栏的折叠容器内，避免 overflow:hidden 裁掉下方菜单项。
	// 定位用 fixed + 触发按钮矩形，超出视口底部时向上翻转。
	const menuRef = useRef<HTMLDivElement>(null);
	const [style, setStyle] = useState<{ top: number; left: number }>({ top: -9999, left: -9999 });
	useEffect(() => {
		if (anchor === undefined || menuRef.current === null) return;
		const menu = menuRef.current;
		const gap = 4;
		const rightAligned = anchor.right - menu.offsetWidth;
		const left = Math.max(8, rightAligned);
		const below = anchor.bottom + gap;
		const top =
			below + menu.offsetHeight > window.innerHeight ? Math.max(8, anchor.top - menu.offsetHeight - gap) : below;
		setStyle({ top, left });
	}, [anchor]);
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

function MenuItem({
	icon,
	label,
	onClick,
	danger = false,
}: {
	readonly icon: ReactNode;
	readonly label: string;
	readonly onClick: () => void;
	readonly danger?: boolean;
}): JSX.Element {
	return (
		<button className={`row-menu-item ${danger ? "is-danger" : ""}`} role="menuitem" onClick={onClick}>
			{icon}
			<span>{label}</span>
		</button>
	);
}

function InlineRename({
	title,
	onSave,
	onCancel,
}: {
	readonly title: string;
	readonly onSave: (title: string) => void;
	readonly onCancel: () => void;
}): JSX.Element {
	const [value, setValue] = useState(title);
	const inputRef = useRef<HTMLInputElement>(null);
	const t = useT();
	useEffect(() => {
		inputRef.current?.focus();
		inputRef.current?.select();
	}, []);
	const commit = (): void => {
		const trimmed = value.trim();
		if (trimmed.length === 0 || trimmed === title) return onCancel();
		onSave(trimmed);
	};
	return createPortal(
		<div className="modal-backdrop" onClick={onCancel}>
			<div
				className="rename-dialog"
				role="dialog"
				aria-label={t("重命名任务")}
				onClick={(event) => event.stopPropagation()}
			>
				<div className="modal-head">
					<h2>{t("重命名任务")}</h2>
					<button className="icon-button icon-close" aria-label={t("关闭")} onClick={onCancel}>
						<XIcon size={16} />
					</button>
				</div>
				<input
					ref={inputRef}
					className="text-input"
					value={value}
					onChange={(event) => setValue(event.target.value)}
					onKeyDown={(event) => {
						if (event.key === "Enter") commit();
						if (event.key === "Escape") onCancel();
					}}
				/>
				<div className="modal-actions">
					<button className="ghost-button" onClick={onCancel}>
						{t("取消")}
					</button>
					<button className="primary-button" onClick={commit}>
						{t("保存")}
					</button>
				</div>
			</div>
		</div>,
		document.body,
	);
}
