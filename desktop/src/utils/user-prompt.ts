/**
 * 用户消息的「展示文本」解析。
 *
 * 发送时为了让模型拿到结构化引用，user.input 的正文是
 * `<conversation_quote>{...}</conversation_quote>` + 防注入说明 + 用户正文。
 * 直接渲染会把这段协议文本暴露在气泡里，因此展示层统一剥掉协议块：
 * 引用还原成引用块，正文只留用户真正输入的内容。
 */

export interface UserPrompt {
	/** 用户真正输入的文字。 */
	readonly text: string;
	/** 引用原文，按顺序展示为引用块。 */
	readonly quotes: readonly string[];
}

const PROTOCOL_PREFIX =
	/^<conversation_quote>\n([\s\S]*?)\n<\/conversation_quote>\n\n(?:Note:[^\n]*\n\n)?(?:<referenced_files>[\s\S]*?<\/referenced_files>\n\n)?/;

/** 解析 user.input 正文；没有协议块时原样返回。 */
export function parseUserPrompt(prompt: string): UserPrompt {
	const match = PROTOCOL_PREFIX.exec(prompt);
	if (match === null) return { text: prompt, quotes: [] };
	try {
		const material = JSON.parse(match[1] ?? "") as { quotes?: readonly { text?: string }[] };
		const quotes = (material.quotes ?? [])
			.map((quote) => (typeof quote.text === "string" ? quote.text.trim() : ""))
			.filter((text) => text.length > 0);
		return { text: prompt.slice(match[0].length), quotes };
	} catch {
		// 结构异常时退回原文，避免把消息吃掉
		return { text: prompt, quotes: [] };
	}
}

/** 复制/编辑用的可读文本：引用以 `> ` 前缀保留，正文附在后面。 */
export function userPromptText(prompt: string): string {
	const { text, quotes } = parseUserPrompt(prompt);
	if (quotes.length === 0) return text;
	const quoted = quotes.map((quote) => `> ${quote.split("\n").join("\n> ")}`).join("\n>\n");
	return text.trim().length === 0 ? quoted : `${quoted}\n\n${text}`;
}
