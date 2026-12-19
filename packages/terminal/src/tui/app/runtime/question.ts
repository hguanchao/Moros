import type { QuestionAnswer, QuestionDraft, QuestionRequest } from "../contract/question.ts";
import { OTHER_ANSWER_LABEL } from "../contract/question.ts";
import type { TuiHost } from "./types.ts";

/**
 * 问卷（ask_user）面板状态机。
 *
 * 请求来自工具线程，异步出现：刷新帧把它同步进 state；作答期间所有变更都发生在这里，
 * 输入层只负责把按键翻译成对应动作。答案形状与桌面端一致：只提交真正作答的题，
 * Other 自由文本在 selected 里附带一个占位 label，同时放在 custom 字段。
 */

/** 同步当前待作答问卷；返回界面是否需要重绘。 */
export function syncQuestionPrompt(host: TuiHost): boolean {
	const source = host.options.question;
	const next = source?.pending();
	const state = host.state;
	if (next === undefined) {
		if (state.questionPrompt === undefined) return false;
		state.questionPrompt = undefined;
		return true;
	}
	const id = source?.pendingId() ?? next.id;
	const current = state.questionPrompt;
	if (current !== undefined && current.id === id) return false;
	if (current === undefined) {
		const header = next.questions[0]?.header.trim() ?? "";
		host.notify(header.length > 0 ? `Question from agent: ${header}` : "Question from agent");
	}
	state.questionPrompt = {
		id,
		request: next,
		index: 0,
		selection: 0,
		editing: false,
		drafts: next.questions.map(() => ({ selected: [], custom: "" })),
	};
	return true;
}

/** 上下移动当前题的高亮行（选项 + Other）。 */
export function moveQuestionSelection(host: TuiHost, delta: number): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined || prompt.editing) return;
	const count = (prompt.request.questions[prompt.index]?.options.length ?? 0) + 1;
	prompt.selection = Math.min(count - 1, Math.max(0, prompt.selection + delta));
	host.render();
}

/** 切换当前题的第 index 个选项；index 指向 Other 行时进入自由文本编辑。 */
export function toggleQuestionOption(host: TuiHost, index: number): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined) return;
	const item = prompt.request.questions[prompt.index];
	const draft = prompt.drafts[prompt.index];
	if (item === undefined || draft === undefined) return;
	if (index >= item.options.length) {
		prompt.selection = item.options.length;
		prompt.editing = true;
		host.render();
		return;
	}
	const option = item.options[index];
	if (option === undefined) return;
	prompt.selection = index;
	if (item.multiSelect) {
		const at = draft.selected.indexOf(option.label);
		if (at >= 0) draft.selected.splice(at, 1);
		else draft.selected.push(option.label);
	} else {
		const only = draft.selected.length === 1 && draft.selected[0] === option.label;
		draft.selected = only ? [] : [option.label];
	}
	host.render();
}

/** 切换当前高亮行。 */
export function toggleQuestionRow(host: TuiHost): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined || prompt.editing) return;
	toggleQuestionOption(host, prompt.selection);
}

/** 下一题；已在最后一题时提交整份问卷（一题都没作答时忽略）。 */
export function nextQuestion(host: TuiHost): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined) return;
	prompt.editing = false;
	if (prompt.index < prompt.request.questions.length - 1) {
		prompt.index += 1;
		prompt.selection = 0;
		host.render();
		return;
	}
	submitQuestion(host);
}

/** 回到上一题。 */
export function previousQuestion(host: TuiHost): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined || prompt.index === 0) return;
	prompt.index -= 1;
	prompt.selection = 0;
	prompt.editing = false;
	host.render();
}

/** 跳过当前题：清空草稿并进入下一题；最后一题不支持跳过。 */
export function skipQuestion(host: TuiHost): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined || prompt.index >= prompt.request.questions.length - 1) return;
	const draft = prompt.drafts[prompt.index];
	if (draft !== undefined) {
		draft.selected = [];
		draft.custom = "";
	}
	prompt.index += 1;
	prompt.selection = 0;
	prompt.editing = false;
	host.render();
}

/** 把界面上的草稿序列化成 Core 的答案列表；未作答的题不出现。 */
export function buildQuestionAnswers(
	request: QuestionRequest,
	drafts: readonly QuestionDraft[],
): readonly QuestionAnswer[] {
	const answers: QuestionAnswer[] = [];
	request.questions.forEach((item, index) => {
		const draft = drafts[index];
		if (draft === undefined) return;
		const custom = draft.custom.trim();
		const selected = [...draft.selected, ...(custom.length > 0 ? [OTHER_ANSWER_LABEL] : [])];
		if (selected.length === 0) return;
		answers.push({ question: item.question, selected, ...(custom.length > 0 ? { custom } : {}) });
	});
	return answers;
}

/** 提交整份问卷：至少作答应一道题，否则保持面板打开等使用者选择或放弃。 */
export function submitQuestion(host: TuiHost): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined) return;
	const answers = buildQuestionAnswers(prompt.request, prompt.drafts);
	if (answers.length === 0) return;
	host.options.question?.respond(prompt.id, answers);
	host.state.questionPrompt = undefined;
	syncQuestionPrompt(host);
	host.render();
}

/** 放弃整份问卷：工具会收到 declined。 */
export function declineQuestion(host: TuiHost): void {
	const prompt = host.state.questionPrompt;
	if (prompt === undefined) return;
	host.options.question?.decline(prompt.id);
	host.state.questionPrompt = undefined;
	syncQuestionPrompt(host);
	host.render();
}
