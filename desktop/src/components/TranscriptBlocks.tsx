import { useEffect, useRef, useState, type JSX, type ReactNode } from "react";

import type { SpecStage, UserInputImage } from "@moros/core";
import type { PlanPreviewInput } from "../shared/contract.ts";
import { call } from "../api/api.ts";
import type { HistoricalUserMessage } from "../utils/user-message-edit.ts";
import { displayPath, firstLine, formatDuration } from "../utils/format.ts";
import { describeToolArgs, describeToolGroup, toolVerb } from "../utils/tool-labels.ts";
import type { FeedbackRating } from "../utils/message-actions.ts";
import { buildSubagentGroups } from "../utils/task-view.ts";
import type { SubagentMember } from "../utils/task-view.ts";
import { resolveToolDetail, shouldCollapseTrail, shouldKeepIntermediateReply } from "../utils/work-steps.ts";
import {
	BrainIcon,
	CheckIcon,
	ChevronLeftIcon,
	ChevronRightIcon,
	CircleAlertIcon,
	CircleCheckIcon,
	CircleQuestionIcon,
	CircleXIcon,
	ClockIcon,
	CopyIcon,
	FileIcon,
	GlobeIcon,
	InfoIcon,
	ListChecksIcon,
	ListTreeIcon,
	PencilIcon,
	PuzzleIcon,
	SearchIcon,
	SparklesIcon,
	TerminalIcon,
	XIcon,
} from "./Icons.tsx";
import { Collapse, DisclosureChevron } from "./Collapse.tsx";
import { Markdown } from "./Markdown.tsx";
import { ThinkingOrb, type ThinkingOrbState } from "./ThinkingOrb.tsx";
import { parseUserPrompt, userPromptText } from "../utils/user-prompt.ts";
import { isPlanImplementationPrompt, planDocumentParts } from "../utils/plan.ts";
import { ChipBadge } from "./editor/ChipNode.tsx";
import { MessageActions } from "./MessageActions.tsx";
import { TodoCard } from "./TodoCard.tsx";
import { SubagentGroupView } from "./SubagentGroupView.tsx";
import { TurnChangesCard } from "./TurnChangesCard.tsx";
import { t as tr } from "../i18n/index.tsx";

import {
	hasReasoningText,
	runningStatusText,
	type Block,
	type WorkStepsConfig,
	type FileBlock,
	type QuestionBlock,
	type ToolBlock,
	type TurnView,
} from "../utils/transcript-timeline.ts";

/** 搜索 / 检索类工具：运行状态行用 searching Orb 细分，其余工具统一用 working。 */
const SEARCH_TOOL_NAMES: ReadonlySet<string> = new Set(["glob", "grep", "web_search", "web_fetch", "search"]);

/** 运行状态对应的 Orb 状态：优先级与 runningStatusText 保持一致。 */
function runningOrbState(
	flags: {
		readonly approvalPending: boolean;
		readonly compacting: boolean;
		readonly runningSubagent: boolean;
		readonly runningTool: boolean;
		readonly planning: boolean;
		readonly hasText: boolean;
	},
	searchingTool: boolean,
): ThinkingOrbState {
	if (flags.approvalPending) return "listening";
	if (flags.compacting) return "weaving";
	if (flags.runningSubagent) return "connecting";
	if (flags.runningTool) return searchingTool ? "searching" : "working";
	if (flags.planning) return "composing";
	if (flags.hasText) return "breathing";
	return "solving";
}

