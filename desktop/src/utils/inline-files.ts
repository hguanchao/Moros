import { call } from "../api/api.ts";
import type { DraftMention } from "../store/draft.ts";
import { MAX_FILE_INLINE_BYTES, MAX_TOTAL_INLINE_BYTES, truncateToBudget, type InlineFile } from "./model-input.ts";

/** 绝对路径（Windows 盘符或 Unix / 开头）视为外部文件，与工作区相对路径区分读取接口。 */
export function isExternalPath(value: string): boolean {
	return /^([A-Za-z]:[\\/]|\/)/.test(value);
}

/**
 * 读取 file mention 的内容并按预算内联；失败/二进制/超预算降级为占位文本，不阻断发送。
 * 必须在会话确定（工作区已切换）之后调用，否则首条消息会读到旧工作区。
 */
export async function collectInlineFilesFromMentions(activeMentions: readonly DraftMention[]): Promise<InlineFile[]> {
	const files: InlineFile[] = [];
	let used = 0;
	for (const mention of activeMentions) {
		if (mention.kind !== "file") continue;
		// 外部文件（系统对话框挑过的绝对路径）与工作区文件读取来源不同，预算与降级共用
		const external = isExternalPath(mention.value);
		try {
			const result = external
				? await call(window.moros.fileReadPicked(mention.value))
				: await call(window.moros.workspaceRead(mention.value));
			if (result.binary || result.text === null) {
				files.push({
					path: mention.value,
					text: "",
					note: external ? "(binary file; content not inlined)" : "(binary or unreadable; use the Read tool)",
				});
				continue;
			}
			const remaining = MAX_TOTAL_INLINE_BYTES - used;
			const budget = Math.min(MAX_FILE_INLINE_BYTES, remaining);
			if (budget <= 0) {
				files.push({ path: mention.value, text: "", note: `(skipped: inline budget reached; use the Read tool)` });
				continue;
			}
			const clipped = truncateToBudget(result.text, budget);
			used += new TextEncoder().encode(clipped.text).length;
			files.push({ path: mention.value, text: clipped.text, truncated: clipped.truncated || result.truncated });
		} catch {
			files.push({
				path: mention.value,
				text: "",
				note: external
					? "(unavailable; pick the file again to attach it)"
					: `(not found or unreadable; use the Read tool)`,
			});
		}
	}
	return files;
}
