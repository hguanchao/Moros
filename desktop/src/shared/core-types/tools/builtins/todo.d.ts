import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 建立任务清单工具。
 *
 * 只影响界面上的任务卡：执行不碰文件、不跑命令，因此按只读资源处理，
 * 免审批也免沙箱。模型每次提交完整清单，界面以最新一次为准。
 * @returns 任务清单工具定义。
 */
export declare function createTodoTool(): ToolDefinition;