export function BlockList({
	blocks,
	sessionId,
	durationMs,
	startedTs,
	planning,
	activePlanSeq,
	running,
	workSteps,
	feedbacks,
	onFeedback,
	projectRoot,
	isActive = false,
	runningHint = false,
	last = false,
	onRetry,
	compacting = false,
	approvalPending = false,
	onOpenPlan,
	specStage,
	specSeq,
	onApproveSpec,
	onReviseSpec,
}: {
	readonly blocks: readonly Block[];
	readonly sessionId: string | undefined;
	readonly durationMs?: number;
	readonly startedTs?: string;
	readonly planning: boolean;
	readonly activePlanSeq: number | undefined;
	readonly specStage: SpecStage | undefined;
	readonly specSeq: number | undefined;
	readonly running: boolean;
	readonly workSteps: WorkStepsConfig;
	readonly feedbacks: Readonly<Record<number, FeedbackRating>>;
	readonly onFeedback?: (seq: number, rating: "up" | "down" | "none") => void;
	readonly projectRoot?: string;
	/** 活跃回合（最后一个且会话运行中）：过程全程平铺，完成后才折叠。 */
	readonly isActive?: boolean;
	/** 仅最后一个回合显示：运行中且在等产出时给出「正在思考」等状态行。 */
	readonly runningHint?: boolean;
	/** 是否最后一个回合：中止分隔线的「继续」入口只在最后一轮有效。 */
	readonly last?: boolean;
	/** 被停止回合的「继续」入口：由宿主恢复上下文重发请求。 */
	readonly onRetry?: (() => void) | undefined;
	/** 本回合处于上下文压缩阶段。 */
	readonly compacting?: boolean;
	/** 当前会话有待处理的审批卡。 */
	readonly approvalPending?: boolean;
	readonly onOpenPlan?: (input: PlanPreviewInput) => void;
	readonly onApproveSpec: () => void;
	readonly onReviseSpec: () => void;
}): JSX.Element {
	const rendered: JSX.Element[] = [];
	/** 最终答案之前的过程（含中间正文、推理、工具、文件）压进摘要。 */
	const trail: JSX.Element[] = [];
	let toolBuffer: ToolBlock[] = [];
	let key = 0;
	const runningTools = blocks.filter(
		(block): block is ToolBlock => block.kind === "tool" && block.result === undefined,
	);
	const hasRunningTool = runningTools.length > 0;
	// 运行中的工具是子任务时单独措辞，避免把「等子代理」说成「调工具」
	const runningSubagent = runningTools.some((block) => block.subagent !== undefined);
	const runningSearchTool = runningTools.some((block) => SEARCH_TOOL_NAMES.has(block.name));
	// 折叠时机由设置驱动；用户手动展开后由 onToggle 记录，不被增量重渲染强行改回。
	const collapseTrail = shouldCollapseTrail(workSteps.collapseTiming, { isActive, hasRunningTool });
	// 是否有可见正文：只有推理也算「还没吐字」，此时由「正在思考」占位负责提示
	const liveHasText = blocks.some((block) => block.kind === "live" && block.text.length > 0);
	const shouldCollapseLive = collapseTrail && liveHasText;
	const [liveCollapsed, setLiveCollapsed] = useState(shouldCollapseLive);
	const liveManuallyToggled = useRef(false);
	useEffect(() => {
		if (!liveManuallyToggled.current && shouldCollapseLive) setLiveCollapsed(true);
	}, [shouldCollapseLive]);

	// 最终答案 = 最后一块含正文的 assistant/live。它之前的所有内容（包括中间正文）都收进过程摘要。
	let lastAnswerIndex = -1;
	for (let i = blocks.length - 1; i >= 0; i -= 1) {
		const block = blocks[i];
		if (block === undefined) continue;
		// 用 trim 判断，避免把仅含换行的空白响应当作最终答案（否则引用会生成空 `>` 行）。
		if ((block.kind === "assistant" || block.kind === "live") && block.text.trim().length > 0) {
			lastAnswerIndex = i;
			break;
		}
	}

	const toolDetail = resolveToolDetail(workSteps.detailLevel);
	// 中间助手回复（最终答案之前的正文）按 collapsedReplies 过滤：记住最后一条的位置。
	const intermediateReplyIndices = blocks
		.map((block, index) => ({ block, index }))
		.filter((entry) => entry.index < lastAnswerIndex && entry.block.kind === "assistant" && entry.block.text.length > 0)
		.map((entry) => entry.index);
	const lastIntermediateIndex = intermediateReplyIndices.at(-1);

	const flushTools = (): void => {
		if (toolBuffer.length === 0) return;
		const group = toolBuffer;
		// 子代理工具块聚合为分组视图（组头计数 + 展开成员），其余走普通工具组。
		const sequence: (SubagentMember | null)[] = group.map((block) => {
			if (block.subagent === undefined) return null;
			const member: SubagentMember = {
				callId: block.callId,
				task: block.subagent.task,
				status: block.subagent.status,
				...(block.subagent.steps === undefined ? {} : { steps: block.subagent.steps }),
				...(block.subagent.totalTokens === undefined ? {} : { totalTokens: block.subagent.totalTokens }),
				...(block.durationMs === undefined ? {} : { durationMs: block.durationMs }),
				...(block.isError === true && block.result !== undefined ? { failure: block.result } : {}),
			};
			return member;
		});
		const hasSubagent = sequence.some((item) => item !== null);
		if (hasSubagent) {
			for (const subGroup of buildSubagentGroups(sequence)) {
				const finished = subGroup.members.every((member) => member.status !== "running");
				if (finished) {
					// 执行完成（全部完成/失败）的组落入对话流常驻卡片。
					rendered.push(<SubagentGroupView key={`subagents-${key++}`} group={subGroup} />);
				}
				// 仍在运行的组交给输入框上方的 SubagentCapsule 显示，这里不进过程摘要。
			}
		}
		const regular = group.filter((block) => block.subagent === undefined);
		if (regular.length > 0) {
			trail.push(<ToolGroup key={`tools-${key++}`} blocks={regular} detail={toolDetail} sessionId={sessionId} />);
		}
		toolBuffer = [];
	};

	const pushTrail = (element: JSX.Element): void => {
		flushTools();
		trail.push(element);
	};

	/** 最终答案下方的操作栏；中止的部分回答仍保留复制，只隐藏反馈。 */
	const renderAnswerActions = (
		text: string,
		seq: number | undefined,
		ts: string | undefined,
		stopped: boolean,
	): JSX.Element | null => {
		if (text.trim().length === 0) return null;
		return (
			<MessageActions
				text={text}
				{...(ts === undefined ? {} : { timestamp: ts })}
				{...(seq === undefined ? {} : { rating: feedbacks[seq] })}
				canFeedback={!stopped && seq !== undefined}
				onFeedback={
					onFeedback === undefined || seq === undefined ? () => undefined : (rating) => onFeedback(seq, rating)
				}
			/>
		);
	};

	/**
	 * 轮结束后的页脚：分割线 + 本轮改动（可展开收起）+ 消息操作栏。
	 * 与 ZCode 一致——运行中不显示，轮结束后才出现。
	 */
	const renderTurnFooter = (
		text: string,
		seq: number | undefined,
		ts: string | undefined,
		stopped: boolean,
	): JSX.Element | null => {
		const turnFiles =
			workSteps.codeWorkspace === false
				? []
				: blocks
						.filter((block): block is FileBlock => block.kind === "file")
						.map((block) => ({ path: block.path, op: block.op, seq: block.seq }));
		const actions = renderAnswerActions(text, seq, ts, stopped);
		if (turnFiles.length === 0 && actions === null) return null;
		return (
			<div className="turn-footer">
				<div className="turn-footer-divider" />
				<TurnChangesCard files={turnFiles} {...(projectRoot === undefined ? {} : { projectRoot })} />
				{actions}
			</div>
		);
	};

	for (let index = 0; index < blocks.length; index += 1) {
		const block = blocks[index];
		if (block === undefined) continue;
		// 只有 lastAnswerIndex 指向的块是最终答案；其余 assistant 正文（含空白尾巴）都进过程摘要，
		// 避免出现多个操作栏或对空白块生成复制/引用。计划卡片始终单独展开（需交互批准）。
		const isProcess = index !== lastAnswerIndex && block.kind !== "plan";
		if (block.kind === "tool") {
			toolBuffer.push(block);
			continue;
		}
		switch (block.kind) {
			case "assistant": {
				if (hasReasoningText(block.reasoning)) {
					pushTrail(<ThinkingDisclosure key={`think-${key++}`} text={block.reasoning ?? ""} />);
				}
				flushTools();
				if (block.text.length > 0) {
					// 最终答案始终可见；中间回复按 collapsedReplies 决定是否保留在过程摘要中。
					const keepIntermediate =
						!isProcess ||
						shouldKeepIntermediateReply(workSteps.collapsedReplies, { isLast: index === lastIntermediateIndex });
					if (keepIntermediate) {
						const markdown = <Markdown key={`md-${key++}`} text={block.text} />;
						if (isProcess) {
							trail.push(markdown);
						} else {
							// 最终答案正文；操作栏在循环后统一追加（用有实质内容的正文，避免空白块）。
							rendered.push(
								<div
									className="answer-block"
									key={`answer-${key++}`}
									{...(block.seq === undefined ? {} : { "data-message-seq": String(block.seq) })}
								>
									{markdown}
								</div>,
							);
						}
					}
				}
				break;
			}
			case "live":
				// live 是当前回合的流式答案，始终展开在摘要之后
				flushTools();
				rendered.push(
					<div className="live-block" key={`live-${key++}`}>
						{hasReasoningText(block.reasoning) ? (
							<ThinkingBody
								open={!liveCollapsed}
								onToggle={() => {
									liveManuallyToggled.current = true;
									setLiveCollapsed(!liveCollapsed);
								}}
								text={block.reasoning ?? ""}
							/>
						) : null}
						{block.text.length > 0 ? <Markdown text={block.text} /> : null}
					</div>,
				);
				break;
			case "notice": {
				const notice = (
					<div className={`inline-notice notice-${block.tone}`} key={`notice-${key++}`}>
						{block.tone === "error" ? <CircleAlertIcon size={13} /> : <ClockIcon size={13} />}
						<span>{block.text}</span>
					</div>
				);
				// 警告/错误始终可见，不折叠进「已工作 X」过程摘要。
				if (block.tone === "warn" || block.tone === "error") {
					flushTools();
					rendered.push(notice);
				} else {
					pushTrail(notice);
				}
				break;
			}
			case "divider":
				// 模型切换分隔线始终可见，不折叠进过程摘要
				flushTools();
				rendered.push(
					<div className="inline-divider" key={`divider-${key++}`}>
						<InfoIcon size={13} />
						<span>{block.text}</span>
						{/* 停止提示只在最后一轮、且后面没有新内容时提供「继续」：恢复上下文重发请求。 */}
						{block.retry === true && last && !running && index === blocks.length - 1 && onRetry !== undefined ? (
							<button type="button" className="ghost-button small" onClick={onRetry}>
								{tr("继续")}
							</button>
						) : null}
					</div>,
				);
				break;
			case "plan":
				// 当前待批准计划在输入框位置；对话流里只留只读记录。
				if (planning && block.seq === activePlanSeq) break;
				flushTools();
				rendered.push(
					<PlanRecord
						key={`plan-${key++}`}
						plan={block.text}
						{...(block.approvedPath === undefined ? {} : { approvedPath: block.approvedPath })}
						{...(onOpenPlan === undefined ? {} : { onOpenPlan })}
					/>,
				);
				break;
			case "spec":
				// 规格卡同样需要批准；只有当前阶段的最后一份提交带按钮
				flushTools();
				rendered.push(
					<SpecCard
						key={`spec-${key++}`}
						stage={block.stage}
						text={block.text}
						actionable={specStage === block.stage && block.seq === specSeq}
						running={running}
						onApprove={onApproveSpec}
						onRevise={onReviseSpec}
					/>,
				);
				break;
			case "question":
				// 已回答的提问卡属于对话内容，始终展开、不折叠进过程摘要。
				flushTools();
				rendered.push(<QuestionAnswerCard key={`question-${key++}`} block={block} />);
				break;
			case "todo":
				// 已收尾任务卡进「已工作」过程摘要；未收尾列表由底部 TodoPanel 常驻展示，避免重复。
				if (block.finished) {
					pushTrail(<TodoCard key={`todo-${key++}`} view={block.view} />);
				}
				break;
			case "file":
				pushTrail(
					<div className="file-row" key={`file-${key++}`}>
						<FileIcon size={14} />
						<span className={`file-op op-${block.op}`}>{opLabel(block.op)}</span>
						<span className="file-path">{displayPath(block.path)}</span>
					</div>,
				);
				break;
		}
	}
	flushTools();
	// 运行中的状态行：文案跟着当前阶段走，前面的 Orb 用点阵动画表示「还在进行」，
	// 状态和文案同优先级对应（等批准 / 压缩 / 子任务 / 调工具 / 规划 / 回复 / 思考）。
	if (runningHint) {
		const flags = {
			approvalPending,
			compacting,
			runningSubagent,
			runningTool: hasRunningTool,
			planning,
			hasText: liveHasText,
		};
		rendered.push(
			<div className="turn-hint" key="running-hint">
				<ThinkingOrb state={runningOrbState(flags, runningSearchTool)} />
				<span>{runningStatusText(flags)}</span>
			</div>,
		);
	}

	// 轮结束后统一追加操作栏：用 lastAnswerIndex 指向的正文，避免空白尾巴块产生空复制/引用。
	if (!isActive && lastAnswerIndex >= 0) {
		const answer = blocks[lastAnswerIndex];
		if (answer !== undefined && (answer.kind === "assistant" || answer.kind === "live")) {
			const footer = renderTurnFooter(
				answer.text,
				"seq" in answer ? answer.seq : undefined,
				"ts" in answer ? answer.ts : startedTs,
				answer.kind === "assistant" && answer.stopped === true,
			);
			if (footer !== null) rendered.push(footer);
		}
	}

	const trailContent = trail.length > 0;
	const toolsForSummary = blocks.filter((block): block is ToolBlock => block.kind === "tool");
	return (
		<>
			{/* 收起时机由设置驱动：never 全程平铺；其余按 shouldCollapseTrail 判定压成「已工作 X」摘要 */}
			{!collapseTrail ? (
				trail
			) : trailContent ? (
				<TurnTrail tools={toolsForSummary} {...(durationMs === undefined ? {} : { durationMs })}>
					{trail}
				</TurnTrail>
			) : null}
			{rendered}
		</>
	);
}

