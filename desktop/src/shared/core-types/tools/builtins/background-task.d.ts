import { spawn, type ChildProcess } from "node:child_process";
import type { ToolContext, ToolDefinition } from "../../harness/types.ts";
export type BackgroundTaskStatus = "running" | "exited" | "stopped" | "timeout";
interface BackgroundTask {
	readonly id: string;
	readonly sessionId: string;
	readonly child: ChildProcess;
	readonly platform: NodeJS.Platform;
	readonly startedAt: number;
	output: Buffer;
	outputEnd: number;
	status: BackgroundTaskStatus;
	exitCode?: number;
	timer?: NodeJS.Timeout;
	settled: boolean;
	closed: Promise<void>;
}
export interface BackgroundTaskManagerOptions {
	readonly now?: () => number;
	readonly spawnProcess?: typeof spawn;
	readonly terminateProcess?: (child: ChildProcess, platform: NodeJS.Platform) => void;
	readonly onStarted?: (task: { readonly id: string; readonly sessionId: string }) => Promise<void> | void;
	readonly onFinished?: (task: {
		readonly id: string;
		readonly sessionId: string;
		readonly status: Exclude<BackgroundTaskStatus, "running">;
		readonly exitCode: number;
	}) => Promise<void> | void;
	readonly onWarning?: (message: string) => void;
}
export interface BackgroundTaskOptions {
	readonly manager: BackgroundTaskManager;
	readonly shellPath?: string;
	readonly platform?: NodeJS.Platform;
	readonly env?: NodeJS.ProcessEnv;
}
export declare class BackgroundTaskManager {
	#private;
	constructor(options?: BackgroundTaskManagerOptions);
	start(
		command: string,
		context: ToolContext,
		options: Omit<BackgroundTaskOptions, "manager">,
		timeoutSec?: number,
	): Promise<string>;
	list(sessionId: string): readonly Pick<BackgroundTask, "id" | "status" | "exitCode" | "startedAt">[];
	forgetSession(sessionId: string): void;
	hasRunning(sessionId: string): boolean;
	logs(
		sessionId: string,
		taskId: string,
		offset: number,
	): {
		text: string;
		nextOffset: number;
		truncated: boolean;
	};
	write(sessionId: string, taskId: string, input: string): Promise<void>;
	stop(sessionId: string, taskId: string): Promise<void>;
	dispose(): Promise<void>;
}
export declare function createBackgroundTaskTools(options: BackgroundTaskOptions): readonly ToolDefinition[];
export {};
