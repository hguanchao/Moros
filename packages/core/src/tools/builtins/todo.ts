import { z } from "zod";

import type { ToolDefinition, ToolResult } from "../../harness/types.ts";
import { asToolArguments } from "../tool-utils.ts";

const TODO_SCHEMA = z.object({
	todos: z
		.array(
			z.object({
				content: z.string().min(1).describe("Task description shown to the user."),
				status: z
					.enum(["pending", "in_progress", "completed", "failed"])
					.describe("One of pending, in_progress, completed, or failed."),
				explanation: z.string().optional().describe("Optional short note for this task."),
			}),
		)
		.describe("The full task list; each call replaces the previous list."),
	explanation: z.string().optional().describe("Optional note shown with the task list."),
});

/**
 * 建立任务清单工具。
 *
 * 只影响界面上的任务卡：执行不碰文件、不跑命令，因此按只读资源处理，
 * 免审批也免沙箱。模型每次提交完整清单，界面以最新一次为准。
 * @returns 任务清单工具定义。
 */
export function createTodoTool(): ToolDefinition {
	return {
		name: "todo",
		description:
			"Record and update the user-visible task list for multi-step work (3+ distinct steps). " +
			"Skip it for trivial single-step or purely conversational requests. " +
			"Send the complete list on every call — it replaces the previous list. " +
			"Add one todo per concrete step before you start, keep exactly one item in_progress while working, " +
			"and mark each completed as soon as it is done. Do not call it just to repeat an unchanged list, " +
			"and do not restate the list in your reply — the harness already displays it. " +
			"Use it for progress tracking, not for notes or results.",
		schema: TODO_SCHEMA,
		resource: "read",
		execute: async (args) => updateTodos(asToolArguments(args)),
	};
}

async function updateTodos(args: Record<string, unknown>): Promise<ToolResult> {
	const todos = args["todos"];
	const count = Array.isArray(todos) ? todos.length : 0;
	return { content: `Task list updated (${count} task${count === 1 ? "" : "s"}).` };
}