/** 时长：1m 59s -> 当前语言的「1 分 59 秒」，不足 1 分钟显示秒。 */
function formatWorkDuration(ms: number | undefined): string {
	if (ms === undefined || ms < 1_000) return tr("刚刚");
	const seconds = Math.round(ms / 1_000);
	if (seconds < 60) return tr("{seconds}秒", { seconds });
	return tr("{minutes}分{seconds}秒", { minutes: Math.floor(seconds / 60), seconds: seconds % 60 });
}

/**
 * 回合过程摘要：把最终答案之前的正文、推理、工具压成一行「已工作 X」，
 * 点击展开看明细（参考 Codex/Claude Code 的折叠视图）。
 * 仅用于已完成回合；活跃回合由调用方直接平铺，不套这层摘要。
 */
/** 思考过程折叠行：标题固定，正文走统一的展开动画（展开状态由调用方持有）。 */
function ThinkingBody({
	open,
	onToggle,
	text,
}: {
	readonly open: boolean;
	readonly onToggle: () => void;
	readonly text: string;
}): JSX.Element {
	return (
		<div className="thinking">
			<button type="button" className="thinking-head" aria-expanded={open} onClick={onToggle}>
				<BrainIcon size={13} />
				<span>{tr("思考过程")}</span>
				<DisclosureChevron open={open} />
			</button>
			<Collapse open={open}>
				<div className="thinking-text">
					<Markdown text={text} />
				</div>
			</Collapse>
		</div>
	);
}

