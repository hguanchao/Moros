import type { EventRecord } from "./events/schema.ts";
/**
 * 计划文档：批准时把最后一次计划提交写成 Markdown，落在 `<projectRoot>/.moros/plans/`。
 *
 * 与 spec 一致——工具本身只读，批准动作由内核落盘；磁盘上的文件即「已批准计划」的
 * 事实源，事件流里的 `tool.call` 是正文来源，重启后仍可重放。
 */
/** plans 根目录（项目相对路径，用于提示词与展示）。 */
export declare const PLANS_RELATIVE_DIRECTORY = ".moros/plans";
/** plans 根目录的绝对路径。 */
export declare function plansRoot(projectRoot: string): string;
/**
 * 计划文件名（不含扩展名）：从 Markdown 的一级标题派生 ASCII slug，再拼上事件 seq 保证唯一。
 * 中文标题派生不出 ASCII 时退回 `plan-<seq>`。
 */
export declare function planFileStem(text: string, seq: number): string;
/** 计划文档的项目相对路径（正斜杠），用于事件、记录卡与提示词。 */
export declare function planRelativePath(stem: string): string;
/** 写入一份已批准的计划文档（原子替换，允许修订后再次批准覆盖同 seq 的文件）。 */
export declare function writePlanDocument(projectRoot: string, stem: string, content: string): Promise<string>;
export interface PlanSubmission {
	readonly text: string;
	readonly toolCallId: string;
	readonly seq: number;
}
/**
 * 取 `sinceSeq` 之后最后一次 plan 工具提交的正文。
 *
 * sinceSeq 是进入计划模式时的事件序号：更早的历史计划不算当前待批准计划，
 * 避免重新进入计划模式时把旧计划当成新的待批准项。
 */
export declare function latestPlanSubmission(
	events: readonly EventRecord[],
	sinceSeq?: number,
): PlanSubmission | undefined;
/** 批准计划后交给模型的实现指令；文档已落盘，指令引用其相对路径。 */
export declare function planImplementationPrompt(path: string, text: string): string;
