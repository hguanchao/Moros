import { randomUUID } from "node:crypto";

import { EventStore } from "../session/event-store.ts";
import type { LlmClient } from "../llm/client.ts";
import { ProviderError } from "../llm/retry.ts";
import type { CanonicalMessage, ModelRequest, ModelResponse } from "../llm/types.ts";
import type { UserInputImage } from "../events/schema.ts";
import type { SessionImageInput } from "../session/image-file.ts";
import type { ContextCompactor } from "../compaction/compactor.ts";
import { applyImageBudget } from "./image-budget.ts";
import { createUserMessage, replayMessages, type ToolInvocation } from "./message-replay.ts";

export type { ToolInvocation } from "./message-replay.ts";

/** 中止原因归一：用户停止、会话关闭与其他外部中止分开，界面据此选择提示文案。 */
function abortReason(reason: unknown): "user" | "session" | "external" {
	if (reason === "user") return "user";
	if (reason === "session") return "session";
	return "external";
}

export interface ToolOutcome {
	readonly content: string;
	readonly isError?: boolean;
	readonly paused?: boolean;
	/** 工具图片已由管线落盘，这里只带元数据。 */
	readonly images?: readonly UserInputImage[];
}

export interface ToolExecutor {
	execute(invocation: ToolInvocation, options: { corr: string; signal?: AbortSignal }): Promise<ToolOutcome>;
	/** 可选并发声明；未提供时视为独占。 */
	isConcurrencySafe?(invocation: ToolInvocation): boolean;
}

export interface LoopOptions {
	readonly llm: LlmClient;
	readonly request: Omit<ModelRequest, "messages">;
	readonly tools: ToolExecutor;
	readonly events: EventStore;
	readonly systemMessage?: string;
	readonly compactor?: ContextCompactor;
	readonly contextWindow: number;
	readonly maxTurns: number;
	/** 当前策略是否允许用户主动暂停和继续。 */
	readonly breakpoint?: boolean;
	/** 接收主模型请求的流式文本增量；不落盘，仅用于 UI 实时显示。 */
	readonly onText?: (text: string) => void;
	/** 接收推理模型的推理增量；不落盘，仅用于 UI 实时显示。 */
	readonly onReasoning?: (text: string) => void;
	/** 流因空闲超时或提前结束而重试时回调，用于清空 UI 中的未完成增量。 */
	readonly onRetry?: () => void;
	readonly maxConsecutiveFailures?: number;
	/** 单个模型步骤中最多并发的安全工具调用数；默认 4。 */
	readonly maxParallelToolCalls?: number;
	readonly now?: () => number;
	readonly createId?: () => string;
	/** 将待注入输入中的预处理图片写入会话附件目录。 */
	readonly storeImages?: (images: readonly SessionImageInput[]) => Promise<readonly UserInputImage[]>;
	/** 根据事件附件元数据读取 Base64 图片数据。 */
	readonly loadImage?: (image: UserInputImage) => Promise<string>;
	/** 本次运行的初始 user.input 已落盘；不包含运行中注入的输入。 */
	readonly onInputCommitted?: () => void;
	/** 输入已作为 user.input 事件加入当前运行上下文。 */
	readonly onInputConsumed?: (id: string) => void;
	/** 未完成任务列表长时间未更新时，注入提醒促使模型同步 todo；缺省关闭。 */
	readonly todoReminder?: TodoReminderOptions;
}

/** todo 停滞提醒配置。 */
export interface TodoReminderOptions {
	/** 距上次 todo 更新多少次模型响应后触发提醒。 */
	readonly intervalSteps: number;
	/** 提醒里最多带多少字符的清单摘要。 */
	readonly maxChars?: number;
}

/** 未完成任务摘要条目。 */
interface OpenTodo {
	readonly content: string;
	readonly status: string;
}

export interface AgentLoopInput {
	readonly id: string;
	readonly text: string;
	readonly images: readonly SessionImageInput[];
}

export interface LoopResult {
	readonly messages: readonly CanonicalMessage[];
	readonly turns: number;
	readonly paused: boolean;
	/** 模型请求最终失败时的原因；中止、暂停与正常结束不设置。 */
	readonly error?: string;
	/** 模型请求失败的结构化信息：上游状态码与错误类型，供界面选择文案与详情展示。 */
	readonly errorInfo?: {
		readonly message: string;
		readonly status?: number;
		readonly errorType?: string;
	};
}

