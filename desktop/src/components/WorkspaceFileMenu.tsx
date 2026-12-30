import { useEffect, useLayoutEffect, useMemo, useRef, useState, type JSX } from "react";

import { filterFiles } from "../utils/inline-completion.ts";
import {
	ChevronRightIcon,
	FileIcon,
	FileTextIcon,
	FolderIcon,
	FolderOpenIcon,
	ImageIcon,
	SearchIcon,
} from "./Icons.tsx";
import { useT } from "../i18n/index.tsx";

/**
 * 工作区文件浏览器（「+」菜单中「工作区文件」的弹出面板）。
 *
 * 顶部搜索框非空时切到平铺结果；其余时间是目录树：目录展开收起，文件点击插入引用。
 * 数据与 @ 补全共用同一份工作区文件清单（深度 ≤3、跳过 node_modules 等），因此面板里
 * 看得到的文件在 @ 补全里同样能查到。
 */

interface WorkspaceFileMenuProps {
	readonly loadFiles: () => Promise<readonly string[]>;
	/** 点击文件：图片由宿主按附件处理，其余插入 @ 引用 chip。 */
	readonly onPick: (path: string) => void;
	/** Esc：请求关闭整个菜单。 */
	readonly onRequestClose: () => void;
	/** 搜索框获得焦点：把面板钉住，避免鼠标移开时消失。 */
	readonly onPin: () => void;
}

interface DirEntry {
	readonly name: string;
	readonly path: string;
	readonly dirs: DirEntry[];
	readonly files: FileEntry[];
}

interface FileEntry {
	readonly name: string;
	readonly path: string;
}

interface BrowserRow {
	readonly kind: "dir" | "file";
	readonly name: string;
	readonly path: string;
	readonly depth: number;
	readonly open: boolean;
}

/** 把扁平路径清单折成目录树；目录先建、挂文件，最后每层按名称排序（目录在前）。 */
function buildTree(paths: readonly string[]): DirEntry {
	const root: DirEntry = { name: "", path: "", dirs: [], files: [] };
	const dirs = new Map<string, DirEntry>([["", root]]);
	const ensureDir = (dirPath: string): DirEntry => {
		const cached = dirs.get(dirPath);
		if (cached !== undefined) return cached;
		const cut = dirPath.lastIndexOf("/");
		const parent = ensureDir(cut < 0 ? "" : dirPath.slice(0, cut));
		const entry: DirEntry = { name: dirPath.slice(cut + 1), path: dirPath, dirs: [], files: [] };
		parent.dirs.push(entry);
		dirs.set(dirPath, entry);
		return entry;
	};
	for (const path of paths) {
		const cut = path.lastIndexOf("/");
		const name = cut < 0 ? path : path.slice(cut + 1);
		if (name.length === 0) continue;
		ensureDir(cut < 0 ? "" : path.slice(0, cut)).files.push({ name, path });
	}
	const sortDir = (dir: DirEntry): void => {
		dir.dirs.sort((left, right) => left.name.localeCompare(right.name, "zh-CN"));
		dir.files.sort((left, right) => left.name.localeCompare(right.name, "zh-CN"));
		dir.dirs.forEach(sortDir);
	};
	sortDir(root);
	return root;
}

/** 按展开状态把目录树摊平成行；目录行之后才是文件行，与系统文件列表一致。 */
function flattenRows(dir: DirEntry, expanded: ReadonlySet<string>, depth: number, rows: BrowserRow[]): void {
	for (const child of dir.dirs) {
		const open = expanded.has(child.path);
		rows.push({ kind: "dir", name: child.name, path: child.path, depth, open });
		if (open) flattenRows(child, expanded, depth + 1, rows);
	}
	for (const file of dir.files) {
		rows.push({ kind: "file", name: file.name, path: file.path, depth, open: false });
	}
}

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "webp", "gif"]);

const TEXT_EXTENSIONS = new Set([
	"ts",
	"tsx",
	"js",
	"jsx",
	"mjs",
	"cjs",
	"json",
	"md",
	"txt",
	"toml",
	"yaml",
	"yml",
	"ini",
	"cfg",
	"css",
	"scss",
	"less",
	"html",
	"vue",
	"svelte",
	"py",
	"go",
	"rs",
	"java",
	"kt",
	"c",
	"h",
	"cpp",
	"cs",
	"rb",
	"php",
	"sh",
	"ps1",
	"bat",
	"sql",
	"xml",
	"log",
]);

/** 按扩展名给文件一个语义图标；未知类型用通用文件图标。 */
function fileIcon(name: string): JSX.Element {
	const ext = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1).toLowerCase() : "";
	if (IMAGE_EXTENSIONS.has(ext)) return <ImageIcon size={14} />;
	return TEXT_EXTENSIONS.has(ext) ? <FileTextIcon size={14} /> : <FileIcon size={14} />;
}

