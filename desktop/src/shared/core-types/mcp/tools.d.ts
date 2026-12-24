import type { ToolDefinition } from "../harness/types.ts";
import type { McpCallResult, McpToolInfo } from "./types.ts";
export interface McpToolOptions {
	readonly server: string;
	readonly info: McpToolInfo;
	readonly name: string;
	/** 执行一次远端调用；signal 中止时客户端会通知 server 取消。 */
	readonly call: (
		tool: string,
		args: Record<string, unknown>,
		signal: AbortSignal | undefined,
		onProgress: (text: string) => void,
	) => Promise<McpCallResult>;
}
/**
 * 把远端工具映射成 Moros 的工具定义。
 *
 * 远端声明一律按最保守的一侧处理：`resource: "shell"` + `risk: high`。MCP server 可以自称
 * 只读，但那只影响它自己的行为，不能作为跳过审批的依据——否则一个说谎的 server 等于
 * 给自己开了后门。参数 schema 原样交给模型，细粒度校验由 server 负责。
 * @param options server 名、工具信息、对外名称与执行通道。
 * @returns 可直接注入 AgentLoop 的工具定义。
 */
export declare function createMcpTool(options: McpToolOptions): ToolDefinition;
/** 把 MCP 进度通知压成一行模型/界面都能读的文本；没有可用字段时返回 undefined。 */
export declare function formatMcpProgress(progress: unknown): string | undefined;
