import { memo, useEffect, useRef, useState, type JSX, type ReactNode } from "react";

import type { EventRecord, UserInputImage } from "@moros/core/events/schema.ts";
import type { LiveState } from "../shared/contract.ts";
import { call } from "../api/api.ts";
import type { HistoricalUserMessage } from "../utils/user-message-edit.ts";
import { displayPath, firstLine, formatDuration } from "../utils/format.ts";
import { describeToolArgs, describeToolGroup, toolVerb } from "../utils/tool-labels.ts";
import type { FeedbackRating } from "../utils/message-actions.ts";
import {
	buildSubagentGroups,
	todoFinished,
	todoFromArgs,
	type SubagentGroup,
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
	BrainIcon,
	CheckIcon,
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
import { EmptyBrand } from "./EmptyBrand.tsx";
import { Collapse, DisclosureChevron } from "./Collapse.tsx";
import { Markdown } from "./Markdown.tsx";
import { parseUserPrompt, userPromptText } from "../utils/user-prompt.ts";
import { ChipBadge } from "./editor/ChipNode.tsx";
import { MessageActions } from "./MessageActions.tsx";
import { TodoCard } from "./TodoCard.tsx";
import { SubagentGroupView } from "./SubagentGroupView.tsx";
import { TurnChangesCard } from "./TurnChangesCard.tsx";
import type { InlineNotice, RunError, SubagentProgressView } from "../store/state.tsx";
import { runErrorHeadline } from "../shared/run-error.ts";
import { t as tr, useI18n, type Translate } from "../i18n/index.tsx";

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
	/** 中止时落下的部分响应：正文保留，但不再提供点赞/点踩。 */
	readonly stopped?: boolean;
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
	/** 中止分隔线：会话空闲时提供「继续」入口（仅最后一轮有效）。 */
	readonly retry?: boolean;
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
	readonly inputSeq: number | undefined;
	readonly prompt: string;
	readonly images: number;
	/** 用户输入的图片附件元数据；字节按需通过 attachmentRead 获取。 */
	readonly imageAttachments?: readonly UserInputImage[];
	readonly blocks: readonly Block[];
	/** 本回合内是否处于上下文压缩阶段（compaction.start 到 compaction.done 之间）。 */
	readonly compacting?: boolean;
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

/**
 * 运行状态行文案：按「最需要解释的事」排序。
 * 等你点批准 > 压缩上下文 > 子任务 > 调工具 > 在写计划 > 在写正文 > 还在想。
 */
function runningStatusText(flags: {
	readonly approvalPending: boolean;
	readonly compacting: boolean;
	readonly runningSubagent: boolean;
	readonly runningTool: boolean;
	readonly planning: boolean;
	readonly hasText: boolean;
}): string {
	if (flags.approvalPending) return tr("等待批准");
	if (flags.compacting) return tr("正在压缩上下文");
	if (flags.runningSubagent) return tr("子任务执行中");
	if (flags.runningTool) return tr("正在调用工具");
	if (flags.planning) return tr("正在拟定计划");
	if (flags.hasText) return tr("正在回复");
	return tr("正在思考");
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

/** 回合时长：首末事件时间戳之差；缺一端或非法时省略。 */
function turnDuration(turn: MutableTurn): number | undefined {
	if (turn.startedTs === undefined || turn.endedTs === undefined) return undefined;
	const elapsed = Date.parse(turn.endedTs) - Date.parse(turn.startedTs);
	return Number.isFinite(elapsed) && elapsed >= 0 ? elapsed : undefined;
}

/** 只依赖事件流的稳定时间线；live 状态由 applyLiveState 叠加。 */
export function buildTimelineBase(events: readonly EventRecord[], translate: Translate = tr): readonly TurnView[] {
	const turns: MutableTurn[] = [];
	let current: MutableTurn | undefined;
	const tools = new Map<string, ToolBlock>();
	const planCalls = new Set<string>();
	const todoCalls = new Set<string>();
	/** 运行中切换模型时，分隔线延后到下一轮开头显示；连续切换只保留最后一条。 */
	let pendingModelDivider: DividerBlock | undefined;

	const ensureCurrent = (): MutableTurn => {
		if (current !== undefined) return current;
		current = {
			key: `turn-orphan-${turns.length + 1}`,
			inputSeq: undefined,
			prompt: "",
			images: 0,
			blocks: [],
		};
		turns.push(current);
		return current;
	};
	/** 同一位置覆盖：连续的分隔块合并为一条，避免堆叠。 */
	const pushDivider = (turn: MutableTurn, divider: DividerBlock): void => {
		const last = turn.blocks.at(-1);
		if (last?.kind === "divider") turn.blocks[turn.blocks.length - 1] = divider;
		else turn.blocks.push(divider);
	};
	const replaceBlock = (oldBlock: ToolBlock, next: ToolBlock): void => {
		for (const turn of turns) {
			const blockIndex = turn.blocks.findIndex((block) => block === oldBlock);
			if (blockIndex === -1) continue;
			turn.blocks[blockIndex] = next;
			return;
		}
	};

	for (const event of events) {
		// 记录回合首末时间戳；首事件即 user.input，后续事件持续刷新 endedTs
		if (event.type !== "user.input" && current !== undefined) current.endedTs = event.ts;
		switch (event.type) {
			case "user.input": {
				current = {
					key: `turn-${event.seq}`,
					inputSeq: event.seq,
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
				const turn = ensureCurrent();
				// 有了响应说明上次失败已被后续尝试覆盖，摘要不再展示。
				turn.pendingLlmError = undefined;
				const reasoning = hasReasoningText(event.payload.reasoning) ? event.payload.reasoning : undefined;
				if (event.payload.text.length > 0 || reasoning !== undefined) {
					turn.blocks.push({
						kind: "assistant",
						text: event.payload.text,
						...(reasoning === undefined ? {} : { reasoning }),
						seq: event.seq,
						ts: event.ts,
						// 中止时落下的部分响应：保留正文，但不把它当成可反馈的完整回答。
						...(event.payload.stopReason === "aborted" ? { stopped: true } : {}),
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
					replaceBlock(existing, next);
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
				const turn = ensureCurrent();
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
					turn.blocks.push(next);
				} else {
					tools.set(block.callId, next);
					replaceBlock(existing, next);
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
					replaceBlock(existing, next);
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
			case "compaction.start": {
				ensureCurrent().compacting = true;
				break;
			}
			case "compaction.done": {
				const turn = ensureCurrent();
				turn.compacting = false;
				turn.blocks.push({
					kind: "notice",
					tone: "info",
					text: translate("上下文已压缩（事件 {from}–{to}）", {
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
					text: translate("已回滚 {scope}：{files}", {
						scope: event.payload.scope === "step" ? translate("最近一步") : translate("整任务"),
						files: event.payload.files.map(displayPath).join(", ") || translate("无文件"),
					}),
				});
				break;
			}
			case "breakpoint.paused":
			case "breakpoint.resumed": {
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "info",
					text: event.type === "breakpoint.paused" ? translate("任务已暂停") : translate("任务已继续"),
				});
				break;
			}
			case "run.aborted": {
				// 分隔线始终可见，不会被「已工作 X」过程摘要收进去。
				ensureCurrent().blocks.push({
					kind: "divider",
					text: translate(
						event.payload.reason === "session"
							? "会话已关闭，生成已中断"
							: event.payload.reason === "external"
								? "生成已中断"
								: "已停止生成",
					),
					retry: true,
				});
				break;
			}
			case "limit.blocked": {
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "error",
					text: event.payload.message ?? event.payload.command ?? event.payload.kind ?? translate("请求被策略拦截"),
				});
				break;
			}
			case "error": {
				// 模型请求失败的原始错误已由输入框上方的错误条展示（含重试/切换模型入口）；
				// 对话流里只留一句可行动的摘要，且只保留最后一次尝试（重试成功或再次失败都会覆盖）。
				if (event.payload.kind === "llm") {
					ensureCurrent().pendingLlmError = translate(
						runErrorHeadline({
							message: event.payload.message,
							...(event.payload.status === undefined ? {} : { status: event.payload.status }),
							...(event.payload.errorType === undefined ? {} : { errorType: event.payload.errorType }),
						}),
					);
					break;
				}
				const label = event.payload.kind === "compaction" ? translate("上下文压缩失败") : translate("运行失败");
				ensureCurrent().blocks.push({
					kind: "notice",
					tone: "error",
					text: translate("{label}：{message}", { label, message: event.payload.message }),
				});
				break;
			}
			case "model.changed": {
				const divider: DividerBlock = {
					kind: "divider",
					text: translate("模型已从 {from} 更改为 {to}", { from: event.payload.from, to: event.payload.to }),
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

	// 运行中切换后本轮直接结束（没有下一轮 user.input）时，分隔线挂在最后一个回合上，
	// 否则事件存在但界面永远看不到这次切换。
	if (pendingModelDivider !== undefined) {
		pushDivider(turns.at(-1) ?? ensureCurrent(), pendingModelDivider);
	}

	return turns.map((turn) => {
		const durationMs = turnDuration(turn);
		const blocks = [...turn.blocks];
		// 该轮最后一次尝试失败：把摘要追加到回合末尾（同轮多次失败只留最新一条）。
		if (turn.pendingLlmError !== undefined) {
			blocks.push({ kind: "notice", tone: "error", text: turn.pendingLlmError });
		}
		return { ...turn, blocks, ...(durationMs === undefined ? {} : { durationMs }) };
	});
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
	const lastIndex = base.length - 1;
	// 实时输出只可能属于正在跑的那一轮：run 结束时 core 会清空 live.toolOutputs，历史轮次的
	// 输出一律来自事件流。因此只扫最后一轮，不必每帧遍历整条时间线。
	const lastTurn = base[lastIndex];
	if (lastTurn !== undefined) {
		let blocks: Block[] | undefined;
		for (const [blockIndex, block] of lastTurn.blocks.entries()) {
			if (block.kind !== "tool") continue;
			const output = block.result === undefined ? live.toolOutputs[block.callId] : undefined;
			const progress = block.subagent === undefined ? undefined : subagents[block.callId];
			if (output === undefined && progress === undefined) continue;
			blocks ??= [...lastTurn.blocks];
			blocks[blockIndex] = {
				...block,
				...(output === undefined ? {} : { output }),
				...(progress === undefined || block.subagent === undefined
					? {}
					: { subagent: { ...block.subagent, steps: progress.steps, totalTokens: progress.totalTokens } }),
			};
		}
		if (blocks !== undefined) changed.set(lastIndex, { ...lastTurn, blocks });
	}

	if (live.text.length > 0 || hasReasoningText(live.reasoning)) {
		const block: LiveBlock = {
			kind: "live",
			text: live.text,
			reasoning: hasReasoningText(live.reasoning) ? live.reasoning : "",
		};
		if (base.length === 0) {
			return [{ key: "turn-live", inputSeq: undefined, prompt: "", images: 0, blocks: [block] }];
		}
		const last = changed.get(lastIndex) ?? base[lastIndex]!;
		changed.set(lastIndex, { ...last, blocks: [...last.blocks, block] });
	}

	if (changed.size === 0) return base;
	return base.map((turn, index) => changed.get(index) ?? turn);
}

/**
 * 取胶囊要显示的任务列表：最后一个 todo 块，且它属于最后一轮。
 *
 * 收尾（全完成/部分完成/失败）后胶囊继续显示，与对话流任务卡并存；
 * 只有用户再发一条消息、产生新的轮次时，todo 留在旧轮，胶囊才消失。
 * 已收尾的列表同时由 TodoCard 落入对话流，二者按轮次边界区分、不冲突。
 */
export function currentTodoView(turns: readonly TurnView[]): TodoView | undefined {
	let latest: { view: TodoView; turnIndex: number } | undefined;
	for (const [turnIndex, turn] of turns.entries()) {
		for (const block of turn.blocks) {
			if (block.kind === "todo") latest = { view: block.view, turnIndex };
		}
	}
	if (latest === undefined || latest.turnIndex !== turns.length - 1) return undefined;
	return latest.view;
}

/**
 * 取胶囊要显示的子代理组：最后一轮里仍在运行的连续 task 块。
 * 全部收尾后成员从胶囊移除，由对话流里的 SubagentGroupView 常驻卡片接手。
 */
export function currentSubagentGroup(turns: readonly TurnView[]): SubagentGroup | undefined {
	const lastTurn = turns.at(-1);
	if (lastTurn === undefined) return undefined;
	const members: SubagentMember[] = [];
	for (const block of lastTurn.blocks) {
		if (block.kind !== "tool" || block.subagent === undefined) continue;
		members.push({
			callId: block.callId,
			task: block.subagent.task,
			status: block.subagent.status,
			...(block.subagent.steps === undefined ? {} : { steps: block.subagent.steps }),
			...(block.subagent.totalTokens === undefined ? {} : { totalTokens: block.subagent.totalTokens }),
			...(block.durationMs === undefined ? {} : { durationMs: block.durationMs }),
		});
	}
	if (members.length === 0 || members.every((member) => member.status !== "running")) return undefined;
	return { members };
}

interface MutableTurn {
	readonly key: string;
	readonly inputSeq: number | undefined;
	readonly prompt: string;
	readonly images: number;
	readonly imageAttachments?: readonly UserInputImage[];
	readonly blocks: Block[];
	compacting?: boolean;
	/**
	 * 最近一次 LLM 失败摘要：只保留最后一次尝试——重试成功后清空，
	 * 多次失败覆盖为一条，避免同一轮堆出多条红色提示。
	 */
	pendingLlmError?: string | undefined;
	/** 事件时间戳字符串，末事件减首事件得到回合时长。 */
	startedTs?: string;
	endedTs?: string;
	durationMs?: number;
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
	readonly planning: boolean;
	readonly running: boolean;
	/** 当前会话是否有待处理的审批卡：运行状态行据此显示「等待批准」而不是「正在调用工具」。 */
	readonly approvalPending?: boolean;
	/** 工作步骤展示与折叠设置；缺省时按默认值渲染。 */
	readonly workSteps?: WorkStepsConfig;
	/** 每条消息的当前反馈（按 llm.response 的 seq 索引）。 */
	readonly feedbacks?: Readonly<Record<number, FeedbackRating>>;
	readonly onFeedback?: (seq: number, rating: "up" | "down" | "none") => void;
	/** 当前项目根，用于拼接文件完整路径的悬停提示。 */
	readonly projectRoot?: string;
	readonly onApprovePlan: (plan: string) => void;
	readonly onRevisePlan: () => void;
	/** 将历史输入回填到底部 Composer。 */
	readonly onEditUserMessage?: ((input: HistoricalUserMessage) => void) | undefined;
	/** 当前是否允许编辑历史输入（会话空闲且无排队消息）；false 时不显示编辑入口。 */
	readonly canEditUserMessage?: boolean;
	/** 会话级提示（警告/无按钮错误），与消息条同源，在对话流末尾留一行摘要。 */
	readonly notices?: readonly InlineNotice[];
	/** 运行错误条；仅非 LLM 来源在流内补摘要（LLM 失败已有 error 事件摘要）。 */
	readonly runError?: RunError | undefined;
	/** 被停止回合的「继续」入口：由宿主恢复上下文重发请求，不追加新输入。 */
	readonly onRetry?: () => void;
}

/** 工作步骤设置的默认值，与 core 的 ConfigSchema.ui 默认值一致。 */
const DEFAULT_WORK_STEPS: WorkStepsConfig = {
	detailLevel: "standard",
	collapseTiming: "afterAnswer",
	collapsedReplies: "all",
};

interface TurnProps {
	readonly turn: TurnView;
	readonly sessionId: string | undefined;
	/** 是否最后一个且会话运行中：过程平铺、状态行只在这一轮显示。 */
	readonly active: boolean;
	/** 是否最后一个回合：中止分隔线的「继续」入口只在最后一轮有效。 */
	readonly last: boolean;
	readonly running: boolean;
	readonly planning: boolean;
	readonly approvalPending: boolean;
	readonly workSteps: WorkStepsConfig;
	readonly feedbacks: Readonly<Record<number, FeedbackRating>>;
	readonly projectRoot: string | undefined;
	readonly onFeedback: ((seq: number, rating: "up" | "down" | "none") => void) | undefined;
	readonly onApprovePlan: (plan: string) => void;
	readonly onRevisePlan: () => void;
	readonly onEditUserMessage: ((input: HistoricalUserMessage) => void) | undefined;
	readonly canEditUserMessage: boolean;
	readonly onRetry?: () => void;
}

/**
 * 单个回合。memo 让已完成回合在流式增量、输入框编辑和滚动状态变化时跳过重渲染，
 * 长会话下只有变化中的最后一轮需要重新构建 BlockList。
 *
 * 内部订阅一次语言 context：`tr` 是模块级函数，memo 会挡住父级重渲染，
 * 语言切换必须由 context 直接触发本组件重渲染才能更新文案。
 */
const Turn = memo(function Turn({
	turn,
	sessionId,
	active,
	last,
	running,
	planning,
	approvalPending,
	workSteps,
	feedbacks,
	projectRoot,
	onFeedback,
	onApprovePlan,
	onRevisePlan,
	onEditUserMessage,
	canEditUserMessage,
	onRetry,
}: TurnProps): JSX.Element {
	useI18n();
	return (
		<div className={`turn${turn.blocks.length === 0 ? " is-unanswered" : ""}`} id={turn.key}>
			{turn.prompt.length > 0 || turn.images > 0 ? (
				<UserMessage turn={turn} sessionId={sessionId} onEdit={onEditUserMessage} canEdit={canEditUserMessage} />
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
					isActive={active}
					runningHint={active}
					last={last}
					onRetry={onRetry}
					compacting={turn.compacting === true}
					approvalPending={approvalPending}
					onApprovePlan={onApprovePlan}
					onRevisePlan={onRevisePlan}
				/>
			</div>
		</div>
	);
});

export function Transcript({
	turns,
	sessionId,
	planning,
	running,
	approvalPending = false,
	workSteps = DEFAULT_WORK_STEPS,
	feedbacks = {},
	onFeedback,
	projectRoot,
	onApprovePlan,
	onRevisePlan,
	onEditUserMessage,
	canEditUserMessage = true,
	notices = [],
	runError,
	onRetry,
}: TranscriptProps): JSX.Element {
	// 消息条的提示在对话流末尾也留一行：消息条会随会话切换/重启消失，流程里保留摘要。
	const flowNotices: readonly InlineNotice[] = [
		...notices,
		...(runError === undefined || runError.source !== "run" ? [] : [{ tone: "error" as const, text: runError.text }]),
	];
	if (turns.length === 0) {
		return (
			<div className="chat-empty">
				<EmptyBrand />
			</div>
		);
	}
	// 最后一轮还没有助手内容时，用户消息下方的悬停操作按钮会落进底部渐隐区：
	// 补一段尾部留白，让按钮完整显示在渐隐上方。
	const tailSpacer = turns.at(-1)?.blocks.length === 0;
	return (
		<>
			<div className="turns">
				{turns.map((turn, index) => {
					const active = running && index === turns.length - 1;
					return (
						<Turn
							key={turn.key}
							turn={turn}
							sessionId={sessionId}
							active={active}
							last={index === turns.length - 1}
							running={running}
							planning={planning}
							// 审批状态只影响活跃回合的运行状态行；否则审批卡出现会让所有历史回合重渲染。
							approvalPending={active && approvalPending}
							workSteps={workSteps}
							feedbacks={feedbacks}
							projectRoot={projectRoot}
							onFeedback={onFeedback}
							onApprovePlan={onApprovePlan}
							onRevisePlan={onRevisePlan}
							onEditUserMessage={onEditUserMessage}
							canEditUserMessage={canEditUserMessage}
							onRetry={onRetry}
						/>
					);
				})}
				{flowNotices.length === 0 ? null : (
					<div className="chat-notices">
						{flowNotices.map((notice, index) => (
							<div className={`inline-notice notice-${notice.tone}`} key={`chat-notice-${index}`}>
								{notice.tone === "error" ? <CircleAlertIcon size={13} /> : <ClockIcon size={13} />}
								<span>{notice.text}</span>
							</div>
						))}
					</div>
				)}
			</div>
			{tailSpacer ? <div className="transcript-tail-spacer" aria-hidden="true" /> : null}
		</>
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
	last = false,
	onRetry,
	compacting = false,
	approvalPending = false,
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
	/** 仅最后一个回合显示：运行中且在等产出时给出「正在思考」等状态行。 */
	readonly runningHint?: boolean;
	/** 是否最后一个回合：中止分隔线的「继续」入口只在最后一轮有效。 */
	readonly last?: boolean;
	/** 被停止回合的「继续」入口：由宿主恢复上下文重发请求。 */
	readonly onRetry?: () => void;
	/** 本回合处于上下文压缩阶段。 */
	readonly compacting?: boolean;
	/** 当前会话有待处理的审批卡。 */
	readonly approvalPending?: boolean;
	readonly onApprovePlan: (plan: string) => void;
	readonly onRevisePlan: () => void;
}): JSX.Element {
	const rendered: JSX.Element[] = [];
	/** 最终答案之前的过程（含中间正文、推理、工具、文件）压进摘要。 */
	const trail: JSX.Element[] = [];
	let toolBuffer: ToolBlock[] = [];
	let key = 0;
	const hasRunningTool = blocks.some((block) => block.kind === "tool" && block.result === undefined);
	// 运行中的工具是子任务时单独措辞，避免把「等子代理」说成「调工具」
	const runningSubagent = blocks.some(
		(block) => block.kind === "tool" && block.result === undefined && block.subagent !== undefined,
	);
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
			trail.push(<ToolGroup key={`tools-${key++}`} blocks={regular} detail={toolDetail} />);
		}
		toolBuffer = [];
	};

	const pushTrail = (element: JSX.Element): void => {
		flushTools();
		trail.push(element);
	};

	/** 最终答案下方的操作栏；正文为空白或已中止的部分回答不渲染。 */
	const renderAnswerActions = (
		text: string,
		seq: number | undefined,
		ts: string | undefined,
		stopped: boolean,
	): JSX.Element | null => {
		if (stopped || text.trim().length === 0) return null;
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
	const renderTurnFooter = (
		text: string,
		seq: number | undefined,
		ts: string | undefined,
		stopped: boolean,
	): JSX.Element | null => {
		const turnFiles = blocks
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
	// 运行中的状态行：文案跟着当前阶段走，三点只作为「还在进行」的尾巴，
	// 避免只剩三个点让人猜在干什么（等批准 / 压缩 / 调工具 / 规划 / 回复 / 思考）。
	if (runningHint) {
		const statusText = runningStatusText({
			approvalPending,
			compacting,
			runningSubagent,
			runningTool: hasRunningTool,
			planning,
			hasText: liveHasText,
		});
		rendered.push(
			<div className="turn-hint" key="running-hint">
				<span>{statusText}</span>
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
	// 单次调用没有聚合价值：直接渲染工具行，省掉「动词 1」组头和一次展开。
	if (blocks.length === 1 && blocks[0] !== undefined) {
		return (
			<div className="tool-group" data-detail-level={detail.showRawEvent ? "full" : undefined}>
				<ToolRow block={blocks[0]} detail={detail} />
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
						<ToolRow key={block.callId} block={block} detail={detail} />
					))}
				</div>
			</Collapse>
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
						</div>
					</div>
				) : null}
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
		<div className="decision-card plan-card">
			<div className="card-head">
				<div className="card-title">{heading}</div>
				<button className="card-close" aria-label={tr("拒绝计划")} onClick={onRevise}>
					<XIcon size={14} />
				</button>
			</div>
			<div className="card-body">
				<div className="plan-steps">
					<Markdown text={body.trim()} />
				</div>
				{planning ? (
					<div className="plan-verify">
						<CircleCheckIcon size={14} />
						<span>{tr("批准后按此计划执行；步骤可在对话中继续修改。")}</span>
					</div>
				) : null}
				{planning ? (
					<>
						<button className="opt-row is-selected" disabled={running} onClick={() => onApprove(plan)}>
							<span className="opt-num">1.</span>
							<span className="opt-label">{tr("批准并实施")}</span>
							<span className="opt-desc" title={tr("按此计划开始执行")}>
								{tr("按此计划开始执行")}
							</span>
						</button>
						<button className="opt-row" onClick={onRevise}>
							<span className="opt-num">2.</span>
							<span className="opt-label">{tr("继续修改计划")}</span>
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

function BranchMeta(): JSX.Element {
	return <span className="branch-meta">{tr("子代理")}</span>;
}

/** 工具名 -> 语义图标；未知工具（含 MCP）用拼图表示「扩展能力」。 */
function iconForTool(name: string): JSX.Element {
	if (name === "bash" || name === "powershell") return <TerminalIcon size={14} />;
	if (name === "read" || name === "write" || name === "edit") return <FileIcon size={14} />;
	if (name === "glob" || name === "grep") return <SearchIcon size={14} />;
	if (name === "ask_user") return <CircleQuestionIcon size={14} />;
	if (name === "plan" || name === "todo") return <ListChecksIcon size={14} />;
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

function UserMessage({
	turn,
	sessionId,
	onEdit,
	canEdit,
}: {
	readonly turn: TurnView;
	readonly sessionId: string | undefined;
	readonly onEdit: TranscriptProps["onEditUserMessage"];
	/** 会话空闲时才显示编辑入口；运行中点击也发不出去。 */
	readonly canEdit: boolean;
}): JSX.Element {
	const inputSeq = turn.inputSeq;
	// 正文里可能带 <conversation_quote> 协议块：展示时还原成引用块 + 用户原文
	const prompt = parseUserPrompt(turn.prompt);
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
				{prompt.text}
			</div>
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
