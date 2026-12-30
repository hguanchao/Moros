import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type JSX } from "react";

import type { WorkspaceEntry, ReadTextFileResult } from "@moros/core";
import { useDesktopActions } from "../hooks/actions.ts";
import { call, errorMessage } from "../api/api.ts";
import { fileName, formatBytes } from "../utils/format.ts";
import { highlightLinesToHtml, languageForPath } from "../utils/code-highlight.ts";
import { PageHeader } from "../components/PageHeader.tsx";
import { useT, t as tr } from "../i18n/index.tsx";
import { SkeletonLine } from "../components/Skeleton.tsx";
import { useContainerWidth } from "../hooks/use-container-width.ts";
import { isWorkbenchSingleMode } from "../utils/workbench.ts";
import type { SummaryDetailRequest } from "../utils/summary.ts";
import { workspaceRootsMatch } from "../utils/workspace.ts";
import {
	ArrowLeftIcon,
	ChevronDownIcon,
	ChevronRightIcon,
	CircleAlertIcon,
	FileIcon,
	FolderIcon,
	FolderOpenIcon,
	RefreshIcon,
	SearchIcon,
	XIcon,
} from "../components/Icons.tsx";
import { useApp } from "../store/state.tsx";

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "webp", "gif", "bmp", "ico", "avif"]);

type Preview =
	| { readonly kind: "empty" }
	| { readonly kind: "loading" }
	| { readonly kind: "text"; readonly data: ReadTextFileResult }
	| { readonly kind: "image"; readonly dataUrl: string; readonly bytes: number; readonly truncated: boolean }
	| { readonly kind: "binary"; readonly bytes: number }
	| { readonly kind: "error"; readonly message: string };

