import { changeOpLabel } from "../utils/labels.ts";
import { useEffect, useState, type JSX } from "react";

import type { FileChangeDiff } from "@moros/core";
import { call } from "../api/api.ts";
import { displayPath } from "../utils/format.ts";
import { Collapse, DisclosureChevron } from "./Collapse.tsx";
import { CircleAlertIcon, DiffIcon } from "./Icons.tsx";
import { useT } from "../i18n/index.tsx";

/** 拼接工作区根与相对路径为完整路径（渲染进程无 node:path，做简单规范化）。 */
function fullPath(projectRoot: string | undefined, relative: string): string {
	// 多根文件变更路径形如 root:2/path，由主进程按 roots 解析；这里按原样展示。
	if (/^root:\d+\//.test(relative)) return relative;
	if (projectRoot === undefined) return relative;
	const sep = projectRoot.includes("\\") ? "\\" : "/";
	return `${projectRoot.replace(/[\\/]+$/, "")}${sep}${relative.replace(/^[\\/]+/, "")}`;
}

interface FileEntry {
	readonly path: string;
	readonly op: "create" | "modify" | "delete";
	readonly seq: number;
}

interface FileDiffState {
	readonly diff?: FileChangeDiff;
	readonly loading: boolean;
}

/**
 * 轮结束时的「本轮改动」卡片：显示本轮改了几个文件 + 增删行。
 * 每个文件行可展开审查该文件的 diff（按需 diffGet 拉取）。
 */
export function TurnChangesCard({
	files,
	projectRoot,
	onReview,
}: {
	readonly files: readonly FileEntry[];
	readonly projectRoot?: string;
	/** 点击 Review：在工作台打开「变更」页审阅全部改动。 */
	readonly onReview?: () => void;
}): JSX.Element | null {
	const t = useT();
	const [stats, setStats] = useState<{ added: number; removed: number } | undefined>(undefined);
	const [open, setOpen] = useState(false);
	const [diffs, setDiffs] = useState<Readonly<Record<number, FileDiffState>>>({});
	// 父组件每次流式增量都会重建 files 数组；用 seq 签名做依赖，内容不变就不重复拉 diff。
	const signature = files.map((file) => `${file.seq}:${file.op}:${file.path}`).join("\n");

	// 汇总行数：仅为统计拉取一次（逐文件并行），失败的文件忽略。
	useEffect(() => {
		if (files.length === 0) return;
		let cancelled = false;
		void (async () => {
			const results = await Promise.all(
				files.map(async (file) => {
					try {
						return await call(window.moros.diffGet(file.seq));
					} catch {
						// 单个文件 diff 失败时忽略其行数，不影响整体。
						return undefined;
					}
				}),
			);
			if (cancelled) return;
			let added = 0;
			let removed = 0;
			for (const diff of results) {
				if (diff === undefined) continue;
				added += diff.added;
				removed += diff.removed;
			}
			setStats({ added, removed });
		})();
		return () => {
			cancelled = true;
		};
	}, [signature]);

	if (files.length === 0) return null;

	const toggleFile = (seq: number): void => {
		const current = diffs[seq];
		if (current !== undefined) {
			// 已加载：切展开状态（用 diff 是否存在标记，折叠通过本地 open 集合同步，见下）。
			return;
		}
		setDiffs((prev) => ({ ...prev, [seq]: { loading: true } }));
		void call(window.moros.diffGet(seq))
			.then((diff) => setDiffs((prev) => ({ ...prev, [seq]: { diff, loading: false } })))
			.catch(() => setDiffs((prev) => ({ ...prev, [seq]: { loading: false } })));
	};

	return (
		<div className={`turn-changes-card ${open ? "is-open" : ""}`}>
			<div className="changes-head">
				<button type="button" className="turn-changes-head" aria-expanded={open} onClick={() => setOpen(!open)}>
					<span className="cc-ic">
						<DiffIcon size={13} />
					</span>
					<span className="cc-main">
						<span className="cc-title">{t("{count} 个文件已更改", { count: files.length })}</span>
						<span className="cc-sub">
							{files.map((file) => displayPath(file.path).split(/[\\/]/).pop() ?? file.path).join(" · ")}
						</span>
					</span>
					<DisclosureChevron open={open} size={12} />
				</button>
				{stats === undefined ? null : (
					<span className="cc-stat">
						{/* 零值省略：`+2 −0` 只会制造噪声 */}
						{stats.added > 0 ? <span className="added">+{stats.added}</span> : null}
						{stats.removed > 0 ? <span className="removed">−{stats.removed}</span> : null}
					</span>
				)}
				{onReview === undefined ? null : (
					<button type="button" className="btn secondary sm" onClick={onReview}>
						{t("Review →")}
					</button>
				)}
			</div>
			<Collapse open={open} className="turn-changes-collapse">
				<div className="turn-changes-body">
					{files.map((file) => (
						<FileChangeRow
							key={file.seq}
							file={file}
							{...(projectRoot === undefined ? {} : { projectRoot })}
							state={diffs[file.seq]}
							onToggle={() => toggleFile(file.seq)}
						/>
					))}
				</div>
			</Collapse>
		</div>
	);
}

function FileChangeRow({
	file,
	projectRoot,
	state,
	onToggle,
}: {
	readonly file: FileEntry;
	readonly projectRoot?: string;
	readonly state: FileDiffState | undefined;
	readonly onToggle: () => void;
}): JSX.Element {
	const t = useT();
	const [expanded, setExpanded] = useState(false);
	const handleClick = (): void => {
		if (!expanded && state === undefined) onToggle();
		setExpanded(!expanded);
	};
	const absolutePath = fullPath(projectRoot, file.path);
	return (
		<div className={`turn-change-file ${expanded ? "is-expanded" : ""}`}>
			<button type="button" className="turn-change-file-head" aria-expanded={expanded} onClick={handleClick}>
				<DisclosureChevron open={expanded} size={12} />
				<span className={`file-op op-${file.op}`}>{changeOpLabel(file.op)}</span>
				<span className="file-path">
					<span className="turn-change-file-link" data-tooltip={absolutePath}>
						{displayPath(file.path)}
					</span>
				</span>
				{state?.diff === undefined ? null : (
					<span className="diff-stats">
						<span className="added">+{state.diff.added}</span>
						<span className="removed">−{state.diff.removed}</span>
					</span>
				)}
			</button>
			<Collapse open={expanded}>
				<div className="turn-change-diff">
					{state === undefined || state.loading ? (
						<div className="turn-change-diff-loading">{t("正在加载改动…")}</div>
					) : state.diff === undefined ? (
						<div className="inline-notice notice-warn">
							<CircleAlertIcon size={13} /> {t("无法加载该文件的改动")}
						</div>
					) : (
						<DiffBlock diff={state.diff} />
					)}
				</div>
			</Collapse>
		</div>
	);
}

/** 单个文件的 unified diff 展示（复用 ChangesPage 的 diff-* 样式类）。 */
function DiffBlock({ diff }: { readonly diff: FileChangeDiff }): JSX.Element {
	const t = useT();
	if (diff.binary) {
		return (
			<div className="inline-notice notice-warn">
				<CircleAlertIcon size={13} /> {t("二进制文件，仅记录变更")}
			</div>
		);
	}
	return (
		<div className="diff-content">
			{diff.hunks.map((hunk, hunkIndex) => (
				<div className="diff-hunk" key={hunkIndex}>
					<div className="diff-hunk-head">
						@@ -{hunk.oldStart},{hunk.oldCount} +{hunk.newStart},{hunk.newCount} @@
					</div>
					{hunk.lines.map((line, lineIndex) => (
						<div className={`diff-line ${line.kind}`} key={lineIndex}>
							<span className="diff-number">{line.oldLine ?? ""}</span>
							<span className="diff-number">{line.newLine ?? ""}</span>
							<span className="diff-marker">{line.kind === "add" ? "+" : line.kind === "remove" ? "−" : " "}</span>
							<span className="diff-text">{line.text.length > 0 ? line.text : " "}</span>
						</div>
					))}
				</div>
			))}
		</div>
	);
}
