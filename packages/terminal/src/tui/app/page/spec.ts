import { renderMarkdown } from "../render/markdown.ts";
import { pageTitle } from "./chrome.ts";
import { reviewActionLines } from "./plan.ts";
import { ACTIONS, PAGE, specStageLabel } from "../copy/index.ts";
import type { TranscriptSpec } from "../transcript/index.ts";

/**
 * 规格审批页。
 *
 * 与计划审批页共用版式与动作条：标记标注当前阶段，正文沿用助手回复的 Markdown 排版；
 * 页面本身只负责排版，滚动、按键与叠加层切换由 layout 决定。
 */

/** 底部固定区：一条分隔线加一行动作；与计划页同高。 */
export const SPEC_ACTION_HEIGHT = 2;

/** 审批页正文：标题（含阶段）、空行与完整文档。 */
export function specReviewLines(spec: TranscriptSpec, width: number): readonly string[] {
	const columns = Math.max(0, width);
	const title = `${PAGE.specTitle} · ${specStageLabel(spec.stage)}`;
	return [pageTitle(title, columns), " ".repeat(columns), ...renderMarkdown(spec.text, columns)];
}

/**
 * 动作条：requirements/design 阶段批准后继续下一段，tasks 阶段批准即进入实现，
 * 两个语义的标签不同；其余按键与计划页一致。
 */
export function specActionLines(width: number, stage: TranscriptSpec["stage"]): readonly string[] {
	const approving = stage === "tasks" ? ACTIONS.approve : ACTIONS.continueApprove;
	const approvingShort = stage === "tasks" ? ACTIONS.approveShort : ACTIONS.continueApproveShort;
	return reviewActionLines(width, {
		approve: approving,
		approveShort: approvingShort,
		leave: ACTIONS.leaveSpec,
		leaveShort: ACTIONS.leaveShort,
	});
}
