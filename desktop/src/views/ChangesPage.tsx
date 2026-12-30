import { useCallback, useEffect, useRef, useState, type JSX } from "react";

import type { ChangeStats, FileChangeDiff } from "@moros/core";
import type { DiffHunk, DiffLine } from "@moros/core";
import type { CheckpointView, FileChangeSummary, GitChangeDiff, GitWorkspaceStatus } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { displayPath, fileName, relativeTime } from "../utils/format.ts";
import { PageHeader } from "../components/PageHeader.tsx";
import {
	ArrowLeftIcon,
	CircleAlertIcon,
	DiffIcon,
	RefreshIcon,
	RestoreIcon,
	RotateCcwIcon,
} from "../components/Icons.tsx";
import { useConfirm } from "../components/ConfirmDialog.tsx";
import { useApp, type PanelFocus } from "../store/state.tsx";
import { useDebouncedValue } from "../hooks/use-debounced.ts";
import { useContainerWidth } from "../hooks/use-container-width.ts";
import { isWorkbenchSingleMode } from "../utils/workbench.ts";
import type { SummaryDetailRequest } from "../utils/summary.ts";
import { useT, t as tr } from "../i18n/index.tsx";

export function ChangesPage({
	embedded = false,
	active = true,
	summaryRequest,
}: {
	readonly embedded?: boolean;
	readonly active?: boolean;
	readonly summaryRequest?: SummaryDetailRequest | undefined;
} = {}): JSX.Element {
	const { state, dispatch } = useApp();
	const { confirm } = useConfirm();
	const t = useT();
	const current = state.current;
	const project = state.project;
	const [source, setSource] = useState<"snapshot" | "git">("snapshot");
	const [focus, setFocus] = useState<PanelFocus | undefined>(undefined);
	const [changes, setChanges] = useState<readonly FileChangeSummary[]>([]);
	const [selected, setSelected] = useState<number | undefined>(undefined);
	const [diff, setDiff] = useState<FileChangeDiff | undefined>(undefined);
	const [diffLoading, setDiffLoading] = useState(false);
	const [checkpoint, setCheckpoint] = useState<CheckpointView | null>(null);
	const [stats, setStats] = useState<ChangeStats | undefined>(undefined);
	const [error, setError] = useState<string | undefined>(undefined);
	const [version, setVersion] = useState(0);
	const [viewMode, setViewMode] = useState<"unified" | "split">("unified");
	const [detailOpen, setDetailOpen] = useState(false);
	const [summaryView, setSummaryView] = useState<
		{ readonly mode: "all" | "single"; readonly path?: string } | undefined
	>(undefined);
	const lastSummaryNonce = useRef<number | undefined>(undefined);
	const { ref: containerRef, width: containerWidth } = useContainerWidth(560);
	const singleMode = embedded && isWorkbenchSingleMode(containerWidth);
	const lastSeq = current === undefined ? 0 : (state.eventCursors[current.meta.id]?.lastSeq ?? 0);
	// 每个事件都重读全量历史代价太高；事件流稳定 300ms 后再刷新。
	const debouncedSeq = useDebouncedValue(lastSeq, 300);
	const clearFocus = useCallback(() => setFocus(undefined), []);

	// 全页面模式消费全局变更焦点；嵌入工作台不读也不消费全局 pendingFocus。
	useEffect(() => {
		if (embedded || !active) return;
		const pending = state.pendingFocus;
		if (pending?.kind !== "snapshot" && pending?.kind !== "git") return;
		setSource(pending.kind);
		setFocus(pending);
		dispatch({ type: "focus-consumed" });
	}, [embedded, active, state.pendingFocus, dispatch]);

	useEffect(() => {
		setDetailOpen(false);
	}, [current?.meta.id]);

	// 摘要请求：all 展示全部 diff 卡片，single 只定位到对应文件的 diff。
	useEffect(() => {
		if (!embedded) return;
		if (summaryRequest === undefined) {
			setSummaryView(undefined);
			return;
		}
		if (lastSummaryNonce.current === summaryRequest.nonce) return;
		lastSummaryNonce.current = summaryRequest.nonce;
		setSource("snapshot");
		setSelected(undefined);
		setDetailOpen(false);
		if (summaryRequest.mode === "single" && summaryRequest.target !== undefined) {
			setSummaryView({ mode: "single", path: summaryRequest.target });
			setDetailOpen(true);
		} else {
			setSummaryView({ mode: "all" });
		}
	}, [embedded, summaryRequest]);

	useEffect(() => {
		if (summaryView?.mode !== "single" || summaryView.path === undefined) return;
		const matched = [...changes].reverse().find((change) => change.path === summaryView.path);
		if (matched !== undefined && selected !== matched.seq) setSelected(matched.seq);
	}, [summaryView, changes, selected]);

	useEffect(() => {
		if (!active) return;
		if (current === undefined) {
			setChanges([]);
			setStats(undefined);
			return;
		}
		let cancelled = false;
		void (async () => {
			try {
				const items = await call(window.moros.sessionsChanges(current.meta.id));
				if (cancelled) return;
				setChanges(items);
				setError(undefined);
				if (focus?.kind === "snapshot") {
					const matched = items.find((item) => item.path === focus.path);
					if (matched !== undefined) {
						setSelected(matched.seq);
						setFocus(undefined);
						return;
					}
				}
				setSelected((existing) =>
					existing !== undefined && items.some((item) => item.seq === existing) ? existing : items.at(-1)?.seq,
				);
			} catch (loadError) {
				if (!cancelled) setError(errorMessage(loadError));
			}
			try {
				const point = await call(window.moros.sessionsCheckpoint());
				if (!cancelled) setCheckpoint(point);
			} catch {
				if (!cancelled) setCheckpoint(null);
			}
			try {
				const result = await call(window.moros.sessionsChangeStats(current.meta.id));
				if (!cancelled) setStats(result);
			} catch {
				if (!cancelled) setStats(undefined);
			}
		})();
		return () => {
			cancelled = true;
		};
	}, [current?.meta.id, debouncedSeq, version, focus, active]);

	useEffect(() => {
		if (!active || (singleMode && !detailOpen)) return;
		if (current === undefined || selected === undefined) {
			setDiff(undefined);
			setDiffLoading(false);
			return;
		}
		// 先清掉上一个 diff，避免新路径下短暂显示旧内容。
		setDiff(undefined);
		setDiffLoading(true);
		let cancelled = false;
		void (async () => {
			try {
				const result = await call(window.moros.diffGet(selected));
				if (!cancelled) {
					setDiff(result);
					setError(undefined);
				}
			} catch (loadError) {
				if (!cancelled) setError(errorMessage(loadError));
			} finally {
				if (!cancelled) setDiffLoading(false);
			}
		})();
		return () => {
			cancelled = true;
		};
	}, [current?.meta.id, selected, version, singleMode, detailOpen, active]);

	const embeddedToolbar = (
		<div className="wb-embedded-toolbar">
			<div className="view-toggle">
				<button
					type="button"
					className={source === "snapshot" ? "is-active" : ""}
					aria-pressed={source === "snapshot"}
					onClick={() => setSource("snapshot")}
				>
					{t("Moros 快照")}
				</button>
				<button
					type="button"
					className={source === "git" ? "is-active" : ""}
					aria-pressed={source === "git"}
					onClick={() => setSource("git")}
				>
					{t("Git 工作区")}
				</button>
			</div>
			<button
				type="button"
				className="icon-button small"
				data-tooltip={t("刷新")}
				aria-label={t("刷新")}
				onClick={() => setVersion((value) => value + 1)}
			>
				<RefreshIcon size={15} />
			</button>
		</div>
	);

	if (source === "git") {
		if (embedded) {
			return (
				<div className="changes-page is-embedded">
					{embeddedToolbar}
					{project === undefined ? (
						<div className="page-empty">
							<DiffIcon size={22} />
							<p>{t("先打开一个工作区")}</p>
						</div>
					) : (
						<GitChangesView
							embedded
							active={active}
							externalVersion={version}
							root={project.root}
							onBack={() => setSource("snapshot")}
							focus={undefined}
							onFocusConsumed={clearFocus}
						/>
					)}
				</div>
			);
		}
		return project === undefined ? (
			<div className="page-empty">
				<DiffIcon size={22} />
				<p>{t("先打开一个工作区")}</p>
			</div>
		) : (
			<GitChangesView
				root={project.root}
				onBack={() => setSource("snapshot")}
				focus={focus?.kind === "git" ? focus : undefined}
				onFocusConsumed={clearFocus}
			/>
		);
	}

	if (current === undefined) {
		return (
			<div className={embedded ? "page-empty is-embedded" : "page-empty"}>
				{embedded ? embeddedToolbar : null}
				<div className="changes-empty-body">
					<DiffIcon size={22} />
					<p>{t("先打开一个会话")}</p>
					{project === undefined ? null : (
						<button className="ghost-button small" onClick={() => setSource("git")}>
							{t("Git 工作区")}
						</button>
					)}
				</div>
			</div>
		);
	}

	const selectedPath = diff?.path ?? changes.find((change) => change.seq === selected)?.path;

	if (embedded && summaryView?.mode === "single") {
		const summaryPath = summaryView.path ?? "";
		const matched = [...changes].reverse().find((change) => change.path === summaryPath);
		const loadingDiff =
			(matched !== undefined && (selected !== matched.seq || diffLoading)) ||
			(changes.length === 0 && error === undefined);
		return (
			<div className="changes-page is-embedded summary-changes-page" ref={containerRef}>
				{embeddedToolbar}
				{error !== undefined ? <div className="inline-notice notice-error">{error}</div> : null}
				<div className="summary-workbench-title-row">
					<div className="summary-workbench-title-wrap">
						<div className="summary-workbench-eyebrow">
							<DiffIcon size={12} />
							<span>{t("变更 · 单个文件")}</span>
						</div>
						<h2 className="summary-workbench-title">{fileName(summaryPath)}</h2>
						<p className="summary-workbench-subtitle">{displayPath(summaryPath)}</p>
					</div>
					<button type="button" className="ghost-button small" onClick={() => setSummaryView({ mode: "all" })}>
						<ArrowLeftIcon size={13} />
						{t("查看全部")}
					</button>
				</div>
				{loadingDiff ? (
					<div className="page-empty">
						<span className="spinner" />
						<p>{t("正在载入 Diff…")}</p>
					</div>
				) : matched === undefined ? (
					<div className="page-empty">
						<DiffIcon size={20} />
						<p>{t("未找到该文件的变更")}</p>
					</div>
				) : diff === undefined ? (
					<div className="page-empty">
						<DiffIcon size={20} />
						<p>{t("选择一条变更查看 Diff")}</p>
					</div>
				) : (
					<div className="summary-change-card">
						<DiffViewer diff={diff} viewMode={viewMode} onViewModeChange={setViewMode} />
					</div>
				)}
			</div>
		);
	}

	if (embedded && summaryView?.mode === "all") {
		const ordered = [...changes].reverse();
		return (
			<div className="changes-page is-embedded summary-changes-page" ref={containerRef}>
				{embeddedToolbar}
				{error !== undefined ? <div className="inline-notice notice-error">{error}</div> : null}
				<div className="summary-workbench-head">
					<div className="summary-workbench-eyebrow">
						<DiffIcon size={12} />
						<span>{t("变更")}</span>
					</div>
					<h2 className="summary-workbench-title">{t("本次会话的变更")}</h2>
					<p className="summary-workbench-subtitle">{t("快照与 Git 变更详情；每个文件单独展示完整差异。")}</p>
				</div>
				<div className="summary-chip-row">
					<span className="summary-chip">{t("{count} 个文件", { count: changes.length })}</span>
					{stats !== undefined && stats.added > 0 ? <span className="summary-chip added">+{stats.added}</span> : null}
					{stats !== undefined && stats.removed > 0 ? (
						<span className="summary-chip removed">-{stats.removed}</span>
					) : null}
				</div>
				{ordered.length === 0 ? (
					<div className="side-empty">{t("当前会话还没有文件变更")}</div>
				) : (
					<div className="summary-change-list">
						{ordered.map((change) => (
							<SummaryChangeDiffCard key={change.seq} change={change} active={active} version={version} />
						))}
					</div>
				)}
			</div>
		);
	}

	return (
		<div className={embedded ? "changes-page is-embedded" : "changes-page"} ref={embedded ? containerRef : undefined}>
			{embedded ? (
				embeddedToolbar
			) : (
				<PageHeader
					title={t("变更")}
					subtitle={t("快照来源：文件工具产生的事件；不会自动包含 Shell 改动。")}
					actions={
						<>
							<div className="view-toggle">
								<button className="is-active" aria-pressed="true" onClick={() => setSource("snapshot")}>
									{t("Moros 快照")}
								</button>
								<button onClick={() => setSource("git")}>{t("Git 工作区")}</button>
							</div>
							<button
								className="icon-button"
								data-tooltip={t("刷新")}
								aria-label={t("刷新")}
								onClick={() => setVersion((value) => value + 1)}
							>
								<RefreshIcon size={16} />
							</button>
							{checkpoint !== null ? (
								<button
									className="icon-button"
									data-tooltip={t("恢复检查点")}
									aria-label={t("恢复检查点")}
									onClick={async () => {
										const confirmed = await confirm({
											title: t("恢复检查点"),
											message: t("恢复到最近检查点？当前工作区中该检查点涉及的文件会被写回。"),
											confirmLabel: t("恢复"),
											danger: true,
										});
										if (!confirmed) return;
										try {
											await call(window.moros.sessionsRestore(checkpoint.id));
											setVersion((value) => value + 1);
										} catch (restoreError) {
											if (current !== undefined) {
												dispatch({
													type: "inline-notice",
													sessionId: current.meta.id,
													tone: "error",
													text: errorMessage(restoreError),
												});
											} else {
												console.error(`[moros] ${errorMessage(restoreError)}`);
											}
										}
									}}
								>
									<RestoreIcon size={16} />
								</button>
							) : null}
							<button
								className="icon-button danger"
								data-tooltip={t("回滚整个任务")}
								aria-label={t("回滚整个任务")}
								onClick={async () => {
									const confirmed = await confirm({
										title: t("回滚整个任务"),
										message: t("回滚该会话内的全部文件改动？所有文件将恢复到任务开始前的状态，该操作不可恢复。"),
										confirmLabel: t("全部回滚"),
										danger: true,
									});
									if (!confirmed) return;
									try {
										await call(window.moros.sessionsRollbackTask());
										setVersion((value) => value + 1);
									} catch (rollbackError) {
										dispatch({
											type: "inline-notice",
											sessionId: current.meta.id,
											tone: "error",
											text: errorMessage(rollbackError),
										});
									}
								}}
							>
								<RotateCcwIcon size={16} />
							</button>
							<button
								className="icon-button danger"
								data-tooltip={t("回滚最近一步")}
								aria-label={t("回滚最近一步")}
								onClick={async () => {
									const confirmed = await confirm({
										title: t("回滚改动"),
										message: t("回滚最近一次文件改动？该操作不可恢复。"),
										confirmLabel: t("回滚"),
										danger: true,
									});
									if (!confirmed) return;
									try {
										await call(window.moros.sessionsRollback());
										setVersion((value) => value + 1);
									} catch (rollbackError) {
										if (current !== undefined) {
											dispatch({
												type: "inline-notice",
												sessionId: current.meta.id,
												tone: "error",
												text: errorMessage(rollbackError),
											});
										} else {
											console.error(`[moros] ${errorMessage(rollbackError)}`);
										}
									}
								}}
							>
								<ArrowLeftIcon size={16} />
							</button>
						</>
					}
				/>
			)}

			{error !== undefined ? <div className="inline-notice notice-error">{error}</div> : null}
			<div className={`changes-body ${singleMode ? "is-single" : ""}`}>
				<div className="change-list" hidden={singleMode && detailOpen}>
					{stats !== undefined && stats.files > 0 ? (
						<div className="change-summary">
							<span className="change-summary-files">{t("{count} 个文件", { count: stats.files })}</span>
							{stats.added > 0 ? <span className="added">+{stats.added}</span> : null}
							{stats.removed > 0 ? <span className="removed">−{stats.removed}</span> : null}
						</div>
					) : null}
					{changes.length === 0 ? <div className="side-empty">{t("当前会话还没有文件变更")}</div> : null}
					{[...changes].reverse().map((change) => (
						<button
							key={change.seq}
							className={`change-row ${selected === change.seq ? "is-selected" : ""}`}
							onClick={() => {
								setSelected(change.seq);
								setDetailOpen(true);
							}}
							data-tooltip={change.path}
						>
							<span className={`file-op op-${change.op}`}>{opLabel(change.op)}</span>
							<span className="change-path">{displayPath(change.path)}</span>
							<small>{relativeTime(change.ts)}</small>
						</button>
					))}
				</div>
				<div className="diff-pane" hidden={singleMode && !detailOpen}>
					{embedded && singleMode ? (
						<div className="wb-detail-back-bar">
							<button type="button" className="ghost-button small" onClick={() => setDetailOpen(false)}>
								<ArrowLeftIcon size={14} />
								{t("返回列表")}
							</button>
							<span className="wb-detail-path" data-tooltip={selectedPath} title={selectedPath}>
								{selectedPath !== undefined ? displayPath(selectedPath) : ""}
							</span>
						</div>
					) : null}
					{diffLoading ? (
						<div className="page-empty">
							<span className="spinner" />
							<p>{t("正在载入 Diff…")}</p>
						</div>
					) : diff === undefined ? (
						<div className="page-empty">
							<DiffIcon size={20} />
							<p>{t("选择一条变更查看 Diff")}</p>
						</div>
					) : (
						<DiffViewer diff={diff} viewMode={viewMode} onViewModeChange={setViewMode} />
					)}
				</div>
			</div>
		</div>
	);
}

