export type DiffLineKind = "equal" | "add" | "remove";
export interface DiffLine {
	readonly kind: DiffLineKind;
	/** 旧文件行号（1 起）；新增行为 undefined。 */
	readonly oldLine?: number;
	/** 新文件行号（1 起）；删除行为 undefined。 */
	readonly newLine?: number;
	readonly text: string;
}
export interface DiffHunk {
	readonly oldStart: number;
	readonly oldCount: number;
	readonly newStart: number;
	readonly newCount: number;
	readonly lines: readonly DiffLine[];
}
export interface DiffResult {
	readonly hunks: readonly DiffHunk[];
	readonly added: number;
	readonly removed: number;
	/** 任一侧是二进制或超过文本上限时为 true。 */
	readonly binary: boolean;
	/** 行数过大而退化为整体替换。 */
	readonly degraded: boolean;
	readonly beforeBytes: number;
	readonly afterBytes: number;
}
/**
 * 计算两份文本的行级差异（LCS，带前后缀裁剪）。
 *
 * 只做展示用途：超大输入降级为「整段删除 + 整段新增」，不抛错；二进制返回空 hunk 并
 * 标记 binary。结果按统一 diff 习惯切成带 3 行上下文的 hunk。
 * @param before 旧文本；文件新建时为 null。
 * @param after 新文本；文件删除时为 null。
 * @param options 二进制标记与字节数由调用方提供，用于展示。
 */
export declare function diffLines(
	before: string | null,
	after: string | null,
	options?: {
		readonly binary?: boolean;
		readonly beforeBytes?: number;
		readonly afterBytes?: number;
	},
): DiffResult;
/** 单个文件的净变更输入（哈希来自 file.changed 事件 payload）。 */
export interface FileChangeEntry {
	readonly path: string;
	/** 该路径首次变更前的快照哈希；新建文件为 null。 */
	readonly before: string | null;
	/** 该路径末次变更后的快照哈希；删除文件为 null。 */
	readonly after: string | null;
}
/** 会话级变更汇总：按文件去重的净增删行统计。 */
export interface ChangeSummary {
	readonly files: number;
	readonly added: number;
	readonly removed: number;
}
/**
 * 汇总会话级净变更：按 path 去重（首个 before → 末个 after），逐文件计算增删行并累加。
 *
 * 纯逻辑，快照读取通过 `get` 注入，便于测试。单个文件快照缺失/损坏时跳过，不影响整体；
 * 最终内容回到原样（before === after）的文件不计入。
 */
export declare function summarizeChangeStats(
	entries: readonly FileChangeEntry[],
	get: (hash: string) => Promise<Buffer>,
): Promise<ChangeSummary>;
/** 文本是否像二进制：前 8 KiB 含 NUL。 */
export declare function looksBinary(buffer: Buffer | null): boolean;
/** 把 Buffer 解码为 diff 文本；超限或二进制时返回 null。 */
export declare function decodeDiffText(
	buffer: Buffer | null,
	options?: {
		maxBytes?: number;
	},
): {
	text: string | null;
	binary: boolean;
	bytes: number;
};
