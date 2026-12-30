import { useCallback, useEffect, useMemo, useRef, useState, type JSX, type ReactNode } from "react";

import type { ChangeStats } from "@moros/core";
import type { EventRecord } from "@moros/core";
import type { TraceTurn } from "../shared/contract.ts";
import { call } from "../api/api.ts";
import { useT } from "../i18n/index.tsx";
import { displayPath, relativeTime } from "../utils/format.ts";
import {
	flattenTraceSteps,
	deriveSummaryArtifacts,
	deriveSummaryChanges,
	deriveSummaryFiles,
	deriveSummaryPlans,
	deriveSummarySources,
	makeTraceTarget,
	type SummaryDetailRequest,
	type SummarySectionKind,
} from "../utils/summary.ts";
import { summarizeTraceStep } from "../utils/trace-summary.ts";
import {
	ChevronRightIcon,
	DiffIcon,
	FileIcon,
	FolderOpenIcon,
	GlobeIcon,
	LinkIcon,
	ListChecksIcon,
	ListTreeIcon,
	SparklesIcon,
} from "./Icons.tsx";

const MAX_PREVIEW_ITEMS = 3;

interface SummaryItem {
	readonly key: string;
	readonly label: string;
	readonly icon: ReactNode;
	readonly trailing?: ReactNode;
	readonly target: string;
}

interface SummarySection {
	readonly kind: SummarySectionKind;
	readonly title: string;
	readonly meta: string;
	readonly icon: ReactNode;
	readonly items: readonly SummaryItem[];
}

