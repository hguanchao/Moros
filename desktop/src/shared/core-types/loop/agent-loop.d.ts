import { EventStore } from "../session/event-store.ts";
import type { LlmClient } from "../llm/client.ts";
import type { CanonicalMessage, ModelRequest } from "../llm/types.ts";
import type { UserInputImage } from "../events/schema.ts";
import type { SessionImageInput } from "../session/image-file.ts";
import type { ContextCompactor } from "../compaction/compactor.ts";
import { type ToolInvocation } from "./message-replay.ts";
export type { ToolInvocation } from "./message-replay.ts";
export interface ToolOutcome {
	readonly content: string;
	readonly isError?: boolean;
	readonly paused?: boolean;
	/** 工具图片已由管线落盘，这里只带元数据。 */
	readonly images?: readonly UserInputImage[];
}
export interface ToolExecutor {
	execute(
		invocation: ToolInvocation,
		options: {
			corr: string;
			signal?: AbortSignal;
		},
	): Promise<ToolOutcome>;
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
export declare class AgentLoop {
	#private;
	constructor(options: LoopOptions);
	/** 请求在当前模型或工具步骤完成后暂停；策略关闭断点时返回 false。 */
	pause(): boolean;
	/** 恢复已暂停的 Loop；首次运行之前调用会在之后的检查点生效。 */
	resume(): boolean;
	/** 中止当前模型请求、审批等待或工具调用。 */
	abort(reason?: unknown): void;
	/** 将输入排入当前运行；当前请求不变，消息在下次模型请求前写入上下文。 */
	enqueueInput(input: AgentLoopInput): boolean;
	/**
	 * 追加用户输入并运行至助手停止、达到限制或暂停。
	 * @param text 用户输入文本。
	 * @param images 已持久化的图片附件元数据，数据由注入读取器加载。
	 * @param replacesInputSeq 可选的当前用户输入 seq；替换时只恢复它之前的对话。
	 * @returns 当前会话恢复出的完整规范消息及运行状态。
	 */
	run(text: string, images?: readonly UserInputImage[], replacesInputSeq?: number): Promise<LoopResult>;
}
