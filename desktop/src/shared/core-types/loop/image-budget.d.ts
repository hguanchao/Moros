import type { CanonicalMessage } from "../llm/types.ts";
/**
 * 请求前的图片预算控制。
 *
 * 图片以 Base64 常驻内存并随每轮请求重发，长会话如果不做裁剪，会同时撑大驻留内存与
 * 请求体（Base64 在线路上还有约 4/3 的膨胀）。策略是「最近优先」：从最新消息往回保留，
 * 累计超出字节预算或张数上限后，更旧的图片替换成固定文案的文本占位——模型知道那里
 * 原本有图，但不必再为它付带宽与 token。
 *
 * JSONL 事件流只存元数据（attachmentId/mediaType/width/height/bytes），这里裁剪的是
 * 内存中的规范消息，不触碰落盘内容：历史仍然完整，重新恢复时按同一条策略再裁一次。
 */
/** 预算覆盖项；仅测试或特殊调用需要收紧，默认取全局上限。 */
export interface ImageBudget {
	readonly maxBytes?: number;
	readonly maxImages?: number;
}
/**
 * 裁剪消息里的图片部件，返回新数组；没有超预算时返回内容等价的新数组。
 *
 * 最新的一张图无论多大都保留：用户刚发的图必须被模型看到，体积问题应由输入校验拦住，
 * 而不是在这里静默丢弃。旧图被换成文本后不再持有 Base64，原字符串可被回收。
 *
 * @param messages 待发送的规范消息（不会被修改）。
 * @param options 预算覆盖。
 * @returns 裁剪后的消息数组；图片顺序与消息顺序保持不变。
 */
export declare function applyImageBudget(
	messages: readonly CanonicalMessage[],
	options?: ImageBudget,
): CanonicalMessage[];
/**
 * 回放前决定哪些历史图片值得解码。
 *
 * 与 `applyImageBudget` 同一套策略，但输入是事件元数据里的 `bytes`，因此不必读取附件
 * 文件、更不必做 Base64 解码，就能把「恢复会话」的开销压到预算之内。
 *
 * @param sizes 按时间顺序排列的图片原始字节数。
 * @param options 预算覆盖。
 * @returns 与 `sizes` 等长的保留标记；最新的一张恒为 true。
 */
export declare function planImageRetention(sizes: readonly number[], options?: ImageBudget): boolean[];
