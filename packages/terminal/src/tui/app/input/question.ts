import { graphemes } from "../../term/index.ts";
import type { QuestionPromptState } from "../contract/question.ts";
import {
	declineQuestion,
	moveQuestionSelection,
	nextQuestion,
	previousQuestion,
	skipQuestion,
	toggleQuestionOption,
	toggleQuestionRow,
} from "../runtime/question.ts";
import { questionKey } from "./keys.ts";
import type { TuiHost } from "../runtime/types.ts";

/** Other 自由文本的最大长度，防止误粘贴把面板撑爆。 */
const CUSTOM_TEXT_LIMIT = 500;

/**
 * 问卷面板输入。
 *
 * 非编辑态：上下移动高亮、空格/回车切换选项、数字键直接勾选、Tab/→ 下一题或提交、
 * ← 上一题、s 跳过当前题、Esc 放弃整份问卷。编辑态只接收文本、退格与 Enter/Esc。
 */
export function handleQuestionInput(host: TuiHost, text: string): void {
	const state = host.state;
	const prompt = state.questionPrompt;
	if (prompt === undefined) return;
	const item = prompt.request.questions[prompt.index];
	if (item === undefined) return;
	const key = questionKey(text);

	if (prompt.editing) {
		handleEditingInput(host, prompt, key, text);
		return;
	}

	switch (key) {
		case "up":
			moveQuestionSelection(host, -1);
			return;
		case "down":
			moveQuestionSelection(host, 1);
			return;
		case "left":
			previousQuestion(host);
			return;
		case "right":
		case "tab":
			nextQuestion(host);
			return;
		case "enter":
		case "space":
			toggleQuestionRow(host);
			return;
		case "escape":
			declineQuestion(host);
			return;
		case "backspace":
			return;
		default:
			break;
	}
	if (text === "s" || text === "S") {
		skipQuestion(host);
		return;
	}
	// 数字键直接勾选对应选项；Other 仍用高亮行进入编辑
	if (/^[1-9]$/.test(text)) {
		const index = Number(text) - 1;
		if (index < item.options.length) toggleQuestionOption(host, index);
		return;
	}
}

function handleEditingInput(
	host: TuiHost,
	prompt: QuestionPromptState,
	key: ReturnType<typeof questionKey>,
	text: string,
): void {
	const draft = prompt.drafts[prompt.index];
	if (draft === undefined) return;
	if (key === "enter" || key === "escape") {
		prompt.editing = false;
		host.render();
		return;
	}
	if (key === "backspace") {
		const chars = [...graphemes(draft.custom)];
		if (chars.length === 0) return;
		chars.pop();
		draft.custom = chars.join("");
		host.render();
		return;
	}
	if (key !== undefined) return;
	// 未识别的转义序列整段丢弃，不能把序列尾巴当文字写进答案
	if (text.includes("\x1b")) return;
	const typed = text.replaceAll(/[\u0000-\u001f\u007f]/g, "");
	if (typed.length === 0) return;
	const room = CUSTOM_TEXT_LIMIT - draft.custom.length;
	if (room <= 0) return;
	draft.custom += typed.slice(0, room);
	host.render();
}
