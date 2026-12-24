import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import { z } from "zod";
export declare const HOOK_EVENT_NAMES: readonly [
	"SessionStart",
	"UserPromptSubmit",
	"PermissionRequest",
	"PreToolUse",
	"PostToolUse",
	"Stop",
	"SessionEnd",
];
export type HookEventName = (typeof HOOK_EVENT_NAMES)[number];
declare const HookHandlerConfigSchema: z.ZodObject<
	{
		command: z.ZodString;
		matcher: z.ZodOptional<z.ZodString>;
		timeoutMs: z.ZodOptional<z.ZodNumber>;
	},
	z.core.$strict
>;
export declare const HooksFileSchema: z.ZodObject<
	{
		enabled: z.ZodDefault<z.ZodBoolean>;
		hooks: z.ZodDefault<
			z.ZodObject<
				{
					SessionStart: z.ZodOptional<
						z.ZodArray<
							z.ZodObject<
								{
									command: z.ZodString;
									matcher: z.ZodOptional<z.ZodString>;
									timeoutMs: z.ZodOptional<z.ZodNumber>;
								},
								z.core.$strict
							>
						>
					>;
					UserPromptSubmit: z.ZodOptional<
						z.ZodArray<
							z.ZodObject<
								{
									command: z.ZodString;
									matcher: z.ZodOptional<z.ZodString>;
									timeoutMs: z.ZodOptional<z.ZodNumber>;
								},
								z.core.$strict
							>
						>
					>;
					PermissionRequest: z.ZodOptional<
						z.ZodArray<
							z.ZodObject<
								{
									command: z.ZodString;
									matcher: z.ZodOptional<z.ZodString>;
									timeoutMs: z.ZodOptional<z.ZodNumber>;
								},
								z.core.$strict
							>
						>
					>;
					PreToolUse: z.ZodOptional<
						z.ZodArray<
							z.ZodObject<
								{
									command: z.ZodString;
									matcher: z.ZodOptional<z.ZodString>;
									timeoutMs: z.ZodOptional<z.ZodNumber>;
								},
								z.core.$strict
							>
						>
					>;
					PostToolUse: z.ZodOptional<
						z.ZodArray<
							z.ZodObject<
								{
									command: z.ZodString;
									matcher: z.ZodOptional<z.ZodString>;
									timeoutMs: z.ZodOptional<z.ZodNumber>;
								},
								z.core.$strict
							>
						>
					>;
					Stop: z.ZodOptional<
						z.ZodArray<
							z.ZodObject<
								{
									command: z.ZodString;
									matcher: z.ZodOptional<z.ZodString>;
									timeoutMs: z.ZodOptional<z.ZodNumber>;
								},
								z.core.$strict
							>
						>
					>;
					SessionEnd: z.ZodOptional<
						z.ZodArray<
							z.ZodObject<
								{
									command: z.ZodString;
									matcher: z.ZodOptional<z.ZodString>;
									timeoutMs: z.ZodOptional<z.ZodNumber>;
								},
								z.core.$strict
							>
						>
					>;
				},
				z.core.$strict
			>
		>;
	},
	z.core.$strict
>;
export type HookHandlerConfig = z.infer<typeof HookHandlerConfigSchema>;
export type HooksFile = z.infer<typeof HooksFileSchema>;
export interface HookInput {
	readonly event: HookEventName;
	readonly sessionId: string;
	readonly projectRoot: string;
	readonly cwd: string;
	readonly timestamp: string;
	readonly prompt?: string;
	readonly tool?: string;
	readonly toolInput?: unknown;
	readonly toolResult?: unknown;
	readonly isError?: boolean;
	readonly reason?: string;
	readonly finalText?: string;
}
export interface HookDecision {
	readonly decision?: "allow" | "deny";
	readonly reason?: string;
	readonly additionalContext?: string;
}
export interface HookOutcome {
	readonly decisions: readonly HookDecision[];
	readonly additionalContext: string;
	readonly denied: boolean;
	readonly reason?: string;
}
export interface HookTriggerInput extends Omit<HookInput, "event" | "timestamp" | "cwd"> {
	readonly cwd?: string;
	readonly timestamp?: string;
	readonly signal?: AbortSignal;
}
export interface HookRunner {
	run(event: HookEventName, input: HookInput, signal?: AbortSignal): Promise<HookOutcome>;
}
export interface HookManagerOptions {
	readonly homeDir: string;
	readonly onWarning?: (message: string) => void;
	readonly env?: NodeJS.ProcessEnv;
	readonly spawnProcess?: typeof spawn;
	readonly readFile?: typeof readFile;
	/** 项目级 hooks 属于可执行工作区内容；未信任时只加载用户级配置。 */
	readonly isTrusted?: (projectRoot: string) => Promise<boolean>;
}
/** 用户级与项目级 hook 配置；命令以 stdin 收 JSON，stdout 返回决定，退出码 2 表示阻断。 */
export declare class HookManager implements HookRunner {
	#private;
	constructor(options: HookManagerOptions);
	run(event: HookEventName, input: HookInput, signal?: AbortSignal): Promise<HookOutcome>;
}
/** 配置文件位置：用户级先于项目级，同名事件按文件顺序追加。 */
export declare function hookFilePaths(homeDir: string, projectRoot: string): readonly string[];
/** 解析 hook 配置；返回值保留默认字段，供测试与设置页复用。 */
export declare function parseHooksFile(raw: string): HooksFile;
export {};
