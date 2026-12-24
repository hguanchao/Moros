import type { CanonicalMessage } from "../llm/types.ts";
import type { EventStore } from "../session/event-store.ts";
export interface CompactionOptions {
	compactAt: number;
	keepRecent: number;
	summaryTimeoutSec: number;
}
export interface CompactionResult {
	messages: CanonicalMessage[];
	compacted: boolean;
	/** 与 messages 一一对应的事件 seq；调用方传入的 eventSeqs 与 messages 不等长时缺省。 */
	seqs?: number[];
	/** 压缩前的估算 token 数 */
	tokensBefore?: number;
	/** 压缩后的估算 token 数 */
	tokensAfter?: number;
	/** 被摘要替换的消息条数 */
	covered?: number;
	fromSeq?: number;
	toSeq?: number;
	summaryChars?: number;
	/** 摘要失败，旧消息被直接丢弃；compacted 仍为 true，但上下文不可恢复。 */
	degraded?: boolean;
}
export interface SummaryGenerator {
	summarize(messages: readonly CanonicalMessage[], signal?: AbortSignal): Promise<string>;
}
/** 在请求前按上下文预算压缩旧消息，压缩失败时丢弃最旧消息并保留近期上下文。 */
export declare class ContextCompactor {
	#private;
	constructor(options: CompactionOptions, generator: SummaryGenerator, events: EventStore);
	compact(
		messages: readonly CanonicalMessage[],
		contextWindow: number,
		signal?: AbortSignal,
		eventSeqs?: readonly number[],
		options?: {
			readonly force?: boolean;
		},
	): Promise<CompactionResult>;
}
/** 使用字符数近似估算 token 数，避免引入 tokenizer 运行依赖。 */
export declare function estimateTokens(messages: readonly CanonicalMessage[]): number;