/**
 * 一次会话的模型与工具执行循环；从事件流重建上下文，工具只经注入的 Harness 执行器。
 */
export class AgentLoop {
	readonly #options: LoopOptions;
	#paused = false;
	#pauseGate: Promise<void> | undefined;
	#resumePause: (() => void) | undefined;
	#abort = new AbortController();
	#running: Promise<LoopResult> | undefined;
	#messages: CanonicalMessage[] = [];
	#messageSeqs: number[] = [];
	#pendingCalls: Array<{ corr: string; invocation: ToolInvocation }> = [];
	#consecutiveFailures = 0;
	#turns = 0;
	/** 本次 run() 的模型请求步数；maxTurns 只限制单回合，不累计历史。 */
	#runTurns = 0;
	#inputInbox: AgentLoopInput[] = [];
	#acceptingInputs = false;
	#requestInFlight = false;
	#requestStarting = false;
	/** 最近一次 todo 调用里未完成的条目；空表示无未完成任务。 */
	#openTodos: readonly OpenTodo[] = [];
	/** 自上次 todo 更新以来的模型响应次数。 */
	#stepsSinceTodo = 0;
	/** 当前 todo 提醒（系统提示）：不进 #messages，避免伪装成用户消息；重复触发只覆盖旧提醒。 */
	#todoReminder = "";
	readonly #taskNotices = new Map<string, string>();
	#noticeSeq = 0;

	constructor(options: LoopOptions) {
		this.#options = options;
	}