export function FilesPage({
	embedded = false,
	active = true,
	summaryRequest,
	onActiveFileChange,
}: {
	readonly embedded?: boolean;
	readonly active?: boolean;
	readonly summaryRequest?: SummaryDetailRequest | undefined;
	/** 工作台文件标签标题：有文件正在预览时回传文件名，回到文件树时回传 undefined。 */
	readonly onActiveFileChange?: ((name: string | undefined) => void) | undefined;
} = {}): JSX.Element {
	const { state, dispatch } = useApp();
	const actions = useDesktopActions();
	const t = useT();
	const platform = state.app?.platform ?? "win32";
	const draftProject = state.draft.project;
	// 工作台文件标签只展示当前任务实际绑定的工作区：新建任务未指定工作区时，不把默认任务根当成「Moros」文件夹展示。
	const project =
		embedded && state.current === undefined
			? draftProject === null
				? state.project?.target.kind === "tasks"
					? undefined
					: state.project
				: state.project !== undefined && workspaceRootsMatch(state.project.root, draftProject.root, platform)
					? state.project
					: undefined
			: state.project;
	/** 「打开工作区」失败就地反馈：该空态没有会话上下文，够不到输入框上方的消息条。 */
	const [openError, setOpenError] = useState<string | undefined>(undefined);
	const [selected, setSelected] = useState<string | undefined>(undefined);
	const [revealPath, setRevealPath] = useState<string | undefined>(undefined);
	const [preview, setPreview] = useState<Preview>({ kind: "empty" });
	const [localVersion, setLocalVersion] = useState(0);
	const [query, setQuery] = useState("");
	const [matches, setMatches] = useState<readonly string[]>([]);
	const [searching, setSearching] = useState(false);
	const [fileDetailOpen, setFileDetailOpen] = useState(false);
	const [summarySingle, setSummarySingle] = useState(false);
	const { ref: containerRef, width: containerWidth } = useContainerWidth(560);
	const singleMode = embedded && isWorkbenchSingleMode(containerWidth);
	const lastFocusNonce = useRef<number | undefined>(undefined);
	const version = state.workspaceVersion + localVersion;

	const chooseFile = (path: string): void => {
		setSelected(path);
		if (singleMode) setFileDetailOpen(true);
	};
	const activeFileLabel =
		selected !== undefined && (summarySingle || !singleMode || fileDetailOpen) ? fileName(selected) : undefined;

	useEffect(() => {
		onActiveFileChange?.(activeFileLabel);
	}, [activeFileLabel, onActiveFileChange]);

	useEffect(
		() => () => {
			onActiveFileChange?.(undefined);
		},
		[onActiveFileChange],
	);

	// 全页模式下右侧面板产物条目跳到文件页时定位；嵌入工作台不消费全局 pendingFocus。
	useEffect(() => {
		if (embedded || !active) return;
		const focus = state.pendingFocus;
		if (focus?.kind !== "file") return;
		setSelected(focus.path);
		setRevealPath(focus.path);
		setQuery("");
		dispatch({ type: "focus-consumed" });
	}, [embedded, active, state.pendingFocus, dispatch]);

	// 嵌入工作台摘要请求：single 只展示目标文件，all 回到工作区文件树。
	useEffect(() => {
		if (!embedded) return;
		if (summaryRequest === undefined) {
			setSummarySingle(false);
			return;
		}
		if (lastFocusNonce.current === summaryRequest.nonce) return;
		lastFocusNonce.current = summaryRequest.nonce;
		setQuery("");
		if (summaryRequest.mode === "single" && summaryRequest.target !== undefined) {
			setSelected(summaryRequest.target);
			setRevealPath(summaryRequest.target);
			setFileDetailOpen(true);
			setSummarySingle(true);
			return;
		}
		setSummarySingle(false);
		setSelected(undefined);
		setRevealPath(undefined);
		setFileDetailOpen(false);
	}, [embedded, summaryRequest]);

	/** 文件名搜索：防抖后递归遍历工作区（忽略目录由 listDirectory 统一处理），大小写不敏感。 */
	useEffect(() => {
		if (!active) return;
		const needle = query.trim().toLocaleLowerCase();
		if (needle.length === 0) {
			setMatches([]);
			setSearching(false);
			return;
		}
		let cancelled = false;
		// 输入过程中不立即遍历：每次按键都全树扫描会在快速输入时堆积多份并发 RPC。
		const timer = setTimeout(() => {
			setSearching(true);
			void collectMatchingFiles("", needle, () => cancelled).then((found) => {
				if (cancelled) return;
				setMatches(found);
				setSearching(false);
			});
		}, 250);
		return () => {
			cancelled = true;
			clearTimeout(timer);
		};
	}, [query, version, active]);

	useEffect(() => {
		if (!active) return;
		if (selected === undefined || project === undefined) {
			setPreview({ kind: "empty" });
			return;
		}
		// 先清掉上一个文件的预览，避免新文件名下短暂显示旧内容。
		setPreview({ kind: "loading" });
		let cancelled = false;
		void (async () => {
			try {
				if (isImage(selected)) {
					const result = await call(window.moros.workspaceReadBinary(selected));
					if (!cancelled) {
						setPreview({
							kind: "image",
							dataUrl: result.dataUrl,
							bytes: result.bytes,
							truncated: result.truncated,
						});
					}
					return;
				}
				const result = await call(window.moros.workspaceRead(selected));
				if (cancelled) return;
				if (result.binary) {
					setPreview({ kind: "binary", bytes: result.bytes });
				} else {
					setPreview({ kind: "text", data: result });
				}
			} catch (error) {
				if (!cancelled) setPreview({ kind: "error", message: errorMessage(error) });
			}
		})();
		return () => {
			cancelled = true;
		};
	}, [selected, project, version, active]);

	if (project === undefined) {
		return (
			<div className={embedded ? "page-empty is-embedded" : "page-empty"}>
				<FolderIcon size={22} />
				<p>{t("先打开一个工作区")}</p>
				<button
					className="primary-button"
					onClick={() => {
						setOpenError(undefined);
						void actions.openProjectDialog().catch((error: unknown) => {
							setOpenError(errorMessage(error));
						});
					}}
				>
					{t("打开工作区")}
				</button>
				{openError !== undefined ? (
					<div className="inline-notice notice-error" role="alert">
						<CircleAlertIcon size={13} />
						<span>{openError}</span>
					</div>
				) : null}
			</div>
		);
	}

	return (
		<div className={embedded ? "files-page is-embedded" : "files-page"} ref={embedded ? containerRef : undefined}>
			{embedded ? null : (
				<PageHeader
					title={t("文件")}
					subtitle={
						(project.roots?.length ?? 1) > 1
							? t("{root} 等 {count} 个文件夹", { root: project.root, count: project.roots?.length ?? 1 })
							: project.root
					}
					actions={
						<button
							className="icon-button"
							data-tooltip={t("刷新")}
							aria-label={t("刷新")}
							onClick={() => setLocalVersion((value) => value + 1)}
						>
							<RefreshIcon size={16} />
						</button>
					}
				/>
			)}
			<div className={singleMode || summarySingle ? "files-body is-single" : "files-body"}>
				<div className="file-tree-pane" hidden={(singleMode || summarySingle) && (summarySingle || fileDetailOpen)}>
					<div className="file-search">
						<SearchIcon size={14} />
						<input
							value={query}
							placeholder={t("搜索文件名")}
							aria-label={t("搜索文件名")}
							onChange={(event) => setQuery(event.target.value)}
						/>
						{query.length > 0 ? (
							<button className="icon-button icon-close" aria-label={t("清除搜索")} onClick={() => setQuery("")}>
								<XIcon size={13} />
							</button>
						) : embedded ? (
							<button
								className="icon-button"
								aria-label={t("刷新")}
								data-tooltip={t("刷新")}
								onClick={() => setLocalVersion((value) => value + 1)}
							>
								<RefreshIcon size={13} />
							</button>
						) : null}
					</div>
					{query.trim().length > 0 ? (
						<div className="file-search-results">
							{searching ? (
								<div className="tree-empty">{t("搜索中…")}</div>
							) : matches.length === 0 ? (
								<div className="tree-empty">{t("没有匹配的文件")}</div>
							) : (
								matches.map((path) => (
									<button
										key={path}
										className={`tree-row file ${selected === path ? "is-selected" : ""}`}
										data-tooltip={path}
										onClick={() => chooseFile(path)}
									>
										<FileIcon size={14} />
										<span>{path.split("/").at(-1) ?? path}</span>
									</button>
								))
							)}
						</div>
					) : (
						<DirectoryNode
							path=""
							name={project.name}
							depth={0}
							version={version}
							active={active}
							selected={selected}
							revealPath={revealPath}
							onSelect={chooseFile}
							defaultOpen
						/>
					)}
				</div>
				<div className="file-preview-pane" hidden={singleMode && !fileDetailOpen}>
					{selected === undefined ? (
						<div className="page-empty">
							<FileIcon size={22} />
							<p>{t("从左侧选择文件查看内容")}</p>
						</div>
					) : (
						<>
							<div className="file-preview-head">
								<div className="file-preview-head-info">
									{embedded && (singleMode || summarySingle) ? (
										<button
											type="button"
											className="ghost-button small wb-back-button"
											onClick={() => {
												if (summarySingle) {
													setSummarySingle(false);
													setSelected(undefined);
													setFileDetailOpen(false);
												} else {
													setFileDetailOpen(false);
												}
											}}
										>
											<ArrowLeftIcon size={14} />
											{summarySingle ? t("查看全部") : t("返回")}
										</button>
									) : null}
									<strong data-tooltip={selected}>{selected}</strong>
									{preview.kind === "text" ? (
										<small>
											{formatBytes(preview.data.bytes)}
											{preview.data.truncated ? ` · ${t("已截断")}` : ""}
										</small>
									) : null}
									{preview.kind === "image" ? (
										<small>
											{formatBytes(preview.bytes)}
											{preview.truncated ? ` · ${t("已截断")}` : ""}
										</small>
									) : null}
									{preview.kind === "binary" ? (
										<small>
											{formatBytes(preview.bytes)} · {t("二进制")}
										</small>
									) : null}
								</div>
								<button
									className="icon-button icon-close"
									data-tooltip={t("关闭预览")}
									aria-label={t("关闭预览")}
									onClick={() => {
										if (summarySingle) {
											setSummarySingle(false);
											setSelected(undefined);
											setFileDetailOpen(false);
										} else {
											setSelected(undefined);
											setFileDetailOpen(false);
										}
									}}
								>
									<XIcon size={15} />
								</button>
							</div>
							<div className="file-preview-content">
								{preview.kind === "loading" ? <div className="page-empty">{t("正在载入…")}</div> : null}
								{preview.kind === "text" ? <TextPreview data={preview.data} path={selected} /> : null}
								{preview.kind === "image" ? <img src={preview.dataUrl} alt={selected} /> : null}
								{preview.kind === "binary" ? <div className="page-empty">{t("二进制文件无法预览")}</div> : null}
								{preview.kind === "error" ? <div className="inline-notice notice-error">{preview.message}</div> : null}
							</div>
						</>
					)}
				</div>
			</div>
		</div>
	);
}

