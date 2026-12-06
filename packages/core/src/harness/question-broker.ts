import type { QuestionAnswer, QuestionRequest, QuestionResult } from "./types.ts";

interface PendingQuestion {
	readonly request: QuestionRequest;
	readonly sessionId: string;
	readonly resolve: (result: QuestionResult) => void;
	readonly signal?: AbortSignal;
	readonly onAbort?: () => void;
	readonly timer?: NodeJS.Timeout;
}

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

export function createQuestionBroker(options: QuestionBrokerOptions = {}): QuestionBroker {
	const pending = new Map<string, PendingQuestion>();
	const timeoutMs = options.timeoutMs ?? 60_000;

	const latest = (): PendingQuestion | undefined => {
		let found: PendingQuestion | undefined;
		for (const entry of pending.values()) found = entry;
		return found;
	};

	const finish = (id: string, outcome: QuestionResult["outcome"], answers: readonly QuestionAnswer[] = []): void => {
		const entry = pending.get(id);
		if (!entry) return;
		pending.delete(id);
		if (entry.signal && entry.onAbort) entry.signal.removeEventListener("abort", entry.onAbort);
		if (entry.timer) clearTimeout(entry.timer);
		entry.resolve({ id, outcome, answers });
	};

	return {
		request(request, signal, sessionId) {
			if (pending.has(request.id)) return Promise.reject(new Error(`Question ${request.id} is already pending`));
			if (signal?.aborted) return Promise.resolve({ id: request.id, outcome: "declined", answers: [] });
			return new Promise<QuestionResult>((resolve) => {
				const onAbort = (): void => finish(request.id, "declined");
				const timer = timeoutMs > 0 ? setTimeout(() => finish(request.id, "timeout"), timeoutMs) : undefined;
				timer?.unref();
				const entry: PendingQuestion = {
					request,
					sessionId: sessionId ?? "",
					resolve,
					...(signal ? { signal, onAbort } : {}),
					...(timer ? { timer } : {}),
				};
				pending.set(request.id, entry);
				if (signal) signal.addEventListener("abort", onAbort, { once: true });
			});
		},
		pending: () => latest()?.request,
		pendingAll: () => [...pending.values()].map((entry) => entry.request),
		pendingId: () => latest()?.request.id,
		respond: (id, answers) => finish(id, "answered", answers),
		decline: (id) => finish(id, "declined"),
		cancelSession(sessionId) {
			for (const entry of [...pending.values()]) {
				if (entry.sessionId === sessionId) finish(entry.request.id, "declined");
			}
		},
	};
}
