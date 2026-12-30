import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type JSX } from "react";
import { createPortal } from "react-dom";

import { call, errorMessage } from "../api/api.ts";
import { useDesktopActions } from "../hooks/actions.ts";
import { useMenuPresence } from "../hooks/use-menu-presence.ts";
import { useApp } from "../store/state.tsx";
import { workspaceTarget, workspaceTargetsMatch } from "../utils/workspace.ts";
import type { ProjectRef } from "../shared/contract.ts";
import { Dropdown, type DropdownOption } from "./Dropdown.tsx";
import {
	BranchIcon,
	CheckIcon,
	ChevronDownIcon,
	FolderIcon,
	FolderPlusIcon,
	MonitorIcon,
	PlusIcon,
	SearchIcon,
	XIcon,
} from "./Icons.tsx";
import { useT } from "../i18n/index.tsx";

const PROJECT_NAME_MAX_LENGTH = 100;

interface ProjectBranches {
	readonly root: string;
	readonly branches: readonly string[];
	readonly current?: string;
}

/**
 * 新任务的工作区选择器：选择结果只关联草稿，不激活旧会话；创建与选择目录作为下拉菜单动作。
 * 目录校验、独占创建和权限检查均由主进程负责。
 */
export function ProjectPicker({ onError }: { readonly onError: (error: unknown) => void }): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const [isCreating, setIsCreating] = useState(false);
	const [isPreparing, setIsPreparing] = useState(false);
	const [menuOpen, setMenuOpen] = useState(false);
	const { mounted: menuMounted, closing: menuClosing } = useMenuPresence(menuOpen);
	const [menuUp, setMenuUp] = useState(false);
	const [menuStyle, setMenuStyle] = useState<CSSProperties | undefined>(undefined);
	const [search, setSearch] = useState("");
	const [branches, setBranches] = useState<ProjectBranches | undefined>();
	const rootRef = useRef<HTMLDivElement>(null);
	const triggerRef = useRef<HTMLButtonElement>(null);
	const menuRef = useRef<HTMLDivElement>(null);
	const project = state.draft.project;
	const projects = state.app?.recentProjects ?? [];
	const allProjects =
		project !== null && !projects.some((item) => item.root === project.root) ? [...projects, project] : projects;
	const needle = search.trim().toLowerCase();
	const filteredProjects =
		needle.length === 0
			? allProjects
			: allProjects.filter(
					(item) => item.name.toLowerCase().includes(needle) || item.root.toLowerCase().includes(needle),
				);
	const isDisabled = !state.ready || state.isSending || state.isNavigating || isPreparing;

	useEffect(() => {
		if (project === null) {
			setBranches(undefined);
			return;
		}
		let cancelled = false;
		void call(window.moros.gitBranches(project.root))
			.then((info) => {
				if (!cancelled) setBranches({ root: project.root, ...info });
			})
			.catch((error: unknown) => {
				if (cancelled) return;
				setBranches(undefined);
				console.warn(`[moros] 无法读取 Git 分支：${errorMessage(error)}`);
			});
		return () => {
			cancelled = true;
		};
	}, [project?.root, dispatch]);

	// 菜单定位：优先向下展开，空间不足时翻转到上方，并夹在窗口内。
	useLayoutEffect(() => {
		if (!menuMounted) {
			setMenuStyle(undefined);
			return;
		}
		const trigger = triggerRef.current;
		const menu = menuRef.current;
		if (trigger === null || menu === null) return;
		const update = (): void => {
			const rect = trigger.getBoundingClientRect();
			const menuRect = menu.getBoundingClientRect();
			const gap = 6;
			const edge = 8;
			const below = window.innerHeight - rect.bottom - gap - edge;
			const above = rect.top - gap - edge;
			const openUp = below < menuRect.height && above > below;
			setMenuUp(openUp);
			const available = openUp ? above : below;
			const top = openUp ? rect.top - Math.min(menuRect.height, available) - gap : rect.bottom + gap;
			const left = Math.max(edge, Math.min(rect.left, window.innerWidth - menuRect.width - edge));
			setMenuStyle({
				top,
				left,
				maxHeight: Math.max(180, available),
				overflowY: "auto",
			});
		};
		update();
		window.addEventListener("resize", update);
		window.addEventListener("scroll", update, true);
		return () => {
			window.removeEventListener("resize", update);
			window.removeEventListener("scroll", update, true);
		};
	}, [menuMounted]);

	// 点击外部或 Escape 关闭菜单。
	useEffect(() => {
		if (!menuOpen) return;
		const close = (): void => setMenuOpen(false);
		const onPointerDown = (event: PointerEvent): void => {
			const target = event.target as Node;
			if (rootRef.current?.contains(target) === true || menuRef.current?.contains(target) === true) return;
			close();
		};
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") {
				event.preventDefault();
				close();
				triggerRef.current?.focus();
			}
		};
		document.addEventListener("pointerdown", onPointerDown);
		window.addEventListener("keydown", onKeyDown);
		return () => {
			document.removeEventListener("pointerdown", onPointerDown);
			window.removeEventListener("keydown", onKeyDown);
		};
	}, [menuOpen]);

	const draftTarget = project === null ? undefined : workspaceTarget(project);
	const draftPrepared =
		draftTarget === undefined ||
		(state.draftWorkspace !== undefined &&
			workspaceTargetsMatch(state.draftWorkspace, draftTarget, state.app?.platform ?? "win32"));

	// 通过侧栏「在工作区中新建任务」进入草稿时只设置了 draft.project，这里补上工作区准备，
	// 让文件标签、信任门等立即对应该工作区（下拉选择路径仍由 chooseProject 负责准备）。
	useEffect(() => {
		if (state.current !== undefined || project === null || draftPrepared || isPreparing) return;
		let cancelled = false;
		const generation = state.draftGeneration;
		void call(window.moros.prepareWorkspace(workspaceTarget(project)))
			.then((prepared) => {
				if (!cancelled) dispatch({ type: "prepare-workspace", project: prepared, generation });
			})
			.catch((error: unknown) => {
				if (!cancelled) console.warn(`[moros] 无法准备工作区：${errorMessage(error)}`);
			});
		return () => {
			cancelled = true;
		};
	}, [state.current, project, draftPrepared, isPreparing, state.draftGeneration, dispatch]);

	const branchInfo = branches !== undefined && branches.root === project?.root ? branches : undefined;
	const branchOptions = (branchInfo?.branches ?? []).map((branch): DropdownOption => ({
		value: branch,
		label: branch,
		icon: <BranchIcon size={14} />,
	}));
	const selectedBranch = state.draft.branch ?? branchInfo?.current;

	/** 选中工作区即准备目标工作区：需要信任时，信任门会立刻出现，而不是等到首次发送。 */
	const prepareDraftProject = async (next: ProjectRef): Promise<void> => {
		setIsPreparing(true);
		try {
			const prepared = await call(window.moros.prepareWorkspace(workspaceTarget(next)));
			dispatch({ type: "prepare-workspace", project: prepared, generation: state.draftGeneration });
		} finally {
			setIsPreparing(false);
		}
	};

	const chooseProject = (next: ProjectRef | null): void => {
		setMenuOpen(false);
		setSearch("");
		dispatch({ type: "draft-project", project: next });
		// 选完后把焦点交给输入框：避免触发器保持 :focus-within，清除按钮闪一下。
		document.querySelector<HTMLElement>(".composer .composer-input")?.focus();
		if (next !== null) void prepareDraftProject(next).catch(onError);
	};

	return (
		<>
			<div
				className={`project-picker-wrap ${project === null ? "" : "has-project"} ${isDisabled ? "is-disabled" : ""}`}
			>
				<button
					ref={triggerRef}
					type="button"
					className={`dropdown-trigger project-picker-trigger ${menuOpen ? "is-open" : ""}`}
					data-tooltip={project?.root ?? t("选择或创建工作区后，任务会归入该工作区")}
					aria-haspopup="listbox"
					aria-expanded={menuOpen}
					disabled={isDisabled}
					onClick={() => {
						if (menuOpen) setMenuOpen(false);
						else {
							setSearch("");
							setMenuOpen(true);
						}
					}}
				>
					<FolderIcon size={16} />
					<span>{project?.name ?? t("不指定工作区")}</span>
					<ChevronDownIcon size={12} />
				</button>
				{project === null ? null : (
					<button
						type="button"
						className="project-clear"
						data-tooltip={t("取消选择工作区")}
						aria-label={t("取消选择工作区")}
						disabled={isDisabled}
						onClick={() => dispatch({ type: "draft-project", project: null })}
					>
						<XIcon size={13} />
					</button>
				)}
			</div>
			{menuMounted
				? createPortal(
						<div
							ref={menuRef}
							className={`project-menu menu-surface ${menuClosing ? "is-closing" : ""}`}
							role="listbox"
							data-menu-direction={menuUp ? "up" : "down"}
							style={menuStyle}
							onKeyDown={(event) => {
								if (event.key === "Escape") setMenuOpen(false);
							}}
						>
							<div className="project-menu-search">
								<SearchIcon size={14} />
								<input
									autoFocus
									value={search}
									placeholder={t("在本机搜索名称或路径...")}
									aria-label={t("在本机搜索名称或路径...")}
									onChange={(event) => setSearch(event.target.value)}
								/>
							</div>
							<div className="project-menu-list">
								<button
									type="button"
									role="option"
									aria-selected={project === null}
									className={`dropdown-option ${project === null ? "is-selected" : ""}`}
									onClick={() => chooseProject(null)}
								>
									<span className="dropdown-option-text">
										<span className="dropdown-option-icon">
											<FolderIcon size={14} />
										</span>
										<span>{t("不指定工作区")}</span>
									</span>
									{project === null ? <CheckIcon size={14} /> : null}
								</button>
								{filteredProjects.map((item) => (
									<button
										key={item.root}
										type="button"
										role="option"
										aria-selected={project?.root === item.root}
										className={`dropdown-option ${project?.root === item.root ? "is-selected" : ""}`}
										data-tooltip={item.root}
										onClick={() => chooseProject(item)}
									>
										<span className="dropdown-option-text">
											<span className="dropdown-option-icon">
												<FolderIcon size={14} />
											</span>
											<span>{item.name}</span>
										</span>
										{project?.root === item.root ? <CheckIcon size={14} /> : null}
									</button>
								))}
								{needle.length > 0 && filteredProjects.length === 0 ? (
									<div className="project-menu-empty">{t("没有匹配的工作区")}</div>
								) : null}
							</div>
							<div className="project-menu-divider" />
							<button
								type="button"
								className="dropdown-option"
								onClick={() => {
									setMenuOpen(false);
									setIsCreating(true);
								}}
							>
								<span className="dropdown-option-text">
									<span className="dropdown-option-icon">
										<PlusIcon size={14} />
									</span>
									<span>{t("新建工作区")}</span>
								</span>
							</button>
						</div>,
						document.body,
					)
				: null}
			{project !== null && branchOptions.length > 0 ? (
				<Dropdown
					className="branch-picker"
					variant="inline"
					tooltip={t("首次发送前切换到该分支；工作区有未提交改动时不会切换")}
					disabled={isDisabled}
					value={selectedBranch ?? ""}
					options={branchOptions}
					placeholder={t("选择分支")}
					trigger={
						<>
							<BranchIcon size={16} />
							<span>{selectedBranch ?? t("选择分支")}</span>
						</>
					}
					onChange={(branch) => dispatch({ type: "draft-branch", branch })}
				/>
			) : null}
			{isCreating ? (
				<CreateProjectDialog
					onClose={() => setIsCreating(false)}
					onCreated={(project) => {
						dispatch({ type: "draft-project", project });
						void prepareDraftProject(project).catch(onError);
					}}
				/>
			) : null}
		</>
	);
}