function DirectoryNode({
	path,
	name,
	depth,
	version,
	active,
	selected,
	revealPath,
	onSelect,
	defaultOpen = false,
}: {
	readonly path: string;
	readonly name: string;
	readonly depth: number;
	readonly version: number;
	readonly active: boolean;
	readonly selected: string | undefined;
	readonly revealPath: string | undefined;
	readonly onSelect: (path: string) => void;
	readonly defaultOpen?: boolean;
}): JSX.Element {
	const { dispatch } = useApp();
	const [open, setOpen] = useState(defaultOpen);
	const [entries, setEntries] = useState<readonly WorkspaceEntry[] | undefined>(undefined);
	const [loading, setLoading] = useState(false);
	const shouldReveal =
		revealPath !== undefined && (path === "" || revealPath === path || revealPath.startsWith(`${path}/`));

	// 布局阶段就展开目标目录，避免从产物跳转进来时先闪一下折叠态。
	useLayoutEffect(() => {
		if (shouldReveal) setOpen(true);
	}, [shouldReveal]);

	useEffect(() => {
		if (!open || !active) return;
		let cancelled = false;
		setLoading(true);
		void (async () => {
			try {
				const items = await call(window.moros.workspaceList(path));
				if (!cancelled) setEntries(items);
			} catch (error) {
				if (!cancelled) {
					setEntries([]);
					// 目录读取失败以空列表呈现，不再弹提示。
					console.warn(`[moros] 无法读取 ${path || "."}：${errorMessage(error)}`);
				}
			} finally {
				if (!cancelled) setLoading(false);
			}
		})();
		return () => {
			cancelled = true;
		};
	}, [open, active, path, version, dispatch]);

	return (
		<div className="tree-node">
			<button
				className="tree-row"
				style={{ paddingLeft: 10 + depth * 14 }}
				onClick={() => setOpen(!open)}
				data-tooltip={path || "."}
			>
				{open ? <ChevronDownIcon size={13} /> : <ChevronRightIcon size={13} />}
				{open ? <FolderOpenIcon size={14} /> : <FolderIcon size={14} />}
				<span>{name}</span>
				{loading ? <span className="spinner small" /> : null}
			</button>
			{open && entries === undefined ? (
				<div className="tree-skeleton" style={{ paddingLeft: 24 + depth * 14 }} aria-hidden="true">
					<SkeletonLine width="58%" height={11} />
					<SkeletonLine width="72%" height={11} />
					<SkeletonLine width="46%" height={11} />
				</div>
			) : null}
			{open && entries !== undefined ? (
				<div>
					{entries.map((entry) =>
						entry.kind === "directory" ? (
							<DirectoryNode
								key={entry.path}
								path={entry.path}
								name={entry.name}
								depth={depth + 1}
								version={version}
								active={active}
								selected={selected}
								revealPath={revealPath}
								onSelect={onSelect}
							/>
						) : (
							<button
								key={entry.path}
								className={`tree-row file ${selected === entry.path ? "is-selected" : ""}`}
								style={{ paddingLeft: 37 + depth * 14 }}
								data-tooltip={entry.path}
								onClick={() => onSelect(entry.path)}
							>
								<FileIcon size={14} />
								<span>{entry.name}</span>
								{entry.bytes !== undefined ? <small>{formatBytes(entry.bytes)}</small> : null}
							</button>
						),
					)}
					{entries.length === 0 ? <div className="tree-empty">{tr("空目录")}</div> : null}
				</div>
			) : null}
		</div>
	);
}

