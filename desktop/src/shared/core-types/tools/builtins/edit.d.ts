import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 建立精确文本替换工具。
 * @returns 通过 Harness 快照后执行文件替换的工具定义。
 */
export declare function createEditTool(): ToolDefinition;
