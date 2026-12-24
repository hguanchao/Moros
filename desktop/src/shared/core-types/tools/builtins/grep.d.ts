import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 建立项目内文本搜索工具。
 * @returns 只搜索普通文件且不跟随符号链接的工具定义。
 */
export declare function createGrepTool(): ToolDefinition;