function TextPreview({ data, path }: { readonly data: ReadTextFileResult; readonly path: string }): JSX.Element {
	const lines = useMemo(() => (data.text ?? "").split("\n"), [data.text]);
	const max = 5_000;
	const visible = useMemo(() => lines.slice(0, max), [lines]);
	const language = languageForPath(path);
	const highlighted = useMemo(() => highlightLinesToHtml(visible.join("\n"), language), [visible, language]);
	const lineNumberDigits = Math.max(2, String(visible.length).length);
	const codeStyle = { "--line-number-digits": String(lineNumberDigits) } as CSSProperties;
	return (
		<>
			{lines.length > max ? <div className="inline-notice notice-warn">{tr("仅显示前 {max} 行", { max })}</div> : null}
			<pre className="code-view" style={codeStyle}>
				{visible.map((_line, index) => {
					const html = highlighted[index] ?? "";
					return (
						<div className="code-line" key={index}>
							<span className="line-number">{index + 1}</span>
							<span
								className="line-text"
								dangerouslySetInnerHTML={{
									__html: html.length > 0 ? html : " ",
								}}
							/>
						</div>
					);
				})}
			</pre>
		</>
	);
}

function isImage(path: string): boolean {
	const extension = path.split(".").at(-1)?.toLowerCase() ?? "";
	return IMAGE_EXTENSIONS.has(extension);
}

/** 递归收集文件名含 needle 的路径；忽略目录与上限由 workspaceList 内部处理。 */
async function collectMatchingFiles(
	dir: string,
	needle: string,
	isCancelled: () => boolean,
	limit = 500,
): Promise<readonly string[]> {
	const found: string[] = [];
	const pending: string[] = [dir];
	while (pending.length > 0 && found.length < limit) {
		if (isCancelled()) return found;
		const current = pending.shift();
		if (current === undefined) break;
		let entries: readonly WorkspaceEntry[];
		try {
			entries = await call(window.moros.workspaceList(current));
		} catch {
			continue;
		}
		if (isCancelled()) return found;
		for (const entry of entries) {
			if (found.length >= limit || isCancelled()) break;
			if (entry.kind === "directory") {
				pending.push(entry.path);
			} else if (entry.kind === "file" && entry.name.toLocaleLowerCase().includes(needle)) {
				found.push(entry.path);
			}
		}
	}
	return found;
}
