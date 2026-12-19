import type { QuestionPromptState } from "../contract/question.ts";
import { sanitizeLine } from "../contract/describe.ts";
import { ACCENT_COLOR, BORDER_COLOR, PANEL_BG, RESET } from "./menu-panel.ts";
import { characterWidth, displayWidth, graphemes, sanitizeForDisplay, truncateToWidth } from "../../term/index.ts";
import { THEME } from "../render/theme.ts";
import { QUESTION } from "../copy/index.ts";

/**
 * 问卷面板（ask_user）。
 *
 * 与审批卡同一套外壳：居中标题嵌在横线里、全宽下边框、面板底色连续。一屏只画当前这一题：
 * 标题行带题号与 header，下面依次是题干、选项行（含 Other 行）与按键提示。
 */

const MARKER = "› ";
const MARKER_SLOT = " ".repeat(displayWidth(MARKER));
const BOLD = "\x1b[1m";
const BOLD_OFF = "\x1b[22m";
/** 题干最多折几行，太长时截断，避免一道题把对话流挤没。 */
const QUESTION_MAX_LINES = 4;
const EDIT_CURSOR = "▏";

export function questionPanelHeight(width: number, state: QuestionPromptState): number {
	return renderQuestionPanel(width, state).length;
}

export function renderQuestionPanel(width: number, state: QuestionPromptState): readonly string[] {
	const columns = Math.max(1, width);
	const total = state.request.questions.length;
	const item = state.request.questions[state.index];
	if (item === undefined) return [titleBorder(columns, state.index + 1, total, ""), bottomBorder(columns)];
	const draft = state.drafts[state.index] ?? { selected: [], custom: "" };
	const lines: string[] = [titleBorder(columns, state.index + 1, total, sanitizeLine(item.header))];

	const bodyWidth = Math.max(1, columns - 4);
	const questionText = wrapText(sanitizeForDisplay(item.question.replace(/\s+/g, " ").trim()), bodyWidth);
	for (const line of questionText.slice(0, QUESTION_MAX_LINES)) {
		lines.push(styledContent(`${THEME.textPrimary}  ${line}${RESET}`, 2 + displayWidth(line), columns));
	}
	lines.push(styledContent("", 0, columns));

	item.options.forEach((option, index) => {
		const checked = draft.selected.includes(option.label);
		lines.push(optionRow(columns, option.label, option.description, index, checked, state.selection === index));
	});
	const otherChecked = draft.custom.trim().length > 0;
	lines.push(
		otherRow(
			columns,
			item.options.length,
			draft.custom,
			otherChecked,
			state.selection === item.options.length,
			state.editing,
		),
	);

	lines.push(styledContent("", 0, columns));
	const hint = truncateToWidth(hintText(state, total), Math.max(1, columns - 2));
	lines.push(styledContent(`${THEME.textSubtle}  ${hint}${RESET}`, 2 + displayWidth(hint), columns));
	lines.push(bottomBorder(columns));
	return lines;
}

function optionRow(
	width: number,
	label: string,
	description: string | undefined,
	index: number,
	checked: boolean,
	cursor: boolean,
): string {
	const slot = cursor ? MARKER : MARKER_SLOT;
	const box = checked ? "[x]" : "[ ]";
	const safeLabel = sanitizeLine(label);
	const safeDescription = description === undefined ? "" : sanitizeLine(description).trim();
	const suffix = safeDescription.length > 0 ? `  — ${safeDescription}` : "";
	const plain = `  ${slot}${box} ${index + 1}. ${safeLabel}${suffix}`;
	const clipped = truncateToWidth(plain, Math.max(1, width));
	const color = cursor ? `${BOLD}${ACCENT_COLOR}` : checked ? THEME.textPrimary : THEME.textSecondary;
	const styled = `${color}${clipped}${cursor ? BOLD_OFF : ""}${RESET}`;
	return styledContent(styled, displayWidth(clipped), width);
}

function otherRow(
	width: number,
	optionCount: number,
	custom: string,
	checked: boolean,
	cursor: boolean,
	editing: boolean,
): string {
	const slot = cursor ? MARKER : MARKER_SLOT;
	const box = checked ? "[x]" : "[ ]";
	const safeCustom = sanitizeLine(custom);
	const value = editing
		? `${safeCustom}${EDIT_CURSOR}`
		: safeCustom.length > 0
			? safeCustom
			: QUESTION.otherPlaceholder;
	const plain = `  ${slot}${box} ${optionCount + 1}. ${QUESTION.other}: ${value}`;
	const clipped = truncateToWidth(plain, Math.max(1, width));
	const color = cursor ? `${BOLD}${ACCENT_COLOR}` : checked ? THEME.textPrimary : THEME.textSecondary;
	const styled = `${color}${clipped}${cursor ? BOLD_OFF : ""}${RESET}`;
	return styledContent(styled, displayWidth(clipped), width);
}

function hintText(state: QuestionPromptState, total: number): string {
	if (state.editing) return `${QUESTION.hintEdit}  ·  Esc cancel edit`;
	const last = state.index >= total - 1;
	const answered = state.drafts.some((draft) => draft.selected.length > 0 || draft.custom.trim().length > 0);
	const parts: string[] = [QUESTION.hintMove, QUESTION.hintToggle];
	if (!last) parts.push(QUESTION.hintNext);
	else if (answered) parts.push(QUESTION.hintSubmit);
	else parts.push(QUESTION.hintSelectFirst);
	if (!last && total > 1) parts.push(QUESTION.hintSkip);
	parts.push(QUESTION.hintDecline);
	return parts.join("  ·  ");
}

function titleBorder(width: number, index: number, total: number, header: string): string {
	const base = `${QUESTION.title} ${index}/${total}`;
	const label = ` ${header.length > 0 ? `${base} · ${header}` : base} `;
	const labelWidth = displayWidth(label);
	if (labelWidth >= width) return `${BORDER_COLOR}${"─".repeat(width)}${RESET}`;
	const left = Math.floor((width - labelWidth) / 2);
	const right = width - labelWidth - left;
	return `${BORDER_COLOR}${"─".repeat(left)}${ACCENT_COLOR}${label}${BORDER_COLOR}${"─".repeat(right)}${RESET}`;
}

function bottomBorder(width: number): string {
	return `${BORDER_COLOR}${"─".repeat(width)}${RESET}`;
}

/** 与审批卡一致：行内 RESET 后重挂面板底色，避免底色断成补丁。 */
function styledContent(styled: string, plainWidth: number, width: number): string {
	const padding = " ".repeat(Math.max(0, width - plainWidth));
	const body = styled.replaceAll(RESET, `${RESET}${PANEL_BG}`);
	return `${PANEL_BG}${body}${padding}${RESET}`;
}

/** 按显示列折行；保留原始词间空格，宽字符按两列算。 */
function wrapText(text: string, width: number): readonly string[] {
	if (text.length === 0) return [""];
	const lines: string[] = [];
	let line = "";
	let used = 0;
	for (const char of graphemes(text)) {
		const charWidth = characterWidth(char);
		if (used + charWidth > width && line.length > 0) {
			lines.push(line);
			line = "";
			used = 0;
		}
		line += char;
		used += charWidth;
	}
	if (line.length > 0) lines.push(line);
	return lines;
}