/** 已完成回合里的思考过程：每次渲染独立记忆展开状态，默认收起。 */
function ThinkingDisclosure({ text }: { readonly text: string }): JSX.Element {
	const [open, setOpen] = useState(false);
	return <ThinkingBody open={open} onToggle={() => setOpen(!open)} text={text} />;
}

function TurnTrail({
	tools,
	durationMs,
	children,
}: {
	readonly tools: readonly ToolBlock[];
	readonly durationMs?: number;
	readonly children: ReactNode;
}): JSX.Element {
	const [open, setOpen] = useState(false);
	const expanded = open;
	const names = tools.map((tool) => tool.name);
	const toolsSummary = describeToolGroup(names, false);
	const label = toolsSummary
		? tr("已工作 {duration} · {tools}", { duration: formatWorkDuration(durationMs), tools: toolsSummary })
		: tr("已工作 {duration}", { duration: formatWorkDuration(durationMs) });
	return (
		<div className={`turn-trail ${expanded ? "is-open" : ""}`}>
			<button className="turn-trail-head" aria-expanded={expanded} onClick={() => setOpen(!open)}>
				<span className="turn-trail-icon">
					<ListTreeIcon size={13} />
				</span>
				<span className="turn-trail-label">{label}</span>
				<DisclosureChevron open={expanded} />
			</button>
			<Collapse open={expanded}>
				<div className="turn-trail-body">{children}</div>
			</Collapse>
		</div>
	);
}