interface DiffViewData {
	readonly path: string;
	readonly hunks: readonly DiffHunk[];
	readonly added: number;
	readonly removed: number;
	readonly binary: boolean;
	readonly degraded?: boolean;
	readonly truncated?: boolean;
}

/** 摘要「查看全部」里的单个文件 diff 卡片：按需加载自己的 diff，互不阻塞。 */
function SummaryChangeDiffCard({
	change,
	active,
	version,
}: {
	readonly change: FileChangeSummary;
	readonly active: boolean;
	readonly version: number;
}): JSX.Element {
	const t = useT();
	const [diff, setDiff] = useState<FileChangeDiff | undefined>(undefined);
	const [loading, setLoading] = useState(false);
	const [error, setError] = useState<string | undefined>(undefined);
	const [viewMode, setViewMode] = useState<"unified" | "split">("unified");

	useEffect(() => {
		if (!active) return;
		setDiff(undefined);
		setLoading(true);
		setError(undefined);
		let cancelled = false;
		void call(window.moros.diffGet(change.seq))
			.then((result) => {
				if (!cancelled) setDiff(result);
			})
			.catch((loadError: unknown) => {
				if (!cancelled) setError(errorMessage(loadError));
			})
			.finally(() => {
				if (!cancelled) setLoading(false);
			});
		return () => {
			cancelled = true;
		};
	}, [active, change.seq, version]);

	return (
		<div className="summary-change-card">
			{loading ? (
				<div className="page-empty">
					<span className="spinner" />
					<p>{t("正在载入 Diff…")}</p>
				</div>
			) : error !== undefined ? (
				<div className="inline-notice notice-error">{error}</div>
			) : diff === undefined ? (
				<div className="page-empty">
					<DiffIcon size={20} />
					<p>{t("暂无 Diff")}</p>
				</div>
			) : (
				<>
					<div className="summary-change-card-meta">
						<span className={`file-op op-${change.op}`}>{opLabel(change.op)}</span>
						<small>{relativeTime(change.ts)}</small>
					</div>
					<DiffViewer diff={diff} viewMode={viewMode} onViewModeChange={setViewMode} />
				</>
			)}
		</div>
	);
}

