import type { EventRecord } from "../events/schema.ts";
import type { SessionMeta } from "./session-manager.ts";
/** 会话导出支持的三种格式；由目标文件扩展名决定。 */
export type SessionExportFormat = "json" | "markdown" | "html";
/** 一次导出的结果；路径为经沙箱校验后的绝对路径。 */
export interface SessionExportResult {
	readonly path: string;
	readonly format: SessionExportFormat;
	readonly bytes: number;
	/** 目标文件原本不存在。 */
	readonly created: boolean;
}
/**
 * 把会话事件流渲染成指定格式的导出内容。
 * @param meta 会话元数据，用于文件头。
 * @param events 按 seq 升序的完整事件记录。
 * @param format 目标格式。
 * @returns 可直接写入文件的 UTF-8 文本。
 */
export declare function renderSessionExport(
	meta: SessionMeta,
	events: readonly EventRecord[],
	format: SessionExportFormat,
): string;
