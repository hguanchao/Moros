import { useEffect, useLayoutEffect, useState, type JSX } from "react";

import type { WorkspaceEntry, ReadTextFileResult } from "@moros/core/workspace/files.ts";
import { useDesktopActions } from "../hooks/actions.ts";
import { call, errorMessage } from "../api/api.ts";
import { formatBytes } from "../utils/format.ts";
import { PageHeader } from "../components/PageHeader.tsx";
import { useT, t as tr } from "../i18n/index.tsx";
import { SkeletonLine } from "../components/Skeleton.tsx";
import {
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

export function FilesPage(): JSX.Element {
	const { state, dispatch } = useApp();
	const actions = useDesktopActions();
	const t = useT();
	const project = state.project;
	/** 「打开工作区」失败就地反馈：该空态没有会话上下文，够不到输入框上方的消息条。 */
	const [openError, setOpenError] = useState<string | undefined>(undefined);
	const [selected, setSelected] = useState<string | undefined>(undefined);
	const [revealPath, setRevealPath] = useState<string | undefined>(undefined);
	const [preview, setPreview] = useState<Preview>({ kind: "empty" });
	const [localVersion, setLocalVersion] = useState(0);
	const [query, setQuery] = useState("");
	const [matches, setMatches] = useState<readonly string[]>([]);
	const [searching, setSearching] = useState(false);
	const version = state.workspaceVersion + localVersion;

	// 右侧面板的产物条目跳到文件页时，选中目标文件并让目录树展开到它的位置。
	useEffect(() => {
		const focus = state.pendingFocus;
		if (focus?.kind !== "file") return;
		setSelected(focus.path);
		setRevealPath(focus.path);
		setQuery("");
		dispatch({ type: "focus-consumed" });
	}, [state.pendingFocus, dispatch]);

	/** 文件名搜索：防抖后递归遍历工作区（忽略目录由 listDirectory 统一处理），大小写不敏感。 */
	useEffect(() => {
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
	}, [query, version]);

	useEffect(() => {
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
	}, [selected, project, version]);

	if (project === undefined) {
		return (
			<div className="page-empty">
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
		<div className="files-page">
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
			<div className="files-body">
				<div className="file-tree-pane">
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
										onClick={() => setSelected(path)}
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
							selected={selected}
							revealPath={revealPath}
							onSelect={setSelected}
							defaultOpen
						/>
					)}
				</div>
				<div className="file-preview-pane">
					{selected === undefined ? (
						<div className="page-empty">
							<FileIcon size={22} />
							<p>{t("从左侧选择文件查看内容")}</p>
						</div>
					) : (
						<>
							<div className="file-preview-head">
								<div>
									<strong>{selected}</strong>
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
									onClick={() => setSelected(undefined)}
								>
									<XIcon size={15} />
								</button>
							</div>
							<div className="file-preview-content">
								{preview.kind === "loading" ? <div className="page-empty">{t("正在载入…")}</div> : null}
								{preview.kind === "text" ? <TextPreview data={preview.data} /> : null}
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
	selected,
	revealPath,
	onSelect,
	defaultOpen = false,
}: {
	readonly path: string;
	readonly name: string;
	readonly depth: number;
	readonly version: number;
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
		if (!open) return;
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
	}, [open, path, version, dispatch]);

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

function TextPreview({ data }: { readonly data: ReadTextFileResult }): JSX.Element {
	const lines = (data.text ?? "").split("\n");
	const max = 5_000;
	const visible = lines.slice(0, max);
	return (
		<>
			{lines.length > max ? <div className="inline-notice notice-warn">{tr("仅显示前 {max} 行", { max })}</div> : null}
			<pre className="code-view">
				{visible.map((line, index) => (
					<div className="code-line" key={index}>
						<span className="line-number">{index + 1}</span>
						<span className="line-text">{line.length > 0 ? line : " "}</span>
					</div>
				))}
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