function DiffViewer({
	diff,
	viewMode,
	onViewModeChange,
}: {
	readonly diff: DiffViewData;
	readonly viewMode: "unified" | "split";
	readonly onViewModeChange: (mode: "unified" | "split") => void;
}): JSX.Element {
	const t = useT();
	return (
		<>
			<div className="diff-head">
				<strong>{displayPath(diff.path)}</strong>
				<div className="diff-head-right">
					<div className="view-toggle">
						<button className={viewMode === "unified" ? "is-active" : ""} onClick={() => onViewModeChange("unified")}>
							{t("统一")}
						</button>
						<button className={viewMode === "split" ? "is-active" : ""} onClick={() => onViewModeChange("split")}>
							{t("并排")}
						</button>
					</div>
					<span className="diff-stats">
						{diff.added > 0 ? <span className="added">+{diff.added}</span> : null}
						{diff.removed > 0 ? <span className="removed">−{diff.removed}</span> : null}
					</span>
				</div>
			</div>
			{diff.binary ? (
				<div className="inline-notice notice-warn">
					<CircleAlertIcon size={14} /> {t("二进制文件，仅显示变更")}
				</div>
			) : null}
			{diff.degraded === true ? (
				<div className="inline-notice notice-warn">{t("文件过大，已降级为整段替换展示")}</div>
			) : null}
			{diff.truncated === true ? <div className="inline-notice notice-warn">{t("文件过大，已跳过 Diff")}</div> : null}
			<div className="diff-content">
				{diff.hunks.map((hunk, hunkIndex) => (
					<div className="diff-hunk" key={hunkIndex}>
						<div className="diff-hunk-head">
							@@ -{hunk.oldStart},{hunk.oldCount} +{hunk.newStart},{hunk.newCount} @@
						</div>
						{viewMode === "unified" ? (
							hunk.lines.map((line, lineIndex) => (
								<div className={`diff-line ${line.kind}`} key={lineIndex}>
									<span className="diff-number">{line.oldLine ?? ""}</span>
									<span className="diff-number">{line.newLine ?? ""}</span>
									<span className="diff-marker">{line.kind === "add" ? "+" : line.kind === "remove" ? "−" : " "}</span>
									<span className="diff-text">{line.text.length > 0 ? line.text : " "}</span>
								</div>
							))
						) : (
							<SplitHunk hunk={hunk} />
						)}
					</div>
				))}
			</div>
		</>
	);
}