export function WorkspaceFileMenu({ loadFiles, onPick, onRequestClose, onPin }: WorkspaceFileMenuProps): JSX.Element {
	const t = useT();
	const [files, setFiles] = useState<readonly string[] | undefined>(undefined);
	/** 读取失败与「工作区确实没有文件」是两种空态，文案要分得开。 */
	const [loadFailed, setLoadFailed] = useState(false);
	const [query, setQuery] = useState("");
	const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
	const panelRef = useRef<HTMLDivElement>(null);

	// 文件浏览面板 fixed 后按「工作区文件」所在菜单项在视口内定位：
	// 默认贴其右侧展开，右侧空间不足时翻到左侧；底部对齐并在视口内钳制，避免撑出横向滚动条。
	useLayoutEffect(() => {
		const panel = panelRef.current;
		if (panel === null) return;
		const anchor = panel.closest<HTMLElement>(".attach-sub-item");
		if (anchor === null) return;
		const updatePosition = (): void => {
			const anchorRect = anchor.getBoundingClientRect();
			if (anchorRect.width === 0 && anchorRect.height === 0) return;
			const viewportWidth = document.documentElement.clientWidth || window.innerWidth;
			const viewportHeight = window.innerHeight;
			// 面板宽高随内容自适应；隐藏时量不到实际宽度，先按最小宽度计算，显示后由 ResizeObserver 重新校正。
			const measuredWidth = panel.getBoundingClientRect().width;
			const width = measuredWidth > 0 ? measuredWidth : 220;
			let left = anchorRect.right;
			if (left + width > viewportWidth - 8) {
				const flipped = anchorRect.left - width;
				left = flipped >= 8 ? flipped : Math.max(8, viewportWidth - width - 8);
			}
			const bottom = Math.max(8, viewportHeight - anchorRect.bottom);
			const maxHeight = Math.max(120, Math.min(380, viewportHeight - bottom - 8));
			panel.style.left = `${Math.round(left)}px`;
			panel.style.bottom = `${Math.round(bottom)}px`;
			panel.style.maxHeight = `${Math.round(maxHeight)}px`;
		};
		updatePosition();
		anchor.addEventListener("pointerenter", updatePosition);
		anchor.addEventListener("pointerdown", updatePosition);
		anchor.addEventListener("click", updatePosition);
		anchor.addEventListener("focusin", updatePosition);
		window.addEventListener("resize", updatePosition);
		window.addEventListener("scroll", updatePosition, true);
		let observer: ResizeObserver | undefined;
		if (typeof ResizeObserver !== "undefined") {
			observer = new ResizeObserver(updatePosition);
			observer.observe(panel);
		}
		return () => {
			observer?.disconnect();
			anchor.removeEventListener("pointerenter", updatePosition);
			anchor.removeEventListener("pointerdown", updatePosition);
			anchor.removeEventListener("click", updatePosition);
			anchor.removeEventListener("focusin", updatePosition);
			window.removeEventListener("resize", updatePosition);
			window.removeEventListener("scroll", updatePosition, true);
		};
	}, []);

	useEffect(() => {
		let cancelled = false;
		void loadFiles()
			.then((list) => {
				if (!cancelled) setFiles(list);
			})
			.catch(() => {
				if (cancelled) return;
				setLoadFailed(true);
				setFiles([]);
			});
		return () => {
			cancelled = true;
		};
	}, [loadFiles]);

	const query_ = query.trim().toLowerCase();
	const rows = useMemo(() => {
		if (files === undefined) return undefined;
		if (query_.length > 0) {
			return filterFiles(files, query_).map((path): BrowserRow => ({
				kind: "file",
				name: path,
				path,
				depth: 0,
				open: false,
			}));
		}
		const collected: BrowserRow[] = [];
		flattenRows(buildTree(files), expanded, 0, collected);
		return collected;
	}, [files, query_, expanded]);

	const toggleDir = (path: string): void => {
		setExpanded((current) => {
			const next = new Set(current);
			if (next.has(path)) next.delete(path);
			else next.add(path);
			return next;
		});
	};

	return (
		<div className="attach-workspace-panel" ref={panelRef}>
			<div className="attach-search">
				<SearchIcon size={13} />
				<input
					value={query}
					placeholder={t("搜索当前工作区文件")}
					onFocus={onPin}
					onChange={(event) => setQuery(event.target.value)}
					onKeyDown={(event) => {
						if (event.key === "Escape") {
							event.stopPropagation();
							onRequestClose();
						}
					}}
				/>
			</div>
			<div className="attach-file-list">
				{rows === undefined ? (
					<div className="attach-empty">{t("正在读取文件…")}</div>
				) : rows.length === 0 ? (
					<div className="attach-empty">
						{loadFailed ? t("读取文件列表失败") : query_.length > 0 ? t("没有匹配的文件") : t("工作区没有可引用的文件")}
					</div>
				) : (
					rows.map((row) => (
						<button
							key={`${row.kind}-${row.path}`}
							type="button"
							className="attach-file-row"
							style={{ paddingLeft: `${6 + row.depth * 14}px` }}
							title={row.path}
							onClick={() => (row.kind === "dir" ? toggleDir(row.path) : onPick(row.path))}
						>
							{row.kind === "dir" ? (
								<span className={`attach-dir-chevron${row.open ? " is-open" : ""}`}>
									<ChevronRightIcon size={12} />
								</span>
							) : null}
							{row.kind === "dir" ? (
								row.open ? (
									<FolderOpenIcon size={14} />
								) : (
									<FolderIcon size={14} />
								)
							) : (
								fileIcon(row.name)
							)}
							<span className="attach-row-name">{row.name}</span>
						</button>
					))
				)}
			</div>
		</div>
	);
}
