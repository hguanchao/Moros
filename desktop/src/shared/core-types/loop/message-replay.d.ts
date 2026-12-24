import type { EventRecord, UserInputImage } from "../events/schema.ts";
import type { CanonicalMessage } from "../llm/types.ts";
/**
 * 从事件流重建模型上下文。
 *
 * Agent Loop 的恢复与手动压缩（/compact）共用这一份重放逻辑，保证两条路径对同一条
 * 事件流得到完全相同的消息序列与事件序号。`compaction.done` 事件带摘要时，被压缩区间
 * 的消息折叠成一条 system 摘要——原始事件流不动，但后续请求与重启都使用压缩后的上下文。
 */
/** 一次工具调用的模型侧形态（来自 llm.response 事件的 toolCalls）。 */
export interface ToolInvocation {
	readonly id: string;
	readonly name: string;
	readonly arguments: Record<string, unknown>;
	/** Responses 协议的 function_call item id，随事件流保存以便重放时原样回传。 */
	readonly itemId?: string;
}
/** 重放结果：消息、每条消息对应的事件序号，以及运行控制所需的计数。 */
export interface ReplayedContext {
	readonly messages: CanonicalMessage[];
	/** 与 messages 一一对应的事件 seq（折叠后的摘要使用区间末条事件的 seq） */
	readonly seqs: number[];
	readonly turns: number;
	readonly pendingCalls: ReadonlyArray<{
		readonly corr: string;
		readonly invocation: ToolInvocation;
	}>;
	readonly lastSeq: number;
	readonly consecutiveFailures: number;
}
/**
 * 把完整事件流重放为模型消息序列。
 * @param records 按 seq 升序的会话事件。
 * @param loadImage 按附件元数据读取 Base64 图片；带图消息需要它。
 */
export declare function replayMessages(
	records: readonly EventRecord[],
	loadImage?: (image: UserInputImage) => Promise<string>,
	maxConsecutiveFailures?: number,
): Promise<ReplayedContext>;
/**
 * 构造用户消息；带图时按附件元数据读取图片数据。
 * @param text 用户输入文本。
 * @param images 图片附件元数据。
 * @param loadImage 读取 Base64 的注入入口；被 `keepImage` 拦下的图片不会调用它。
 * @param keepImage 是否真正加载某张图；缺省全部加载。回放用它跳过超预算的旧图。
 */
export declare function createUserMessage(
	text: string,
	images: readonly UserInputImage[],
	loadImage?: (image: UserInputImage) => Promise<string>,
	keepImage?: (image: UserInputImage) => boolean,
): Promise<CanonicalMessage>;
/** 解析 llm.response 事件里的工具调用参数；形状不对的条目跳过。 */
export declare function parseToolCalls(value: unknown): ToolInvocation[];
