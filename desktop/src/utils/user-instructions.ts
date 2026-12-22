/** 用户指令正文比较：只关心内容差异，换行风格不同不算改动。 */
export function instructionContentChanged(left: string, right: string): boolean {
	return normalizeInstructionNewlines(left) !== normalizeInstructionNewlines(right);
}

/** 统一 CRLF/CR 为 LF：跨平台保存时避免同一份内容被判成有改动。 */
export function normalizeInstructionNewlines(content: string): string {
	return content.replace(/\r\n?/g, "\n");
}

/** 保存时沿用原文的换行风格（取首次出现的换行序列），Windows 下不会被强行换成 LF。 */
export function preserveInstructionNewlines(content: string, base: string): string {
	const newline = base.match(/\r\n|\r|\n/)?.[0] ?? "\n";
	return normalizeInstructionNewlines(content).replace(/\n/g, newline);
}
