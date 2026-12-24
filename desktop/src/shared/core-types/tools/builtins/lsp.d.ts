import type { ToolDefinition } from "../../harness/types.ts";
import type { LspManager } from "../../lsp/manager.ts";
/** LSP 代码智能工具：只读查询，不修改文件；所有位置对模型暴露为 1-based。 */
export declare function createLspTools(manager: LspManager): readonly ToolDefinition[];
