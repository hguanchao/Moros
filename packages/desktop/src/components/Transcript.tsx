import { useEffect, useRef, useState, type JSX, type ReactNode } from "react";

import type { EventRecord, UserInputImage } from "@moros/core/events/schema.ts";
import type { LiveState } from "../shared/contract.ts";
import { call } from "../api/api.ts";
import { displayPath, firstLine, formatDuration } from "../utils/format.ts";
import { describeToolGroup, toolVerb } from "../utils/tool-labels.ts";
import type { FeedbackRating } from "../utils/message-actions.ts";
import {
	buildSubagentGroups,
	todoFinished,
	todoFromArgs,
	type SubagentMember,
	type TodoView,
} from "../utils/task-view.ts";
import {
	resolveToolDetail,
	shouldCollapseTrail,
	shouldKeepIntermediateReply,
	type CollapseTiming,
	type CollapsedReplies,
	type WorkStepDetail,
} from "../utils/work-steps.ts";
import {
	AlertIcon,
	CheckIcon,
	ChevronDownIcon,
	ChevronRightIcon,
	ClockIcon,
	CopyIcon,
	FileIcon,
	FolderOpenIcon,
	InfoIcon,
	ListTreeIcon,
	PencilIcon,
	SparklesIcon,
	TerminalIcon,
} from "./Icons.tsx";
import { EmptyBrand } from "./EmptyBrand.tsx";
import { Markdown } from "./Markdown.tsx";
import { MessageActions } from "./MessageActions.tsx";
import { TodoCard } from "./TodoCard.tsx";
import { SubagentGroupView } from "./SubagentGroupView.tsx";
import { TurnChangesCard } from "./TurnChangesCard.tsx";
import type { InlineNotice, SubagentProgressView } from "../store/state.tsx";
import { t as tr } from "../i18n/index.tsx";

export interface ToolBlock {
	kind: "tool";
	callId: string;
	name: string;
	args: unknown;
	result?: string;
	isError?: boolean;
	durationMs?: number;
	output?: string;
	subagent?: {
		task: string;
		status: "running" | "done" | "failed";
		steps?: number;
		totalTokens?: number;
	};
}

export interface AssistantBlock {
	readonly kind: "assistant";
	readonly text: string;
	/** 落盘的模型推理链；缺省（旧事件/供应商未回传）时不渲染推理块。 */
	readonly reasoning?: string;
	/** 来源 llm.response 事件序号：作为点赞/点踩的 targetSeq 与唯一标识。 */
	readonly seq?: number;
	/** 来源事件时间：作为消息时间戳。 */
	readonly ts?: string;
}

export interface LiveBlock {
	readonly kind: "live";
	readonly text: string;
	readonly reasoning: string;
}

export interface NoticeBlock {
	readonly kind: "notice";
	readonly tone: "info" | "warn" | "error";
	readonly text: string;
}

/** 对话中的居中分隔提示，如模型切换。 */
export interface DividerBlock {
	readonly kind: "divider";
	readonly text: string;
}

export interface PlanBlock {
	readonly kind: "plan";
	readonly text: string;
}

/** 任务列表卡（来自 todo 工具调用）。 */
export interface TodoBlock {
	readonly kind: "todo";
	readonly view: TodoView;
	/** 是否全部完成/失败（收尾后落入对话流，未收尾由底部面板展示）。 */
	readonly finished: boolean;
	readonly seq: number;
}

export interface FileBlock {
	readonly kind: "file";
	readonly path: string;
	readonly op: "create" | "modify" | "delete";
	readonly seq: number;
}

export type Block =
	AssistantBlock | LiveBlock | ToolBlock | NoticeBlock | DividerBlock | PlanBlock | TodoBlock | FileBlock;

export interface TurnView {
	readonly key: string;
	readonly prompt: string;
	readonly images: number;
	/** 用户输入的图片附件元数据；字节按需通过 attachmentRead 获取。 */
	readonly imageAttachments?: readonly UserInputImage[];
	readonly blocks: readonly Block[];
	/** 本回合从用户输入到结束的时长（毫秒）；用于完成态的「已工作 X」摘要。 */
	readonly durationMs?: number;
	/** 回合起始时间（用户输入事件时间），作为最终回答时间戳的兜底。 */
	readonly startedTs?: string;
	readonly endedTs?: string;
}

