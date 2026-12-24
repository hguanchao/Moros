import { type SpecStage } from "../../specs.ts";
import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 建立「规格提交」工具，只在 spec 工作流激活时注入。
 *
 * 模型在只读的规格编写阶段用它逐段提交文档；界面把这次调用的参数渲染成规格卡，等使用者
 * 批准后由内核把正文写入 `.moros/specs/<slug>/`。执行本身不写任何文件，因此按只读资源处理。
 * @param active 当前活跃规格的目录名与所处阶段（工具面与状态同轮生成，不会跨轮错位）。
 * @returns 规格提交工具定义。
 */
export declare function createSpecTool(active: { readonly slug: string; readonly stage: SpecStage }): ToolDefinition;