function ToolGroup({
	blocks,
	detail,
	sessionId,
}: {
	readonly blocks: readonly ToolBlock[];
	readonly detail: ReturnType<typeof resolveToolDetail>;
	readonly sessionId: string | undefined;
}): JSX.Element {
	const hasRunning = blocks.some((block) => block.result === undefined);
	const hasError = blocks.some((block) => block.isError === true);
	const [open, setOpen] = useState(hasRunning);
	useEffect(() => {
		if (hasRunning) setOpen(true);
	}, [hasRunning]);
	const label = describeToolGroup(
		blocks.map((block) => block.name),
		hasRunning,
	);
	// 单次调用没有聚合价值：直接渲染工具行，省掉「动词 1」组头和一次展开。
	if (blocks.length === 1 && blocks[0] !== undefined) {
		return (
			<div className="tool-group" data-detail-level={detail.showRawEvent ? "full" : undefined}>
				<ToolRow block={blocks[0]} detail={detail} sessionId={sessionId} />
			</div>
		);
	}
	return (
		<div
			className={`tool-group ${hasRunning ? "is-running" : ""} ${open ? "is-open" : ""}`}
			data-detail-level={detail.showRawEvent ? "full" : undefined}
		>
			<button
				className={`tool-group-head ${hasError ? "has-error" : ""}`}
				aria-expanded={open}
				onClick={() => setOpen(!open)}
			>
				<span className="tool-state">
					{hasError ? (
						<CircleXIcon size={13} className="state-done" />
					) : (
						<CircleCheckIcon size={13} className="state-done" />
					)}
					{hasRunning ? <span className="spinner small state-running" /> : null}
				</span>
				<span>{label}</span>
				{hasError ? <span className="tool-error-count">{tr("有失败")}</span> : null}
				<DisclosureChevron open={open} />
			</button>
			<Collapse open={open}>
				<div className="tool-rows">
					{blocks.map((block) => (
						<ToolRow key={block.callId} block={block} detail={detail} sessionId={sessionId} />
					))}
				</div>
			</Collapse>
		</div>
	);
}

