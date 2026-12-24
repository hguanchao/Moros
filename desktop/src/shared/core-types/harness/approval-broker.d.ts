import type { ApprovalDecision, ApprovalRequest } from "./types.ts";
/** 审批卡展示内容；与管线请求解耦，宿主只消费这个形状。 */
export interface ApprovalPrompt {
	readonly tool: string;
	readonly risk: string;
	readonly detail: string;
	readonly summary?: string;
	readonly preview?: string;
	readonly previewLabel?: string;
	/** 本会话放行作用域短词；缺省时不提供记住档。 */
	readonly saveShort?: string;
}
/** 审批卡给出的三种决定；always 映射为管线 allow-session。 */
export type ApprovalAnswer = "once" | "always" | "deny";
/**
 * Core 与所有宿主共用的审批队列：Core 侧 request 挂起工具，宿主消费 pending/pendingAll
 * 展示审批卡，再通过 respond 或 resolve 回传决定。
 *
 * 超时（默认 120 秒）与中止信号都按 deny / AbortError 收尾，避免工具永久挂起。
 */
export interface ApprovalBroker {
	request(request: ApprovalRequest, signal?: AbortSignal, sessionId?: string): Promise<ApprovalDecision>;
	current(): ApprovalRequest | undefined;
	pending(): ApprovalPrompt | undefined;
	pendingAll(): readonly ApprovalPrompt[];
	subscribe(listener: (request?: ApprovalRequest) => void): () => void;
	respond(id: string, decision: ApprovalDecision): void;
	pendingId(): number | undefined;
	resolve(answer: ApprovalAnswer, id?: number): void;
	denyAll(): void;
	/** 放行指定会话的全部挂起审批；用于运行中切到完全访问时自动放行当前卡。 */
	allowSession(sessionId: string): void;
}
export interface ApprovalBrokerOptions {
	/** 自动拒绝时间；0 关闭。缺省 120 秒，与管线一致。 */
	readonly timeoutMs?: number;
}
/**
 * 创建审批队列。
 * @param options 超时毫秒数。
 */
export declare function createApprovalBroker(options?: ApprovalBrokerOptions): ApprovalBroker;
