import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 建立递归 glob 文件查找工具。
 * @returns 只遍历项目目录、不跟随符号链接的工具定义。
 */
export declare function createGlobTool(): ToolDefinition;