const GIT_GROUPS = [
	{ group: "staged", label: "已暂存" },
	{ group: "unstaged", label: "未暂存" },
	{ group: "untracked", label: "未跟踪" },
] as const;

/** 只读 Git 工作区视图：与会话快照完全分开，不提供回滚或提交。 */
function GitChangesView({
	root,
	onBack,
	focus,
	onFocusConsumed,
	embedded = false,
	active = true,
	externalVersion = 0,
}: {
	readonly root: string;
	readonly onBack: () => void;
	readonly focus: Extract<PanelFocus, { kind: "git" }> | undefined;
	readonly onFocusConsumed: () => void;
	readonly embedded?: boolean;
	readonly active?: boolean;
	readonly externalVersion?: number;
}): JSX.Element {
	const t = useT();
	const [status, setStatus] = useState<GitWorkspaceStatus | undefined>(undefined);
	const [selected, setSelected] = useState<
		{ readonly group: GitChangeDiff["group"]; readonly path: string } | undefined
	>(undefined);
	const [diff, setDiff] = useState<GitChangeDiff | undefined>(undefined);
	const [diffLoading, setDiffLoading] = useState(false);
	const [error, setError] = useState<string | undefined>(undefined);
	const [localVersion, setLocalVersion] = useState(0);
	const version = localVersion + externalVersion;
	const [viewMode, setViewMode] = useState<"unified" | "split">("unified");
	const [detailOpen, setDetailOpen] = useState(false);
	const { ref: containerRef, width: containerWidth } = useContainerWidth(560);
	const singleMode = embedded && isWorkbenchSingleMode(containerWidth);

	useEffect(() => {
		if (embedded || focus === undefined) return;
		setSelected({ group: focus.group, path: focus.path });
		onFocusConsumed();
	}, [embedded, focus, onFocusConsumed]);

	useEffect(() => {
		if (!active) return;
		let cancelled = false;
		void call(window.moros.gitWorkspaceStatus(root))
			.then((next) => {
				if (cancelled) return;
				setStatus(next);
				setError(undefined);
				const first = GIT_GROUPS.flatMap(({ group }) => next[group].map((change) => ({ group, path: change.path })))[0];
				setSelected((existing) => {
					const valid =
						existing !== undefined &&
						GIT_GROUPS.some(
							({ group }) => group === existing.group && next[group].some((item) => item.path === existing.path),
						);
					return valid ? existing : first;
				});
			})
			.catch((loadError: unknown) => {
				if (!cancelled) setError(errorMessage(loadError));
			});
		return () => {
			cancelled = true;
		};
	}, [root, version, active]);

	useEffect(() => {
		if (!active || (singleMode && !detailOpen)) return;
		if (selected === undefined) {
			setDiff(undefined);
			setDiffLoading(false);
			return;
		}
		setDiff(undefined);
		setDiffLoading(true);
		let cancelled = false;
		void call(window.moros.gitWorkspaceDiff(root, selected.group, selected.path))
			.then((next) => {
				if (!cancelled) {
					setDiff(next);
					setError(undefined);
				}
			})
			.catch((loadError: unknown) => {
				if (!cancelled) setError(errorMessage(loadError));
			})
			.finally(() => {
				if (!cancelled) setDiffLoading(false);
			});
		return () => {
			cancelled = true;
		};
	}, [root, selected, version, singleMode, detailOpen, active]);

	const count = status === undefined ? 0 : GIT_GROUPS.reduce((total, { group }) => total + status[group].length, 0);

	return (
		<div className={embedded ? "git-changes-embedded" : "changes-page"} ref={embedded ? containerRef : undefined}>
			{embedded ? null : (
				<PageHeader
					title={t("变更")}
					subtitle={t("Git 来源：当前工作区，只读。")}
					actions={
						<>
							<div className="view-toggle">
								<button onClick={onBack}>{t("Moros 快照")}</button>
								<button className="is-active" aria-pressed="true">
									{t("Git 工作区")}
								</button>
							</div>
							<button
								className="icon-button"
								data-tooltip={t("刷新")}
								aria-label={t("刷新")}
								onClick={() => setLocalVersion((value) => value + 1)}
							>
								<RefreshIcon size={16} />
							</button>
						</>
					}
				/>
			)}
			{error !== undefined ? <div className="inline-notice notice-error">{error}</div> : null}
			<div className={`changes-body ${singleMode ? "is-single" : ""}`}>
				<div className="change-list" hidden={singleMode && detailOpen}>
					{status !== undefined && count > 0 ? (
						<div className="change-summary">{t("{count} 个文件", { count })}</div>
					) : null}
					{status !== undefined && count === 0 ? <div className="side-empty">{t("工作区没有 Git 变更")}</div> : null}
					{GIT_GROUPS.map(({ group, label }) =>
						(status?.[group].length ?? 0) === 0 ? null : (
							<div key={group}>
								<div className="git-group-label">{t(label)}</div>
								{status?.[group].map((change) => (
									<button
										key={`${group}:${change.path}`}
										className={`change-row ${selected?.group === group && selected.path === change.path ? "is-selected" : ""}`}
										onClick={() => {
											setSelected({ group, path: change.path });
											setDetailOpen(true);
										}}
										data-tooltip={change.path}
									>
										<span className={`file-op op-${change.op}`}>{opLabel(change.op)}</span>
										<span className="change-path">{displayPath(change.path)}</span>
									</button>
								))}
							</div>
						),
					)}
				</div>
				<div className="diff-pane" hidden={singleMode && !detailOpen}>
					{embedded && singleMode ? (
						<div className="wb-detail-back-bar">
							<button type="button" className="ghost-button small" onClick={() => setDetailOpen(false)}>
								<ArrowLeftIcon size={14} />
								{t("返回列表")}
							</button>
							<span
								className="wb-detail-path"
								data-tooltip={diff?.path ?? selected?.path}
								title={diff?.path ?? selected?.path}
							>
								{displayPath(diff?.path ?? selected?.path ?? "")}
							</span>
						</div>
					) : null}
					{diffLoading ? (
						<div className="page-empty">
							<span className="spinner" />
							<p>{t("正在载入 Diff…")}</p>
						</div>
					) : diff === undefined ? (
						<div className="page-empty">
							<DiffIcon size={20} />
							<p>{t("选择一条变更查看 Diff")}</p>
						</div>
					) : (
						<DiffViewer diff={diff} viewMode={viewMode} onViewModeChange={setViewMode} />
					)}
				</div>
			</div>
		</div>
	);
}