export function SummaryCapsule({
	sessionId,
	events,
	onOpenDetail,
}: {
	readonly sessionId: string;
	readonly events: readonly EventRecord[];
	readonly onOpenDetail: (request: Omit<SummaryDetailRequest, "nonce">) => void;
}): JSX.Element | null {
	const t = useT();
	const rootRef = useRef<HTMLDivElement | null>(null);
	const [open, setOpen] = useState(false);
	const [changeStats, setChangeStats] = useState<ChangeStats | undefined>(undefined);
	const [traceTurns, setTraceTurns] = useState<readonly TraceTurn[]>([]);
	const lastEventSeq = events.at(-1)?.seq ?? 0;

	useEffect(() => {
		setOpen(false);
		setChangeStats(undefined);
		setTraceTurns([]);
	}, [sessionId]);

	useEffect(() => {
		if (!open || sessionId.length === 0) return;
		let cancelled = false;
		void call(window.moros.sessionsChangeStats(sessionId))
			.then((stats) => {
				if (!cancelled) setChangeStats(stats);
			})
			.catch(() => {
				if (!cancelled) setChangeStats(undefined);
			});
		void call(window.moros.traceGet(sessionId))
			.then((turns) => {
				if (!cancelled) setTraceTurns(turns);
			})
			.catch(() => {
				if (!cancelled) setTraceTurns([]);
			});
		return () => {
			cancelled = true;
		};
	}, [open, sessionId, lastEventSeq]);

	useEffect(() => {
		if (!open) return;
		const onPointerDown = (event: PointerEvent): void => {
			if (rootRef.current !== null && !rootRef.current.contains(event.target as Node)) setOpen(false);
		};
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key !== "Escape") return;
			event.preventDefault();
			event.stopPropagation();
			setOpen(false);
		};
		window.addEventListener("pointerdown", onPointerDown, true);
		window.addEventListener("keydown", onKeyDown, true);
		return () => {
			window.removeEventListener("pointerdown", onPointerDown, true);
			window.removeEventListener("keydown", onKeyDown, true);
		};
	}, [open]);

	const plans = useMemo(() => deriveSummaryPlans(events), [events]);
	const changes = useMemo(() => deriveSummaryChanges(events), [events]);
	const artifacts = useMemo(() => deriveSummaryArtifacts(events), [events]);
	const files = useMemo(() => deriveSummaryFiles(events), [events]);
	const sources = useMemo(() => deriveSummarySources(events), [events]);
	const traceSteps = useMemo(() => flattenTraceSteps(traceTurns), [traceTurns]);

	const sections = useMemo<readonly SummarySection[]>(() => {
		const result: SummarySection[] = [];
		const latestPlan = plans.at(-1);
		if (latestPlan !== undefined) {
			const approved = latestPlan.path !== undefined;
			const status = approved ? t("已批准") : t("待批准");
			const meta =
				plans.length > 1
					? t("共 {count} 次计划 · 第 {ordinal} 次 · {status}", {
							count: plans.length,
							ordinal: latestPlan.ordinal,
							status,
						})
					: status;
			const planItems: SummaryItem[] = latestPlan.steps.slice(0, MAX_PREVIEW_ITEMS).map((step) => ({
				key: `plan-${step.index}`,
				label: step.text,
				icon: <span className="summary-step-dot" aria-hidden="true" />,
				target: `${latestPlan.toolCallId}:${step.index}`,
			}));
			if (planItems.length > 0) {
				result.push({
					kind: "plan",
					title: t("计划"),
					meta,
					icon: <ListChecksIcon size={14} />,
					items: planItems,
				});
			}
		}
		if (changes.length > 0) {
			const meta = [
				t("{count} 个文件", { count: changes.length }),
				...(changeStats !== undefined && changeStats.added > 0 ? [`+${changeStats.added}`] : []),
				...(changeStats !== undefined && changeStats.removed > 0 ? [`-${changeStats.removed}`] : []),
			].join(" · ");
			result.push({
				kind: "changes",
				title: t("变更"),
				meta,
				icon: <DiffIcon size={14} />,
				items: changes.slice(0, MAX_PREVIEW_ITEMS).map((change) => ({
					key: `change-${change.seq}`,
					label: displayPath(change.path),
					icon: <FileIcon size={13} />,
					trailing: <span className="summary-item-meta">{changeOpLabel(change.op, t)}</span>,
					target: change.path,
				})),
			});
		}
		if (artifacts.length > 0) {
			result.push({
				kind: "artifacts",
				title: t("产物"),
				meta: t("{count} 个产物", { count: artifacts.length }),
				icon: <GlobeIcon size={14} />,
				items: artifacts.slice(0, MAX_PREVIEW_ITEMS).map((artifact) => ({
					key: `artifact-${artifact.path}`,
					label: displayPath(artifact.path),
					icon: <GlobeIcon size={13} />,
					target: artifact.path,
				})),
			});
		}
		if (files.length > 0) {
			result.push({
				kind: "files",
				title: t("文件"),
				meta: t("{count} 个相关文件", { count: files.length }),
				icon: <FolderOpenIcon size={14} />,
				items: files.slice(0, MAX_PREVIEW_ITEMS).map((file) => ({
					key: `file-${file.path}`,
					label: displayPath(file.path),
					icon: <FileIcon size={13} />,
					target: file.path,
				})),
			});
		}
		if (sources.length > 0) {
			result.push({
				kind: "sources",
				title: t("来源"),
				meta: t("{count} 条来源", { count: sources.length }),
				icon: <LinkIcon size={14} />,
				items: sources.slice(0, MAX_PREVIEW_ITEMS).map((source) => ({
					key: `source-${source.id}`,
					label: source.title,
					icon: source.kind === "image" ? <FileIcon size={13} /> : <GlobeIcon size={13} />,
					target: source.id,
				})),
			});
		}
		if (traceSteps.length > 0) {
			const turnCount = traceTurns.length;
			const meta = t("{turns} 回合 · {steps} 步", { turns: turnCount, steps: traceSteps.length });
			result.push({
				kind: "trace",
				title: t("轨迹"),
				meta,
				icon: <ListTreeIcon size={14} />,
				items: traceSteps.slice(0, MAX_PREVIEW_ITEMS).map(({ turn, step }) => ({
					key: `trace-${turn.id}-${step.id}`,
					label: summarizeTraceStep(step),
					icon: <span className={`summary-status-dot status-${step.status}`} aria-hidden="true" />,
					trailing: <span className="summary-item-meta">{relativeTime(step.ts)}</span>,
					target: makeTraceTarget(turn.id, step.id),
				})),
			});
		}
		return result;
	}, [plans, changes, artifacts, files, sources, traceSteps, traceTurns.length, changeStats, t]);

	const closeAndOpen = useCallback(
		(section: SummarySectionKind, mode: "all" | "single", target?: string): void => {
			setOpen(false);
			onOpenDetail({ section, mode, ...(target === undefined ? {} : { target }) });
		},
		[onOpenDetail],
	);

	if (events.length === 0) return null;

	return (
		<div className="summary-entry" ref={rootRef}>
			<button
				type="button"
				className="summary-capsule"
				aria-haspopup="dialog"
				aria-expanded={open}
				aria-controls="summary-popover"
				onClick={() => setOpen((value) => !value)}
			>
				<SparklesIcon size={14} />
				<span>{t("摘要")}</span>
			</button>
			{open ? (
				<div className="summary-popover" id="summary-popover" role="dialog" aria-label={t("摘要")}>
					{sections.length === 0 ? (
						<div className="summary-empty">{t("暂无摘要内容")}</div>
					) : (
						sections.map((section) => (
							<section className="summary-section" key={section.kind}>
								<button
									type="button"
									className="summary-section-head"
									aria-label={t("查看全部{title}", { title: section.title })}
									onClick={() => closeAndOpen(section.kind, "all")}
								>
									<span className="summary-section-icon" aria-hidden="true">
										{section.icon}
									</span>
									<span className="summary-section-title">{section.title}</span>
									<span className="summary-section-meta">{section.meta}</span>
									<ChevronRightIcon size={13} className="summary-section-chevron" />
								</button>
								<div className="summary-list">
									{section.items.map((item) => (
										<button
											type="button"
											className="summary-item"
											key={item.key}
											onClick={() => closeAndOpen(section.kind, "single", item.target)}
										>
											<span className="summary-item-icon" aria-hidden="true">
												{item.icon}
											</span>
											<span className="summary-item-label">{item.label}</span>
											{item.trailing}
										</button>
									))}
								</div>
							</section>
						))
					)}
				</div>
			) : null}
		</div>
	);
}

function changeOpLabel(op: "create" | "modify" | "delete", t: (source: string) => string): string {
	if (op === "create") return t("新建");
	if (op === "delete") return t("删除");
	return t("修改");
}