	/** 请求在当前模型或工具步骤完成后暂停；策略关闭断点时返回 false。 */
	pause(): boolean {
		if (this.#options.breakpoint === false) return false;
		this.#paused = true;
		this.#pauseGate ??= new Promise<void>((resolve) => {
			this.#resumePause = resolve;
		});
		return true;
	}

	/** 恢复已暂停的 Loop；首次运行之前调用会在之后的检查点生效。 */
	resume(): boolean {
		if (this.#options.breakpoint === false) return false;
		this.#paused = false;
		this.#resumePause?.();
		this.#resumePause = undefined;
		this.#pauseGate = undefined;
		return true;
	}

	/** 中止当前模型请求、审批等待或工具调用。 */
	abort(reason?: unknown): void {
		this.#abort.abort(reason);
		this.#resumePause?.();
		this.#resumePause = undefined;
		this.#pauseGate = undefined;
	}

	/** 将输入排入当前运行；当前请求不变，消息在下次模型请求前写入上下文。 */
	enqueueInput(input: AgentLoopInput): boolean {
		if (!this.#acceptingInputs || this.#requestStarting || this.#abort.signal.aborted) return false;
		if (this.#options.maxTurns > 0 && this.#runTurns + Number(this.#requestInFlight) >= this.#options.maxTurns) {
			return false;
		}
		this.#inputInbox.push(input);
		return true;
	}

	/**
	 * 追加用户输入并运行至助手停止、达到限制或暂停。
	 * @param text 用户输入文本。
	 * @param images 已持久化的图片附件元数据，数据由注入读取器加载。
	 * @param replacesInputSeq 可选的当前用户输入 seq；替换时只恢复它之前的对话。
	 * @returns 当前会话恢复出的完整规范消息及运行状态。
	 */
	run(text: string, images: readonly UserInputImage[] = [], replacesInputSeq?: number): Promise<LoopResult> {
		if (this.#running) return Promise.reject(new Error("Agent loop is already running"));
		this.#abort = new AbortController();
		this.#runTurns = 0;
		this.#inputInbox = [];
		this.#acceptingInputs = true;
		this.#requestInFlight = false;
		this.#requestStarting = false;
		this.#stepsSinceTodo = 0;
		this.#todoReminder = "";
		this.#running = this.#run(text, images, replacesInputSeq).finally(() => {
			this.#acceptingInputs = false;
			this.#requestInFlight = false;
			this.#requestStarting = false;
			this.#inputInbox = [];
			this.#running = undefined;
		});
		return this.#running;
	}

	async #run(text: string, images: readonly UserInputImage[], replacesInputSeq?: number): Promise<LoopResult> {
		const { events } = this.#options;
		if (replacesInputSeq !== undefined) {
			this.#abort.signal.throwIfAborted();
			if (!text && images.length === 0) throw new Error("Replacement input must include text or images");
		}
		await this.#restoreContext(replacesInputSeq);
		/**
		 * 当前请求已流出的正文/推理。中止时落成一条 stopReason=aborted 的 llm.response，
		 * 保留用户已经看到的部分回答；请求正常落盘后清空，避免中止时重复记录。
		 */
		let streamed: { text: string; reasoning: string } | undefined;
		/** 最近一次请求的 corr，供中止时的部分响应关联到同一次请求。 */
		let lastCorr: string | undefined;
		/**
		 * 中止收尾：先落部分响应（如果有），再落 run.aborted。
		 * 模型请求中、工具执行中、回合开始前的所有中止路径都复用它，避免漏记。
		 */
		const recordAbort = async (): Promise<void> => {
			if (streamed !== undefined && (streamed.text.length > 0 || streamed.reasoning.length > 0)) {
				await events
					.append({
						type: "llm.response",
						...(lastCorr === undefined ? {} : { corr: lastCorr }),
						payload: {
							text: streamed.text,
							...(streamed.reasoning.length > 0 ? { reasoning: streamed.reasoning } : {}),
							toolCalls: [],
							usage: { inputTokens: 0, outputTokens: 0 },
							stopReason: "aborted",
						},
					})
					.catch(() => undefined);
			}
			await events
				.append({ type: "run.aborted", payload: { reason: abortReason(this.#abort.signal.reason) } })
				.catch(() => undefined);
		};
		if (text || images.length > 0) {
			// 普通新回合先补齐历史上未执行的 toolCalls；替换只恢复目标之前已结清的对话。
			if (replacesInputSeq === undefined) await this.#settlePendingCalls("Tool call was cancelled before execution.");
			const userMessage = await createUserMessage(text, images, this.#options.loadImage);
			if (replacesInputSeq !== undefined) this.#abort.signal.throwIfAborted();
			const userEvent = await events.append({
				type: "user.input",
				payload: {
					text,
					...(images.length > 0 ? { images: [...images] } : {}),
					...(replacesInputSeq === undefined ? {} : { replacesInputSeq }),
				},
			});
			this.#messages.push(userMessage);
			this.#messageSeqs.push(userEvent.seq);
			this.#options.onInputCommitted?.();
		}

		while (!this.#abort.signal.aborted) {
			await this.#checkpoint();
			if (this.#abort.signal.aborted) break;
			if (this.#options.maxTurns > 0 && this.#runTurns >= this.#options.maxTurns) {
				await this.#settlePendingCalls("Tool call was cancelled: turn limit reached.");
				await events.append({ type: "breakpoint.paused", payload: { reason: "turn-limit" } });
				return { messages: this.#messages, turns: this.#turns, paused: true };
			}

			if (this.#pendingCalls.length > 0) {
				const toolResult = await this.#executePendingTools();
				if (toolResult.paused || this.#abort.signal.aborted) {
					await this.#settlePendingCalls("Tool call was cancelled.");
					if (this.#abort.signal.aborted) await recordAbort();
					return { messages: this.#messages, turns: this.#turns, paused: true };
				}
				continue;
			}

			await this.#appendInbox();
			if (this.#abort.signal.aborted) break;

			// 图片按「最近优先」裁剪后再发请求：常驻消息与请求体都只保留预算内的 Base64，
			// 旧图替换为文本占位。数组长度与顺序不变，#messageSeqs 的对应关系不受影响。
			this.#messages = applyImageBudget(this.#messages);
			if (this.#options.compactor) {
				const compacted = await this.#options.compactor.compact(
					this.#messages,
					this.#options.contextWindow,
					this.#abort.signal,
					this.#messageSeqs,
				);
				// 压缩结果必须回写：否则下一轮仍按完整历史判断阈值，每回合重复摘要。
				if (compacted.compacted) {
					this.#messages = compacted.messages;
					if (compacted.seqs !== undefined) this.#messageSeqs = compacted.seqs;
				}
			}
			if (this.#inputInbox.length > 0) continue;
			await this.#maybeInjectTodoReminder();
			const noticeBatch = await this.#pendingTaskNotices();
			const noticeSystem = noticeBatch
				.map(([id, text]) => `<system-reminder data-id="${id}">\n${text}\n</system-reminder>`)
				.join("\n");
			const system = [this.#options.systemMessage, noticeSystem, this.#todoReminder]
				.filter((text) => text !== undefined && text.length > 0)
				.join("\n\n");
			const inputMessages =
				system.length > 0 ? [{ role: "system" as const, content: system }, ...this.#messages] : this.#messages;
			const corr = (this.#options.createId ?? randomUUID)();
			lastCorr = corr;
			const request = { ...this.#options.request, messages: inputMessages };
			streamed = { text: "", reasoning: "" };
			const currentStream = streamed;
			this.#requestInFlight = true;
			this.#requestStarting = true;
			try {
				await events.append({
					type: "llm.request",
					corr,
					payload: {
						endpoint: request.api,
						model: request.model,
						// 路由与档位随真实请求落流（DeepSeek Harness 语义）：会话重开时据此恢复选择
						provider: request.provider,
						...(request.reasoningEffort === undefined ? {} : { reasoningEffort: request.reasoningEffort }),
						messageCount: inputMessages.length,
					},
				});
			} finally {
				this.#requestStarting = false;
			}

			let response: ModelResponse;
			try {
				response = await this.#options.llm.complete(request, {
					signal: this.#abort.signal,
					onText: (delta) => {
						currentStream.text += delta;
						this.#options.onText?.(delta);
					},
					onReasoning: (delta) => {
						currentStream.reasoning += delta;
						this.#options.onReasoning?.(delta);
					},
					// 流中断重试会从头重放：已累积的部分内容作废，界面同步清空。
					onRetry: () => {
						currentStream.text = "";
						currentStream.reasoning = "";
						this.#options.onRetry?.();
					},
				});
			} catch (error) {
				this.#requestInFlight = false;
				if (this.#abort.signal.aborted) break;
				const message = error instanceof Error ? error.message : "Unknown LLM error";
				const status = error instanceof ProviderError ? error.status : undefined;
				const errorType = error instanceof ProviderError ? error.errorType : undefined;
				await events.append({
					type: "error",
					corr,
					payload: {
						kind: "llm",
						message,
						recoverable: true,
						...(status === undefined ? {} : { status }),
						...(errorType === undefined ? {} : { errorType }),
					},
				});
				return {
					messages: this.#messages,
					turns: this.#turns,
					paused: false,
					error: message,
					errorInfo: {
						message,
						...(status === undefined ? {} : { status }),
						...(errorType === undefined ? {} : { errorType }),
					},
				};
			}

			this.#requestInFlight = false;
			this.#turns += 1;
			this.#runTurns += 1;
			await this.#recordResponse(response, corr, response.stopReason === "error" ? [] : noticeBatch.map(([id]) => id));
			// 请求已经完整落盘，之后的中止（如工具执行中）不应再补一份部分响应。
			streamed = undefined;
			this.#stepsSinceTodo += 1;
			if (response.toolCalls.length === 0) {
				if (this.#inputInbox.length > 0) continue;
				this.#acceptingInputs = false;
				break;
			}
			this.#pendingCalls = response.toolCalls.map((call) => ({
				corr,
				invocation: { id: call.id, name: call.name, arguments: call.arguments },
			}));
		}
		if (this.#abort.signal.aborted) {
			await this.#settlePendingCalls("Tool call was cancelled.");
			await recordAbort();
		}
		return { messages: this.#messages, turns: this.#turns, paused: this.#paused };
	}

	/**
	 * 未完成任务列表长时间未更新时，注入一条 model-visible 提醒。
	 * 与 dsh 的 stale-list reminder 同思路：只提醒同步 todo，不强制模型照做；
	 * 提醒不落事件流，只进入本次模型上下文。
	 */
	async #maybeInjectTodoReminder(): Promise<void> {
		const config = this.#options.todoReminder;
		if (config === undefined || config.intervalSteps <= 0) return;
		if (this.#stepsSinceTodo < config.intervalSteps) return;
		if (this.#openTodos.length === 0) return;
		// 触发后重新计数，保留 openTodos 供下次继续提醒。
		this.#stepsSinceTodo = 0;
		const maxChars = config.maxChars ?? 4_096;
		let list = this.#openTodos.map((todo) => `- [${todo.status}] ${todo.content}`).join("\n");
		if (list.length > maxChars) list = `${list.slice(0, maxChars)}…`;
		const reminder =
			"<system-reminder>\n" +
			"An open task list has remained unchanged while work continued. Reconcile it with actual progress: " +
			"call the todo tool with the full list — mark finished work `completed`, current work `in_progress`, " +
			"later work `pending`. If tracking is no longer useful, clear it with an empty list. " +
			"Keep this reminder out of your reply to the user.\n\n" +
			`Current task list:\n${list}\n` +
			"</system-reminder>";
		// 走系统提示通道，不伪装成用户消息，也不占事件 seq 位。
		// 各协议适配器都会把 system 消息提到请求顶层，避免打断 user/tool 的成对结构。
		this.#todoReminder = reminder;
	}

	async #appendInbox(): Promise<void> {
		while (this.#inputInbox.length > 0) {
			// 停止后不再提交待注入输入：它们留在 inbox 外，由宿主恢复回队列。
			if (this.#abort.signal.aborted) return;
			const input = this.#inputInbox[0];
			if (input === undefined) return;
			const images = input.images.length === 0 ? [] : await this.#options.storeImages?.(input.images);
			if (images === undefined) throw new Error("Image storage is not configured");
			const message = await createUserMessage(input.text, images, this.#options.loadImage);
			const event = await this.#options.events.append({
				type: "user.input",
				payload: { text: input.text, ...(images.length === 0 ? {} : { images: [...images] }) },
			});
			this.#messages.push(message);
			this.#messageSeqs.push(event.seq);
			this.#inputInbox.shift();
			this.#options.onInputConsumed?.(input.id);
		}
	}

	/**
	 * 为尚未执行的工具调用补一条取消结果。
	 *
	 * 模型响应里的 toolCalls 必须与 tool 消息成对出现；中止或触顶后直接丢弃会让
	 * 下一次重放发出悬空 tool_use，Anthropic 与 Chat Completions 都会返回 400。
	 */
	async #settlePendingCalls(reason: string): Promise<void> {
		if (this.#pendingCalls.length === 0) return;
		const pending = this.#pendingCalls;
		this.#pendingCalls = [];
		for (const { corr, invocation } of pending) {
			await this.#recordToolResult(corr, invocation, { content: reason, isError: true });
		}
	}

	async #recordToolResult(corr: string, invocation: ToolInvocation, outcome: ToolOutcome, seq?: number): Promise<void> {
		// Harness 通常已落盘，只有取消或执行器未写入结果时才补齐配对事件。
		if (seq === undefined) {
			const event = await this.#options.events.append({
				type: "tool.result",
				corr,
				payload: {
					tool: invocation.name,
					result: outcome.content,
					isError: outcome.isError ?? false,
					elapsedMs: 0,
					toolCallId: invocation.id,
				},
			});
			seq = event.seq;
		}
		const toolMessage: CanonicalMessage = {
			role: "tool",
			toolCallId: invocation.id,
			content: outcome.content,
			...(outcome.isError ? { isError: true } : {}),
		};
		const appendImages = async (): Promise<void> => {
			if (!outcome.images?.length) return;
			this.#messages.push(
				await createUserMessage(
					`Tool ${invocation.name} returned ${outcome.images.length} image(s).`,
					outcome.images,
					this.#options.loadImage,
				),
			);
			this.#messageSeqs.push(seq);
		};
		for (let index = this.#messages.length - 1; index >= 0; index -= 1) {
			const assistant = this.#messages[index];
			if (assistant?.role !== "assistant" || !assistant.toolCalls?.some((call) => call.id === invocation.id)) continue;
			const callOrder = new Map(assistant.toolCalls.map((call, order) => [call.id, order]));
			const order = callOrder.get(invocation.id)!;
			let insertAt = index + 1;
			while (insertAt < this.#messages.length) {
				const next = this.#messages[insertAt];
				if (next?.role !== "tool" || (callOrder.get(next.toolCallId) ?? Number.MAX_SAFE_INTEGER) > order) break;
				insertAt += 1;
			}
			this.#messages.splice(insertAt, 0, toolMessage);
			this.#messageSeqs.splice(insertAt, 0, seq);
			await appendImages();
			return;
		}
		this.#messages.push(toolMessage);
		this.#messageSeqs.push(seq);
		await appendImages();
	}

	async #executePendingTools(): Promise<{ paused: boolean }> {
		const { tools, events, maxConsecutiveFailures = 5, maxParallelToolCalls = 4 } = this.#options;
		const { signal } = this.#abort;
		const width = Math.max(1, maxParallelToolCalls);

		while (this.#pendingCalls.length > 0) {
			await this.#checkpoint();
			if (signal.aborted) return { paused: true };
			const batch = [this.#pendingCalls.shift()!];
			if (this.#isSafe(batch[0]!)) {
				while (batch.length < width && this.#pendingCalls.length > 0 && this.#isSafe(this.#pendingCalls[0]!)) {
					batch.push(this.#pendingCalls.shift()!);
				}
			}
			const seqs = new Map<string, number>();
			const unsubscribe = events.subscribe((event) => {
				if (event.type === "tool.result" && event.corr === batch[0]!.corr) {
					seqs.set(event.payload.toolCallId, event.seq);
				}
			});
			const outcomes = await Promise.all(
				batch.map(async ({ invocation, corr }): Promise<ToolOutcome> => {
					if (signal.aborted) return { content: "Tool call was cancelled.", isError: true };
					try {
						return await tools.execute(invocation, { corr, signal });
					} catch (error) {
						return { content: error instanceof Error ? error.message : "Tool execution failed", isError: true };
					}
				}),
			).finally(unsubscribe);

			let circuitBreak = false;
			for (const [index, { invocation, corr }] of batch.entries()) {
				const outcome = outcomes[index]!;
				await this.#recordToolResult(corr, invocation, outcome, seqs.get(invocation.id));
				this.#consecutiveFailures = outcome.isError ? this.#consecutiveFailures + 1 : 0;
				circuitBreak ||= this.#consecutiveFailures >= maxConsecutiveFailures;
				if (!outcome.isError && invocation.name === "todo") {
					this.#openTodos = parseOpenTodos(invocation.arguments);
					this.#stepsSinceTodo = 0;
					this.#todoReminder = "";
				}
			}
			if (signal.aborted || outcomes.some((outcome) => outcome.paused)) return { paused: true };
			if (circuitBreak) {
				await events.append({
					type: "breakpoint.paused",
					corr: batch[0]!.corr,
					payload: { reason: "circuit-break" },
				});
				return { paused: true };
			}
		}
		return { paused: false };
	}

	#isSafe(pending: { invocation: ToolInvocation }): boolean {
		return this.#options.tools.isConcurrencySafe?.(pending.invocation) === true;
	}

	async #pendingTaskNotices(): Promise<[string, string][]> {
		const events = await this.#options.events.snapshot();
		for (; this.#noticeSeq < events.length; this.#noticeSeq += 1) {
			const event = events[this.#noticeSeq]!;
			if (event.type === "background-task.finished") {
				const { taskId, status, exitCode } = event.payload;
				this.#taskNotices.set(taskId, `Background task ${taskId}: ${status} (exit ${exitCode}).`);
			} else if (event.type === "subagent.finished" && event.payload.taskId) {
				const { taskId, status, preview, role } = event.payload;
				const label = role ? `Subagent ${role}` : "Subagent";
				this.#taskNotices.set(
					taskId,
					`${label} ${taskId}: ${status ?? (event.payload.ok ? "exited" : "error")}.\n${preview.slice(0, 200)}`,
				);
			} else if (event.type === "team.message") {
				const { messageId, from, to, text } = event.payload;
				this.#taskNotices.set(messageId, `Team message ${from} → ${to}: ${text.slice(0, 200)}`);
			} else if (event.type === "team.finished") {
				const noticeId = `team-${event.seq}`;
				this.#taskNotices.set(
					noticeId,
					`Team finished: ${event.payload.ok ? "ok" : "stopped"}. ${event.payload.summary.slice(0, 200)}`,
				);
			} else if (event.type === "llm.response" && event.payload.consumedTaskIds) {
				for (const id of event.payload.consumedTaskIds) this.#taskNotices.delete(id);
			}
		}
		return [...this.#taskNotices];
	}

	async #recordResponse(response: ModelResponse, corr: string, consumedTaskIds: string[]): Promise<void> {
		const responseEvent = await this.#options.events.append({
			type: "llm.response",
			corr,
			payload: {
				text: response.text,
				// 推理链随响应落盘供对话流回放；不进入 #messages，回传 API 时不含推理内容
				...(response.reasoning === undefined ? {} : { reasoning: response.reasoning }),
				toolCalls: response.toolCalls,
				...(consumedTaskIds.length > 0 ? { consumedTaskIds } : {}),
				usage: response.usage ?? { inputTokens: 0, outputTokens: 0 },
				stopReason: response.stopReason,
			},
		});
		this.#messages.push({
			role: "assistant",
			content: response.text,
			...(response.toolCalls.length > 0 ? { toolCalls: response.toolCalls } : {}),
		});
		this.#messageSeqs.push(responseEvent.seq);
	}

	async #restoreContext(replacesInputSeq?: number): Promise<void> {
		const { events, loadImage, maxConsecutiveFailures } = this.#options;
		let { events: records } = await events.readConversation();
		if (replacesInputSeq !== undefined) {
			const index = records.findIndex((event) => event.seq === replacesInputSeq && event.type === "user.input");
			if (index < 0) throw new Error(`No active user input at seq ${replacesInputSeq}`);
			records = records.slice(0, index);
		}
		const replayed = await replayMessages(records, loadImage, maxConsecutiveFailures);
		if (replacesInputSeq !== undefined && replayed.pendingCalls.length > 0) {
			throw new Error("The conversation before this message contains unfinished tool calls");
		}
		this.#messages = replayed.messages;
		this.#messageSeqs = replayed.seqs;
		this.#turns = replayed.turns;
		this.#pendingCalls = [...replayed.pendingCalls];
		this.#consecutiveFailures = replayed.consecutiveFailures;
		// 恢复会话时从事件流还原最后一次 todo 的未完成项；只有新一轮 user.input 之后才需要提醒。
		this.#openTodos = [];
		if (replacesInputSeq === undefined) {
			for (let i = records.length - 1; i >= 0; i -= 1) {
				const event = records[i];
				if (event === undefined) continue;
				if (event.type === "user.input") break;
				if (event.type !== "tool.call" || event.payload.tool !== "todo") continue;
				const args = event.payload.args;
				this.#openTodos = parseOpenTodos(
					args !== null && typeof args === "object" && !Array.isArray(args) ? (args as Record<string, unknown>) : {},
				);
				break;
			}
		}
	}

	async #checkpoint(): Promise<void> {
		if (this.#abort.signal.aborted || !this.#paused) return;
		await this.#options.events.append({ type: "breakpoint.paused", payload: { reason: "user" } });
		if (!this.#paused || this.#abort.signal.aborted) return;
		const pauseGate =
			this.#pauseGate ??
			new Promise<void>((resolve) => {
				this.#resumePause = resolve;
			});
		this.#pauseGate = pauseGate;
		await pauseGate;
		if (this.#abort.signal.aborted) return;
		this.#paused = false;
		this.#pauseGate = undefined;
		await this.#options.events.append({ type: "breakpoint.resumed", payload: { reason: "user" } });
	}
}

/** 从 todo 工具参数里取未完成条目（pending / in_progress）；输入异常时返回空。 */
function parseOpenTodos(args: Record<string, unknown>): readonly OpenTodo[] {
	const todos = args["todos"];
	if (!Array.isArray(todos)) return [];
	const open: OpenTodo[] = [];
	for (const entry of todos) {
		if (entry === null || typeof entry !== "object" || Array.isArray(entry)) continue;
		const record = entry as Record<string, unknown>;
		if (typeof record["content"] !== "string") continue;
		const status = typeof record["status"] === "string" ? record["status"] : "pending";
		if (status === "completed" || status === "failed" || status === "cancelled") continue;
		open.push({ content: record["content"], status });
	}
	return open;
}