function CreateProjectDialog({
	onClose,
	onCreated,
}: {
	readonly onClose: () => void;
	readonly onCreated: (project: ProjectRef) => void;
}): JSX.Element {
	const actions = useDesktopActions();
	const t = useT();
	const dialog = useRef<HTMLDialogElement | null>(null);
	const titleId = useId();
	const nameId = useId();
	const [name, setName] = useState("");
	const [sources, setSources] = useState<readonly string[]>([]);
	const [isCreating, setIsCreating] = useState(false);
	const [error, setError] = useState<string | undefined>();
	const closeTimer = useRef<number | undefined>(undefined);

	useEffect(() => {
		const element = dialog.current;
		element?.showModal();
		return () => window.clearTimeout(closeTimer.current);
	}, []);

	const requestClose = (): void => {
		const element = dialog.current;
		if (element === null) {
			onClose();
			return;
		}
		element.classList.add("is-closing");
		window.clearTimeout(closeTimer.current);
		closeTimer.current = window.setTimeout(() => onClose(), 130);
	};

	const pickSource = async (): Promise<void> => {
		setError(undefined);
		try {
			const picked = await actions.pickDirectory();
			if (picked === null || picked.length === 0) return;
			const additions = picked.filter((root) => !sources.includes(root));
			if (additions.length === 0) return;
			const next = [...sources, ...additions];
			setSources(next);
			const primary = next[0] as string;
			const oldPrimary = sources[0];
			const suggested =
				primary
					.split(/[\\/]/)
					.filter((part) => part.length > 0)
					.at(-1) ?? primary;
			if (name.trim().length === 0 || (oldPrimary !== undefined && name === oldPrimary.split(/[\\/]/).at(-1))) {
				setName(suggested);
			}
		} catch (cause) {
			setError(errorMessage(cause));
		}
	};

	const makePrimary = (root: string): void => {
		setSources([root, ...sources.filter((item) => item !== root)]);
	};

	const removeSource = (root: string): void => {
		setSources(sources.filter((item) => item !== root));
	};

	const create = async (): Promise<void> => {
		if (isCreating || name.trim().length === 0) return;
		setIsCreating(true);
		setError(undefined);
		try {
			const primary = sources[0];
			const selection =
				primary === undefined
					? await actions.createProjectDialog(name)
					: await actions.registerProject(primary, name, sources);
			if (selection !== null) {
				onCreated(selection.project);
				requestClose();
			}
		} catch (cause) {
			setError(errorMessage(cause));
		} finally {
			setIsCreating(false);
		}
	};

	return (
		<dialog
			ref={dialog}
			className="project-create-dialog workspace-create-dialog"
			aria-labelledby={titleId}
			onClose={onClose}
			onCancel={(event) => {
				event.preventDefault();
				requestClose();
			}}
		>
			<form
				onSubmit={(event) => {
					event.preventDefault();
					void create();
				}}
			>
				<div className="modal-head">
					<h2 id={titleId}>{t("新建工作区")}</h2>
					<button
						type="button"
						className="icon-button icon-close"
						aria-label={t("关闭")}
						onClick={requestClose}
						disabled={isCreating}
					>
						<XIcon size={16} />
					</button>
				</div>

				<div className="workspace-create-body">
					<div className="workspace-field">
						<span className="workspace-label">{t("文件所在位置")}</span>
						<div className="workspace-location">
							<MonitorIcon size={15} />
							<span>{t("此电脑")}</span>
							<ChevronDownIcon size={14} />
						</div>
					</div>

					<div className="workspace-field">
						<span className="workspace-label">{t("源文件夹")}</span>
						{sources.length === 0 ? (
							<button
								type="button"
								className="workspace-source-drop"
								disabled={isCreating}
								onClick={() => void pickSource()}
							>
								<span className="workspace-source-icon">
									<FolderPlusIcon size={18} />
								</span>
								<span className="workspace-source-title">{t("添加可读写文件夹")}</span>
							</button>
						) : (
							<div className="workspace-source-list">
								<div className="workspace-source-scroll">
									{sources.map((root, index) => (
										<div className="workspace-source-row" key={root}>
											<span className="workspace-source-icon">
												<FolderIcon size={16} />
											</span>
											<span className="workspace-source-path" data-tooltip={root}>
												{root}
											</span>
											{index === 0 ? (
												<span className="workspace-primary-badge">{t("主")}</span>
											) : (
												<button
													type="button"
													className="ghost-button workspace-source-primary"
													disabled={isCreating}
													onClick={() => makePrimary(root)}
												>
													{t("设为主要")}
												</button>
											)}
											<button
												type="button"
												className="icon-button icon-close"
												aria-label={t("移除文件夹")}
												disabled={isCreating}
												onClick={() => removeSource(root)}
											>
												<XIcon size={12} />
											</button>
										</div>
									))}
								</div>
								<button
									type="button"
									className="workspace-source-drop is-compact"
									disabled={isCreating}
									onClick={() => void pickSource()}
								>
									<span className="workspace-source-icon">
										<FolderPlusIcon size={16} />
									</span>
									<span className="workspace-source-title">{t("添加可读写文件夹")}</span>
								</button>
							</div>
						)}
					</div>

					<div className="workspace-field">
						<label className="workspace-label" htmlFor={nameId}>
							{t("工作区名称")}
						</label>
						<input
							id={nameId}
							className="workspace-name-input"
							autoFocus
							value={name}
							maxLength={PROJECT_NAME_MAX_LENGTH}
							disabled={isCreating}
							placeholder={t("输入名称...")}
							onChange={(event) => setName(event.target.value)}
						/>
					</div>
				</div>

				{error === undefined ? null : (
					<p className="project-create-error" role="alert">
						{error}
					</p>
				)}
				<div className="modal-actions">
					<button type="button" className="ghost-button" disabled={isCreating} onClick={requestClose}>
						{t("取消")}
					</button>
					<button type="submit" className="primary-button" disabled={isCreating || name.trim().length === 0}>
						{isCreating ? t("创建中…") : t("创建")}
					</button>
				</div>
			</form>
		</dialog>
	);
}
