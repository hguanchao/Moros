/** 计划文档的展示辅助：标题提取与「实现指令」识别。 */

/**
 * 计划正文通常以 Markdown `# 标题` 开头：把首行提为卡片标题，正文不再重复一级标题。
 * 没有标题时 heading 为空字符串，由调用方补默认文案。
 */
export function planDocumentParts(plan: string): { readonly heading: string; readonly body: string } {
	const lines = plan.split("\n");
	const headingIndex = lines.findIndex((line) => line.trim().length > 0);
	const hasHeading = headingIndex >= 0 && /^#\s+/.test(lines[headingIndex] ?? "");
	return {
		heading: hasHeading ? (lines[headingIndex] ?? "").replace(/^#\s+/, "").trim() : "",
		body: hasHeading ? lines.slice(headingIndex + 1).join("\n") : plan,
	};
}

/** 批准计划后内核生成、由宿主作为下一条用户消息发出的实现指令；对话流里不重复展示全文。 */
export function isPlanImplementationPrompt(text: string): boolean {
	return /^Implement this plan\b/.test(text.trimStart());
}