/** 推理内容是否含实质文本：排除供应商在结束时回传的纯空白占位（如单个空格）。 */
function hasReasoningText(value: string | undefined): boolean {
	return value !== undefined && value.trim().length > 0;
}

/** 三段式打字动画：等待首 token 与流式输出共用。 */
function TypingDots(): JSX.Element {
	return (
		<span className="typing-dots" aria-hidden="true">
			<span />
			<span />
			<span />
		</span>
	);
}

/**
 * 会话事件 -> 对话框投影。
 *
 * 只保留用户能读懂的内容：正文、工具调用、计划、文件变更与错误；审批/回放细节在轨迹页。
 * 流式增量和工具实时输出不落盘，只能从 live 状态拼接在当前回合末尾。
 */
/** 兼容入口：事件流 + 运行中状态合成完整时间线（测试与旧调用方使用）。 */
export function buildTimeline(
	events: readonly EventRecord[],
	live: LiveState,
	subagents: Readonly<Record<string, SubagentProgressView>>,
): readonly TurnView[] {
	return applyLiveState(buildTimelineBase(events), live, subagents);
}

/** 只依赖事件流的稳定时间线；live 状态由 applyLiveState 叠加。 */
export function buildTimelineBase(events: readonly EventRecord[]): readonly TurnView[] {
	const turns: MutableTurn[] = [];
	let current: MutableTurn | undefined;
	const tools = new Map<string, ToolBlock>();
	const planCalls = new Set<string>();
	/** todo 工具调用已投影为 TodoBlock，忽略其 tool.result，避免多余工具行。 */
	const todoCalls = new Set<string>();
	/** 运行中切换模型时，分隔线延后到下一轮开头显示；连续切换只保留最后一条。 */
	let pendingModelDivider: DividerBlock | undefined;
	/** 同一位置覆盖：连续的分隔块合并为一条，避免堆叠。 */
	const pushDivider = (turn: MutableTurn, divider: DividerBlock): void => {
		const last = turn.blocks.at(-1);
		if (last?.kind === "divider") turn.blocks[turn.blocks.length - 1] = divider;
		else turn.blocks.push(divider);
	};
	const ensureCurrent = (): MutableTurn => {
		if (current !== undefined) return current;
		current = { key: `turn-orphan-${turns.length + 1}`, prompt: "", images: 0, blocks: [] };
		turns.push(current);
		return current;
	};

	for (const event of events) {
		// 记录回合首末时间戳；首事件即 user.input，后续事件持续刷新 endedTs
		if (event.type !== "user.input" && current !== undefined) current.endedTs = event.ts;
		switch (event.type) {
			case "user.input": {
				current = {
					key: `turn-${event.seq}`,
					prompt: event.payload.text,
					images: event.payload.images?.length ?? 0,
					...(event.payload.images === undefined ? {} : { imageAttachments: event.payload.images }),
					blocks: [],
					startedTs: event.ts,
					endedTs: event.ts,
				};
				// 运行中切换的模型在下一轮发送后才显示分隔线。
				if (pendingModelDivider !== undefined) {
					current.blocks.push(pendingModelDivider);
					pendingModelDivider = undefined;
				}
				turns.push(current);
				tools.clear();
				break;
			}
			case "llm.response": {
				const reasoning = hasReasoningText(event.payload.reasoning) ? event.payload.reasoning : undefined;
				if (event.payload.text.length > 0 || reasoning !== undefined) {
					ensureCurrent().blocks.push({
						kind: "assistant",
						text: event.payload.text,
						...(reasoning === undefined ? {} : { reasoning }),
						seq: event.seq,
						ts: event.ts,
					});
				}
				break;
			}
			case "tool.call": {
				const args = asRecord(event.payload.args);
				const plan = stringField(args, "plan");
				if (event.payload.tool === "plan" && plan !== undefined) {
					planCalls.add(event.payload.toolCallId);
					ensureCurrent().blocks.push({ kind: "plan", text: plan });
					break;
				}
				if (event.payload.tool === "todo" && args !== undefined) {
					const view = todoFromArgs(args);
					if (view !== undefined) {
						todoCalls.add(event.payload.toolCallId);
						ensureCurrent().blocks.push({
							kind: "todo",
							view,
							finished: todoFinished(view.items),
							seq: event.seq,
						});
						break;
					}
					// 解析失败（参数形状不对）时按普通工具行处理，让校验错误有处可挂。
				}
				const block: ToolBlock = {
					kind: "tool",
					callId: event.payload.toolCallId,
					name: event.payload.tool,
					args: event.payload.args,
				};
				tools.set(block.callId, block);
				ensureCurrent().blocks.push(block);
				break;
			}
			case "tool.result": {
				if (planCalls.has(event.payload.toolCallId) || todoCalls.has(event.payload.toolCallId)) break;
				const existing = tools.get(event.payload.toolCallId);
				if (existing !== undefined) {
					const next: ToolBlock = {
						...existing,
						result: event.payload.result,
						isError: event.payload.isError,
						...(event.payload.elapsedMs === undefined ? {} : { durationMs: event.payload.elapsedMs }),
					};
					tools.set(next.callId, next);
					replaceBlock(turns, existing, next);
				} else {
					const block: ToolBlock = {
						kind: "tool",
						callId: event.payload.toolCallId,
						name: event.payload.tool,
						args: {},
						result: event.payload.result,
						isError: event.payload.isError,
						...(event.payload.elapsedMs === undefined ? {} : { durationMs: event.payload.elapsedMs }),
					};
					tools.set(block.callId, block);
					ensureCurrent().blocks.push(block);
				}
				break;
			}
			case "subagent.started": {
				const orTurn = ensureCurrent();
				const existing = tools.get(event.payload.toolCallId);
				const block: ToolBlock = existing ?? {
					kind: "tool",
					callId: event.payload.toolCallId,
					name: "task",
					args: { task: event.payload.task },
					subagent: { task: event.payload.task, status: "running" },
				};
				const next: ToolBlock = { ...block, subagent: { task: event.payload.task, status: "running" } };
				if (existing === undefined) {
					tools.set(block.callId, next);
					orTurn.blocks.push(next);
				} else {
					tools.set(block.callId, next);
					replaceBlock(turns, existing, next);
				}
				break;
			}
			case "subagent.finished": {
				const existing = tools.get(event.payload.toolCallId);
				if (existing !== undefined) {
					const next: ToolBlock = {
						...existing,
						result: event.payload.preview,
						isError: !event.payload.ok,
						durationMs: event.payload.durationMs,
						subagent: {
							task: existing.subagent?.task ?? "task",
							status: event.payload.ok ? "done" : "failed",
							steps: event.payload.steps,
							totalTokens: event.payload.totalTokens,
						},
					};
					tools.set(existing.callId, next);
					replaceBlock(turns, existing, next);
				}
				break;
			}
			case "file.changed": {
				ensureCurrent().blocks.push({
					kind: "file",
					path: event.payload.path,
					op: event.payload.op,
					seq: event.seq,
				});
				break;
			}
			case "compaction.done": {
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "info",
					text: tr("上下文已压缩（事件 {from}–{to}）", {
						from: event.payload.fromSeq,
						to: event.payload.toSeq,
					}),
				});
				break;
			}
			case "rollback.done": {
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "info",
					text: tr("已回滚 {scope}：{files}", {
						scope: event.payload.scope === "step" ? tr("最近一步") : tr("整任务"),
						files: event.payload.files.map(displayPath).join(", ") || tr("无文件"),
					}),
				});
				break;
			}
			case "breakpoint.paused":
			case "breakpoint.resumed": {
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "info",
					text: event.type === "breakpoint.paused" ? tr("任务已暂停") : tr("任务已继续"),
				});
				break;
			}
			case "limit.blocked": {
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "error",
					text: event.payload.message ?? event.payload.command ?? event.payload.kind ?? tr("请求被策略拦截"),
				});
				break;
			}
			case "error": {
				const label =
					event.payload.kind === "llm"
						? tr("模型请求失败")
						: event.payload.kind === "compaction"
							? tr("上下文压缩失败")
							: tr("运行失败");
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "error",
					text: tr("{label}：{message}", { label, message: event.payload.message }),
				});
				break;
			}
			case "model.changed": {
				const divider: DividerBlock = {
					kind: "divider",
					text: tr("模型已从 {from} 更改为 {to}", { from: event.payload.from, to: event.payload.to }),
				};
				if (event.payload.appliesNextTurn) {
					// 运行中切换：延后到下一轮，连续切换只保留最后一条。
					pendingModelDivider = divider;
				} else {
					pushDivider(ensureCurrent(), divider);
				}
				break;
			}
			case "approval.granted":
			case "approval.denied":
			case "approval.reviewed":
			case "session.created":
			case "session.renamed":
			case "session.archived":
			case "mode.switched":
			case "llm.request":
			case "approval.requested":
				break;
		}
	}

	for (const turn of turns) {
		if (turn.startedTs === undefined || turn.endedTs === undefined) continue;
		const elapsed = Date.parse(turn.endedTs) - Date.parse(turn.startedTs);
		if (Number.isFinite(elapsed) && elapsed >= 0) turn.durationMs = elapsed;
	}

	return turns;
}