function ToolRow({
	block,
	detail: policy,
	sessionId,
}: {
	readonly block: ToolBlock;
	readonly detail: ReturnType<typeof resolveToolDetail>;
	readonly sessionId: string | undefined;
}): JSX.Element {
	const [open, setOpen] = useState(policy.defaultOpenDetail);
	/** 详情内容是否已渲染：首次展开才序列化参数/结果，收起动画结束后卸载。 */
	const [detailRendered, setDetailRendered] = useState(open);
	const resultRef = useRef<HTMLPreElement | null>(null);
	const status = block.result === undefined ? "running" : block.isError === true ? "error" : "ok";
	const detail = describeTool(block);
	const result = block.output ?? block.result;
	const streaming = status === "running" && result !== undefined;

	// 收起后等 grid 过渡结束再卸载内容；展开时立即挂载，与 is-open 同一次提交完成。
	useEffect(() => {
		if (open) {
			setDetailRendered(true);
			return undefined;
		}
		if (!detailRendered) return undefined;
		const timer = setTimeout(() => setDetailRendered(false), 260);
		return () => clearTimeout(timer);
	}, [open, detailRendered]);

	const toggle = (): void => {
		const next = !open;
		setOpen(next);
		if (next) setDetailRendered(true);
	};

	// 结果框滚动策略：流式期间跟随输出尾部（仅当视口已在底部附近，不打扰向上翻阅）；
	// 结果落定后回到顶部，从开头阅读完整输出，避免停在半截看起来像被截断。
	useEffect(() => {
		const pre = resultRef.current;
		if (pre === null) return;
		if (streaming) {
			const nearBottom = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 24;
			if (nearBottom) pre.scrollTop = pre.scrollHeight;
			return;
		}
		pre.scrollTop = 0;
	}, [streaming, result, open]);
	return (
		<div className={`tool-row status-${status} ${open ? "is-open" : ""}`}>
			<button className="tool-row-main" onClick={toggle}>
				<span className="tool-icon">{iconForTool(block.name)}</span>
				<span className="tool-name">{block.subagent === undefined ? toolVerb(block.name) : tr("子任务")}</span>
				{policy.showSummary ? <span className="tool-detail">{detail}</span> : null}
				{policy.showRawEvent ? <span className="tool-raw-id">{block.callId}</span> : null}
				{status === "running" ? <span className="spinner small" /> : null}
				{status === "error" ? <CircleAlertIcon size={13} className="tool-status-error" /> : null}
				{block.durationMs !== undefined ? (
					<span className="tool-duration">{formatDuration(block.durationMs)}</span>
				) : null}
			</button>
			{block.subagent !== undefined ? (
				<div className="subagent-meta">
					<BranchMeta />
					<span>{block.subagent.task}</span>
					{block.subagent.steps !== undefined ? (
						<small>
							{tr("{steps} 步 · {tokens} tokens", {
								steps: block.subagent.steps,
								tokens: block.subagent.totalTokens ?? 0,
							})}
						</small>
					) : null}
				</div>
			) : null}
			{/* 展开时才渲染参数/结果：长会话里每个工具行常驻 6 KB 文本会把 DOM 与
			    formatArgs/truncateText 的渲染成本拖到每一帧；收起动画结束后再卸载内容。 */}
			<div className={`tool-detail-wrap ${open ? "is-open" : ""}`}>
				{detailRendered ? (
					<div className="tool-detail-panel">
						<div className="tool-detail-panel-inner">
							<div className="detail-label">{tr("参数")}</div>
							<pre>{formatArgs(block.args)}</pre>
							{result !== undefined ? (
								<>
									<div className="detail-label">{block.isError === true ? tr("错误") : tr("结果")}</div>
									<pre ref={resultRef} className={block.isError === true ? "is-error" : ""}>
										{truncateText(result, 6_000)}
									</pre>
								</>
							) : null}
							{block.images?.length ? (
								<>
									<div className="detail-label">{tr("图片")}</div>
									<MessageImages sessionId={sessionId} images={block.images} />
								</>
							) : null}
						</div>
					</div>
				) : null}
			</div>
		</div>
	);
}

