import type { ToolDefinition } from "../../harness/types.ts";
export interface BashToolOptions {
	readonly shellPath?: string;
	readonly platform?: NodeJS.Platform;
	readonly env?: NodeJS.ProcessEnv;
	readonly timeoutMs?: number;
	readonly now?: () => number;
}
/**
 * 建立单个 shell 工具；配置的 shellPath 只用于同类型的工具。
 * @param kind 工具名与解释器类型。
 * @param options Shell 可执行文件、环境、超时及时钟配置。
 * @returns 交由统一 Harness 管线控制的 Shell 工具。
 */
export declare function createShellTool(kind: "bash" | "powershell", options?: BashToolOptions): ToolDefinition;
/**
 * 按运行平台装载单个 shell 工具：Windows 用 PowerShell，其余平台用 Bash。
 * 显式配置的 shellPath 优先决定工具类型，便于使用 Git Bash 或 pwsh。
 * @param options Shell 可执行文件、环境、超时及时钟配置。
 * @returns 当前平台对应的 shell 工具定义。
 */
export declare function createShellToolForPlatform(options?: BashToolOptions): ToolDefinition;
export declare function createShellArguments(shellPath: string, command: string, platform: NodeJS.Platform): string[];
