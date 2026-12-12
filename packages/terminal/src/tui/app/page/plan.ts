import { renderMarkdown } from "../render/markdown.ts";
import { displayWidth, truncateToWidth } from "../../term/index.ts";
import { THEME } from "../render/theme.ts";
import type { TranscriptPlan } from "../transcript/index.ts";
import { pageTitle } from "./chrome.ts";
import { ACTIONS, PAGE } from "../copy/index.ts";

/**
 * 计划审批页。
 *
 * 计划正文沿用助手回复的 Markdown 排版；动作条固定在视口底部，计划再长也不用来回滚动
 * 才能找到批准键。页面本身只负责排版，滚动、按键与模式切换由 layout 决定。
 */

/** 底部固定区：一条分隔线加一行动作。 */
export const PLAN_ACTION_HEIGHT = 2;

const TITLE = PAGE.planTitle;
const SCROLL_HINT = `↑/↓ ${ACTIONS.scroll}`;
const ACTION_LABEL_COLOR = THEME.textSecondary;
const KEY_COLOR = THEME.accent;
const LEAVE_KEY_COLOR = THEME.warning;
const CLOSE_KEY_COLOR = THEME.textSubtle;
const RESET = THEME.reset;

interface ActionKey {
	readonly key: string;
	readonly label: string;
	readonly color: string;
}

/** 动作条的可变标签：spec 与计划共用版式，批准/离开的措辞不同。 */
interface ReviewActionLabels {
	readonly approve: string;
	readonly approveShort: string;
	readonly leave: string;
	readonly leaveShort: string;
}

/** 审批页正文：标题、空行与完整计划。 */
export function planReviewLines(plan: TranscriptPlan, width: number): readonly string[] {
	const columns = Math.max(0, width);
	return [pageTitle(TITLE, columns), " ".repeat(columns), ...renderMarkdown(plan.text, columns)];
}

/** 计划审批页的动作条。 */
export function planActionLines(width: number): readonly string[] {
	return reviewActionLines(width, {
		approve: ACTIONS.approve,
		approveShort: ACTIONS.approveShort,
		leave: ACTIONS.leave,
		leaveShort: ACTIONS.leaveShort,
	});
}

/**
 * 审批类页面共用的动作条：分隔线加固定按键提示（a/r/q/Esc）。
 *
 * 计划页与 spec 页共用同一套几何，动作条变化时不会各自偏移。窄屏换成短标签，
 * 再窄就整段截断。
 */
export function reviewActionLines(width: number, labels: ReviewActionLabels): readonly string[] {
	const columns = Math.max(0, width);
	const rule = `${THEME.border}${"─".repeat(columns)}${RESET}`;
	if (columns === 0) return ["", ""];

	const fullKeys: readonly ActionKey[] = [
		{ key: "a", label: labels.approve, color: KEY_COLOR },
		{ key: "r", label: ACTIONS.revise, color: KEY_COLOR },
		{ key: "q", label: labels.leave, color: LEAVE_KEY_COLOR },
		{ key: "Esc", label: ACTIONS.close, color: CLOSE_KEY_COLOR },
	];
	const compactKeys: readonly ActionKey[] = [
		{ key: "a", label: labels.approveShort, color: KEY_COLOR },
		{ key: "r", label: ACTIONS.reviseShort, color: KEY_COLOR },
		{ key: "q", label: labels.leaveShort, color: LEAVE_KEY_COLOR },
		{ key: "Esc", label: ACTIONS.close, color: CLOSE_KEY_COLOR },
	];

	const full = actionLine(fullKeys, "   ");
	if (full.width + 2 + displayWidth(SCROLL_HINT) <= columns) {
		const gap = " ".repeat(columns - full.width - displayWidth(SCROLL_HINT));
		return [rule, `${full.text}${gap}${THEME.textSubtle}${SCROLL_HINT}${RESET}`];
	}
	if (full.width <= columns) {
		return [rule, `${full.text}${" ".repeat(columns - full.width)}`];
	}

	const compact = actionLine(compactKeys, "  ");
	if (compact.width <= columns) {
		return [rule, `${compact.text}${" ".repeat(columns - compact.width)}`];
	}
	const compactActions = `a ${labels.approveShort}  r ${ACTIONS.reviseShort}  q ${labels.leaveShort}  Esc ${ACTIONS.close}`;
	const plain = truncateToWidth(compactActions, columns);
	return [rule, `${plain}${" ".repeat(Math.max(0, columns - displayWidth(plain)))}`];
}

interface ActionLine {
	readonly text: string;
	readonly width: number;
}

function actionLine(keys: readonly ActionKey[], gap: string): ActionLine {
	const text = keys.map((key) => `${key.color}${key.key}${RESET} ${ACTION_LABEL_COLOR}${key.label}${RESET}`).join(gap);
	const plain = keys.map((key) => `${key.key} ${key.label}`).join(gap);
	return { text, width: displayWidth(plain) };
}