function PlanRecord({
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
function SpecCard({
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
function QuestionAnswerCard({ block }: { readonly block: QuestionBlock }): JSX.Element {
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
function specStageTitle(stage: SpecStage): string {
	if (stage === "requirements") return tr("需求文档");
	if (stage === "design") return tr("设计文档");
	return tr("任务清单");
}
function BranchMeta(): JSX.Element {
	return <span className="branch-meta">{tr("子代理")}</span>;
}

/** 工具名 -> 语义图标；未知工具（含 MCP）用拼图表示「扩展能力」。 */
function iconForTool(name: string): JSX.Element {
	if (name === "bash" || name === "powershell") return <TerminalIcon size={14} />;
	if (name === "read" || name === "write" || name === "edit") return <FileIcon size={14} />;
	if (name === "glob" || name === "grep") return <SearchIcon size={14} />;
	if (name === "ask_user") return <CircleQuestionIcon size={14} />;
	if (name === "plan" || name === "spec" || name === "todo") return <ListChecksIcon size={14} />;
	if (name === "skill" || name === "task") return <SparklesIcon size={14} />;
	if (name === "web_fetch") return <GlobeIcon size={14} />;
	return <PuzzleIcon size={14} />;
}

function describeTool(block: ToolBlock): string {
	if (block.subagent !== undefined) return firstLine(block.subagent.task, 100);
	// 折叠态只显示核心信息；完整参数在展开面板里查看。
	const fallback = formatArgs(block.args).replaceAll(/\s+/g, " ");
	return describeToolArgs(block.name, block.args, fallback);
}

function opLabel(op: "create" | "modify" | "delete"): string {
	if (op === "create") return tr("新建");
	if (op === "delete") return tr("删除");
	return tr("修改");
}

function truncateText(text: string, limit: number): string {
	return text.length <= limit ? text : `${text.slice(0, limit)}…`;
}

function formatArgs(value: unknown): string {
	if (value === undefined) return "";
	if (typeof value === "string") return value;
	try {
		return JSON.stringify(value, null, 2) ?? String(value);
	} catch {
		return String(value);
	}
}

/** 历史图片 bytes 以“会话 + attachmentId”为键缓存，避免重复 RPC；null 表示读取失败，不再重试。 */
const attachmentDataUrlCache = new Map<string, string | null>();

function attachmentCacheKey(sessionId: string, attachmentId: string): string {
	return `${sessionId}\u0000${attachmentId}`;
}

/** 用户消息中的图片附件：按需从主进程读取字节并渲染缩略图。 */
function MessageImages({
	sessionId,
	images,
}: {
	readonly sessionId: string | undefined;
	readonly images: readonly UserInputImage[];
}): JSX.Element {
	const [tick, setTick] = useState(0);

	useEffect(() => {
		if (sessionId === undefined) return;
		// 切换会话时释放上一会话的图片 Data URL，避免长跑进程保留所有访问过的附件。
		const prefix = `${sessionId}\u0000`;
		for (const key of attachmentDataUrlCache.keys()) {
			if (!key.startsWith(prefix)) attachmentDataUrlCache.delete(key);
		}
		let cancelled = false;
		for (const image of images) {
			const key = attachmentCacheKey(sessionId, image.attachmentId);
			if (attachmentDataUrlCache.has(key)) continue;
			void call(window.moros.attachmentRead(sessionId, image.attachmentId))
				.then((result) => {
					if (!cancelled) attachmentDataUrlCache.set(key, result.dataUrl);
				})
				.catch(() => {
					if (!cancelled) attachmentDataUrlCache.set(key, null);
				})
				.finally(() => {
					if (!cancelled) setTick((value) => value + 1);
				});
		}
		return () => {
			cancelled = true;
		};
	}, [sessionId, images, tick]);

	return (
		<div className="message-images">
			{images.map((image) => {
				const key = sessionId === undefined ? undefined : attachmentCacheKey(sessionId, image.attachmentId);
				const dataUrl = key === undefined ? undefined : attachmentDataUrlCache.get(key);
				return (
					<div className="message-image" key={image.attachmentId}>
						{dataUrl === undefined || dataUrl === null ? (
							<span className="image-count">{dataUrl === null ? tr("图片不可用") : tr("图片加载中…")}</span>
						) : (
							<img src={dataUrl} alt={tr("用户附加的图片")} />
						)}
					</div>
				);
			})}
		</div>
	);
}

export function UserMessage({
	turn,
	sessionId,
	onEdit,
	canEdit,
}: {
	readonly turn: TurnView;
	readonly sessionId: string | undefined;
	readonly onEdit: ((input: HistoricalUserMessage) => void) | undefined;
	/** 会话空闲时才显示编辑入口；运行中点击也发不出去。 */
	readonly canEdit: boolean;
}): JSX.Element {
	const inputSeq = turn.inputSeq;
	// 正文里可能带 <conversation_quote> 协议块：展示时还原成引用块 + 用户原文
	const prompt = parseUserPrompt(turn.prompt);
	// 批准计划后的实现指令是内核生成的合成输入：流里只留一句状态，不重复整份计划。
	const implementation = isPlanImplementationPrompt(turn.prompt);
	return (
		<div className="user-message">
			<div className="bubble">
				{turn.imageAttachments !== undefined && turn.imageAttachments.length > 0 ? (
					<MessageImages sessionId={sessionId} images={turn.imageAttachments} />
				) : turn.images > 0 ? (
					<span className="image-count">{tr("{count} 张图片", { count: turn.images })}</span>
				) : null}
				{prompt.quotes.map((quote, index) => (
					<ChipBadge
						key={`${index}-${quote.slice(0, 8)}`}
						kind="quote"
						label={tr("引用：{text}", { text: quote.replace(/\s+/g, " ").trim().slice(0, 10) })}
					/>
				))}
				{implementation ? tr("已批准计划，开始实施") : prompt.text}
			</div>
			{implementation ? null : (
				<UserMessageActions
					text={userPromptText(turn.prompt)}
					onEdit={
						!canEdit ||
						onEdit === undefined ||
						sessionId === undefined ||
						inputSeq === undefined ||
						// 旧事件的图片只有数量、没有附件元数据，编辑会静默丢图；不提供入口。
						(turn.images > 0 && turn.imageAttachments === undefined)
							? undefined
							: // 传原始正文：ChatPage 会把引用协议解析回 chip，编辑框里不会出现协议文本
								() => onEdit({ inputSeq, text: turn.prompt, images: turn.imageAttachments ?? [] })
					}
				/>
			)}
		</div>
	);
}

/** 用户消息气泡下方的操作：复制原文、回填到输入框；悬停气泡时显示。 */
function UserMessageActions({
	text,
	onEdit,
}: {
	readonly text: string;
	readonly onEdit: (() => void) | undefined;
}): JSX.Element | null {
	const [copied, setCopied] = useState(false);
	const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

	useEffect(
		() => () => {
			if (timer.current !== undefined) clearTimeout(timer.current);
		},
		[],
	);

	if (text.length === 0 && onEdit === undefined) return null;

	const copy = (): void => {
		void navigator.clipboard.writeText(text).then(() => {
			setCopied(true);
			if (timer.current !== undefined) clearTimeout(timer.current);
			timer.current = setTimeout(() => setCopied(false), 2_000);
		});
	};

	return (
		<div className="user-message-actions">
			{text.length === 0 ? null : (
				<button
					type="button"
					className="icon-button"
					aria-label={tr("复制用户消息")}
					data-tooltip={copied ? tr("已复制") : tr("复制")}
					onClick={copy}
				>
					{copied ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
				</button>
			)}
			{onEdit === undefined ? null : (
				<button
					type="button"
					className="icon-button"
					aria-label={tr("编辑用户消息")}
					data-tooltip={tr("编辑")}
					onClick={onEdit}
				>
					<PencilIcon size={13} />
				</button>
			)}
		</div>
	);
}
