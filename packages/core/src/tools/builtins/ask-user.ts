import { randomUUID } from "node:crypto";

import { z } from "zod";

import type { ToolDefinition, ToolResult } from "../../harness/types.ts";
import { asToolArguments } from "../tool-utils.ts";

const QUESTION_SCHEMA = z.object({
	questions: z
		.array(
			z.object({
				header: z.string().min(1).max(12).describe("Short label for the question, at most 12 characters."),
				question: z.string().min(1).describe("The question shown to the user."),
				options: z
					.array(
						z.object({
							label: z.string().min(1).describe("Option label."),
							description: z.string().optional().describe("Short explanation of this option."),
						}),
					)
					.min(2)
					.max(4)
					.describe("Two to four concrete options. The host appends a free-text Other option."),
				multiSelect: z
					.boolean()
					.default(false)
					.describe("Allow more than one option to be selected. Defaults to false."),
			}),
		)
		.min(1)
		.max(4)
		.describe("One to four questions shown together as a single form."),
});

/**
 * 结构化提问工具：模型在「这个决定该由用户做」时调用，宿主渲染成问卷卡并阻塞当前回合，
 * 用户的答案作为工具结果回灌模型，随后进入下一轮推理。
 *
 * 只在宿主提供 requestUserInput 回调时装配；无 UI 环境（CI / 无 TTY CLI）里工具不存在。
 * 执行本身不碰文件、不跑命令，因此按只读资源处理，免审批也免沙箱。
 */
export function createAskUserTool(): ToolDefinition {
	return {
		name: "ask_user",
		description:
			"Ask the user a structured question when the decision must be theirs, not yours. " +
			"Use it when you cannot safely guess a preference, architecture choice, or approach, " +
			"or when several reasonable options lead to very different work. " +
			"Provide 1-4 questions, each with 2-4 concrete options and a short header. " +
			"The host appends a free-text Other option automatically — do not add it yourself. " +
			"The user's answer is returned to you as the tool result; continue the work from that answer. " +
			"Do not use it for trivial decisions or to ask permission for tool calls — that is the approval system.",
		schema: QUESTION_SCHEMA,
		resource: "read",
		execute: async (args, context) => askUser(asToolArguments(args), context),
	};
}

async function askUser(
	args: Record<string, unknown>,
	context: Parameters<ToolDefinition["execute"]>[1],
): Promise<ToolResult> {
	const requestUserInput = context.requestUserInput;
	if (requestUserInput === undefined) return { content: "No user input channel is available", isError: true };

	const parsed = QUESTION_SCHEMA.safeParse(args);
	if (!parsed.success) return { content: `Invalid question: ${parsed.error.message}`, isError: true };

	const result = await requestUserInput(
		{
			id: randomUUID(),
			toolCallId: context.toolCallId ?? "",
			questions: parsed.data.questions.map((question) => ({
				...question,
				options: question.options.map((option) =>
					option.description === undefined
						? { label: option.label }
						: { label: option.label, description: option.description },
				),
			})),
		},
		context.sessionId,
		context.signal,
	);
	if (result.outcome !== "answered") {
		// 跳过/超时是用户正常决策，不是工具失败：不标 isError，避免对话流显示成红错。
		return { content: `User ${result.outcome} the question` };
	}
	return { content: JSON.stringify(result.answers) };
}
