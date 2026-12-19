import type { QuestionAnswer, QuestionRequest } from "@moros/core/harness/types.ts";

/** TUI 侧消费的提问队列句柄；与 Core 的 QuestionBroker 同名方法同形。 */
export interface QuestionBroker {
	pending(): QuestionRequest | undefined;
	pendingId(): string | undefined;
	respond(id: string, answers: readonly QuestionAnswer[]): void;
	decline(id: string): void;
	cancelSession(sessionId: string): void;
}

/** Other 自由文本在 selected 里的占位标签，与桌面端保持一致。 */
export const OTHER_ANSWER_LABEL = "Other";

/** 单题草稿：已勾选的选项 label 与 Other 自由文本。 */
export interface QuestionDraft {
	selected: string[];
	custom: string;
}

/** 当前展示中的问卷：请求本体加上界面侧的作答进度与草稿。 */
export interface QuestionPromptState {
	readonly id: string;
	readonly request: QuestionRequest;
	/** 当前题下标 */
	index: number;
	/** 当前行下标：0..options.length，最后一行是 Other */
	selection: number;
	/** 是否正在编辑 Other 自由文本 */
	editing: boolean;
	readonly drafts: QuestionDraft[];
}

export type { QuestionAnswer, QuestionItem, QuestionOption, QuestionRequest } from "@moros/core/harness/types.ts";
