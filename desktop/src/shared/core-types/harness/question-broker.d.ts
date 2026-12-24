import type { QuestionAnswer, QuestionRequest, QuestionResult } from "./types.ts";
/**
 * Core 与所有宿主共用的提问队列：宿主消费 pending 渲染问卷卡，用户回答后 respond 回传。
 *
 * 超时（默认 60 秒）与中止都按明确的 outcome 收尾，绝不把「没人回答」伪装成
 * 「用户拒答」，也不让工具永久挂起。
 */
export interface QuestionBroker {
	request(request: QuestionRequest, signal?: AbortSignal, sessionId?: string): Promise<QuestionResult>;
	pending(): QuestionRequest | undefined;
	pendingAll(): readonly QuestionRequest[];
	pendingId(): string | undefined;
	respond(id: string, answers: readonly QuestionAnswer[]): void;
	decline(id: string): void;
	/** 会话中止时清掉该会话全部挂起提问，避免残留卡片。 */
	cancelSession(sessionId: string): void;
}
export interface QuestionBrokerOptions {
	/** 自动超时毫秒数；0 关闭。缺省 60 秒。 */
	readonly timeoutMs?: number;
}
export declare function createQuestionBroker(options?: QuestionBrokerOptions): QuestionBroker;
