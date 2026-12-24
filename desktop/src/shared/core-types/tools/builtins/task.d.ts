import type { ToolDefinition, ToolContext, ToolResult } from "../../harness/types.ts";
/**
 * 委派任务的执行通道；由 Core 注入，把 task 调用转成一次性子会话运行。
 *
 * Core 组装工具时才知道自己有哪些服务（会话管理、审批、配置），工具工厂保持纯定义，
 * 运行通道在装配时绑进来——与 bash 工具的 ShellAdapter 同一套路。
 */
export type TaskRunner = (task: string, context: ToolContext) => Promise<ToolResult>;
/**
 * 建立「委派子代理」工具。
 *
 * 委派本身不碰文件，按只读资源处理；子代理内部的动作照常走拦截管线与审批。执行通道
 * 由 Core 注入：工具定义不含任何会话或 LLM 依赖，保证工具面可以在无 Core 的测试里组装。
 * @param runner 子会话执行通道。
 * @returns task 工具定义。
 */
export declare function createTaskTool(runner: TaskRunner): ToolDefinition;
