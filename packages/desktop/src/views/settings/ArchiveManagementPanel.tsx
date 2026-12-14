import { useEffect, useRef, useState, type JSX } from "react";

import type { ArchivedSessionPage } from "../../shared/contract.ts";

import { relativeTime } from "../../utils/format.ts";
import { displaySessionTitle } from "../../utils/labels.ts";
import { workspaceRootsMatch } from "../../utils/workspace.ts";

import { Dropdown } from "../../components/Dropdown.tsx";

import { RefreshIcon, SearchIcon, MoreIcon, TrashIcon } from "../../components/Icons.tsx";
import { SettingsSection } from "./primitives.tsx";

import { useT } from "../../i18n/index.tsx";

export function ArchiveManagementPanel({
	page,
	loading,
	initialLoading,
	error,
	query,
	projectRoot,
	actionId,
	cursor,
	taskRoot,
	platform,
	onQueryChange,
	onProjectChange,
	onRefresh,
	onLoadMore,
	onRestore,
	onDelete,
}: {
	readonly page: ArchivedSessionPage | undefined;
	readonly loading: boolean;
	readonly initialLoading: boolean;
	readonly error: string | undefined;
	readonly query: string;
	readonly projectRoot: string;
	readonly actionId: string | undefined;
	readonly cursor: number | undefined;
	readonly taskRoot: string;
	readonly platform: NodeJS.Platform;
	readonly onQueryChange: (query: string) => void;
	readonly onProjectChange: (root: string) => void;
	readonly onRefresh: () => void;
	readonly onLoadMore: () => void;
	readonly onRestore: (id: string) => void;
	readonly onDelete: (id: string, title: string, projectRoot: string) => void;
}): JSX.Element {
	const t = useT();
	const projectName = (root: string): string =>
		workspaceRootsMatch(root, taskRoot, platform) ? t("任务") : root.replaceAll("\\", "/").split("/").at(-1) || root;
	const projectNameCounts = new Map<string, number>();
	const [openMenuId, setOpenMenuId] = useState<string | undefined>(undefined);
	const [menuClosing, setMenuClosing] = useState(false);
	const menuTimer = useRef<number | undefined>(undefined);
	const menuRootRef = useRef<HTMLDivElement>(null);

	useEffect(() => () => window.clearTimeout(menuTimer.current), []);

	const closeMenu = (): void => {
		if (openMenuId === undefined) return;
		setMenuClosing(true);
		window.clearTimeout(menuTimer.current);
		menuTimer.current = window.setTimeout(() => {
			menuTimer.current = undefined;
			setMenuClosing(false);
			setOpenMenuId(undefined);
		}, 120);
	};

	useEffect(() => {
		if (openMenuId === undefined) return;
		const close = (): void => closeMenu();
		const onPointerDown = (event: PointerEvent): void => {
			if (menuRootRef.current !== null && !menuRootRef.current.contains(event.target as Node)) closeMenu();
		};
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") closeMenu();
		};
		document.addEventListener("pointerdown", onPointerDown);
		document.addEventListener("keydown", onKeyDown);
		return () => {
			document.removeEventListener("pointerdown", onPointerDown);
			document.removeEventListener("keydown", onKeyDown);
		};
	}, [openMenuId]);
	for (const root of page?.projects ?? []) {
		const name = projectName(root);
		projectNameCounts.set(name, (projectNameCounts.get(name) ?? 0) + 1);
	}
	const projectLabel = (root: string): string => {
		const name = projectName(root);
		return (projectNameCounts.get(name) ?? 0) > 1 ? `${name} · ${root}` : name;
	};
	return (
		<SettingsSection
			title={t("已归档会话")}
			description={t("跨工作区查看 Moros 本机保存的归档会话。恢复会保留原会话与历史。")}
		>
			<div className="archive-toolbar">
				<label className="search-box">
					<SearchIcon size={14} />
					<input value={query} placeholder={t("搜索标题")} onChange={(event) => onQueryChange(event.target.value)} />
				</label>
				<Dropdown
					className="archive-project-select"
					value={projectRoot}
					options={[
						{ value: "", label: t("所有工作区") },
						...(page?.projects.map((root) => ({ value: root, label: projectLabel(root) })) ?? []),
					]}
					onChange={onProjectChange}
				/>
				<button className="ghost-button small" disabled={loading} onClick={onRefresh}>
					<RefreshIcon size={13} />
					{t("刷新")}
				</button>
			</div>
			{initialLoading ? <div className="settings-loading">{t("正在载入归档会话…")}</div> : null}
			{error === undefined ? null : (
				<div className="inline-notice notice-error archive-error" role="alert">
					<span>{error}</span>
					{!loading ? (
						<button className="ghost-button small" onClick={onRefresh}>
							{t("重试")}
						</button>
					) : null}
				</div>
			)}
			{!loading && error === undefined && page?.items.length === 0 ? (
				<div className="settings-empty-hint">
					{page.projects.length === 0 ? t("还没有归档会话。") : t("没有符合当前搜索和工作区筛选的归档会话。")}
				</div>
			) : null}
			{page !== undefined && page.items.length > 0 ? (
				<div className="archive-list">
					{page.items.map((meta) => (
						<div className="archive-row" key={meta.id}>
							<span className="archive-row-main">
								<strong title={displaySessionTitle(meta.title)}>{displaySessionTitle(meta.title)}</strong>
								<small title={meta.projectRoot}>
									{projectLabel(meta.projectRoot)} · {relativeTime(meta.updatedAt)} · {meta.id}
								</small>
							</span>
							<button
								type="button"
								className="primary-button small"
								disabled={actionId !== undefined}
								onClick={() => onRestore(meta.id)}
							>
								{t("恢复")}
							</button>
							<div className="archive-row-menu" ref={openMenuId === meta.id ? menuRootRef : undefined}>
								<button
									type="button"
									className="ghost-button small archive-more-trigger"
									aria-label={t("会话操作")}
									aria-haspopup="menu"
									aria-expanded={openMenuId === meta.id}
									disabled={actionId !== undefined}
									onClick={() => setOpenMenuId((current) => (current === meta.id ? undefined : meta.id))}
								>
									<MoreIcon size={15} />
								</button>
								{openMenuId === meta.id ? (
									<div
										className={`archive-row-dropdown menu-surface ${menuClosing ? "is-closing" : ""}`}
										role="menu"
										data-menu-direction="down"
									>
										<button
											type="button"
											role="menuitem"
											className="archive-row-delete"
											disabled={actionId !== undefined}
											onClick={() => {
												closeMenu();
												onDelete(meta.id, displaySessionTitle(meta.title), meta.projectRoot);
											}}
										>
											<TrashIcon size={14} />
											{t("永久删除")}
										</button>
									</div>
								) : null}
							</div>
						</div>
					))}
				</div>
			) : null}
			{cursor !== undefined && page !== undefined && page.items.length > 0 ? (
				<button className="load-older" disabled={loading} onClick={onLoadMore}>
					{t("加载更多")}
				</button>
			) : null}
		</SettingsSection>
	);
}