/**
 * 把运行中的 live 状态叠加到已完成的时间线上。
 *
 * 基础时间线只依赖事件流，流式增量不应触发全量重建；这里只克隆受影响的回合与工具块。
 */
export function applyLiveState(
	base: readonly TurnView[],
	live: LiveState,
	subagents: Readonly<Record<string, SubagentProgressView>>,
): readonly TurnView[] {
	const changed = new Map<number, TurnView>();
	base.forEach((turn, index) => {
		let blocks: Block[] | undefined;
		for (const [blockIndex, block] of turn.blocks.entries()) {
			if (block.kind !== "tool") continue;
			const output = block.result === undefined ? live.toolOutputs[block.callId] : undefined;
			const progress = block.subagent === undefined ? undefined : subagents[block.callId];
			if (output === undefined && progress === undefined) continue;
			blocks ??= [...turn.blocks];
			blocks[blockIndex] = {
				...block,
				...(output === undefined ? {} : { output }),
				...(progress === undefined || block.subagent === undefined
					? {}
					: { subagent: { ...block.subagent, steps: progress.steps, totalTokens: progress.totalTokens } }),
			};
		}
		if (blocks !== undefined) changed.set(index, { ...turn, blocks });
	});

	if (live.text.length > 0 || hasReasoningText(live.reasoning)) {
		const block: LiveBlock = {
			kind: "live",
			text: live.text,
			reasoning: hasReasoningText(live.reasoning) ? live.reasoning : "",
		};
		if (base.length === 0) {
			return [{ key: "turn-live", prompt: "", images: 0, blocks: [block] }];
		}
		const lastIndex = base.length - 1;
		const last = changed.get(lastIndex) ?? base[lastIndex]!;
		changed.set(lastIndex, { ...last, blocks: [...last.blocks, block] });
	}

	if (changed.size === 0) return base;
	return base.map((turn, index) => changed.get(index) ?? turn);
}

