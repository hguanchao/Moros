import { useState, type JSX } from "react";

import type { SpecStage } from "@moros/core";
import type { PlanPreviewInput } from "../shared/contract.ts";
import type { SummarySource } from "../utils/summary.ts";
import type { QuestionBlock } from "../utils/transcript-timeline.ts";
import { planDocumentParts } from "../utils/plan.ts";
import { t as tr } from "../i18n/index.tsx";
import {
	ArrowUpRightIcon,
	CheckIcon,
	ChevronLeftIcon,
	ChevronRightIcon,
	CircleCheckIcon,
	PencilIcon,
	XIcon,
} from "./Icons.tsx";
import { Markdown } from "./Markdown.tsx";
export function PlanRecord({
	plan,
	approvedPath,
	onOpenPlan,
}: {
	readonly plan: string;
	readonly approvedPath?: string;
	readonly onOpenPlan?: (input: PlanPreviewInput) => void;
}): JSX.Element {
	const { heading, body } = planDocumentParts(plan);
	const open =
		onOpenPlan === undefined
			? undefined
			: () => onOpenPlan({ text: plan, ...(approvedPath === undefined ? {} : { path: approvedPath }) });
	return (
		<div className="decision-card plan-card plan-record">
			<div className="card-head">
				<div className="card-title">{heading.length > 0 ? heading : tr("实施计划")}</div>
				<span className={`plan-status ${approvedPath === undefined ? "" : "is-approved"}`}>
					{approvedPath === undefined ? tr("计划") : tr("已批准")}
				</span>
			</div>
			<div className="card-body">
				<div
					className="plan-steps is-preview"
					{...(open === undefined ? {} : { role: "button", tabIndex: 0 })}
					onClick={open}
					onKeyDown={
						open === undefined
							? undefined
							: (event) => {
									if (event.key !== "Enter" && event.key !== " ") return;
									event.preventDefault();
									open();
								}
					}
				>
					<Markdown text={body.trim()} />
				</div>
			</div>
		</div>
	);
}

/**
 * 规格卡：与计划卡同构，标题带阶段标注；requirements/design 批准后继续下一段，
 * tasks 批准即进入实现。只有当前阶段最后一份提交（actionable）显示批准/修改按钮。
 */
