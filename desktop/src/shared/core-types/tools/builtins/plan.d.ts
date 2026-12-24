import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 建立「计划」工具，只在计划模式下注入。
 *
 * 模型在只读规划阶段用它提交完整计划；界面把这次调用的参数渲染成计划卡，等待使用者
 * 批准后再进入实现。执行本身不改任何状态，因此按只读资源处理。
 * @returns 计划提交工具定义。
 */
export declare function createPlanTool(): ToolDefinition;
