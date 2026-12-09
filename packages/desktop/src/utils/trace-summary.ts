/**
 * 轨迹步骤的人话摘要：把 TraceStep 压成一行可读文案，供列表、图谱与详情标题共用。
 *
 * 依赖 tool-labels 的动词映射，保持对话工具行与轨迹文案一致；不依赖组件状态，
 * 便于单测。未知步骤退回原 title，保证新增事件类型不会丢信息。
 */

import type { TraceStep } from "../shared/contract.ts";
import { t } from "../i18n/index.tsx";
import { describeToolArgs, toolVerb } from "./tool-labels.ts";

/** 把工具步骤的失败状态并入摘要，扫一眼就能看到出错的那一步。 */
function withFailure(summary: string, step: TraceStep): string {
	return step.status === "error" ? `${summary} · ${t("失败")}` : summary;
}

/**
 * 生成步骤的一行摘要。
 * @param step 轨迹步骤。
 * @returns 中文/英文随当前 locale 的一行文案。
 */
export function summarizeTraceStep(step: TraceStep): string {
	switch (step.kind) {
		case "tool": {
			if (step.tool === undefined) return withFailure(step.title, step);
			const detail = describeToolArgs(step.tool, step.argsObject ?? step.args ?? "", step.args ?? "");
			return withFailure(`${toolVerb(step.tool)} ${detail}`, step);
		}
		case "llm":
			return step.title;
		case "approval":
			return step.tool === undefined ? step.title : `${t("审批")} · ${toolVerb(step.tool)}`;
		case "subagent":
			return step.title;
		case "file":
			return step.title;
		case "compaction":
			return t("压缩上下文");
		case "error":
			return step.title;
		case "system":
			return step.title;
	}
}