export function SpecCard({
	stage,
	text,
	actionable,
	running,
	onApprove,
	onRevise,
}: {
	readonly stage: SpecStage;
	readonly text: string;
	readonly actionable: boolean;
	readonly running: boolean;
	readonly onApprove: () => void;
	readonly onRevise: () => void;
}): JSX.Element {
	// 与计划卡一致：正文通常以 Markdown `# 标题` 开头，把它提为卡片标题。
	const lines = text.split("\n");
	const headingIndex = lines.findIndex((line) => line.trim().length > 0);
	const hasHeading = headingIndex >= 0 && /^#\s+/.test(lines[headingIndex] ?? "");
	const heading = hasHeading ? (lines[headingIndex] ?? "").replace(/^#\s+/, "").trim() : specStageTitle(stage);
	const body = hasHeading ? lines.slice(headingIndex + 1).join("\n") : text;
	const final = stage === "tasks";
	return (
		<div className="decision-card plan-card spec-card">
			<div className="card-head">
				<div className="card-title">
					<span className="spec-stage">{specStageTitle(stage)}</span>
					{heading}
				</div>
				{actionable ? (
					<button className="card-close" aria-label={tr("要求修改规格")} onClick={onRevise}>
						<XIcon size={14} />
					</button>
				) : null}
			</div>
			<div className="card-body">
				<div className="plan-steps">
					<Markdown text={body.trim()} />
				</div>
				{actionable ? (
					<>
						<div className="plan-verify">
							<CircleCheckIcon size={14} />
							<span>
								{final
									? tr("批准后将开始实现规格；进展由任务清单跟踪。")
									: tr("批准后进入下一阶段；文档保存在工作区 .moros/specs/ 下。")}
							</span>
						</div>
						<button className="opt-row is-selected" disabled={running} onClick={onApprove}>
							<span className="opt-num">1.</span>
							<span className="opt-label">{final ? tr("批准并实施") : tr("批准并继续")}</span>
							<span className="opt-desc" title={final ? tr("按任务清单开始实现") : tr("进入下一阶段")}>
								{final ? tr("按任务清单开始实现") : tr("进入下一阶段")}
							</span>
						</button>
						<button className="opt-row" onClick={onRevise}>
							<span className="opt-num">2.</span>
							<span className="opt-label">{tr("继续修改")}</span>
							<span className="opt-desc" title={tr("回到输入框补充说明")}>
								{tr("回到输入框补充说明")}
							</span>
						</button>
					</>
				) : null}
			</div>
		</div>
	);
}

/**
 * 已回答的提问卡：沿用提问卡的翻页结构，只读回显每题候选与用户选择；
 * 自定义答案作为候选之外的额外一行（铅笔标记）。
 */
export function QuestionAnswerCard({ block }: { readonly block: QuestionBlock }): JSX.Element {
	const [page, setPage] = useState(0);
	const questions = block.asked.questions;
	const current = questions[page];
	if (current === undefined) return <></>;
	const answer = block.answers.find((entry) => entry.question === current.question);
	const selected = new Set(answer?.selected ?? []);
	const custom = answer?.custom?.trim() ?? "";
	return (
		<div className="question-answer-card">
			<div className="card-head">
				<div className="card-title">{current.question}</div>
				{questions.length > 1 ? (
					<div className="card-nav">
						<button
							disabled={page === 0}
							aria-label={tr("上一题")}
							onClick={() => setPage((value) => Math.max(0, value - 1))}
						>
							<ChevronLeftIcon size={14} />
						</button>
						<span>
							{page + 1}/{questions.length}
						</span>
						<button
							disabled={page === questions.length - 1}
							aria-label={tr("下一题")}
							onClick={() => setPage((value) => Math.min(questions.length - 1, value + 1))}
						>
							<ChevronRightIcon size={14} />
						</button>
					</div>
				) : null}
			</div>
			<div className="card-body">
				{current.options.map((option, index) => {
					const chosen = selected.has(option.label);
					return (
						<div className={`opt-row ${chosen ? "is-selected" : ""}`} key={`${index}-${option.label}`}>
							<span className="opt-num">{index + 1}</span>
							<span className="opt-label">{option.label}</span>
							{option.description === undefined ? null : (
								<span className="opt-desc" title={option.description}>
									{option.description}
								</span>
							)}
							{chosen ? <CheckIcon size={15} className="answer-check" strokeWidth={2.2} /> : null}
						</div>
					);
				})}
				{custom.length > 0 ? (
					<div className="opt-row is-selected">
						<span className="opt-num">{current.options.length + 1}</span>
						<span className="opt-label">{custom}</span>
						<span className="opt-desc">{tr("自定义答案")}</span>
						<PencilIcon size={15} className="answer-check is-pencil" />
					</div>
				) : null}
				{answer === undefined ? <div className="answer-skipped">{tr("本题已跳过")}</div> : null}
			</div>
		</div>
	);
}

/** 规格阶段的中文标签；卡片标题、工具行与查看页共用。 */
/** 回答引用的来源（AI Patterns · Citation Pill）：编号 + 标题 + 域名，点击在右侧「来源」页定位。 */
export function AnswerSources({
	sources,
	onOpenSource,
}: {
	readonly sources: readonly SummarySource[];
	readonly onOpenSource?: (sourceId: string) => void;
}): JSX.Element | null {
	if (sources.length === 0) return null;
	return (
		<div className="answer-sources" role="group" aria-label={tr("回答引用的来源")}>
			{sources.map((source, index) => (
				<button
					type="button"
					className="cite-source-card"
					key={source.id}
					title={source.url ?? source.title}
					onClick={() => onOpenSource?.(source.id)}
				>
					<span className="cite-n">{index + 1}</span>
					<span className="cite-source-main">
						<span className="cite-source-title">{source.title}</span>
						<span className="cite-source-meta">{sourceHost(source.url) ?? source.detail}</span>
					</span>
					<ArrowUpRightIcon size={12} className="cite-source-arrow" />
				</button>
			))}
		</div>
	);
}

function sourceHost(url: string | undefined): string | undefined {
	if (url === undefined) return undefined;
	try {
		return new URL(url).hostname.replace(/^www\./, "");
	} catch {
		return url;
	}
}

function specStageTitle(stage: SpecStage): string {
	if (stage === "requirements") return tr("需求文档");
	if (stage === "design") return tr("设计文档");
	return tr("任务清单");
}
