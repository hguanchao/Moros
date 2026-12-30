import { useEffect, useRef, useState, type JSX } from "react";

import { Markdown } from "../components/Markdown.tsx";
import { useT } from "../i18n/index.tsx";
import { relativeTime } from "../utils/format.ts";
import type { SummaryDetailRequest, SummaryPlan } from "../utils/summary.ts";
import { ArrowLeftIcon, FileTextIcon, ListChecksIcon } from "../components/Icons.tsx";

interface PlanView {
	readonly mode: "all" | "single";
	readonly planId: string;
	readonly stepIndex?: number;
}

function parsePlanTarget(
	target: string | undefined,
): { readonly planId: string; readonly stepIndex?: number } | undefined {
	if (target === undefined) return undefined;
	const separator = target.lastIndexOf(":");
	if (separator <= 0) return { planId: target };
	const planId = target.slice(0, separator);
	const parsed = Number(target.slice(separator + 1));
	return Number.isInteger(parsed) && parsed >= 0 ? { planId, stepIndex: parsed } : { planId: target };
}

export function PlanWorkbench({
	plans,
	summaryRequest,
	onOpenDocument,
}: {
	readonly plans: readonly SummaryPlan[];
	readonly summaryRequest?: SummaryDetailRequest | undefined;
	readonly onOpenDocument: (path: string) => void;
}): JSX.Element {
	const t = useT();
	const latest = plans.at(-1);
	const [view, setView] = useState<PlanView>(() => ({
		mode: "all",
		planId: latest?.toolCallId ?? "",
	}));
	const requestNonce = summaryRequest?.nonce;
	const lastNonce = useRef<number | undefined>(undefined);

	useEffect(() => {
		if (summaryRequest === undefined) {
			if (view.mode !== "all" || !plans.some((plan) => plan.toolCallId === view.planId)) {
				setView({ mode: "all", planId: plans.at(-1)?.toolCallId ?? "" });
			}
			return;
		}
		if (lastNonce.current === summaryRequest.nonce) return;
		lastNonce.current = summaryRequest.nonce;
		const parsed = parsePlanTarget(summaryRequest.target);
		const planId =
			parsed?.planId !== undefined && plans.some((plan) => plan.toolCallId === parsed.planId)
				? parsed.planId
				: (plans.at(-1)?.toolCallId ?? "");
		if (summaryRequest.mode === "single" && parsed?.stepIndex !== undefined) {
			setView({ mode: "single", planId, stepIndex: parsed.stepIndex });
		} else {
			setView({ mode: "all", planId });
		}
	}, [requestNonce, summaryRequest, plans, view.mode, view.planId]);

	const selected = plans.find((plan) => plan.toolCallId === view.planId) ?? latest;
	if (selected === undefined) {
		return (
			<div className="summary-workbench">
				<div className="page-empty">
					<ListChecksIcon size={20} />
					<p>{t("暂无计划")}</p>
					<span>{t("从对话中的计划卡打开预览，或在计划模式提交计划")}</span>
				</div>
			</div>
		);
	}

	const showAll = (planId = selected.toolCallId): void => setView({ mode: "all", planId });
	const documentBlock =
		selected.path === undefined ? (
			<div className="summary-plan-doc is-pending">
				<span className="summary-plan-doc-icon" aria-hidden="true">
					<FileTextIcon size={14} />
				</span>
				<div className="summary-plan-doc-copy">
					<div className="summary-plan-doc-title">{t("尚未生成计划文档")}</div>
					<div className="summary-plan-doc-sub">
						{t("待批准计划仅保存在会话事件中；批准后会保存到工作区 .moros/plans/")}
					</div>
				</div>
				<span className="summary-badge is-pending">{t("待批准")}</span>
			</div>
		) : (
			<div className="summary-plan-doc">
				<span className="summary-plan-doc-icon" aria-hidden="true">
					<FileTextIcon size={14} />
				</span>
				<div className="summary-plan-doc-copy">
					<div className="summary-plan-doc-title">{t("已保存为计划文档")}</div>
					<div className="summary-plan-doc-sub is-path">{selected.path}</div>
				</div>
				<button type="button" className="ghost-button small" onClick={() => onOpenDocument(selected.path ?? "")}>
					<FileTextIcon size={13} />
					{t("打开文档")}
				</button>
			</div>
		);

	if (view.mode === "single" && view.stepIndex !== undefined) {
		const step = selected.steps[view.stepIndex];
		if (step !== undefined) {
			return (
				<div className="summary-workbench">
					<div className="summary-workbench-title-row">
						<div className="summary-workbench-title-wrap">
							<div className="summary-workbench-eyebrow">
								<ListChecksIcon size={12} />
								<span>{t("计划 · 单个步骤")}</span>
							</div>
							<h2 className="summary-workbench-title">{step.text}</h2>
							<p className="summary-workbench-subtitle">{selected.title}</p>
						</div>
						<button type="button" className="ghost-button small" onClick={() => showAll()}>
							<ArrowLeftIcon size={13} />
							{t("查看全部")}
						</button>
					</div>
					<div className="summary-chip-row">
						<span className="summary-chip">{t("第 {ordinal} 次计划", { ordinal: selected.ordinal })}</span>
						<span className="summary-chip">
							{t("步骤 {index} / {total}", { index: step.index + 1, total: selected.steps.length })}
						</span>
						<span className="summary-chip">{selected.path === undefined ? t("待批准") : t("已批准")}</span>
					</div>
					{documentBlock}
					<div className="summary-plan-step is-focused">
						<span className="summary-plan-step-index">{step.index + 1}</span>
						<div>
							<div className="summary-plan-step-title">{step.text}</div>
							{step.detail.length > 0 ? <div className="summary-plan-step-detail">{step.detail}</div> : null}
						</div>
					</div>
				</div>
			);
		}
	}

	const approvedCount = plans.filter((plan) => plan.path !== undefined).length;
	const pendingCount = plans.length - approvedCount;
	return (
		<div className="summary-workbench">
			<div className="summary-workbench-head">
				<div className="summary-workbench-eyebrow">
					<ListChecksIcon size={12} />
					<span>{t("计划")}</span>
				</div>
				<h2 className="summary-workbench-title">{t("本会话的计划")}</h2>
				<p className="summary-workbench-subtitle">
					{t("按提交时间倒序展示；已批准计划会保存为工作区 Markdown 文档。")}
				</p>
			</div>
			<div className="summary-chip-row">
				<span className="summary-chip">{t("共 {count} 次计划", { count: plans.length })}</span>
				<span className="summary-chip">{t("{count} 份已批准", { count: approvedCount })}</span>
				<span className="summary-chip">{t("{count} 份待批准", { count: pendingCount })}</span>
			</div>
			<div className="summary-section-label">{t("全部计划")}</div>
			<div className="summary-plan-history">
				{[...plans].reverse().map((plan) => {
					const isLatest = plan.toolCallId === latest?.toolCallId;
					const approved = plan.path !== undefined;
					return (
						<button
							type="button"
							key={plan.toolCallId}
							className={`summary-plan-row ${plan.toolCallId === selected.toolCallId ? "is-selected" : ""}`}
							onClick={() => showAll(plan.toolCallId)}
						>
							<span className="summary-plan-index" aria-hidden="true">
								<ListChecksIcon size={13} />
							</span>
							<span className="summary-plan-row-copy">
								<span className="summary-plan-row-title">
									{t("第 {ordinal} 次 · {title}", { ordinal: plan.ordinal, title: plan.title })}
								</span>
								<span className="summary-plan-row-sub">
									{relativeTime(plan.ts)} · {t("{count} 个步骤", { count: plan.steps.length })}
								</span>
							</span>
							<span className="summary-badges">
								<span className={`summary-badge ${isLatest ? "is-strong" : ""}`}>
									{isLatest ? t("最新") : t("旧版本")}
								</span>
								<span className={`summary-badge ${approved ? "is-approved" : "is-pending"}`}>
									{approved ? t("已批准") : t("待批准")}
								</span>
							</span>
						</button>
					);
				})}
			</div>
			<div className="summary-section-label">{t("第 {ordinal} 次计划", { ordinal: selected.ordinal })}</div>
			<div className="summary-plan-detail-head">
				<h3 className="summary-plan-detail-title">{selected.title}</h3>
				<div className="summary-plan-detail-sub">
					{relativeTime(selected.ts)} · {t("{count} 个步骤", { count: selected.steps.length })}
				</div>
			</div>
			{documentBlock}
			<div className="summary-plan-content">
				<Markdown text={selected.text} className="plan-preview-md" />
			</div>
		</div>
	);
}
