import { z } from "zod";

import { SPEC_STAGES, type SpecStage } from "../../specs.ts";
import type { ToolDefinition, ToolResult } from "../../harness/types.ts";
import { asToolArguments } from "../tool-utils.ts";

const SPEC_SCHEMA = z.object({
	stage: z.enum(SPEC_STAGES).describe('The stage this document belongs to: "requirements", "design", or "tasks".'),
	content: z.string().min(1).describe("The complete document for the current stage, in Markdown."),
});

/**
 * 建立「规格提交」工具，只在 spec 工作流激活时注入。
 *
 * 模型在只读的规格编写阶段用它逐段提交文档；界面把这次调用的参数渲染成规格卡，等使用者
 * 批准后由内核把正文写入 `.moros/specs/<slug>/`。执行本身不写任何文件，因此按只读资源处理。
 * @param active 当前活跃规格的目录名与所处阶段（工具面与状态同轮生成，不会跨轮错位）。
 * @returns 规格提交工具定义。
 */
export function createSpecTool(active: { readonly slug: string; readonly stage: SpecStage }): ToolDefinition {
	return {
		name: "spec",
		description:
			"Submit one spec document for user review. Use it only in spec mode: pass the current stage " +
			'("requirements", "design", or "tasks") and the complete document in Markdown. The document is saved ' +
			"to the spec directory only after the user approves it. Produce one stage at a time, then end your " +
			"turn and wait for review; never implement the spec here.",
		schema: SPEC_SCHEMA,
		resource: "read",
		execute: async (args) => submitSpec(asToolArguments(args), active),
	};
}

async function submitSpec(
	args: Record<string, unknown>,
	active: { slug: string; stage: SpecStage },
): Promise<ToolResult> {
	const stage = args["stage"];
	if (stage !== active.stage) {
		return {
			content:
				`Stage mismatch: the spec "${active.slug}" is at the "${active.stage}" stage. ` +
				`Submit the "${active.stage}" document now; later stages come after this one is approved.`,
			isError: true,
		};
	}
	const content = typeof args["content"] === "string" ? args["content"] : "";
	return {
		content: `The ${stage} document was submitted for review (${content.length} characters). Waiting for the user's approval.`,
	};
}