/**
 * 从投影结果中取"当前未收尾的任务列表"：最后一个 todo 块且未 finished。
 * 供底部常驻面板使用；已收尾的列表不入面板（应由 TodoCard 落入对话流）。
 */
export function currentTodoView(turns: readonly TurnView[]): TodoView | undefined {
	let latest: TodoBlock | undefined;
	for (const turn of turns) {
		for (const block of turn.blocks) {
			if (block.kind === "todo") latest = block;
		}
	}
	return latest !== undefined && !latest.finished ? latest.view : undefined;
}

interface MutableTurn {
	readonly key: string;
	readonly prompt: string;
	readonly images: number;
	readonly imageAttachments?: readonly UserInputImage[];
	readonly blocks: Block[];
	/** 事件时间戳字符串，末事件减首事件得到回合时长。 */
	startedTs?: string;
	endedTs?: string;
	durationMs?: number;
}

function replaceBlock(turns: readonly MutableTurn[], oldBlock: ToolBlock, next: ToolBlock): void {
	for (const turn of turns) {
		const index = turn.blocks.findIndex((block) => block === oldBlock);
		if (index !== -1) {
			turn.blocks[index] = next;
			return;
		}
	}
}

/** 工作步骤相关设置（来自 ui.workStepDetail / collapseTiming / collapsedReplies）。 */
export interface WorkStepsConfig {
	readonly detailLevel: WorkStepDetail;
	readonly collapseTiming: CollapseTiming;
	readonly collapsedReplies: CollapsedReplies;
}

