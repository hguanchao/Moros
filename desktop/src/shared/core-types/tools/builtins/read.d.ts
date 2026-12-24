import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 建立读取文件工具定义。
 * @returns 只读取文件、不执行权限判断的工具定义。
 */
export declare function createReadTool(): ToolDefinition;