function SplitHunk({ hunk }: { readonly hunk: DiffHunk }): JSX.Element {
	const rows = splitRows(hunk.lines);
	return (
		<div className="diff-split">
			{rows.map((row, index) => (
				<div className="split-row" key={index}>
					<SplitCell line={row.left} side="left" />
					<SplitCell line={row.right} side="right" />
				</div>
			))}
		</div>
	);
}

function SplitCell({
	line,
	side,
}: {
	readonly line: DiffLine | undefined;
	readonly side: "left" | "right";
}): JSX.Element {
	const number = line === undefined ? "" : side === "left" ? (line.oldLine ?? "") : (line.newLine ?? "");
	const kind = line?.kind ?? "empty";
	return (
		<div className={`split-cell ${kind} ${side}`}>
			<span className="diff-number">{number}</span>
			<span className="diff-text">{line === undefined ? "" : line.text.length > 0 ? line.text : " "}</span>
		</div>
	);
}

interface SplitRow {
	readonly left?: DiffLine;
	readonly right?: DiffLine;
}

/** 把 hunk 的删除/新增段按行配对成左右两栏；相等的行两侧同源。 */
function splitRows(lines: readonly DiffLine[]): readonly SplitRow[] {
	const rows: SplitRow[] = [];
	let index = 0;
	while (index < lines.length) {
		const line = lines[index];
		if (line === undefined) break;
		if (line.kind === "equal") {
			rows.push({ left: line, right: line });
			index += 1;
			continue;
		}
		const removes: DiffLine[] = [];
		const adds: DiffLine[] = [];
		while (index < lines.length && lines[index]?.kind === "remove") {
			const remove = lines[index];
			if (remove !== undefined) removes.push(remove);
			index += 1;
		}
		while (index < lines.length && lines[index]?.kind === "add") {
			const add = lines[index];
			if (add !== undefined) adds.push(add);
			index += 1;
		}
		const count = Math.max(removes.length, adds.length);
		for (let offset = 0; offset < count; offset += 1) {
			const left = removes[offset];
			const right = adds[offset];
			rows.push({
				...(left === undefined ? {} : { left }),
				...(right === undefined ? {} : { right }),
			});
		}
	}
	return rows;
}

function opLabel(op: FileChangeSummary["op"]): string {
	if (op === "create") return tr("新建");
	if (op === "delete") return tr("删除");
	return tr("修改");
}