export interface TranscriptProps {
	readonly turns: readonly TurnView[];
	/** 当前会话 id，用于按需读取历史图片附件。 */
	readonly sessionId?: string;
	/** 会话级警告/错误，直接显示在对话流顶部。 */
	readonly inlineNotices: readonly InlineNotice[];
	readonly planning: boolean;
	readonly running: boolean;
	/** 工作步骤展示与折叠设置；缺省时按默认值渲染。 */
	readonly workSteps?: WorkStepsConfig;
	/** 每条消息的当前反馈（按 llm.response 的 seq 索引）。 */
	readonly feedbacks?: Readonly<Record<number, FeedbackRating>>;
	readonly onFeedback?: (seq: number, rating: "up" | "down" | "none") => void;
	/** 当前项目根，用于拼接文件完整路径的悬停提示。 */
	readonly projectRoot?: string;
	readonly onApprovePlan: (plan: string) => void;
	readonly onRevisePlan: () => void;
	/** 用户消息编辑：把原文回填到输入框，使用者改完可重新发送。 */
	readonly onEditUserMessage?: (text: string) => void;
}

/** 工作步骤设置的默认值，与 core 的 ConfigSchema.ui 默认值一致。 */
const DEFAULT_WORK_STEPS: WorkStepsConfig = {
	detailLevel: "standard",
	collapseTiming: "afterAnswer",
	collapsedReplies: "all",
};

export function Transcript({
	turns,
	sessionId,
	inlineNotices,
	planning,
	running,
	workSteps = DEFAULT_WORK_STEPS,
	feedbacks = {},
	onFeedback,
	projectRoot,
	onApprovePlan,
	onRevisePlan,
	onEditUserMessage,
}: TranscriptProps): JSX.Element {
	const noticeBlocks =
		inlineNotices.length === 0 ? null : (
			<div className="inline-notices">
				{inlineNotices.map((notice, index) => (
					<div className={`inline-notice notice-${notice.tone}`} key={`inline-${index}`}>
						<AlertIcon size={13} />
						<span>{notice.text}</span>
					</div>
				))}
			</div>
		);
	if (turns.length === 0) {
		return (
			<div className="chat-empty">
				{noticeBlocks}
				<EmptyBrand />
			</div>
		);
	}
	return (
		<div className="turns">
			{noticeBlocks}
			{turns.map((turn, index) => (
				<div className="turn" id={turn.key} key={turn.key}>
					{turn.prompt.length > 0 || turn.images > 0 ? (
						<div className="user-message">
							<div className="bubble">
								{turn.imageAttachments !== undefined && turn.imageAttachments.length > 0 ? (
									<MessageImages sessionId={sessionId} images={turn.imageAttachments} />
								) : turn.images > 0 ? (
									<span className="image-count">{tr("{count} 张图片", { count: turn.images })}</span>
								) : null}
								{turn.prompt}
							</div>
							<UserMessageActions
								text={turn.prompt}
								{...(onEditUserMessage === undefined ? {} : { onEdit: onEditUserMessage })}
							/>
						</div>
					) : null}
					<div className="assistant-column">
						<BlockList
							blocks={turn.blocks}
							{...(turn.durationMs === undefined ? {} : { durationMs: turn.durationMs })}
							{...(turn.startedTs === undefined ? {} : { startedTs: turn.startedTs })}
							planning={planning}
							running={running}
							workSteps={workSteps}
							feedbacks={feedbacks}
							{...(onFeedback === undefined ? {} : { onFeedback })}
							{...(projectRoot === undefined ? {} : { projectRoot })}
							isActive={running && index === turns.length - 1}
							runningHint={running && index === turns.length - 1}
							onApprovePlan={onApprovePlan}
							onRevisePlan={onRevisePlan}
						/>
					</div>
				</div>
			))}
		</div>
	);
}

