import type { EventRecord, SpecStage, UserInputImage } from "@moros/core";

import type { LiveState } from "../shared/contract.ts";
import type { SubagentProgressView } from "../store/state.tsx";
import { runErrorHeadline } from "../shared/run-error.ts";
import { displayPath } from "./format.ts";
import { todoFinished, todoFromArgs, type SubagentGroup, type SubagentMember, type TodoView } from "./task-view.ts";
import { type CollapseTiming, type CollapsedReplies, type WorkStepDetail } from "./work-steps.ts";
import { t as tr, type Translate } from "../i18n/index.tsx";

export interface ToolBlock {
	kind: "tool";
	callId: string;
	name: string;
	args: unknown;
	result?: string;
	/** 工具结果附带的图片元数据；字节按需读取。 */
	images?: readonly UserInputImage[];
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
	/** tool.call 事件 seq；用于定位当前待批准计划。 */
	readonly seq: number;
	readonly toolCallId: string;
	/** 批准后落盘的文档相对路径；未批准时缺省。 */
	readonly approvedPath?: string;
}

/** 规格阶段文档卡（来自 spec 工具调用）；与计划卡同构，阶段标注在标题里。 */
export interface SpecBlock {
	readonly kind: "spec";
	readonly stage: SpecStage;
	readonly text: string;
	/** tool.call 事件 seq；用于定位「当前阶段最后一份提交」。 */
	readonly seq: number;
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

/** 结构化提问的事件载荷；问题与答案都直接取 Core 事件，前端不另造字段。 */
type QuestionAskedPayload = Extract<EventRecord, { type: "question.asked" }>["payload"];
type QuestionAnswers = Extract<EventRecord, { type: "question.answered" }>["payload"]["answers"];

/** 已回答的提问卡：留在对话流里，逐题回看候选答案与用户选择。 */
export interface QuestionBlock {
	readonly kind: "question";
	readonly asked: QuestionAskedPayload;
	readonly answers: QuestionAnswers;
}

export type Block =
	| AssistantBlock
	| LiveBlock
	| ToolBlock
	| NoticeBlock
	| DividerBlock
	| PlanBlock
	| SpecBlock
	| TodoBlock
	| FileBlock
	| QuestionBlock;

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
export function hasReasoningText(value: string | undefined): boolean {
	return value !== undefined && value.trim().length > 0;
}

/**
 * 运行状态行文案：按「最需要解释的事」排序。
 * 等你点批准 > 压缩上下文 > 子任务 > 调工具 > 在写计划 > 在写正文 > 还在想。
 */
export function runningStatusText(flags: {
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
	const specCalls = new Set<string>();
	const todoCalls = new Set<string>();
	/** ask_user 的提问载荷按提问 id 暂存；回答事件到达后把工具行换成回答卡。 */
	const questionAsked = new Map<string, QuestionAskedPayload>();
	const answeredQuestions = new Set<string>();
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
	const replaceBlock = (oldBlock: ToolBlock, next: Block): void => {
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
				questionAsked.clear();
				answeredQuestions.clear();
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
					ensureCurrent().blocks.push({
						kind: "plan",
						text: plan,
						seq: event.seq,
						toolCallId: event.payload.toolCallId,
					});
					break;
				}
				const stage = stringField(args, "stage");
				const specText = stringField(args, "content");
				if (event.payload.tool === "spec" && isSpecStage(stage) && specText !== undefined) {
					specCalls.add(event.payload.toolCallId);
					ensureCurrent().blocks.push({ kind: "spec", stage, text: specText, seq: event.seq });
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
				if (
					answeredQuestions.has(event.payload.toolCallId) ||
					planCalls.has(event.payload.toolCallId) ||
					specCalls.has(event.payload.toolCallId) ||
					todoCalls.has(event.payload.toolCallId)
				)
					break;
				const existing = tools.get(event.payload.toolCallId);
				if (existing !== undefined) {
					const next: ToolBlock = {
						...existing,
						result: event.payload.result,
						isError: event.payload.isError,
						...(event.payload.images?.length ? { images: event.payload.images } : {}),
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
						...(event.payload.images?.length ? { images: event.payload.images } : {}),
						...(event.payload.elapsedMs === undefined ? {} : { durationMs: event.payload.elapsedMs }),
					};
					tools.set(block.callId, block);
					ensureCurrent().blocks.push(block);
				}
				break;
			}
			case "question.asked": {
				questionAsked.set(event.payload.id, event.payload);
				break;
			}
			case "plan.approved": {
				for (const turn of turns) {
					const index = turn.blocks.findIndex(
						(block) => block.kind === "plan" && block.toolCallId === event.payload.toolCallId,
					);
					if (index === -1) continue;
					const block = turn.blocks[index];
					if (block !== undefined && block.kind === "plan") {
						turn.blocks[index] = { ...block, approvedPath: event.payload.path };
					}
					break;
				}
				break;
			}
			case "question.answered": {
				// 跳过/超时仍保留工具行（与现状一致）；只有真实回答才换成对话流里的回答卡。
				if (event.payload.outcome !== "answered") break;
				const asked = questionAsked.get(event.payload.id);
				if (asked === undefined) break;
				const existing = tools.get(asked.toolCallId);
				if (existing === undefined) break;
				answeredQuestions.add(asked.toolCallId);
				tools.delete(asked.toolCallId);
				replaceBlock(existing, { kind: "question", asked, answers: event.payload.answers });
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
			case "background-task.started":
			case "background-task.finished":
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
 * 取最后一轮里的全部子代理成员（含已完成/失败），供会话信息 popover 汇总。
 * 只取最后一轮：用户发新消息后旧的子任务不再算“当前子任务”。
 */
export function latestSubagentGroup(turns: readonly TurnView[]): SubagentGroup | undefined {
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
	return members.length === 0 ? undefined : { members };
}

/**
 * 取胶囊要显示的子代理组：最后一轮里仍在运行的连续 task 块。
 * 全部收尾后成员从胶囊移除，由对话流里的 SubagentGroupView 常驻卡片接手。
 */
export function currentSubagentGroup(turns: readonly TurnView[]): SubagentGroup | undefined {
	const group = latestSubagentGroup(turns);
	if (group === undefined || group.members.every((member) => member.status !== "running")) return undefined;
	return group;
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

export function asRecord(value: unknown): Record<string, unknown> | undefined {
	return value !== null && typeof value === "object" && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;
}

export function stringField(record: Record<string, unknown> | undefined, key: string): string | undefined {
	const value = record?.[key];
	return typeof value === "string" && value.length > 0 ? value : undefined;
}

/** spec 提交的阶段字段；形状不对时按普通工具行处理，校验错误才有处可挂。 */
export function isSpecStage(value: string | undefined): value is SpecStage {
	return value === "requirements" || value === "design" || value === "tasks";
}

/** 工作步骤相关设置（来自 ui.workStepDetail；折叠时机、回复保留与代码工作视图固定为默认值）。 */
export interface WorkStepsConfig {
	readonly detailLevel: WorkStepDetail;
	readonly collapseTiming: CollapseTiming;
	readonly collapsedReplies: CollapsedReplies;
	/** 关闭后不显示本轮文件改动卡；工具行里的文件事件仍保留。 */
	readonly codeWorkspace?: boolean;
}
