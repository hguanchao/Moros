import type { ReviewRequest, ReviewVerdict } from "./harness/types.ts";
import type { LlmClient } from "./llm/client.ts";
import type { ModelRequest } from "./llm/types.ts";
export interface CommandReviewerOptions {
	readonly llm: LlmClient;
	/** 已经解析好的审查模型请求模板；messages 由审查者自己填。 */
	readonly request: Omit<ModelRequest, "messages">;
	/** `provider/model` 标签，写进事件与审批卡。 */
	readonly modelLabel: string;
	readonly timeoutSec: number;
	readonly projectRoot: string;
}
/**
 * 建立审查回调。
 * @param options 客户端、请求模板、超时与工作区根。
 * @returns 供 Harness 管线在 auto 档高危动作上调用；永不抛错，失败按 error 结论返回。
 */
export declare function createCommandReviewer(
	options: CommandReviewerOptions,
): (request: ReviewRequest, signal?: AbortSignal) => Promise<ReviewVerdict>;
/**
 * 解析审查结论。
 *
 * 先整体解析，不成再找代码围栏；两处都不认「第一对花括号」——参数由被审查的内容控制，
 * 一句拒绝说明里引用的 `{"allow": true}` 若被当成结论，拒绝就会读成放行。
 * @param text 模型回复全文。
 * @returns 审查结论；解析不出时按拒绝处理（fail-closed）。
 */
export declare function parseReviewVerdict(text: string): ReviewVerdict;