function BlockList({
	blocks,
	durationMs,
	startedTs,
	planning,
	running,
	workSteps,
	feedbacks,
	onFeedback,
	projectRoot,
	isActive = false,
	runningHint = false,
	onApprovePlan,
	onRevisePlan,
}: {
	readonly blocks: readonly Block[];
	readonly durationMs?: number;
	readonly startedTs?: string;
	readonly planning: boolean;
	readonly running: boolean;
	readonly workSteps: WorkStepsConfig;
	readonly feedbacks: Readonly<Record<number, FeedbackRating>>;
	readonly onFeedback?: (seq: number, rating: "up" | "down" | "none") => void;
	readonly projectRoot?: string;
	/** 活跃回合（最后一个且会话运行中）：过程全程平铺，完成后才折叠。 */
	readonly isActive?: boolean;
	/** 仅最后一个回合显示：运行中且尚无流式输出时给出「正在推理」占位。 */
	readonly runningHint?: boolean;
	readonly onApprovePlan: (plan: string) => void;
	readonly onRevisePlan: () => void;
}): JSX.Element {
	const rendered: JSX.Element[] = [];
	/** 最终答案之前的过程（含中间正文、推理、工具、文件）压进摘要。 */
	const trail: JSX.Element[] = [];
	let toolBuffer: ToolBlock[] = [];
	let key = 0;
	let hasLive = false;
	const hasRunningTool = blocks.some((block) => block.kind === "tool" && block.result === undefined);
	// 折叠时机由设置驱动；用户手动展开后由 onToggle 记录，不被增量重渲染强行改回。
	const collapseTrail = shouldCollapseTrail(workSteps.collapseTiming, { isActive, hasRunningTool });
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
				trail.push(<SubagentGroupView key={`subagents-${key++}`} group={subGroup} />);
			}
		}
		const regular = group.filter((block) => block.subagent === undefined);
		if (regular.length > 0) {
			trail.push(<ToolGroup key={`tools-${key++}`} blocks={regular} detail={toolDetail} />);
		}
		toolBuffer = [];
	};

	const pushTrail = (element: JSX.Element): void => {
		flushTools();
		trail.push(element);
	};

	/** 最终答案下方的操作栏；正文为空白时不渲染。 */
	const renderAnswerActions = (text: string, seq: number | undefined, ts: string | undefined): JSX.Element | null => {
		if (text.trim().length === 0) return null;
		return (
			<MessageActions
				text={text}
				{...(ts === undefined ? {} : { timestamp: ts })}
				{...(seq === undefined ? {} : { rating: feedbacks[seq] })}
				canFeedback={seq !== undefined}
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
	const renderTurnFooter = (text: string, seq: number | undefined, ts: string | undefined): JSX.Element | null => {
		const turnFiles = blocks
			.filter((block): block is FileBlock => block.kind === "file")
			.map((block) => ({ path: block.path, op: block.op, seq: block.seq }));
		const actions = renderAnswerActions(text, seq, ts);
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
					pushTrail(
						<details className="thinking" key={`think-${key++}`}>
							<summary>
								<SparklesIcon size={13} />
								<span>{tr("推理过程")}</span>
								<ChevronDownIcon size={13} />
							</summary>
							<div className="thinking-text">
								<Markdown text={block.reasoning ?? ""} />
							</div>
						</details>,
					);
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
				hasLive = true;
				// live 是当前回合的流式答案，始终展开在摘要之后
				flushTools();
				rendered.push(
					<div className="live-block" key={`live-${key++}`}>
						{hasReasoningText(block.reasoning) ? (
							<details
								className="thinking"
								open={!liveCollapsed}
								onToggle={(event) => {
									liveManuallyToggled.current = true;
									setLiveCollapsed(!(event.currentTarget as HTMLDetailsElement).open);
								}}
							>
								<summary>
									<SparklesIcon size={13} />
									<span>{tr("推理过程")}</span>
									<ChevronDownIcon size={13} />
								</summary>
								<div className="thinking-text">
									<Markdown text={block.reasoning ?? ""} />
								</div>
							</details>
						) : null}
						{block.text.length > 0 ? <Markdown text={block.text} /> : null}
						<TypingDots />
					</div>,
				);
				break;
			case "notice": {
				const notice = (
					<div className={`inline-notice notice-${block.tone}`} key={`notice-${key++}`}>
						{block.tone === "error" ? <AlertIcon size={13} /> : <ClockIcon size={13} />}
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
					</div>,
				);
				break;
			case "plan":
				// 计划卡片需要用户批准，属于交互内容，不折叠进过程摘要
				flushTools();
				rendered.push(
					<PlanCard
						key={`plan-${key++}`}
						plan={block.text}
						planning={planning}
						running={running}
						onApprove={onApprovePlan}
						onRevise={onRevisePlan}
					/>,
				);
				break;
			case "todo":
				// 仅已收尾任务卡落入对话流；未收尾列表由底部 TodoPanel 常驻展示，避免重复。
				if (block.finished) {
					flushTools();
					rendered.push(<TodoCard key={`todo-${key++}`} view={block.view} />);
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
	// 运行中但还没有任何可见输出（首 token 延迟、工具结果后的下一次生成间隙）：
	// 最后一块不是仍在执行的工具时，给出轻量的推理占位，避免界面看起来像没反应。
	const lastBlock = blocks.at(-1);
	const toolRunning = lastBlock?.kind === "tool" && lastBlock.result === undefined;
	if (runningHint && !hasLive && !toolRunning) {
		rendered.push(
			<div className="turn-hint" key="running-hint">
				<span>{tr("正在推理")}</span>
				<TypingDots />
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
			<button className="turn-trail-head" onClick={() => setOpen(!open)}>
				<span className="turn-trail-icon">
					<ListTreeIcon size={13} />
				</span>
				<span className="turn-trail-label">{label}</span>
				{expanded ? <ChevronDownIcon size={13} /> : <ChevronRightIcon size={13} />}
			</button>
			{expanded ? <div className="turn-trail-body">{children}</div> : null}
		</div>
	);
}

function ToolGroup({
	blocks,
	detail,
}: {
	readonly blocks: readonly ToolBlock[];
	readonly detail: ReturnType<typeof resolveToolDetail>;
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
	return (
		<div
			className={`tool-group ${hasRunning ? "is-running" : ""}`}
			data-detail-level={detail.showRawEvent ? "full" : undefined}
		>
			<button className={`tool-group-head ${hasError ? "has-error" : ""}`} onClick={() => setOpen(!open)}>
				<span className="tool-state">
					{hasError ? <AlertIcon size={13} className="state-done" /> : <CheckIcon size={13} className="state-done" />}
					{hasRunning ? <span className="spinner small state-running" /> : null}
				</span>
				<span>{label}</span>
				{hasError ? <span className="tool-error-count">{tr("有失败")}</span> : null}
				{open ? <ChevronDownIcon size={13} /> : <ChevronRightIcon size={13} />}
			</button>
			{open ? (
				<div className="tool-rows">
					{blocks.map((block) => (
						<ToolRow key={block.callId} block={block} detail={detail} />
					))}
				</div>
			) : null}
		</div>
	);
}

function ToolRow({
	block,
	detail: policy,
}: {
	readonly block: ToolBlock;
	readonly detail: ReturnType<typeof resolveToolDetail>;
}): JSX.Element {
	const [open, setOpen] = useState(policy.defaultOpenDetail);
	const resultRef = useRef<HTMLPreElement | null>(null);
	const status = block.result === undefined ? "running" : block.isError === true ? "error" : "ok";
	const detail = describeTool(block);
	const result = block.output ?? block.result;
	const streaming = status === "running" && result !== undefined;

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
		<div className={`tool-row status-${status}`}>
			<button className="tool-row-main" onClick={() => setOpen(!open)}>
				<span className="tool-icon">{iconForTool(block.name)}</span>
				<span className="tool-name">{block.subagent === undefined ? toolVerb(block.name) : tr("子任务")}</span>
				{policy.showSummary ? <span className="tool-detail">{detail}</span> : null}
				{policy.showRawEvent ? <span className="tool-raw-id">{block.callId}</span> : null}
				{status === "running" ? <span className="spinner small" /> : null}
				{status === "error" ? <AlertIcon size={13} className="tool-status-error" /> : null}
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
			{/* 面板常驻挂载，grid-rows 折叠过渡展开/收起；视觉样式放内层，折叠层保持零尺寸 */}
			<div className={`tool-detail-wrap ${open ? "is-open" : ""}`}>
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
					</div>
				</div>
			</div>
		</div>
	);
}

function PlanCard({
	plan,
	planning,
	running,
	onApprove,
	onRevise,
}: {
	readonly plan: string;
	readonly planning: boolean;
	readonly running: boolean;
	readonly onApprove: (plan: string) => void;
	readonly onRevise: () => void;
}): JSX.Element {
	// 计划正文通常以 Markdown `# 标题` 开头：把它提为卡片标题，正文不再重复渲染一级标题。
	const lines = plan.split("\n");
	const headingIndex = lines.findIndex((line) => line.trim().length > 0);
	const hasHeading = headingIndex >= 0 && /^#\s+/.test(lines[headingIndex] ?? "");
	const heading = hasHeading ? (lines[headingIndex] ?? "").replace(/^#\s+/, "").trim() : tr("实施计划");
	const body = hasHeading ? lines.slice(headingIndex + 1).join("\n") : plan;
	return (
		<div className="plan-card">
			<div className="plan-head">
				<SparklesIcon size={15} />
				<span className="plan-title">{heading}</span>
				{planning ? <span className="pill">{tr("计划模式")}</span> : null}
			</div>
			<Markdown text={body.trim()} />
			{planning ? (
				<div className="plan-actions">
					<button className="primary-button" disabled={running} onClick={() => onApprove(plan)}>
						{tr("批准并实施")}
					</button>
					<button className="ghost-button" onClick={onRevise}>
						{tr("继续修改")}
					</button>
				</div>
			) : null}
		</div>
	);
}

function BranchMeta(): JSX.Element {
	return <span className="branch-meta">{tr("子代理")}</span>;
}

function iconForTool(name: string): JSX.Element {
	if (name === "bash" || name === "powershell") return <TerminalIcon size={14} />;
	if (name === "read" || name === "write" || name === "edit" || name === "glob" || name === "grep") {
		return <FileIcon size={14} />;
	}
	if (name === "task") return <SparklesIcon size={14} />;
	return <FolderOpenIcon size={14} />;
}

function describeTool(block: ToolBlock): string {
	const args = asRecord(block.args);
	if (block.subagent !== undefined) return firstLine(block.subagent.task, 100);
	const path = stringField(args, "path") ?? stringField(args, "file_path");
	const command = stringField(args, "command");
	const pattern = stringField(args, "pattern");
	const task = stringField(args, "task");
	if (block.name === "plan") return tr("提交计划");
	if (command !== undefined) return firstLine(command, 120);
	if (path !== undefined) return path;
	if (pattern !== undefined) return pattern;
	if (task !== undefined) return firstLine(task, 100);
	const json = formatArgs(args).replaceAll(/\s+/g, " ");
	return firstLine(json, 100);
}

function opLabel(op: "create" | "modify" | "delete"): string {
	if (op === "create") return tr("新建");
	if (op === "delete") return tr("删除");
	return tr("修改");
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
	return value !== null && typeof value === "object" && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;
}

function stringField(record: Record<string, unknown> | undefined, key: string): string | undefined {
	const value = record?.[key];
	return typeof value === "string" && value.length > 0 ? value : undefined;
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

/** 历史图片 bytes 以 attachmentId 为键缓存，避免重复 RPC。null 表示读取失败，不再重试。 */
const attachmentDataUrlCache = new Map<string, string | null>();

/** 用户消息中的图片附件：按需从主进程读取字节并渲染缩略图。 */
function MessageImages({
	sessionId,
	images,
}: {
	readonly sessionId: string | undefined;
	readonly images: readonly UserInputImage[];
}): JSX.Element {
	const [, setTick] = useState(0);

	useEffect(() => {
		if (sessionId === undefined) return;
		let cancelled = false;
		for (const image of images) {
			if (attachmentDataUrlCache.has(image.attachmentId)) continue;
			void call(window.moros.attachmentRead(sessionId, image.attachmentId))
				.then((result) => {
					attachmentDataUrlCache.set(image.attachmentId, result.dataUrl);
				})
				.catch(() => {
					attachmentDataUrlCache.set(image.attachmentId, null);
				})
				.finally(() => {
					if (!cancelled) setTick((value) => value + 1);
				});
		}
		return () => {
			cancelled = true;
		};
	}, [sessionId, images]);

	return (
		<div className="message-images">
			{images.map((image) => {
				const dataUrl = attachmentDataUrlCache.get(image.attachmentId);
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

/** 用户消息气泡下方的操作：复制原文、回填输入框编辑；悬停气泡时显示。 */
function UserMessageActions({
	text,
	onEdit,
}: {
	readonly text: string;
	readonly onEdit?: (text: string) => void;
}): JSX.Element | null {
	const [copied, setCopied] = useState(false);
	const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

	useEffect(
		() => () => {
			if (timer.current !== undefined) clearTimeout(timer.current);
		},
		[],
	);

	if (text.length === 0) return null;

	const copy = (): void => {
		void navigator.clipboard.writeText(text).then(() => {
			setCopied(true);
			if (timer.current !== undefined) clearTimeout(timer.current);
			timer.current = setTimeout(() => setCopied(false), 2_000);
		});
	};

	return (
		<div className="user-message-actions">
			<button
				type="button"
				className="icon-button"
				aria-label={tr("复制用户消息")}
				data-tooltip={copied ? tr("已复制") : tr("复制")}
				onClick={copy}
			>
				{copied ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
			</button>
			{onEdit === undefined ? null : (
				<button
					type="button"
					className="icon-button"
					aria-label={tr("编辑用户消息")}
					data-tooltip={tr("编辑")}
					onClick={() => onEdit(text)}
				>
					<PencilIcon size={13} />
				</button>
			)}
		</div>
	);
}
